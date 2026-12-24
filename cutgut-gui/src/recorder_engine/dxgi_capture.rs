//! Experimental native Windows Desktop Duplication capture (`Etap 2`).
//!
//! This is the optional alternative to FFmpeg's `ddagrab` input. It owns
//! one `ID3D11Device` per capture session, duplicates the selected
//! `output_idx` via `IDXGIOutputDuplication`, copies every acquired frame
//! into its own staging texture **before** `ReleaseFrame()`, and feeds
//! raw BGRA frames at the target FPS into the existing FFmpeg encoder on
//! `pipe:0` (`-f rawvideo`).
//!
//! The point of the native path is Alt-Tab resilience: when Windows
//! reports `DXGI_ERROR_ACCESS_LOST`, only the `IDXGIOutputDuplication` is
//! released (the D3D11 device/context and staging texture stay alive and
//! the QPC frame clock is never reset). The duplication is recreated in
//! a loop with 50 / 100 / 200 / 500 ms backoff while the last valid frame
//! is repeated at the target cadence, so the FFmpeg process keeps running
//! and the replay buffer gets no session restart / `restart gap(s) skipped`.
//!
//! Toggle with the environment variable `CUTGUT_CAPTURE_BACKEND=dxgi`
//! (default is the existing `ddagrab` path; `CUTGUT_CAPTURE_BACKEND=ddagrab`
//! forces the fallback explicitly).

use std::io::Write;
use std::process::ChildStdin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D, D3D11_CPU_ACCESS_READ,
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_READ, D3D11_SDK_VERSION,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{
    IDXGIAdapter, IDXGIDevice, IDXGIOutput, IDXGIOutput1, IDXGIOutputDuplication, IDXGIResource,
    DXGI_ERROR_ACCESS_LOST, DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO,
};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows_core::Interface;

use super::engine_log;

/// Environment variable selecting the capture backend. `dxgi` (or
/// `native`) enables the experimental native Desktop Duplication path;
/// anything else — including the default — keeps FFmpeg `ddagrab`.
pub(super) const CAPTURE_BACKEND_ENV: &str = "CUTGUT_CAPTURE_BACKEND";

/// Backoff before each recreation attempt of `IDXGIOutputDuplication`
/// after `DXGI_ERROR_ACCESS_LOST`. The last step is held for further
/// failures (50, 100, 200, 500, 500, ... ms).
pub(super) const RECOVERY_BACKOFF_MS: [u64; 4] = [50, 100, 200, 500];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CaptureBackend {
    Ddagrabb,
    Dxgi,
}

/// Pure parser so the toggle is unit-testable without mutating process
/// environment state.
fn parse_capture_backend(value: Option<&str>) -> CaptureBackend {
    match value.map(str::trim).map(str::to_ascii_lowercase).as_deref() {
        Some("dxgi") | Some("native") => CaptureBackend::Dxgi,
        _ => CaptureBackend::Ddagrabb,
    }
}

pub(super) fn capture_backend_from_env() -> CaptureBackend {
    parse_capture_backend(std::env::var(CAPTURE_BACKEND_ENV).ok().as_deref())
}

/// One QPC tick deadline for frame `frame_index`, computed from the
/// session's fixed `start` tick. Recovery never changes `start`, so the
/// output stays on the same 60 fps (or configured target) timeline across
/// an `ACCESS_LOST` event instead of restarting timestamps.
fn frame_deadline(start: i64, frame_index: u64, freq: i64, fps: u64) -> i64 {
    (start as i128 + (frame_index as i128 * freq as i128) / fps.max(1) as i128)
        .clamp(i64::MIN as i128, i64::MAX as i128) as i64
}

fn qpc_now() -> i64 {
    let mut value = 0i64;
    // SAFETY: plain QPC query with a valid out-pointer.
    unsafe {
        let _ = QueryPerformanceCounter(&mut value);
    }
    value
}

fn qpc_frequency() -> i64 {
    let mut value = 0i64;
    // SAFETY: plain QPC frequency query with a valid out-pointer.
    unsafe {
        let _ = QueryPerformanceFrequency(&mut value);
    }
    value.max(1)
}

