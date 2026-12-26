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
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use windows::Win32::Foundation::{HMODULE, RECT};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, D3D11_VIDEO_COLOR_YCbCrA, ID3D11Device, ID3D11DeviceContext,
    ID3D11Texture2D, ID3D11VideoContext, ID3D11VideoDevice, ID3D11VideoProcessor,
    ID3D11VideoProcessorInputView, ID3D11VideoProcessorOutputView, D3D11_BIND_RENDER_TARGET,
    D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
    D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_READ, D3D11_SDK_VERSION, D3D11_TEX2D_VPIV,
    D3D11_TEX2D_VPOV, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING,
    D3D11_VIDEO_COLOR, D3D11_VIDEO_COLOR_0, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
    D3D11_VIDEO_PROCESSOR_CONTENT_DESC, D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_INPUT,
    D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_OUTPUT, D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC,
    D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC,
    D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0, D3D11_VIDEO_PROCESSOR_STREAM,
    D3D11_VIDEO_USAGE_OPTIMAL_SPEED, D3D11_VPIV_DIMENSION_TEXTURE2D,
    D3D11_VPOV_DIMENSION_TEXTURE2D,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12, DXGI_RATIONAL, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    IDXGIAdapter, IDXGIDevice, IDXGIOutput, IDXGIOutput1, IDXGIOutputDuplication, IDXGIResource,
    DXGI_ERROR_ACCESS_LOST, DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO,
};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows_core::{Interface, BOOL};

use super::{engine_log, unix_micros_now};

/// Environment variable selecting the capture backend. `dxgi` (or
/// `native`) enables the experimental native Desktop Duplication path;
/// anything else — including the default — keeps FFmpeg `ddagrab`.
pub(super) const CAPTURE_BACKEND_ENV: &str = "CUTGUT_CAPTURE_BACKEND";

/// Backoff before each recreation attempt of `IDXGIOutputDuplication`
/// after `DXGI_ERROR_ACCESS_LOST`. The last step is held for further
/// failures (50, 100, 200, 500, 500, ... ms).
pub(super) const RECOVERY_BACKOFF_MS: [u64; 4] = [50, 100, 200, 500];

/// Maximum attempts to install a hot-switched output before rolling back
/// to the previous output (keeps the session from freezing on the last
/// frame forever when `DuplicateOutput` keeps failing).
pub(super) const SWITCH_MAX_ATTEMPTS: usize = 3;
/// Short backoff between hot-switch installation attempts.
pub(super) const SWITCH_RETRY_BACKOFF_MS: [u64; 3] = [50, 100, 200];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CaptureBackend {
    Ddagrabb,
    Dxgi,
    DxgiHw,
}

/// Pure parser so the toggle is unit-testable without mutating process
/// environment state.
fn parse_capture_backend(value: Option<&str>) -> CaptureBackend {
    match value.map(str::trim).map(str::to_ascii_lowercase).as_deref() {
        Some("dxgi") | Some("native") => CaptureBackend::Dxgi,
        Some("dxgi_hw") | Some("native_hw") => CaptureBackend::DxgiHw,
        _ => CaptureBackend::Ddagrabb,
    }
}

pub(super) fn capture_backend_from_config(configured: &str) -> CaptureBackend {
    resolve_capture_backend(
        configured,
        std::env::var(CAPTURE_BACKEND_ENV).ok().as_deref(),
    )
}

fn configured_capture_backend(value: &str) -> CaptureBackend {
    if value.trim().eq_ignore_ascii_case("dxgi_hw") {
        CaptureBackend::DxgiHw
    } else {
        CaptureBackend::Ddagrabb
    }
}

fn resolve_capture_backend(configured: &str, test_override: Option<&str>) -> CaptureBackend {
    match test_override {
        Some(value) => parse_capture_backend(Some(value)),
        None => configured_capture_backend(configured),
    }
}

/// One QPC tick deadline for frame `frame_index`, computed from the
/// session's fixed `start` tick. Recovery never changes `start`, so the
/// output stays on the same 60 fps (or configured target) timeline across
/// an `ACCESS_LOST` event instead of restarting timestamps.
pub(super) fn frame_deadline(start: i64, frame_index: u64, freq: i64, fps: u64) -> i64 {
    (start as i128 + (frame_index as i128 * freq as i128) / fps.max(1) as i128)
        .clamp(i64::MIN as i128, i64::MAX as i128) as i64
}

pub(super) fn qpc_now() -> i64 {
    let mut value = 0i64;
    // SAFETY: plain QPC query with a valid out-pointer.
    unsafe {
        let _ = QueryPerformanceCounter(&mut value);
    }
    value
}

pub(super) fn qpc_frequency() -> i64 {
    let mut value = 0i64;
    // SAFETY: plain QPC frequency query with a valid out-pointer.
    unsafe {
        let _ = QueryPerformanceFrequency(&mut value);
    }
    value.max(1)
}

pub(super) fn ms_to_ticks(ms: u64, freq: i64) -> i64 {
    (freq as i128 * ms as i128 / 1000) as i64
}

/// Waits for an absolute QPC deadline in short chunks so teardown can
/// interrupt the capture thread promptly. Returns false when stop was
/// requested.
pub(super) fn wait_until(deadline: i64, freq: i64, stop: &AtomicBool) -> bool {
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

#[derive(Debug, PartialEq, Eq)]
enum FrameOutcome {
    NewFrame,
    NoFrame,
    AccessLost,
    Error(String),
}

/// Classifies errors common to AcquireNextFrame and ReleaseFrame. Only
/// ACCESS_LOST is recoverable by recreating IDXGIOutputDuplication; device
/// removal and every other failure retain their fatal-error behaviour.
fn classify_frame_error(operation: &str, error: windows_core::Error) -> FrameOutcome {
    if error.code() == DXGI_ERROR_ACCESS_LOST {
        FrameOutcome::AccessLost
    } else {
        FrameOutcome::Error(format!("{operation} failed: {error}"))
    }
}

fn classify_acquire_error(error: windows_core::Error) -> FrameOutcome {
    if error.code() == DXGI_ERROR_WAIT_TIMEOUT {
        FrameOutcome::NoFrame
    } else {
        classify_frame_error("AcquireNextFrame", error)
    }
}

/// Resolves the two operations that must both complete after a successful
/// acquire. ACCESS_LOST from ReleaseFrame takes precedence over a copy error:
/// both can be caused by the same mode change, and the duplication must be
/// recreated rather than terminating the capture thread.
fn finish_acquired_frame(
    copy_result: Result<(), String>,
    release_result: windows_core::Result<()>,
) -> Result<(), FrameOutcome> {
    let release_result =
        release_result.map_err(|error| classify_frame_error("ReleaseFrame", error));
    if matches!(&release_result, Err(FrameOutcome::AccessLost)) {
        return Err(FrameOutcome::AccessLost);
    }
    copy_result.map_err(FrameOutcome::Error)?;
    release_result
}

/// Starts (or restarts) the existing duplication-recovery sequence without
/// touching the D3D11 device, last valid frame, or QPC session anchor.
fn restart_recovery(backoff_index: &mut usize) -> u64 {
    *backoff_index = 0;
    RECOVERY_BACKOFF_MS[0]
}

fn recovery_retry_delay(backoff_index: &mut usize) -> u64 {
    *backoff_index = (*backoff_index + 1).min(RECOVERY_BACKOFF_MS.len() - 1);
    RECOVERY_BACKOFF_MS[*backoff_index]
}

/// Nearest-neighbour BGRA scaling with letterboxing into the fixed output
/// frame size. Used only when a hot-switched output has a different
/// resolution than the session's initial monitor; the FFmpeg rawvideo
/// `-video_size` must stay constant for the whole process lifetime.
#[derive(Debug, Clone, PartialEq, Eq)]
struct LetterboxMap {
    src_w: usize,
    src_h: usize,
    dst_w: usize,
    dst_h: usize,
    x_off: usize,
    y_off: usize,
    x_map: Vec<usize>,
    y_map: Vec<usize>,
}

impl LetterboxMap {
    fn new(src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> Self {
        let sw = u64::from(src_w.max(1));
        let sh = u64::from(src_h.max(1));
        let dw = u64::from(dst_w.max(1));
        let dh = u64::from(dst_h.max(1));
        // Fit preserving aspect ratio, then centre (letterbox/pillarbox).
        let (scaled_w, scaled_h) = if sw * dh >= dw * sh {
            let scaled_h = ((dw * sh + sw / 2) / sw).clamp(1, dh);
            (dw, scaled_h)
        } else {
            let scaled_w = ((dh * sw + sh / 2) / sh).clamp(1, dw);
            (scaled_w, dh)
        };
        let x_off = ((dw - scaled_w) / 2) as usize;
        let y_off = ((dh - scaled_h) / 2) as usize;
        let x_map: Vec<usize> = (0..scaled_w)
            .map(|x| ((x * sw) / scaled_w).min(sw - 1) as usize)
            .collect();
        let y_map: Vec<usize> = (0..scaled_h)
            .map(|y| ((y * sh) / scaled_h).min(sh - 1) as usize)
            .collect();
        Self {
            src_w: sw as usize,
            src_h: sh as usize,
            dst_w: dw as usize,
            dst_h: dh as usize,
            x_off,
            y_off,
            x_map,
            y_map,
        }
    }

    fn scale_into(&self, src: &[u8], dst: &mut [u8]) {
        dst.fill(0);
        let src_stride = self.src_w * 4;
        let dst_stride = self.dst_w * 4;
        for (row_index, &sy) in self.y_map.iter().enumerate() {
            let dst_y = self.y_off + row_index;
            let dst_row = dst_y * dst_stride + self.x_off * 4;
            let src_row = sy * src_stride;
            for (column_index, &sx) in self.x_map.iter().enumerate() {
                let d = dst_row + column_index * 4;
                let s = src_row + sx * 4;
                dst[d..d + 4].copy_from_slice(&src[s..s + 4]);
            }
        }
    }
}

/// Output rectangle for a source frame fitted (preserving aspect ratio) and
/// centred inside the fixed output size. Passed to the DX11 video processor
/// so scaling and letterboxing happen on the GPU.
fn letterbox_rect(src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> RECT {
    let sw = u64::from(src_w.max(1));
    let sh = u64::from(src_h.max(1));
    let dw = u64::from(dst_w.max(1));
    let dh = u64::from(dst_h.max(1));
    let (scaled_w, scaled_h) = if sw * dh >= dw * sh {
        let scaled_h = ((dw * sh + sw / 2) / sw).clamp(1, dh);
        (dw, scaled_h)
    } else {
        let scaled_w = ((dh * sw + sh / 2) / sh).clamp(1, dw);
        (scaled_w, dh)
    };
    let x_off = (dw - scaled_w) / 2;
    let y_off = (dh - scaled_h) / 2;
    RECT {
        left: x_off as i32,
        top: y_off as i32,
        right: (x_off + scaled_w) as i32,
        bottom: (y_off + scaled_h) as i32,
    }
}

/// Bytes in one packed NV12 frame (`Y: W*H`, `UV: W*H/2`). `None` when the
/// odd dimensions cannot be represented in NV12.
fn nv12_frame_bytes(width: u32, height: u32) -> Option<usize> {
    if width == 0 || height == 0 || !width.is_multiple_of(2) || !height.is_multiple_of(2) {
        return None;
    }
    let pixels = (width as usize).checked_mul(height as usize)?;
    pixels.checked_mul(3).map(|bytes| bytes / 2)
}

/// Packs mapped NV12 staging rows (Y plane followed by UV plane in system
/// memory, each row at `pitch` stride) into one contiguous `W*H*3/2` frame.
fn pack_nv12(
    y_plane: &[u8],
    uv_plane: &[u8],
    width: usize,
    height: usize,
    pitch: usize,
    dst: &mut [u8],
) -> Result<(), String> {
    if width == 0 || height == 0 || !width.is_multiple_of(2) || !height.is_multiple_of(2) {
        return Err(format!("invalid NV12 dimensions {width}x{height}"));
    }
    if pitch < width {
        return Err(format!(
            "NV12 row pitch {pitch} is smaller than width {width}"
        ));
    }
    let y_bytes = width
        .checked_mul(height)
        .ok_or_else(|| "NV12 frame size overflow".to_string())?;
    let frame_bytes = y_bytes + y_bytes / 2;
    if dst.len() != frame_bytes {
        return Err(format!(
            "NV12 destination is {} bytes, expected {frame_bytes}",
            dst.len()
        ));
    }
    let uv_height = height / 2;
    let rows_bytes = |rows: usize, plane_len: usize| -> Result<(), String> {
        let needed = if rows == 0 {
            0
        } else {
            pitch
                .checked_mul(rows - 1)
                .and_then(|offset| offset.checked_add(width))
                .ok_or_else(|| "NV12 plane size overflow".to_string())?
        };
        if plane_len < needed {
            return Err(format!(
                "NV12 plane has {plane_len} bytes, needs at least {needed}"
            ));
        }
        Ok(())
    };
    rows_bytes(height, y_plane.len())?;
    rows_bytes(uv_height, uv_plane.len())?;
    for row in 0..height {
        let source = row * pitch;
        let destination = row * width;
        dst[destination..destination + width].copy_from_slice(&y_plane[source..source + width]);
    }
    for row in 0..uv_height {
        let source = row * pitch;
        let destination = y_bytes + row * width;
        dst[destination..destination + width].copy_from_slice(&uv_plane[source..source + width]);
    }
    Ok(())
}

/// GPU BGRA -> NV12 conversion (with GPU scaling/letterboxing) using the
/// D3D11 Video Processor. Output is always the fixed session geometry; only
/// the NV12 staging texture is mapped for CPU readback (1.5 B/pixel).
struct Nv12Pipeline {
    video_context: ID3D11VideoContext,
    processor: ID3D11VideoProcessor,
    input_texture: ID3D11Texture2D,
    input_view: ID3D11VideoProcessorInputView,
    output_texture: ID3D11Texture2D,
    output_view: ID3D11VideoProcessorOutputView,
    staging: ID3D11Texture2D,
}

impl Nv12Pipeline {
    fn new(
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        input_width: u32,
        input_height: u32,
        output_width: u32,
        output_height: u32,
        fps: u32,
    ) -> Result<Self, String> {
        if nv12_frame_bytes(output_width, output_height).is_none() {
            return Err(format!(
                "NV12 output {output_width}x{output_height} needs even non-zero dimensions"
            ));
        }
        let video_device: ID3D11VideoDevice = device
            .cast()
            .map_err(|error| format!("ID3D11VideoDevice cast failed: {error}"))?;
        let video_context: ID3D11VideoContext = context
            .cast()
            .map_err(|error| format!("ID3D11VideoContext cast failed: {error}"))?;
        let rate = DXGI_RATIONAL {
            Numerator: fps.max(1),
            Denominator: 1,
        };
        let content_desc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: rate,
            InputWidth: input_width,
            InputHeight: input_height,
            OutputFrameRate: rate,
            OutputWidth: output_width,
            OutputHeight: output_height,
            Usage: D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
        };
        let enumerator = unsafe { video_device.CreateVideoProcessorEnumerator(&content_desc) }
            .map_err(|error| format!("CreateVideoProcessorEnumerator failed: {error}"))?;
        let input_support =
            unsafe { enumerator.CheckVideoProcessorFormat(DXGI_FORMAT_B8G8R8A8_UNORM) }
                .map_err(|error| format!("CheckVideoProcessorFormat(BGRA) failed: {error}"))?;
        if input_support & D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_INPUT.0 as u32 == 0 {
            return Err("video processor does not support BGRA input".to_string());
        }
        let output_support = unsafe { enumerator.CheckVideoProcessorFormat(DXGI_FORMAT_NV12) }
            .map_err(|error| format!("CheckVideoProcessorFormat(NV12) failed: {error}"))?;
        if output_support & D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_OUTPUT.0 as u32 == 0 {
            return Err("video processor does not support NV12 output".to_string());
        }
        let processor = unsafe { video_device.CreateVideoProcessor(&enumerator, 0) }
            .map_err(|error| format!("CreateVideoProcessor failed: {error}"))?;
        let src_rect = RECT {
            left: 0,
            top: 0,
            right: input_width as i32,
            bottom: input_height as i32,
        };
        let dst_rect = letterbox_rect(input_width, input_height, output_width, output_height);
        let black = D3D11_VIDEO_COLOR {
            Anonymous: D3D11_VIDEO_COLOR_0 {
                YCbCr: D3D11_VIDEO_COLOR_YCbCrA {
                    Y: 16.0 / 255.0,
                    Cb: 0.5,
                    Cr: 0.5,
                    A: 1.0,
                },
            },
        };
        unsafe {
            video_context.VideoProcessorSetStreamFrameFormat(
                &processor,
                0,
                D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            );
            video_context.VideoProcessorSetStreamSourceRect(&processor, 0, true, Some(&src_rect));
            video_context.VideoProcessorSetStreamDestRect(&processor, 0, true, Some(&dst_rect));
            video_context.VideoProcessorSetOutputTargetRect(&processor, false, None);
            video_context.VideoProcessorSetOutputBackgroundColor(&processor, true, &black);
        }
        let input_desc = D3D11_TEXTURE2D_DESC {
            Width: input_width,
            Height: input_height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let input_texture = create_texture2d(device, &input_desc, "video processor BGRA input")?;
        let output_desc = D3D11_TEXTURE2D_DESC {
            Format: DXGI_FORMAT_NV12,
            Width: output_width,
            Height: output_height,
            CPUAccessFlags: 0,
            ..input_desc
        };
        let output_texture = create_texture2d(device, &output_desc, "video processor NV12 output")?;
        let staging_desc = D3D11_TEXTURE2D_DESC {
            Format: DXGI_FORMAT_NV12,
            Width: output_width,
            Height: output_height,
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            MiscFlags: 0,
            ..output_desc
        };
        let staging = create_texture2d(device, &staging_desc, "NV12 staging")?;
        let input_view_desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
            FourCC: 0,
            ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPIV {
                    MipSlice: 0,
                    ArraySlice: 0,
                },
            },
        };
        let mut input_view: Option<ID3D11VideoProcessorInputView> = None;
        unsafe {
            video_device.CreateVideoProcessorInputView(
                &input_texture,
                &enumerator,
                &input_view_desc,
                Some(&mut input_view),
            )
        }
        .map_err(|error| format!("CreateVideoProcessorInputView failed: {error}"))?;
        let input_view = input_view
            .ok_or_else(|| "CreateVideoProcessorInputView returned no view".to_string())?;
        let output_view_desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
            ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 },
            },
        };
        let mut output_view: Option<ID3D11VideoProcessorOutputView> = None;
        unsafe {
            video_device.CreateVideoProcessorOutputView(
                &output_texture,
                &enumerator,
                &output_view_desc,
                Some(&mut output_view),
            )
        }
        .map_err(|error| format!("CreateVideoProcessorOutputView failed: {error}"))?;
        let output_view = output_view
            .ok_or_else(|| "CreateVideoProcessorOutputView returned no view".to_string())?;
        Ok(Self {
            video_context,
            processor,
            input_texture,
            input_view,
            output_texture,
            output_view,
            staging,
        })
    }

    fn convert(
        &self,
        context: &ID3D11DeviceContext,
        source: &ID3D11Texture2D,
    ) -> Result<(), String> {
        // SAFETY: all textures are source/output-sized default resources;
        // the video processor views are bound to them for the whole
        // pipeline lifetime and the immediate context is thread-local.
        unsafe { context.CopyResource(&self.input_texture, source) };
        let mut stream = D3D11_VIDEO_PROCESSOR_STREAM {
            Enable: BOOL::from(true),
            pInputSurface: std::mem::ManuallyDrop::new(Some(self.input_view.clone())),
            ..Default::default()
        };
        let result = unsafe {
            self.video_context.VideoProcessorBlt(
                &self.processor,
                &self.output_view,
                0,
                std::slice::from_ref(&stream),
            )
        };
        // SAFETY: pInputSurface is a ManuallyDrop clone created above; release it.
        unsafe { std::mem::ManuallyDrop::drop(&mut stream.pInputSurface) };
        result.map_err(|error| format!("VideoProcessorBlt failed: {error}"))?;
        // SAFETY: NV12 output and staging match fixed output geometry.
        unsafe { context.CopyResource(&self.staging, &self.output_texture) };
        Ok(())
    }
}