fn ms_to_ticks(ms: u64, freq: i64) -> i64 {
    (freq as i128 * ms as i128 / 1000) as i64
}

/// Waits for an absolute QPC deadline in short chunks so teardown can
/// interrupt the capture thread promptly. Returns false when stop was
/// requested.
fn wait_until(deadline: i64, freq: i64, stop: &AtomicBool) -> bool {
    loop {
        if stop.load(Ordering::SeqCst) {
            return false;
        }
        let now = qpc_now();
        if now >= deadline {
            return true;
        }
        let remaining_ticks = (deadline - now).max(0) as u128;
        let remaining_ns = (remaining_ticks * 1_000_000_000u128 / freq as u128) as u64;
        // Cap the sleep so a stop request (Alt-Tab test teardown, idle
        // pause, monitor follow) is noticed within ~20 ms even at low FPS.
        let sleep_ns = remaining_ns.clamp(1, 20_000_000);
        std::thread::sleep(Duration::from_nanos(sleep_ns));
    }
}

enum FrameOutcome {
    NewFrame,
    NoFrame,
    AccessLost,
    Error(String),
}

/// Native Desktop Duplication capture state. The D3D11 device, immediate
/// context and staging texture live for the whole session; only
/// `duplication` is dropped and recreated on `ACCESS_LOST`.
pub(super) struct DxgiCapture {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    duplication: Option<IDXGIOutputDuplication>,
    output_idx: u32,
    width: u32,
    height: u32,
    staging: ID3D11Texture2D,
    last_frame: Vec<u8>,
    has_frame: bool,
}

impl DxgiCapture {
    pub(super) fn new(output_idx: u32) -> Result<Self, String> {
        let mut device: Option<ID3D11Device> = None;
        let mut context: Option<ID3D11DeviceContext> = None;
        // SAFETY: all out-pointers are valid stack slots; the adapter is
        // the default (None) and the feature list is a static slice.
        unsafe {
            D3D11CreateDevice(
                None::<&IDXGIAdapter>,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE(std::ptr::null_mut()),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&[D3D_FEATURE_LEVEL_11_0]),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
        }
        .map_err(|error| format!("D3D11CreateDevice failed: {error}"))?;
        let device = device.ok_or_else(|| "D3D11CreateDevice returned no device".to_string())?;
        let context = context.ok_or_else(|| "D3D11CreateDevice returned no context".to_string())?;
        let (width, height) = output_dimensions(&device, output_idx)?;
        let staging = create_staging_texture(&device, width, height)?;
        let duplication = create_duplication(&device, output_idx)?;
        let frame_bytes = (width as usize)
            .checked_mul(height as usize)
            .and_then(|pixels| pixels.checked_mul(4))
            .ok_or_else(|| format!("desktop frame too large: {width}x{height}"))?;
        Ok(Self {
            device,
            context,
            duplication: Some(duplication),
            output_idx,
            width,
            height,
            staging,
            last_frame: vec![0u8; frame_bytes],
            has_frame: false,
        })
    }

    pub(super) fn width(&self) -> u32 {
        self.width
    }

    pub(super) fn height(&self) -> u32 {
        self.height
    }

    /// Recreates only `IDXGIOutputDuplication`. The D3D11 device, context
    /// and staging texture are intentionally kept alive across recovery.
    fn try_recover(&mut self) -> Result<(), String> {
        self.duplication = None;
        let output = device_output(&self.device, self.output_idx)?;
        let desc = unsafe { output.GetDesc() }
            .map_err(|error| format!("IDXGIOutput::GetDesc failed: {error}"))?;
        let width = (desc.DesktopCoordinates.right - desc.DesktopCoordinates.left) as u32;
        let height = (desc.DesktopCoordinates.bottom - desc.DesktopCoordinates.top) as u32;
        if width != self.width || height != self.height {
            return Err(format!(
                "output resolution changed from {}x{} to {width}x{height}",
                self.width, self.height
            ));
        }
        let output1: IDXGIOutput1 = output
            .cast()
            .map_err(|error| format!("IDXGIOutput1 cast failed: {error}"))?;
        let duplication = unsafe { output1.DuplicateOutput(&self.device) }
            .map_err(|error| format!("DuplicateOutput failed: {error}"))?;
        self.duplication = Some(duplication);
        Ok(())
    }