/// Result of consuming the capture control slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SwitchRequest {
    /// Start (or retarget) a switch to another output.
    Start(u32),
    /// Requested the output currently being captured while another
    /// switch is pending: clear the pending switch instead of jumping.
    Cancel,
}

/// Takes a pending output index from the capture control slot.
///
/// A request equal to `current_output` normally is a no-op, but when a
/// switch to another monitor is still pending it cancels that pending
/// switch (the DXGI thread then restores the current output). Requests
/// equal to the pending target are ignored so a polling caller does not
/// restart the attempt counter.
pub(super) fn take_switch_request(
    control: &AtomicU32,
    current_output: u32,
    pending_target: Option<u32>,
    last_failed: &mut Option<(u32, i64)>,
    retry_cooldown_ms: u64,
) -> Option<SwitchRequest> {
    let requested = control.swap(u32::MAX, Ordering::SeqCst);
    if requested == u32::MAX {
        return None;
    }
    if let Some(pending) = pending_target {
        if requested == current_output {
            return Some(SwitchRequest::Cancel);
        }
        if requested == pending {
            return None;
        }
        // Check cooldown: don't attempt the same failed output during cooldown
        if let Some((failed_output, failure_time)) = last_failed {
            if requested == *failed_output
                && unix_micros_now() - *failure_time < retry_cooldown_ms as i64
            {
                // Reset the slot so a later explicit target change can proceed
                control.store(u32::MAX, Ordering::SeqCst);
                return None;
            }
        }
        return Some(SwitchRequest::Start(requested));
    }
    (requested != current_output).then_some(SwitchRequest::Start(requested))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SwitchFailureAction {
    Retry { delay_ms: u64 },
    Rollback { previous_output: u32 },
}

/// Per-request hot-switch attempt tracker. After
/// `SWITCH_MAX_ATTEMPTS` failures it tells the caller to roll back to
/// the previous output instead of repeating the last frame forever.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct PendingSwitch {
    pub(super) previous_output: u32,
    pub(super) target_output: u32,
    pub(super) failed_attempts: usize,
}

impl PendingSwitch {
    pub(super) fn new(previous_output: u32, target_output: u32) -> Self {
        Self {
            previous_output,
            target_output,
            failed_attempts: 0,
        }
    }

    pub(super) fn on_failure(&mut self) -> SwitchFailureAction {
        let index = self.failed_attempts.min(SWITCH_RETRY_BACKOFF_MS.len() - 1);
        let delay_ms = SWITCH_RETRY_BACKOFF_MS[index];
        self.failed_attempts += 1;
        if self.failed_attempts >= SWITCH_MAX_ATTEMPTS {
            SwitchFailureAction::Rollback {
                previous_output: self.previous_output,
            }
        } else {
            SwitchFailureAction::Retry { delay_ms }
        }
    }
}

/// Native Desktop Duplication capture state. The D3D11 device, immediate
/// context and fixed output frame size live for the whole session; only
/// `duplication` (and the source-sized staging texture) are recreated on
/// `ACCESS_LOST` or an output hot-switch.
pub(super) struct DxgiCapture {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    duplication: Option<IDXGIOutputDuplication>,
    output_idx: u32,
    fps: u32,
    /// Fixed output frame dimensions sent to FFmpeg (`-video_size`).
    width: u32,
    height: u32,
    /// Dimensions of the currently duplicated monitor (may differ from
    /// `width`/`height` after a hot-switch to a different-resolution screen).
    source_width: u32,
    source_height: u32,
    /// BGRA fallback staging texture (also used when the video processor
    /// could not be created).
    staging: Option<ID3D11Texture2D>,
    /// GPU BGRA -> NV12 pipeline; when `Some`, frames are converted,
    /// scaled and read back as NV12 and `staging` is unused.
    nv12: Option<Nv12Pipeline>,
    last_frame: Vec<u8>,
    source_frame: Vec<u8>,
    scaler: Option<LetterboxMap>,
    has_frame: bool,
    /// Last failed output and its failure timestamp for cooldown tracking.
    /// Used to prevent repeated switch attempts to the same failed output.
    last_failed: Option<(u32, i64)>,
}

impl DxgiCapture {
    pub(super) fn new(output_idx: u32, fps: u32) -> Result<Self, String> {
        let mut device: Option<ID3D11Device> = None;
        let mut context: Option<ID3D11DeviceContext> = None;
        // SAFETY: all out-pointers are valid stack slots; the adapter is
        // the default (None) and the feature list is a static slice.
        unsafe {
            D3D11CreateDevice(
                None::<&IDXGIAdapter>,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE(std::ptr::null_mut()),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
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
        let nv12 = match Nv12Pipeline::new(&device, &context, width, height, width, height, fps) {
            Ok(pipeline) => Some(pipeline),
            Err(error) => {
                engine_log(&format!(
                    "DXGI: video processor unavailable ({error}); falling back to BGRA rawvideo"
                ));
                None
            }
        };
        let staging = if nv12.is_none() {
            Some(create_staging_texture(&device, width, height)?)
        } else {
            None
        };
        let duplication = create_duplication(&device, output_idx)?;
        let frame_bytes = if nv12.is_some() {
            nv12_frame_bytes(width, height)
                .ok_or_else(|| format!("NV12 frame too large: {width}x{height}"))?
        } else {
            (width as usize)
                .checked_mul(height as usize)
                .and_then(|pixels| pixels.checked_mul(4))
                .ok_or_else(|| format!("desktop frame too large: {width}x{height}"))?
        };
        Ok(Self {
            device,
            context,
            duplication: Some(duplication),
            output_idx,
            fps: fps.max(1),
            width,
            height,
            source_width: width,
            source_height: height,
            staging,
            nv12,
            last_frame: vec![0u8; frame_bytes],
            source_frame: Vec::new(),
            scaler: None,
            has_frame: false,
            last_failed: None,
        })
    }

    pub(super) fn width(&self) -> u32 {
        self.width
    }

    pub(super) fn height(&self) -> u32 {
        self.height
    }

    /// Pixel format written to FFmpeg's rawvideo stdin. `nv12` when the GPU
    /// video processor is active, otherwise the original `bgra` fallback.
    pub(super) fn pixel_format(&self) -> &'static str {
        if self.nv12.is_some() {
            "nv12"
        } else {
            "bgra"
        }
    }

    /// Releases only the old `IDXGIOutputDuplication`, then creates a new
    /// duplication for `target` on the same D3D11 device. The fixed output
    /// frame dimensions (`width`/`height`) stay unchanged; a different
    /// source resolution is letterboxed/scaled into them on the GPU (NV12
    /// path) or on the CPU (BGRA fallback).
    fn install_output(&mut self, target: u32) -> Result<(), String> {
        self.duplication = None;
        let (source_width, source_height) = output_dimensions(&self.device, target)?;
        let duplication = create_duplication(&self.device, target)?;
        let nv12 = if self.nv12.is_some() {
            Some(Nv12Pipeline::new(
                &self.device,
                &self.context,
                source_width,
                source_height,
                self.width,
                self.height,
                self.fps,
            )?)
        } else {
            None
        };
        let staging = if nv12.is_none() && self.nv12.is_none() {
            Some(create_staging_texture(
                &self.device,
                source_width,
                source_height,
            )?)
        } else {
            None
        };
        let scaler = if nv12.is_none() && self.nv12.is_none() {
            if source_width == self.width && source_height == self.height {
                None
            } else {
                engine_log(&format!(
                    "DXGI: output {target} is {source_width}x{source_height}, scaling/letterboxing into fixed {}x{}",
                    self.width, self.height
                ));
                Some(LetterboxMap::new(
                    source_width,
                    source_height,
                    self.width,
                    self.height,
                ))
            }
        } else {
            if nv12.is_some() && (source_width != self.width || source_height != self.height) {
                engine_log(&format!(
                    "DXGI: output {target} is {source_width}x{source_height}, scaling/letterboxing into fixed {}x{} on GPU",
                    self.width, self.height
                ));
            }
            None
        };
        self.output_idx = target;
        self.source_width = source_width;
        self.source_height = source_height;
        if nv12.is_some() {
            self.nv12 = nv12;
            self.staging = None;
            self.scaler = None;
            self.source_frame.clear();
        } else {
            self.staging = staging;
            self.scaler = scaler;
        }
        self.duplication = Some(duplication);
        Ok(())
    }

    /// Recreates only `IDXGIOutputDuplication` for the current output.
    /// The D3D11 device, context and fixed output timeline are kept alive.
    fn try_recover(&mut self) -> Result<(), String> {
        self.install_output(self.output_idx)
    }

    /// Hot-switch to another output without touching FFmpeg or the QPC
    /// frame clock. Returns an error (leaving `duplication` empty so the
    /// last frame keeps being repeated and the switch can be retried).
    fn try_switch_output(&mut self, target: u32) -> Result<(), String> {
        if target == self.output_idx && self.duplication.is_some() {
            return Ok(());
        }
        self.install_output(target)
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
                if let Err(outcome) = finish_acquired_frame(copy_result, release_result) {
                    return outcome;
                }
                match self.read_back_frame() {
                    Ok(()) => {
                        self.has_frame = true;
                        FrameOutcome::NewFrame
                    }
                    Err(error) => FrameOutcome::Error(error),
                }
            }
            Err(error) => classify_acquire_error(error),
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
        if desc.Width != self.source_width || desc.Height != self.source_height {
            return Err(format!(
                "desktop frame size {}x{} does not match {}x{}",
                desc.Width, desc.Height, self.source_width, self.source_height
            ));
        }
        if let Some(nv12) = self.nv12.as_ref() {
            nv12.convert(&self.context, &source)
        } else {
            let staging = self
                .staging
                .as_ref()
                .ok_or_else(|| "BGRA staging texture missing".to_string())?;
            // SAFETY: both textures are 2D BGRA8 with matching dimensions;
            // the immediate context is only used by this capture thread.
            unsafe { self.context.CopyResource(staging, &source) };
            Ok(())
        }
    }