    fn poll_frame(&mut self) -> FrameOutcome {
        // Clone the COM handle so the borrow of `self.duplication` ends
        // before the frame copy touches `self.context`/`self.staging`.
        let Some(duplication) = self.duplication.clone() else {
            return FrameOutcome::AccessLost;
        };
        let mut frame_info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource: Option<IDXGIResource> = None;
        let acquired = unsafe { duplication.AcquireNextFrame(0, &mut frame_info, &mut resource) };
        match acquired {
            Ok(()) => {
                // Copy to our own staging texture BEFORE ReleaseFrame():
                // the acquired desktop texture is only valid until then.
                let copy_result = self.copy_acquired_frame(resource);
                let release_result = unsafe { duplication.ReleaseFrame() };
                if let Err(error) = copy_result {
                    return FrameOutcome::Error(error);
                }
                if let Err(error) = release_result {
                    return FrameOutcome::Error(format!("ReleaseFrame failed: {error}"));
                }
                match self.read_back_frame() {
                    Ok(()) => {
                        self.has_frame = true;
                        FrameOutcome::NewFrame
                    }
                    Err(error) => FrameOutcome::Error(error),
                }
            }
            Err(error) if error.code() == DXGI_ERROR_WAIT_TIMEOUT => FrameOutcome::NoFrame,
            Err(error) if error.code() == DXGI_ERROR_ACCESS_LOST => FrameOutcome::AccessLost,
            Err(error) => FrameOutcome::Error(format!("AcquireNextFrame failed: {error}")),
        }
    }

    fn copy_acquired_frame(&mut self, resource: Option<IDXGIResource>) -> Result<(), String> {
        let resource =
            resource.ok_or_else(|| "AcquireNextFrame returned no desktop resource".to_string())?;
        let source: ID3D11Texture2D = resource
            .cast()
            .map_err(|error| format!("ID3D11Texture2D cast failed: {error}"))?;
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: desc is a valid out-slot for GetDesc.
        unsafe { source.GetDesc(&mut desc) };
        if desc.Width != self.width || desc.Height != self.height {
            return Err(format!(
                "desktop frame size {}x{} does not match {}x{}",
                desc.Width, desc.Height, self.width, self.height
            ));
        }
        // SAFETY: both textures are 2D BGRA8 with matching dimensions;
        // the immediate context is only used by this capture thread.
        unsafe { self.context.CopyResource(&self.staging, &source) };
        Ok(())
    }