    fn read_back_frame(&mut self) -> Result<(), String> {
        if let Some(nv12) = self.nv12.as_ref() {
            return read_back_nv12(
                &self.context,
                &nv12.staging,
                self.width,
                self.height,
                &mut self.last_frame,
            );
        }
        let staging = self
            .staging
            .as_ref()
            .ok_or_else(|| "BGRA staging texture missing".to_string())?;
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: staging is a CPU-readable staging texture; mapped is a
        // valid out-structure and is always Unmap'ed below.
        unsafe {
            self.context
                .Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
        }
        .map_err(|error| format!("Map staging texture failed: {error}"))?;
        let row_bytes = self.source_width as usize * 4;
        let pitch = mapped.RowPitch as usize;
        let copy_result = if mapped.pData.is_null() || pitch < row_bytes {
            Err("staging texture map returned an invalid pointer/pitch".to_string())
        } else {
            if let Some(scaler) = self.scaler.as_ref() {
                let needed = self.source_width as usize * self.source_height as usize * 4;
                if self.source_frame.len() != needed {
                    self.source_frame.resize(needed, 0);
                }
                // SAFETY: mapped.pData points to source_height rows of
                // pitch bytes; source_frame is sized for the full source.
                unsafe {
                    let source = mapped.pData as *const u8;
                    for row in 0..self.source_height as usize {
                        let source_row =
                            std::slice::from_raw_parts(source.add(row * pitch), row_bytes);
                        let destination_start = row * row_bytes;
                        self.source_frame[destination_start..destination_start + row_bytes]
                            .copy_from_slice(source_row);
                    }
                }
                scaler.scale_into(&self.source_frame, &mut self.last_frame);
            } else {
                // SAFETY: mapped.pData points to `height` rows of `pitch`
                // bytes; row_bytes <= pitch and last_frame is exactly
                // width * height * 4 bytes (source == output size here).
                unsafe {
                    let source = mapped.pData as *const u8;
                    for row in 0..self.height as usize {
                        let source_row =
                            std::slice::from_raw_parts(source.add(row * pitch), row_bytes);
                        let destination_start = row * row_bytes;
                        self.last_frame[destination_start..destination_start + row_bytes]
                            .copy_from_slice(source_row);
                    }
                }
            }
            Ok(())
        };
        // SAFETY: pairs with the successful Map above.
        unsafe { self.context.Unmap(staging, 0) };
        copy_result
    }