    fn read_back_frame(&mut self) -> Result<(), String> {
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: staging is a CPU-readable staging texture; mapped is a
        // valid out-structure and is always Unmap'ed below.
        unsafe {
            self.context
                .Map(&self.staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
        }
        .map_err(|error| format!("Map staging texture failed: {error}"))?;
        let row_bytes = self.width as usize * 4;
        let pitch = mapped.RowPitch as usize;
        let copy_result = if mapped.pData.is_null() || pitch < row_bytes {
            Err("staging texture map returned an invalid pointer/pitch".to_string())
        } else {
            // SAFETY: mapped.pData points to `height` rows of `pitch`
            // bytes; row_bytes <= pitch and last_frame is exactly
            // width * height * 4 bytes.
            unsafe {
                let source = mapped.pData as *const u8;
                for row in 0..self.height as usize {
                    let source_row = std::slice::from_raw_parts(source.add(row * pitch), row_bytes);
                    let destination_start = row * row_bytes;
                    self.last_frame[destination_start..destination_start + row_bytes]
                        .copy_from_slice(source_row);
                }
            }
            Ok(())
        };
        // SAFETY: pairs with the successful Map above.
        unsafe { self.context.Unmap(&self.staging, 0) };
        copy_result
    }

    fn stream(mut self, mut stdin: ChildStdin, fps: u32, stop: Arc<AtomicBool>) {
        let _timer = crate::player::TimerResolution::raise();
        let frequency = qpc_frequency();
        let start = qpc_now();
        let target_fps = u64::from(fps.max(1));
        let mut frame_index: u64 = 0;
        let mut recovery_backoff_index: usize = 0;
        let mut next_retry_qpc = 0i64;
        let mut in_recovery = false;

        loop {
            if stop.load(Ordering::SeqCst) {
                break;
            }
            let deadline = frame_deadline(start, frame_index, frequency, target_fps);
            if !wait_until(deadline, frequency, &stop) {
                break;
            }
            let now = qpc_now();

            if self.duplication.is_none() {
                if !in_recovery {
                    in_recovery = true;
                    recovery_backoff_index = 0;
                    next_retry_qpc = now + ms_to_ticks(RECOVERY_BACKOFF_MS[0], frequency);
                } else if now >= next_retry_qpc {
                    match self.try_recover() {
                        Ok(()) => {
                            engine_log("DXGI: duplication recovered");
                            in_recovery = false;
                            recovery_backoff_index = 0;
                        }
                        Err(error) => {
                            if recovery_backoff_index == 0 {
                                engine_log(&format!(
                                    "DXGI: duplication recovery pending ({error})"
                                ));
                            }
                            recovery_backoff_index =
                                (recovery_backoff_index + 1).min(RECOVERY_BACKOFF_MS.len() - 1);
                            next_retry_qpc = now
                                + ms_to_ticks(
                                    RECOVERY_BACKOFF_MS[recovery_backoff_index],
                                    frequency,
                                );
                        }
                    }
                }
            }

            let mut new_frame = false;
            if self.duplication.is_some() {
                match self.poll_frame() {
                    FrameOutcome::NewFrame => new_frame = true,
                    FrameOutcome::NoFrame => {}
                    FrameOutcome::AccessLost => {
                        engine_log("DXGI: ACCESS_LOST detected");
                        // Release only the duplication; keep the D3D11
                        // device/context/staging and the QPC timeline.
                        self.duplication = None;
                        in_recovery = true;
                        recovery_backoff_index = 0;
                        next_retry_qpc = now + ms_to_ticks(RECOVERY_BACKOFF_MS[0], frequency);
                    }
                    FrameOutcome::Error(error) => {
                        engine_log(&format!("DXGI: capture error: {error}"));
                        break;
                    }
                }
            }

            // Always deliver a frame at the target cadence: a new desktop
            // frame when one arrived, otherwise the last valid frame (this
            // is what keeps FFmpeg alive and the timeline continuous while
            // the duplication is being recreated).
            if new_frame || self.has_frame {
                if let Err(error) = stdin.write_all(&self.last_frame) {
                    engine_log(&format!("DXGI: capture pipe closed: {error}"));
                    break;
                }
            }
            frame_index = frame_index.saturating_add(1);
        }
        drop(stdin);
        engine_log("DXGI: capture thread stopped");
    }
}

fn device_output(device: &ID3D11Device, output_idx: u32) -> Result<IDXGIOutput, String> {
    let dxgi_device: IDXGIDevice = device
        .cast()
        .map_err(|error| format!("IDXGIDevice cast failed: {error}"))?;
    let adapter = unsafe { dxgi_device.GetAdapter() }
        .map_err(|error| format!("IDXGIDevice::GetAdapter failed: {error}"))?;
    unsafe { adapter.EnumOutputs(output_idx) }
        .map_err(|error| format!("IDXGIAdapter::EnumOutputs({output_idx}) failed: {error}"))
}

fn output_dimensions(device: &ID3D11Device, output_idx: u32) -> Result<(u32, u32), String> {
    let output = device_output(device, output_idx)?;
    let desc = unsafe { output.GetDesc() }
        .map_err(|error| format!("IDXGIOutput::GetDesc failed: {error}"))?;
    let width = desc.DesktopCoordinates.right - desc.DesktopCoordinates.left;
    let height = desc.DesktopCoordinates.bottom - desc.DesktopCoordinates.top;
    if width <= 0 || height <= 0 {
        return Err(format!(
            "output {output_idx} has invalid desktop rectangle {width}x{height}"
        ));
    }
    Ok((width as u32, height as u32))
}

fn create_duplication(
    device: &ID3D11Device,
    output_idx: u32,
) -> Result<IDXGIOutputDuplication, String> {
    let output = device_output(device, output_idx)?;
    let output1: IDXGIOutput1 = output
        .cast()
        .map_err(|error| format!("IDXGIOutput1 cast failed: {error}"))?;
    unsafe { output1.DuplicateOutput(device) }
        .map_err(|error| format!("DuplicateOutput failed: {error}"))
}

fn create_staging_texture(
    device: &ID3D11Device,
    width: u32,
    height: u32,
) -> Result<ID3D11Texture2D, String> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_STAGING,
        BindFlags: 0,
        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
        MiscFlags: 0,
    };
    let mut texture: Option<ID3D11Texture2D> = None;
    // SAFETY: desc is fully initialized and texture is a valid out-slot.
    unsafe { device.CreateTexture2D(&desc, None, Some(&mut texture)) }
        .map_err(|error| format!("CreateTexture2D(staging {width}x{height}) failed: {error}"))?;
    texture.ok_or_else(|| "CreateTexture2D returned no staging texture".to_string())
}

/// Handle to the native capture thread so teardown can stop and join it
/// after FFmpeg has been reaped (the thread owns FFmpeg's stdin).
pub(super) struct CaptureThread {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl CaptureThread {
    pub(super) fn start(capture: DxgiCapture, stdin: ChildStdin, fps: u32) -> Result<Self, String> {
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        let handle = std::thread::Builder::new()
            .name("cutgut-dxgi-capture".into())
            .spawn(move || {
                // D3D11/DXGI calls on this thread; the COM apartment is
                // MTA and balances with CoUninitialize on exit.
                let _com = super::ComApartment::init("dxgi capture");
                capture.stream(stdin, fps, thread_stop);
            })
            .map_err(|error| format!("could not spawn DXGI capture thread: {error}"))?;
        Ok(Self {
            stop,
            handle: Some(handle),
        })
    }

    pub(super) fn signal_stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }

    pub(super) fn join(&mut self) {
        self.signal_stop();
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for CaptureThread {
    fn drop(&mut self) {
        self.join();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_backend_env_toggle_is_opt_in() {
        assert_eq!(parse_capture_backend(None), CaptureBackend::Ddagrabb);
        assert_eq!(parse_capture_backend(Some("")), CaptureBackend::Ddagrabb);
        assert_eq!(
            parse_capture_backend(Some("ddagrab")),
            CaptureBackend::Ddagrabb
        );
        assert_eq!(parse_capture_backend(Some("dxgi")), CaptureBackend::Dxgi);
        assert_eq!(
            parse_capture_backend(Some(" NAtive ")),
            CaptureBackend::Dxgi
        );
    }

    #[test]
    fn recovery_backoff_starts_short_and_holds_at_500_ms() {
        assert_eq!(RECOVERY_BACKOFF_MS, [50, 100, 200, 500]);
    }

    #[test]
    fn qpc_frame_deadlines_stay_anchored_to_session_start() {
        let start = 1_000_000i64;
        let freq = 10_000_000i64;
        assert_eq!(frame_deadline(start, 0, freq, 60), start);
        // 60 frames at 60 fps is exactly one second of QPC ticks.
        assert_eq!(frame_deadline(start, 60, freq, 60), start + freq);
        // Recovery does not reset the anchor: frame 120 still lands at
        // start + 2 s regardless of how many ACCESS_LOST events happened.
        assert_eq!(frame_deadline(start, 120, freq, 60), start + 2 * freq);
        assert!(frame_deadline(start, 61, freq, 60) > frame_deadline(start, 60, freq, 60));
    }

    #[test]
    #[ignore = "requires a live Windows desktop and a DXGI output"]
    fn dxgi_capture_smoke_on_live_output() {
        // Mirrors production: `DxgiCapture::new` runs on the session-start
        // thread (which has no ComApartment guard of its own).
        let mut capture = DxgiCapture::new(0).expect("DxgiCapture::new(0)");
        let mut got_frame = false;
        for _ in 0..120 {
            if matches!(capture.poll_frame(), FrameOutcome::NewFrame) {
                got_frame = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(got_frame, "no frame within 600 ms");
        // Simulate ACCESS_LOST: dropping only the duplication must be
        // recoverable on the same D3D11 device and staging texture.
        capture.duplication = None;
        capture.try_recover().expect("duplication recovery");
        assert!(capture.duplication.is_some());
    }
}