    fn stream(
        mut self,
        mut stdin: ChildStdin,
        fps: u32,
        stop: Arc<AtomicBool>,
        output_switch: super::native_thread::OutputSwitch,
        active_output: Arc<AtomicU32>,
    ) {
        let super::native_thread::OutputSwitch {
            target_output,
            pending_output_switch,
        } = output_switch;
        let _timer = crate::player::TimerResolution::raise();
        let frequency = qpc_frequency();
        let start = qpc_now();
        let target_fps = u64::from(fps.max(1));
        let mut frame_index: u64 = 0;
        let mut recovery_backoff_index: usize = 0;
        let mut next_retry_qpc = 0i64;
        let mut in_recovery = false;
        let mut pending_switch: Option<PendingSwitch> = None;
        let mut switch_next_retry_qpc = 0i64;

        loop {
            if stop.load(Ordering::SeqCst) {
                break;
            }
            let deadline = frame_deadline(start, frame_index, frequency, target_fps);
            if !wait_until(deadline, frequency, &stop) {
                break;
            }
            let now = qpc_now();

            // Control channel: hot-switch output without restarting FFmpeg
            // or resetting the QPC frame timeline.
            if let Some(request) = take_switch_request(
                &target_output,
                self.output_idx,
                pending_switch.map(|pending| pending.target_output),
                &mut self.last_failed,
                15_000_000, // 15 second retry cooldown
            ) {
                match request {
                    SwitchRequest::Start(target) => {
                        engine_log(&format!(
                            "DXGI: switching output {} -> {target}",
                            self.output_idx
                        ));
                        // Release only the old duplication; the D3D11 device,
                        // context, fixed frame buffer and QPC clock stay alive.
                        self.duplication = None;
                        pending_switch = Some(PendingSwitch::new(self.output_idx, target));
                        pending_output_switch.store(true, Ordering::SeqCst);
                        switch_next_retry_qpc = now;
                        in_recovery = false;
                        recovery_backoff_index = 0;
                    }
                    SwitchRequest::Cancel => {
                        engine_log(&format!(
                            "DXGI: output switch cancelled; staying on output {}",
                            self.output_idx
                        ));
                        pending_switch = None;
                        pending_output_switch.store(false, Ordering::SeqCst);
                        // The old duplication was released when the switch
                        // started; restore it immediately through recovery.
                        in_recovery = true;
                        recovery_backoff_index = 0;
                        next_retry_qpc = now;
                    }
                }
            }

            if let Some(mut pending) = pending_switch {
                if now >= switch_next_retry_qpc {
                    match self.try_switch_output(pending.target_output) {
                        Ok(()) => {
                            engine_log("DXGI: output switch recovered");
                            active_output.store(self.output_idx, Ordering::SeqCst);
                            pending_switch = None;
                            pending_output_switch.store(false, Ordering::SeqCst);
                            in_recovery = false;
                            recovery_backoff_index = 0;
                            // Clear failure state on successful switch
                            self.last_failed = None;
                        }
                        Err(error) => {
                            if pending.failed_attempts == 0 {
                                engine_log(&format!(
                                    "DXGI: output switch pending ({error}); repeating last frame"
                                ));
                            }
                            match pending.on_failure() {
                                SwitchFailureAction::Retry { delay_ms } => {
                                    switch_next_retry_qpc = now + ms_to_ticks(delay_ms, frequency);
                                    pending_switch = Some(pending);
                                }
                                SwitchFailureAction::Rollback { previous_output } => {
                                    engine_log(&format!(
                                        "DXGI: warning: output switch to {} failed after {} attempts ({error}); rolling back to output {previous_output}",
                                        pending.target_output, SWITCH_MAX_ATTEMPTS
                                    ));
                                    match self.install_output(previous_output) {
                                        Ok(()) => {
                                            active_output.store(previous_output, Ordering::SeqCst);
                                            pending_switch = None;
                                            pending_output_switch.store(false, Ordering::SeqCst);
                                            in_recovery = false;
                                            recovery_backoff_index = 0;
                                            // Record the failed output and its timestamp
                                            self.last_failed =
                                                Some((pending.target_output, unix_micros_now()));
                                            engine_log(&format!(
                                                "DXGI: output switch rolled back to output {previous_output}"
                                            ));
                                        }
                                        Err(rollback_error) => {
                                            engine_log(&format!(
                                                "DXGI: rollback to output {previous_output} failed ({rollback_error}); recovering previous output"
                                            ));
                                            pending_switch = None;
                                            pending_output_switch.store(false, Ordering::SeqCst);
                                            in_recovery = true;
                                            recovery_backoff_index = 0;
                                            next_retry_qpc = now
                                                + ms_to_ticks(RECOVERY_BACKOFF_MS[0], frequency);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            if pending_switch.is_none() && self.duplication.is_none() {
                if !in_recovery {
                    in_recovery = true;
                    recovery_backoff_index = 0;
                    next_retry_qpc = now + ms_to_ticks(RECOVERY_BACKOFF_MS[0], frequency);
                } else if now >= next_retry_qpc {
                    match self.try_recover() {
                        Ok(()) => {
                            engine_log("DXGI: duplication recovered");
                            active_output.store(self.output_idx, Ordering::SeqCst);
                            in_recovery = false;
                            recovery_backoff_index = 0;
                        }
                        Err(error) => {
                            if recovery_backoff_index == 0 {
                                engine_log(&format!(
                                    "DXGI: duplication recovery pending ({error})"
                                ));
                            }
                            next_retry_qpc = now
                                + ms_to_ticks(
                                    recovery_retry_delay(&mut recovery_backoff_index),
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
                        next_retry_qpc = now
                            + ms_to_ticks(restart_recovery(&mut recovery_backoff_index), frequency);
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

fn read_back_nv12(
    context: &ID3D11DeviceContext,
    staging: &ID3D11Texture2D,
    width: u32,
    height: u32,
    dst: &mut [u8],
) -> Result<(), String> {
    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
    // SAFETY: staging is a CPU-readable NV12 staging texture; mapped is a
    // valid out-structure and is always Unmap'ed below.
    unsafe { context.Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped)) }
        .map_err(|error| format!("Map NV12 staging texture failed: {error}"))?;
    let result = (|| {
        let width = width as usize;
        let height = height as usize;
        let pitch = mapped.RowPitch as usize;
        if mapped.pData.is_null() || pitch < width {
            return Err("NV12 staging map returned an invalid pointer/pitch".to_string());
        }
        let y_len = pitch
            .checked_mul(height)
            .ok_or_else(|| "NV12 Y plane size overflow".to_string())?;
        let uv_len = pitch
            .checked_mul(height / 2)
            .ok_or_else(|| "NV12 UV plane size overflow".to_string())?;
        // SAFETY: an NV12 D3D11 staging map exposes the Y plane at pData
        // and the interleaved UV plane immediately after RowPitch * Height.
        let (y_plane, uv_plane) = unsafe {
            let base = mapped.pData as *const u8;
            (
                std::slice::from_raw_parts(base, y_len),
                std::slice::from_raw_parts(base.add(y_len), uv_len),
            )
        };
        pack_nv12(y_plane, uv_plane, width, height, pitch, dst)
    })();
    // SAFETY: pairs with the successful Map above.
    unsafe { context.Unmap(staging, 0) };
    result
}

fn create_texture2d(
    device: &ID3D11Device,
    desc: &D3D11_TEXTURE2D_DESC,
    label: &str,
) -> Result<ID3D11Texture2D, String> {
    let mut texture: Option<ID3D11Texture2D> = None;
    // SAFETY: desc is fully initialized and texture is a valid out-slot.
    unsafe { device.CreateTexture2D(desc, None, Some(&mut texture)) }.map_err(|error| {
        format!(
            "CreateTexture2D({label} {}x{}) failed: {error}",
            desc.Width, desc.Height
        )
    })?;
    texture.ok_or_else(|| format!("CreateTexture2D returned no {label} texture"))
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
    create_texture2d(device, &desc, "staging")
}

/// Handle to the native capture thread so teardown can stop and join it
/// after FFmpeg has been reaped (the thread owns FFmpeg's stdin).
pub(super) struct CaptureThread {
    stop: Arc<AtomicBool>,
    target_output: Arc<AtomicU32>,
    active_output: Arc<AtomicU32>,
    pending_output_switch: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl CaptureThread {
    pub(super) fn start(capture: DxgiCapture, stdin: ChildStdin, fps: u32) -> Result<Self, String> {
        let stop = Arc::new(AtomicBool::new(false));
        let target_output = Arc::new(AtomicU32::new(u32::MAX));
        let pending_output_switch = Arc::new(AtomicBool::new(false));
        let active_output = Arc::new(AtomicU32::new(capture.output_idx));
        let thread_stop = Arc::clone(&stop);
        let thread_target = Arc::clone(&target_output);
        let thread_pending = Arc::clone(&pending_output_switch);
        let thread_active = Arc::clone(&active_output);
        let handle = std::thread::Builder::new()
            .name("cutgut-dxgi-capture".into())
            .spawn(move || {
                // D3D11/DXGI calls on this thread; the COM apartment is
                // MTA and balances with CoUninitialize on exit.
                let _com = super::ComApartment::init("dxgi capture");
                capture.stream(
                    stdin,
                    fps,
                    thread_stop,
                    super::native_thread::OutputSwitch {
                        target_output: thread_target,
                        pending_output_switch: thread_pending,
                    },
                    thread_active,
                );
            })
            .map_err(|error| format!("could not spawn DXGI capture thread: {error}"))?;
        Ok(Self {
            stop,
            target_output,
            active_output,
            pending_output_switch,
            handle: Some(handle),
        })
    }

    /// Requests a hot-switch to another DXGI output. The capture thread
    /// releases only the duplication, keeps FFmpeg and the QPC timeline
    /// alive, and repeats the last valid frame while switching.
    pub(super) fn request_output_switch(&self, output_idx: u32) {
        self.target_output.store(output_idx, Ordering::SeqCst);
    }

    /// Output confirmed installed by the capture thread (updated only
    /// after `install_output` succeeds, or after a rollback).
    pub(super) fn cancel_pending_output_switch(&self, current_output: u32) -> bool {
        super::native_thread::claim_pending_output_switch(
            &self.pending_output_switch,
            &self.target_output,
            current_output,
        )
    }

    pub(super) fn active_output_idx(&self) -> u32 {
        self.active_output.load(Ordering::SeqCst)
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
        assert_eq!(
            resolve_capture_backend("dxgi_hw", None),
            CaptureBackend::DxgiHw
        );
        assert_eq!(
            resolve_capture_backend("ddagrab", Some("dxgi_hw")),
            CaptureBackend::DxgiHw
        );
        assert_eq!(
            resolve_capture_backend("dxgi_hw", Some("ddagrab")),
            CaptureBackend::Ddagrabb
        );
        assert_eq!(
            resolve_capture_backend("dxgi", None),
            CaptureBackend::Ddagrabb
        );
        assert_eq!(
            resolve_capture_backend("unknown", None),
            CaptureBackend::Ddagrabb
        );
        assert_eq!(
            parse_capture_backend(Some("ddagrab")),
            CaptureBackend::Ddagrabb
        );
        assert_eq!(parse_capture_backend(Some("dxgi")), CaptureBackend::Dxgi);
        assert_eq!(
            parse_capture_backend(Some("dxgi_hw")),
            CaptureBackend::DxgiHw
        );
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
    fn access_lost_is_recoverable_for_acquire_and_release_frame() {
        let acquire =
            classify_acquire_error(windows_core::Error::from_hresult(DXGI_ERROR_ACCESS_LOST));
        assert_eq!(acquire, FrameOutcome::AccessLost);

        let release = finish_acquired_frame(
            Ok(()),
            Err(windows_core::Error::from_hresult(DXGI_ERROR_ACCESS_LOST)),
        );
        assert_eq!(release, Err(FrameOutcome::AccessLost));

        // A mode change can invalidate both operations. The recoverable
        // ReleaseFrame result must not be hidden by the resulting copy error.
        let release_after_copy_error = finish_acquired_frame(
            Err("copy invalidated by mode change".into()),
            Err(windows_core::Error::from_hresult(DXGI_ERROR_ACCESS_LOST)),
        );
        assert_eq!(release_after_copy_error, Err(FrameOutcome::AccessLost));
    }

    #[test]
    fn non_transient_dxgi_errors_are_not_reclassified_as_access_lost() {
        assert_eq!(
            classify_acquire_error(windows_core::Error::from_hresult(DXGI_ERROR_WAIT_TIMEOUT)),
            FrameOutcome::NoFrame
        );

        for hresult in [
            windows::Win32::Graphics::Dxgi::DXGI_ERROR_DEVICE_REMOVED,
            DXGI_ERROR_WAIT_TIMEOUT,
            windows::Win32::Foundation::E_FAIL,
        ] {
            let error =
                finish_acquired_frame(Ok(()), Err(windows_core::Error::from_hresult(hresult)))
                    .expect_err("non-ACCESS_LOST ReleaseFrame failures must stay fatal");
            match error {
                FrameOutcome::Error(message) => {
                    assert!(message.starts_with("ReleaseFrame failed:"), "{message}")
                }
                other => panic!("unexpected recoverable ReleaseFrame outcome: {other:?}"),
            }
        }
    }

    #[test]
    fn copy_error_keeps_priority_over_an_unrelated_fatal_release_error() {
        let error = finish_acquired_frame(
            Err("copy failed".into()),
            Err(windows_core::Error::from_hresult(
                windows::Win32::Foundation::E_FAIL,
            )),
        )
        .expect_err("copy failure must remain fatal");
        assert_eq!(error, FrameOutcome::Error("copy failed".into()));
    }

    #[test]
    fn access_lost_restarts_recovery_backoff_without_resetting_qpc_anchor() {
        let start = 1_000_000i64;
        let frequency = 10_000_000i64;
        let deadline_before = frame_deadline(start, 120, frequency, 60);
        let mut backoff_index = RECOVERY_BACKOFF_MS.len() - 1;
        assert_eq!(recovery_retry_delay(&mut backoff_index), 500);

        assert_eq!(restart_recovery(&mut backoff_index), 50);
        assert_eq!(backoff_index, 0);
        assert_eq!(recovery_retry_delay(&mut backoff_index), 100);
        assert_eq!(recovery_retry_delay(&mut backoff_index), 200);
        assert_eq!(recovery_retry_delay(&mut backoff_index), 500);
        assert_eq!(recovery_retry_delay(&mut backoff_index), 500);
        assert_eq!(deadline_before, frame_deadline(start, 120, frequency, 60));
        assert_eq!(deadline_before, start + 2 * frequency);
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
    fn hot_switch_control_slot_takes_pending_target_once() {
        let control = AtomicU32::new(u32::MAX);
        assert_eq!(take_switch_request(&control, 0, None, &mut None, 0), None);
        control.store(1, Ordering::SeqCst);
        assert_eq!(
            take_switch_request(&control, 0, None, &mut None, 0),
            Some(SwitchRequest::Start(1))
        );
        // Consumed: the next loop tick sees no pending request.
        assert_eq!(take_switch_request(&control, 0, None, &mut None, 0), None);
        // Requesting the already captured output is a no-op without a
        // pending switch.
        control.store(0, Ordering::SeqCst);
        assert_eq!(take_switch_request(&control, 0, None, &mut None, 0), None);
        // With a pending switch, the same target is ignored (does not
        // reset attempts) while a request for the active output cancels.
        control.store(1, Ordering::SeqCst);
        assert_eq!(
            take_switch_request(&control, 0, Some(1), &mut None, 0),
            None
        );
        control.store(0, Ordering::SeqCst);
        assert_eq!(
            take_switch_request(&control, 0, Some(1), &mut None, 0),
            Some(SwitchRequest::Cancel)
        );
    }

    #[test]
    fn failed_duplicate_output_rolls_back_to_previous_output() {
        let mut pending = PendingSwitch::new(1, 2);
        let duplicate_output = |target: u32| -> Result<(), &'static str> {
            if target == 2 {
                Err("DuplicateOutput failed")
            } else {
                Ok(())
            }
        };
        let mut attempts = Vec::new();
        let mut rolled_back_to = None;
        loop {
            attempts.push(pending.target_output);
            match duplicate_output(pending.target_output) {
                Ok(()) => break,
                Err(_) => match pending.on_failure() {
                    SwitchFailureAction::Retry { delay_ms } => assert!(delay_ms > 0),
                    SwitchFailureAction::Rollback { previous_output } => {
                        rolled_back_to = Some(previous_output);
                        duplicate_output(previous_output).expect("rollback output must install");
                        break;
                    }
                },
            }
        }
        assert_eq!(attempts, vec![2, 2, 2]);
        assert_eq!(rolled_back_to, Some(1));
    }

    #[test]
    fn cancelling_pending_switch_prevents_later_jump_to_failed_monitor() {
        let control = AtomicU32::new(u32::MAX);
        let mut pending = PendingSwitch::new(1, 2);
        // Pending switch 1 -> 2 has already failed twice.
        assert_eq!(
            pending.on_failure(),
            SwitchFailureAction::Retry { delay_ms: 50 }
        );
        assert_eq!(
            pending.on_failure(),
            SwitchFailureAction::Retry { delay_ms: 100 }
        );
        // User clicks back to monitor 1 while 2 is still pending.
        control.store(1, Ordering::SeqCst);
        let request = take_switch_request(&control, 1, Some(pending.target_output), &mut None, 0);
        assert_eq!(request, Some(SwitchRequest::Cancel));
        // Cancel clears pending; the slot is consumed and active stays 1,
        // so no later jump to monitor 2 can occur.
        let pending = match request {
            Some(SwitchRequest::Cancel) => None,
            _ => Some(pending),
        };
        assert!(pending.is_none());
        assert_eq!(
            take_switch_request(&control, 1, pending.map(|p| p.target_output), &mut None, 0),
            None
        );
    }

    #[test]
    fn nv12_packing_strips_row_pitch_and_writes_y_then_uv() {
        let width = 4usize;
        let height = 4usize;
        let pitch = 8usize;
        // Each source row has 4 payload bytes plus 4 padding bytes.
        let mut y_plane = vec![0xEEu8; pitch * height];
        for row in 0..height {
            for col in 0..width {
                y_plane[row * pitch + col] = (0x10 + row * 4 + col) as u8;
            }
        }
        let uv_height = height / 2;
        let mut uv_plane = vec![0xDDu8; pitch * uv_height];
        for row in 0..uv_height {
            for col in 0..width {
                uv_plane[row * pitch + col] = (0x80 + row * 4 + col) as u8;
            }
        }
        let mut dst = vec![0u8; width * height * 3 / 2];
        pack_nv12(&y_plane, &uv_plane, width, height, pitch, &mut dst)
            .expect("packing contiguous NV12");
        // Y plane tightened to width * height bytes.
        for row in 0..height {
            let expected = ((0x10 + row * 4)..(0x10 + row * 4 + 4))
                .map(|byte| byte as u8)
                .collect::<Vec<_>>();
            assert_eq!(
                &dst[row * width..(row + 1) * width],
                expected.as_slice(),
                "Y row {row}"
            );
        }
        // UV plane follows immediately at width * height, two rows of width bytes.
        let uv_offset = width * height;
        for row in 0..uv_height {
            let expected = ((0x80 + row * 4)..(0x80 + row * 4 + 4))
                .map(|byte| byte as u8)
                .collect::<Vec<_>>();
            assert_eq!(
                &dst[uv_offset + row * width..uv_offset + (row + 1) * width],
                expected.as_slice(),
                "UV row {row}"
            );
        }
        assert_eq!(dst.len(), 24);
        // Sanity: truncated planes / odd dimensions are rejected.
        assert!(pack_nv12(&y_plane, &uv_plane, 3, 4, pitch, &mut dst).is_err());
        let mut short = vec![0u8; 4 * 4 * 3 / 2 - 1];
        assert!(pack_nv12(&y_plane, &uv_plane, width, height, pitch, &mut short).is_err());
    }

    #[test]
    fn letterbox_rect_fits_source_into_fixed_output() {
        // 4x2 source into 4x4 fixed output: full width, centered vertically.
        let rect = letterbox_rect(4, 2, 4, 4);
        assert_eq!((rect.left, rect.top, rect.right, rect.bottom), (0, 1, 4, 3));
        // 2:1 source into 4:4: fits width, leaves pillarbox bars.
        let rect = letterbox_rect(2, 2, 4, 4);
        assert_eq!((rect.left, rect.top, rect.right, rect.bottom), (0, 0, 4, 4));
    }

    #[test]
    fn letterbox_scaling_keeps_fixed_output_size() {
        // 4x2 source into 4x4 fixed output: letterboxed to 4x2 in the
        // middle, black bars above/below, still exactly 4x4x4 bytes.
        let map = LetterboxMap::new(4, 2, 4, 4);
        let src: Vec<u8> = (0..(4 * 2 * 4)).map(|byte| byte as u8).collect();
        let mut dst = vec![0xAAu8; 4 * 4 * 4];
        map.scale_into(&src, &mut dst);
        assert_eq!(dst.len(), 4 * 4 * 4);
        assert!(dst[..16].iter().all(|&byte| byte == 0));
        assert!(dst[48..].iter().all(|&byte| byte == 0));
        assert_eq!(&dst[16..32], &src[..16]);
        assert_eq!(&dst[32..48], &src[16..32]);

        // Same aspect ratio fills the whole output with nearest mapping.
        let fill = LetterboxMap::new(2, 2, 4, 4);
        let small: Vec<u8> = (0..(2 * 2 * 4)).map(|byte| byte as u8).collect();
        let mut out = vec![0u8; 4 * 4 * 4];
        fill.scale_into(&small, &mut out);
        assert_eq!(&out[..4], &small[..4]);
        assert_eq!(&out[12..16], &small[4..8]);
        // Nearest neighbour duplicates each source row twice.
        assert_eq!(&out[16..20], &small[..4]);
        assert_eq!(&out[28..32], &small[4..8]);
        assert_eq!(&out[32..36], &small[8..12]);
        assert_eq!(&out[44..48], &small[12..16]);
        assert_eq!(&out[48..52], &small[8..12]);
        assert_eq!(&out[60..64], &small[12..16]);
    }

    #[test]
    #[ignore = "requires a live Windows desktop and a DXGI output"]
    fn dxgi_capture_smoke_on_live_output() {
        // Mirrors production: `DxgiCapture::new` runs on the session-start
        // thread (which has no ComApartment guard of its own).
        let mut capture = DxgiCapture::new(0, 60).expect("DxgiCapture::new(0, 60)");
        eprintln!("smoke pixel_format={}", capture.pixel_format());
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
