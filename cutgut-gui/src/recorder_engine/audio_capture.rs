//! WASAPI audio capture for the recorder: system/microphone loopback
//! and per-application process-loopback threads, live session scanning,
//! qualification of app tracks, and the rolling one-second PCM chunks.

use super::video_capture::{find_process_pid, process_exe_path};
use super::*;

const AUDCLNT_STREAMFLAGS_EVENTCALLBACK: u32 = 0x0004_0000;
const AUDCLNT_STREAMFLAGS_LOOPBACK: u32 = 0x0002_0000;
const AUDCLNT_BUFFERFLAGS_SILENT: u32 = 0x2;

const CLSID_MMDEVICE_ENUMERATOR: GUID = GUID::from_u128(0xbcde0395_e52f_467c_8e3d_c4579291692e);
const IID_IAUDIO_CLIENT: GUID = GUID::from_u128(0x1cb9ad4c_dbfa_4c32_b178_c2f568a703b2);

// ---------------------------------------------------------------------------
// WASAPI: format probing + per-stream capture threads writing to named pipes.

#[derive(Clone, Debug)]
enum AudioSource {
    DeviceLoopback,
    /// Microphone input; the string is a WASAPI endpoint id, empty for
    /// the system default capture device.
    DeviceCapture(String),
    ProcessLoopback(u32),
}

/// One microphone the user can pick in the Clips settings: a WASAPI
/// endpoint id (what the recorder opens) plus its friendly name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CaptureDevice {
    pub id: String,
    pub label: String,
}

#[derive(Clone, Debug)]
struct AudioPlan {
    source: AudioSource,
    /// "game" | "discord" | "system" | "microphone"; also the PCM chunk
    /// file's role tag.
    role: String,
    /// Editor/gallery display name.
    label: String,
}

/// One application holding an active WASAPI render session on the
/// default output device: its process, exe stem (lowercase, no
/// `.exe`) for list matching, a display label, and the loudest peak
/// meter reading across its sessions (linear 0..1).
#[derive(Clone, Debug)]
pub struct AudioSessionApp {
    pub pid: u32,
    pub stem: String,
    pub label: String,
    pub peak: f32,
}

/// Enumerates render sessions on the default output device, grouped by
/// owning process. This is how the recorder learns which applications
/// are *actually* producing sound right now (peak meter), instead of
/// guessing from the foreground window.
pub fn list_audio_session_apps() -> Vec<AudioSessionApp> {
    // SAFETY: _com keeps the apartment alive for the whole scan; every COM
    // object is a smart pointer, dropped at return — early exits included.
    unsafe {
        let _com = ComApartment::init("audio session scan");
        let enumerator: IMMDeviceEnumerator =
            match CoCreateInstance(&CLSID_MMDEVICE_ENUMERATOR, None, CLSCTX_ALL) {
                Ok(e) => e,
                Err(_) => return Vec::new(),
            };
        let device = match enumerator.GetDefaultAudioEndpoint(eRender, eMultimedia) {
            Ok(d) => d,
            Err(_) => return Vec::new(),
        };
        let manager: IAudioSessionManager2 = match device.Activate(CLSCTX_ALL, None) {
            Ok(m) => m,
            Err(_) => return Vec::new(),
        };
        let sessions = match manager.GetSessionEnumerator() {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        let count = match sessions.GetCount() {
            Ok(c) => c,
            Err(_) => return Vec::new(),
        };
        let mut peaks: std::collections::HashMap<u32, f32> = std::collections::HashMap::new();
        for i in 0..count {
            let Ok(control) = sessions.GetSession(i) else {
                continue;
            };
            if control.GetState() != Ok(AudioSessionStateActive) {
                continue;
            }
            let Ok(control2) = control.cast::<IAudioSessionControl2>() else {
                continue;
            };
            let pid = match control2.GetProcessId() {
                Ok(pid) if pid != 0 => pid,
                _ => continue,
            };
            let mut peak = 0.0f32;
            if let Ok(meter) = control.cast::<IAudioMeterInformation>() {
                if let Ok(value) = meter.GetPeakValue() {
                    peak = value.clamp(0.0, 1.0);
                }
            }
            let entry = peaks.entry(pid).or_insert(0.0);
            *entry = entry.max(peak);
        }
        let mut apps: Vec<AudioSessionApp> = peaks
            .into_iter()
            .filter_map(|(pid, peak)| {
                let exe = process_exe_path(pid)?;
                let name = exe.file_name()?.to_string_lossy().into_owned();
                let stem_orig = name.strip_suffix(".exe").unwrap_or(&name).trim();
                if stem_orig.is_empty() {
                    return None;
                }
                // First sight of a sounding app: cache its native
                // exe icon (`ensure_cached` is a file check afterwards).
                crate::app_icons::ensure_cached(stem_orig, &exe);
                Some(AudioSessionApp {
                    pid,
                    stem: stem_orig.to_ascii_lowercase(),
                    label: clipcap::sanitize_label(stem_orig),
                    peak,
                })
            })
            .collect();
        apps.sort_by(|a, b| {
            b.peak
                .partial_cmp(&a.peak)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        apps
    }
}

pub(super) fn db_to_linear(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

/// Current peak level (linear, 0..1) on the capture endpoint a
/// microphone track would record from (chosen id, or the system
/// default input when empty). The idle detector samples this: an
/// open voice call lights the meter whether or not the user moves
/// the mouse. `None` when the endpoint/meter is unavailable.
pub(super) fn capture_peak_linear(microphone_id: &str) -> Option<f32> {
    // SAFETY: _com balances the apartment; every COM object is a
    // smart pointer dropped at return, early exits included.
    unsafe {
        let _com = ComApartment::init("capture peak");
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&CLSID_MMDEVICE_ENUMERATOR, None, CLSCTX_ALL).ok()?;
        let device = if microphone_id.is_empty() {
            enumerator
                .GetDefaultAudioEndpoint(eCapture, eMultimedia)
                .ok()?
        } else {
            enumerator
                .GetDevice(&windows_core::HSTRING::from(microphone_id))
                .ok()?
        };
        let meter: IAudioMeterInformation = device.Activate(CLSCTX_ALL, None).ok()?;
        meter.GetPeakValue().ok()
    }
}

/// Lowercase role slug for an exe stem: alphanumerics kept, everything
/// else becomes `-`. Empty results fall back to `app`.
fn slugify_stem(stem: &str) -> String {
    let mut slug: String = stem
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    while slug.starts_with('-') {
        slug.remove(0);
    }
    while slug.ends_with('-') {
        slug.pop();
    }
    if slug.is_empty() {
        "app".to_string()
    } else {
        slug
    }
}

/// Hard cap on simultaneous per-app audio tracks (typical sessions:
/// game + browser + Discord + a couple more; the cap only bites on
/// pathological session sprawl).
const MAX_APP_TRACKS: usize = 8;

struct QualifyParams<'a> {
    auto_detect: bool,
    threshold_linear: f32,
    include: &'a [String],
    exclude: &'a [String],
    include_discord: bool,
    discord_pid: u32,
    foreground_pid: u32,
    own_pid: u32,
}

/// Which session apps earn their own capture thread this pass. Rules,
/// in order: excluded apps never; always-included apps and (toggled)
/// Discord always, even while silent; any app sounding at or above the
/// peak threshold when auto-detect is on; the foreground app sounding
/// at/above threshold even when auto-detect is off. Always-included
/// tracks are kept first when the cap bites, then the loudest win.
fn desired_app_pids(sessions: &[AudioSessionApp], params: &QualifyParams) -> Vec<u32> {
    let listed =
        |list: &[String], stem: &str| list.iter().any(|entry| entry.eq_ignore_ascii_case(stem));
    let mut qualified: Vec<&AudioSessionApp> = sessions
        .iter()
        .filter(|s| {
            s.pid != 0
                && s.pid != params.own_pid
                && !listed(params.exclude, &s.stem)
                && (listed(params.include, &s.stem)
                    || (params.include_discord
                        && params.discord_pid != 0
                        && s.pid == params.discord_pid)
                    || (s.peak >= params.threshold_linear
                        && (params.auto_detect || s.pid == params.foreground_pid)))
        })
        .collect();
    let always = |s: &AudioSessionApp| {
        listed(params.include, &s.stem)
            || (params.include_discord && params.discord_pid != 0 && s.pid == params.discord_pid)
    };
    qualified.sort_by(|a, b| {
        (always(b) as u8).cmp(&(always(a) as u8)).then_with(|| {
            b.peak
                .partial_cmp(&a.peak)
                .unwrap_or(std::cmp::Ordering::Equal)
        })
    });
    qualified.truncate(MAX_APP_TRACKS);
    qualified.iter().map(|s| s.pid).collect()
}

fn pwstr_to_string(ptr: *mut u16) -> String {
    if ptr.is_null() {
        return String::new();
    }
    // SAFETY: ptr is a COM-allocated, NUL-terminated PWSTR (GetId /
    // PropVariantToStringAlloc); copied out first, then freed exactly once.
    unsafe {
        let mut len = 0usize;
        while *ptr.add(len) != 0 {
            len += 1;
        }
        let text = String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len));
        CoTaskMemFree(ptr as *mut c_void);
        text
    }
}

fn default_endpoint_id(render: bool) -> Result<String, String> {
    // SAFETY: _com balances the apartment when the block exits, `?` paths
    // included; the endpoint-id PWSTR is freed by pwstr_to_string.
    unsafe {
        let _com = ComApartment::init("default endpoint id");
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&CLSID_MMDEVICE_ENUMERATOR, None, CLSCTX_ALL)
                .map_err(|e| format!("MMDeviceEnumerator: {e}"))?;
        let device: IMMDevice = enumerator
            .GetDefaultAudioEndpoint(if render { eRender } else { eCapture }, eMultimedia)
            .map_err(|e| format!("default endpoint: {e}"))?;
        let id = device.GetId().map_err(|e| format!("endpoint id: {e}"))?;
        Ok(pwstr_to_string(id.0))
    }
}

/// Friendly name (`PKEY_Device_FriendlyName`) of an endpoint, falling
/// back to its id when the property store has nothing better.
fn endpoint_label(device: &IMMDevice) -> String {
    // SAFETY: `device` is a live caller-owned interface; the GetId PWSTR
    // is freed by pwstr_to_string, and the PROPVARIANT below is cleared once.
    let fallback = unsafe { device.GetId() }
        .map(|id| pwstr_to_string(id.0))
        .unwrap_or_default();
    unsafe {
        let key = windows::Win32::Foundation::PROPERTYKEY {
            fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
            pid: 14,
        };
        let Ok(store) = device.OpenPropertyStore(windows::Win32::System::Com::STGM_READ) else {
            return fallback;
        };
        let Ok(mut value) = store.GetValue(&key) else {
            return fallback;
        };
        let label =
            windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc(&value)
                .map(|ptr| pwstr_to_string(ptr.0))
                .unwrap_or_default();
        let _ = windows::Win32::System::Com::StructuredStorage::PropVariantClear(&mut value);
        if label.trim().is_empty() {
            fallback
        } else {
            label
        }
    }
}

/// Every active capture endpoint (microphones, line inputs, …), in the
/// order the enumerator reports them. Empty when enumeration fails —
/// the settings picker then just offers the default device.
pub fn list_capture_devices() -> Vec<CaptureDevice> {
    // SAFETY: _com balances the apartment for the enumeration; all COM
    // objects are smart pointers dropped at return (early exits included).
    unsafe {
        let _com = ComApartment::init("capture devices");
        let Ok(enumerator): Result<IMMDeviceEnumerator, _> =
            CoCreateInstance(&CLSID_MMDEVICE_ENUMERATOR, None, CLSCTX_ALL)
        else {
            return Vec::new();
        };
        let Ok(collection) = enumerator.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE) else {
            return Vec::new();
        };
        let Ok(count) = collection.GetCount() else {
            return Vec::new();
        };
        let mut devices = Vec::new();
        for index in 0..count {
            let Ok(device) = collection.Item(index) else {
                continue;
            };
            let Ok(id) = device.GetId() else {
                continue;
            };
            let id = pwstr_to_string(id.0);
            if !id.is_empty() {
                devices.push(CaptureDevice {
                    label: endpoint_label(&device),
                    id,
                });
            }
        }
        devices
    }
}

/// Audio client for one capture endpoint id (empty = default device).
fn capture_client_for_id(id: &str) -> Result<IAudioClient, String> {
    if id.trim().is_empty() {
        return device_client(false);
    }
    // SAFETY: _com balances the apartment across this call, including the
    // `?` early returns inside the block.
    unsafe {
        let _com = ComApartment::init("microphone client");
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&CLSID_MMDEVICE_ENUMERATOR, None, CLSCTX_ALL)
                .map_err(|e| format!("MMDeviceEnumerator: {e}"))?;
        let device: IMMDevice = enumerator
            .GetDevice(&windows_core::HSTRING::from(id))
            .map_err(|e| format!("microphone endpoint: {e}"))?;
        device
            .Activate::<IAudioClient>(CLSCTX_ALL, None)
            .map_err(|e| format!("activate microphone: {e}"))
    }
}

fn device_client(render: bool) -> Result<IAudioClient, String> {
    // SAFETY: _com balances the apartment across this call, including the
    // `?` early returns inside the block.
    unsafe {
        let _com = ComApartment::init("device client");
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&CLSID_MMDEVICE_ENUMERATOR, None, CLSCTX_ALL)
                .map_err(|e| format!("MMDeviceEnumerator: {e}"))?;
        let device: IMMDevice = enumerator
            .GetDefaultAudioEndpoint(if render { eRender } else { eCapture }, eMultimedia)
            .map_err(|e| format!("default endpoint: {e}"))?;
        device
            .Activate::<IAudioClient>(CLSCTX_ALL, None)
            .map_err(|e| format!("activate endpoint: {e}"))
    }
}

#[windows_implement::implement(IActivateAudioInterfaceCompletionHandler)]
struct ActivationHandler {
    tx: Sender<Result<IAudioClient, String>>,
}

impl IActivateAudioInterfaceCompletionHandler_Impl for ActivationHandler_Impl {
    fn ActivateCompleted(
        &self,
        operation: windows_core::Ref<IActivateAudioInterfaceAsyncOperation>,
    ) -> windows_core::Result<()> {
        let send = |value| {
            let _ = self.tx.send(value);
        };
        unsafe {
            let mut hr = windows_core::HRESULT(0);
            let mut unknown: Option<windows_core::IUnknown> = None;
            match operation.unwrap().GetActivateResult(&mut hr, &mut unknown) {
                Ok(()) if hr.is_ok() => match unknown {
                    Some(unknown) => match unknown.cast::<IAudioClient>() {
                        Ok(client) => send(Ok(client)),
                        Err(error) => send(Err(format!("process loopback cast: {error}"))),
                    },
                    None => send(Err("process loopback returned no interface".into())),
                },
                Ok(()) => send(Err(format!("process loopback activation failed: {hr:?}"))),
                Err(error) => send(Err(format!("process loopback result: {error}"))),
            }
        }
        Ok(())
    }
}

/// Hand-laid-out `PROPVARIANT` carrying the activation params as a plain
/// `VT_BLOB`. `InitPropVariantFromBuffer` produces `VT_BLOB | VT_VECTOR`
/// (4113), which the activation API rejects; the documented form is a
/// blob of exactly the params struct.
#[repr(C)]
struct RawBlobPropVariant {
    vt: u16,
    w1: u16,
    w2: u16,
    w3: u16,
    cb_size: u32,
    pad: u32,
    blob_ptr: *const c_void,
}

fn process_loopback_client(pid: u32, _render_id: &str) -> Result<IAudioClient, String> {
    // SAFETY: _com balances the apartment for this call; the hand-laid
    // VT_BLOB propvariant points at the stack params, which outlive the
    // synchronous ActivateAudioInterfaceAsync call that copies them.
    unsafe {
        let _com = ComApartment::init("process loopback");
        let mut params = AUDIOCLIENT_ACTIVATION_PARAMS {
            ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
            Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
                ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                    TargetProcessId: pid,
                    ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
                },
            },
        };
        let propvar = RawBlobPropVariant {
            vt: 65, // VT_BLOB
            w1: 0,
            w2: 0,
            w3: 0,
            cb_size: std::mem::size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32,
            pad: 0,
            blob_ptr: std::ptr::addr_of_mut!(params) as *const c_void,
        };
        let (tx, rx) = mpsc::channel();
        let handler: IActivateAudioInterfaceCompletionHandler = ActivationHandler { tx }.into();
        // Process loopback is activated on the special
        // VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK interface, not on a
        // physical endpoint (passing an endpoint ID fails with
        // ERROR_FILE_NOT_FOUND). The params must stay alive until the
        // completion callback fires, which the recv below guarantees.
        let result = ActivateAudioInterfaceAsync(
            VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
            &IID_IAUDIO_CLIENT,
            Some((std::ptr::addr_of!(propvar) as *const c_void).cast()),
            &handler,
        )
        .map_err(|e| format!("ActivateAudioInterfaceAsync: {e}"));
        let client = match result {
            Ok(_) => rx
                .recv_timeout(Duration::from_secs(5))
                .map_err(|_| "process loopback activation timed out".to_string())?,
            Err(error) => Err(error),
        };
        let _ = &mut params;
        client
    }
}

fn client_for(source: &AudioSource, render_id: &str) -> Result<IAudioClient, String> {
    match source {
        AudioSource::DeviceLoopback => device_client(true),
        AudioSource::DeviceCapture(id) => capture_client_for_id(id),
        AudioSource::ProcessLoopback(pid) => process_loopback_client(*pid, render_id),
    }
}

struct MixFormat {
    spec_format: String,
    sample_rate: u32,
    channels: u16,
    block_align: u16,
}

fn read_mix_format(
    ptr: *mut windows::Win32::Media::Audio::WAVEFORMATEX,
) -> Result<MixFormat, String> {
    // SAFETY: ptr is a GetMixFormat buffer (cbSize + 18 bytes) owned by
    // the caller, who frees it; WAVE_FORMAT_EXTENSIBLE implies the
    // extensible layout (>= 40 bytes), so SubFormat bytes 24..26 are in-bounds.
    unsafe {
        if ptr.is_null() {
            return Err("mix format is null".into());
        }
        let fmt = &*ptr;
        let (tag, bits) = if fmt.wFormatTag == 0xFFFE {
            // WAVE_FORMAT_EXTENSIBLE: SubFormat GUID starts at byte 24;
            // its first field is 3 (IEEE float) or 1 (PCM).
            let sub =
                *(ptr as *const u8).add(24) as u16 | ((*(ptr as *const u8).add(25) as u16) << 8);
            (sub, fmt.wBitsPerSample)
        } else {
            (fmt.wFormatTag, fmt.wBitsPerSample)
        };
        let spec_format = match (tag, bits) {
            (3, 32) => "f32le".to_string(),
            (1, 16) => "s16le".to_string(),
            (1, 8) => "u8".to_string(),
            _ => {
                return Err(format!(
                    "unsupported WASAPI mix format tag={tag} bits={bits}"
                ));
            }
        };
        Ok(MixFormat {
            spec_format,
            sample_rate: fmt.nSamplesPerSec,
            channels: fmt.nChannels.max(1),
            block_align: fmt.nBlockAlign.max(1),
        })
    }
}

fn mix_format_of(client: &IAudioClient) -> Result<MixFormat, String> {
    // SAFETY: the GetMixFormat buffer is freed exactly once below, after
    // the read, whether the read succeeded or not.
    unsafe {
        let ptr = client
            .GetMixFormat()
            .map_err(|e| format!("mix format: {e}"))?;
        let info = read_mix_format(ptr);
        CoTaskMemFree(ptr as *mut c_void);
        info
    }
}

/// Activates a client and initializes it with its mix format (a NULL format
/// pointer is rejected with E_POINTER on current Windows). Device loopback
/// wants the LOOPBACK flag; process loopback is already loopback by
/// activation, so try the event-callback form first there. Each attempt
/// uses a fresh client because Initialize may only be called once.
fn init_client(source: &AudioSource, render_id: &str) -> Result<(IAudioClient, MixFormat), String> {
    let flag_sets: &[u32] = match source {
        AudioSource::DeviceLoopback => &[
            AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
            AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
        ],
        AudioSource::ProcessLoopback(_) => &[
            AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
            AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
        ],
        AudioSource::DeviceCapture(_) => &[AUDCLNT_STREAMFLAGS_EVENTCALLBACK],
    };
    let mut last_error = String::new();
    for &flags in flag_sets {
        let client = match client_for(source, render_id) {
            Ok(client) => client,
            Err(error) => {
                last_error = error;
                continue;
            }
        };
        // Process-loopback clients answer E_NOTIMPL to GetMixFormat; the
        // format comes from the default render endpoint instead (the
        // virtual loopback device negotiates against it).
        let ptr = if matches!(source, AudioSource::ProcessLoopback(_)) {
            match device_client(true) {
                Ok(device) => match unsafe { device.GetMixFormat() } {
                    Ok(ptr) => ptr,
                    Err(error) => {
                        last_error = format!("mix format: {error}");
                        continue;
                    }
                },
                Err(error) => {
                    last_error = error;
                    continue;
                }
            }
        } else {
            match unsafe { client.GetMixFormat() } {
                Ok(ptr) => ptr,
                Err(error) => {
                    last_error = format!("mix format: {error}");
                    continue;
                }
            }
        };
        let format = read_mix_format(ptr);
        // SAFETY: Initialize copies the format during the call; the
        // CoTaskMem buffer is freed exactly once right below, on every path.
        let init = unsafe { client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 0, 0, ptr, None) };
        unsafe {
            CoTaskMemFree(ptr as *mut c_void);
        }
        match (init, format) {
            (Ok(()), Ok(format)) => return Ok((client, format)),
            (Err(error), _) => last_error = format!("init: {error}"),
            (Ok(()), Err(error)) => last_error = error,
        }
    }
    Err(last_error)
}

fn probe_audio(source: &AudioSource, render_id: &str) -> Result<MixFormat, String> {
    let client = client_for(source, render_id)?;
    let format = if matches!(source, AudioSource::ProcessLoopback(_)) {
        // GetMixFormat is E_NOTIMPL on process-loopback clients.
        let device = device_client(true)?;
        mix_format_of(&device)?
    } else {
        mix_format_of(&client)?
    };
    // SAFETY: `client` is owned by this fn; Stop on a never-started probe
    // client is best-effort cleanup, failures logged rather than silenced.
    unsafe {
        if let Err(error) = client.Stop() {
            engine_log(&format!("audio probe stop: {error}"));
        }
    }
    Ok(format)
}

// SAFETY: callers pass a validated, owned, non-zero event handle; the
// zero-timeout probe never blocks and is compared to WAIT_OBJECT_0.
fn session_stopped(stop_event: usize) -> bool {
    stop_event != 0 && unsafe { WaitForSingleObject(stop_event as *mut c_void, 0) } == WAIT_OBJECT_0
}

/// How often an audio slot re-checks the clock and pads silence (ms). WASAPI
/// loopback delivers nothing while the endpoint is idle, so the thread must
/// keep the PCM timeline advancing at real time by itself.
const PACE_TICK_MS: u32 = 20;

/// Frames the stream is behind the clock after `elapsed_ns` of wall time.
fn owed_frames(rate: u64, elapsed_ns: u128, written: u64) -> u64 {
    let expected = (elapsed_ns * rate as u128 / 1_000_000_000) as u64;
    expected.saturating_sub(written)
}

/// Accumulates one audio track as rolling one-second s16le blocks in RAM.
/// Each block's `start_us` is the wall-clock time of its first sample,
/// which is the only clock clip assembly needs: video bundles anchor the
/// window, these blocks fill the same wall-clock interval. The newest
/// block is appended to live (not sealed at one second), so a clip
/// requested at any moment sees every sample captured so far — exactly
/// like the direct chunk-file writes this replaces, minus the SSD wear.
struct PcmWriter {
    blocks: Arc<Mutex<VecDeque<clipcap::PcmBlock>>>,
    keep_us: i64,
    sample_rate: u32,
    channels: u16,
    bytes_per_frame: usize,
    origin_us: i64,
    started: std::time::Instant,
    /// Total frames written since `origin_us` (block frames included).
    written_frames: u64,
    chunk_start_frame: u64,
    chunk_frames: u64,
}

impl PcmWriter {
    fn new(
        blocks: Arc<Mutex<VecDeque<clipcap::PcmBlock>>>,
        keep_us: i64,
        sample_rate: u32,
        channels: u16,
    ) -> Self {
        let mut writer = Self {
            blocks,
            keep_us,
            sample_rate: sample_rate.max(1),
            channels: channels.max(1),
            bytes_per_frame: channels.max(1) as usize * 2,
            origin_us: unix_micros_now(),
            started: std::time::Instant::now(),
            written_frames: 0,
            chunk_start_frame: 0,
            chunk_frames: 0,
        };
        writer.open_block();
        writer
    }

    fn open_block(&mut self) {
        let start_us = self.origin_us
            + (self.chunk_start_frame as i128 * 1_000_000 / self.sample_rate as i128) as i64;
        self.blocks.lock().unwrap().push_back(clipcap::PcmBlock {
            start_us,
            sample_rate: self.sample_rate,
            channels: self.channels,
            data: Vec::new(),
        });
        self.chunk_frames = 0;
    }

    fn prune(&self) {
        let cutoff = unix_micros_now() - self.keep_us;
        let mut blocks = self.blocks.lock().unwrap();
        while blocks.front().is_some_and(|front| front.end_us() < cutoff) {
            blocks.pop_front();
        }
    }

    fn finish_block_if_full(&mut self) {
        if self.chunk_frames >= self.sample_rate as u64 {
            self.chunk_start_frame += self.sample_rate as u64;
            self.open_block();
            self.prune();
        }
    }

    fn write_s16le(&mut self, mut data: &[u8], mut frames: u64) -> std::io::Result<()> {
        while frames > 0 {
            self.finish_block_if_full();
            let room = (self.sample_rate as u64 - self.chunk_frames) as usize;
            let take = (frames as usize).min(room);
            let bytes = take * self.bytes_per_frame;
            let mut blocks = self.blocks.lock().unwrap();
            if let Some(back) = blocks.back_mut() {
                back.data.extend_from_slice(&data[..bytes]);
            }
            drop(blocks);
            self.chunk_frames += take as u64;
            self.written_frames += take as u64;
            data = &data[bytes..];
            frames -= take as u64;
        }
        Ok(())
    }

    fn silence(&mut self, frames: u64) -> std::io::Result<()> {
        let zeros = vec![0u8; self.bytes_per_frame * 4096];
        let mut left = frames;
        while left > 0 {
            let n = left.min(4096);
            self.write_s16le(&zeros[..n as usize * self.bytes_per_frame], n)?;
            left -= n;
        }
        Ok(())
    }

    /// Pads when the captured audio has fallen more than 20 ms behind the
    /// wall clock (idle WASAPI endpoints deliver no packets at all).
    fn catch_up(&mut self) -> std::io::Result<()> {
        let owed = owed_frames(
            self.sample_rate as u64,
            self.started.elapsed().as_nanos(),
            self.written_frames,
        );
        if owed > self.sample_rate as u64 / 50 {
            self.silence(owed)?;
        }
        Ok(())
    }

    /// Writes one captured packet. If the stream is more than 40 ms ahead of
    /// the clock (a driver burst), the packet is dropped instead of letting
    /// the track run into the future.
    fn packet(&mut self, data: &[u8], frames: u64, spec_format: &str) -> std::io::Result<()> {
        let expected =
            (self.started.elapsed().as_nanos() * self.sample_rate as u128 / 1_000_000_000) as u64;
        if self.written_frames > expected.saturating_add(self.sample_rate as u64 / 25) {
            return Ok(());
        }
        let owed = expected.saturating_sub(self.written_frames);
        if owed > self.sample_rate as u64 / 50 {
            self.silence(owed)?;
        }
        let converted;
        let bytes = match spec_format {
            "s16le" => data,
            "f32le" => {
                converted = f32le_to_s16le(data);
                &converted
            }
            "u8" => {
                converted = u8_to_s16le(data);
                &converted
            }
            _ => return Ok(()),
        };
        self.write_s16le(bytes, frames)
    }
}

/// Converts WASAPI's usual IEEE-float mix format to signed 16-bit PCM.
fn f32le_to_s16le(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() / 2);
    for sample in data.as_chunks::<4>().0 {
        let value = f32::from_le_bytes([sample[0], sample[1], sample[2], sample[3]]);
        let scaled = if value.is_finite() {
            (value.clamp(-1.0, 1.0) * 32767.0).round() as i16
        } else {
            0
        };
        out.extend_from_slice(&scaled.to_le_bytes());
    }
    out
}

/// Converts 8-bit unsigned PCM to signed 16-bit PCM.
fn u8_to_s16le(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() * 2);
    for &sample in data {
        let value = ((sample as i16) - 128) << 8;
        out.extend_from_slice(&value.to_le_bytes());
    }
    out
}

/// One audio slot: stream WASAPI packets into timestamped PCM chunks. If the
/// WASAPI client dies (device switched, default endpoint changed under us,
/// game restarted its audio engine…) the thread re-initializes it and starts
/// a fresh chunk timeline instead of abandoning the track — a short silent
/// gap is worse than no audio at all. Exits only when the capture session is
/// torn down.
fn audio_thread(
    plan: AudioPlan,
    render_id: String,
    blocks: Arc<Mutex<VecDeque<clipcap::PcmBlock>>>,
    keep_us: i64,
    stop_event: usize,
) {
    // SAFETY: one unsafe region for the thread's whole life. _com balances
    // COM at thread exit; the WASAPI event handle is closed exactly once on
    // every reconnect path; GetBuffer payloads are copied before
    // ReleaseBuffer (null/silent handled); stop_event is owned by the
    // AudioTrackHandle, which joins this thread before closing it.
    unsafe {
        let _com = ComApartment::init("audio thread");
        engine_log(&format!("audio {}: thread start", plan.role));
        let mut warned = false;
        'reconnect: loop {
            if session_stopped(stop_event) {
                break;
            }
            // Re-resolve the default render endpoint per reconnect so a
            // mid-run output-device switch (new headset as default)
            // moves loopback/process-loopback capture to the new device
            // instead of the stale one captured at thread start.
            let render_id_now = if matches!(plan.source, AudioSource::DeviceCapture(_)) {
                render_id.clone()
            } else {
                default_endpoint_id(true).unwrap_or_else(|_| render_id.clone())
            };
            let (client, format) = match init_client(&plan.source, &render_id_now) {
                Ok(pair) => pair,
                Err(error) => {
                    engine_log(&format!("audio {}: init failed: {error}", plan.role));
                    if !warned {
                        warn(format!(
                            "audio {} unavailable: {error} (retrying)",
                            plan.role
                        ));
                        warned = true;
                    }
                    if WaitForSingleObject(stop_event as *mut c_void, 1_000) == WAIT_OBJECT_0 {
                        break;
                    }
                    continue 'reconnect;
                }
            };
            let capture: IAudioCaptureClient = match client.GetService() {
                Ok(capture) => capture,
                Err(error) => {
                    engine_log(&format!("audio {} service: {error}", plan.role));
                    if let Err(error) = client.Stop() {
                        engine_log(&format!("audio {}: stop: {error}", plan.role));
                    }
                    if WaitForSingleObject(stop_event as *mut c_void, 1_000) == WAIT_OBJECT_0 {
                        break;
                    }
                    continue 'reconnect;
                }
            };
            let event = CreateEventW(std::ptr::null(), 0, 0, std::ptr::null());
            if event.is_null() || client.SetEventHandle(HANDLE(event)).is_err() {
                engine_log(&format!("audio {} event handle failed", plan.role));
                if !event.is_null() {
                    let _ = CloseHandle(HANDLE(event));
                }
                if let Err(error) = client.Stop() {
                    engine_log(&format!("audio {}: stop: {error}", plan.role));
                }
                if WaitForSingleObject(stop_event as *mut c_void, 1_000) == WAIT_OBJECT_0 {
                    break;
                }
                continue 'reconnect;
            }
            if client.Start().is_err() {
                engine_log(&format!("audio {} start failed", plan.role));
                let _ = CloseHandle(HANDLE(event));
                if WaitForSingleObject(stop_event as *mut c_void, 1_000) == WAIT_OBJECT_0 {
                    break;
                }
                continue 'reconnect;
            }
            // A fresh writer per (re)connect: new wall-clock origin,
            // but the same block deque — the track's RAM timeline
            // continues across device switches with a stamped gap.
            let mut writer = PcmWriter::new(
                Arc::clone(&blocks),
                keep_us,
                format.sample_rate,
                format.channels,
            );
            engine_log(&format!(
                "audio {}: streaming {} Hz {} ch {}",
                plan.role, format.sample_rate, format.channels, format.spec_format
            ));
            warned = false;
            let handles: [*const c_void; 2] = [stop_event as *const c_void, event];
            'stream: loop {
                let waited = WaitForMultipleObjects(2, handles.as_ptr(), 0, PACE_TICK_MS);
                if waited == WAIT_OBJECT_0 {
                    break 'stream;
                }
                if waited != WAIT_OBJECT_0 + 1 && waited != WAIT_TIMEOUT {
                    break 'stream;
                }
                loop {
                    let packet_frames = match capture.GetNextPacketSize() {
                        Ok(frames) => frames,
                        Err(error) => {
                            engine_log(&format!("audio {}: packet size: {error}", plan.role));
                            break 'stream;
                        }
                    };
                    if packet_frames == 0 {
                        break;
                    }
                    let mut data: *mut u8 = std::ptr::null_mut();
                    let mut frames = 0u32;
                    let mut flags = 0u32;
                    if capture
                        .GetBuffer(&mut data, &mut frames, &mut flags, None, None)
                        .is_err()
                    {
                        engine_log(&format!("audio {}: get buffer failed", plan.role));
                        break 'stream;
                    }
                    let bytes = frames as usize * format.block_align as usize;
                    let result = if flags & AUDCLNT_BUFFERFLAGS_SILENT != 0 || data.is_null() {
                        writer.silence(frames as u64)
                    } else {
                        writer.packet(
                            std::slice::from_raw_parts(data, bytes),
                            frames as u64,
                            &format.spec_format,
                        )
                    };
                    let _ = capture.ReleaseBuffer(frames);
                    if let Err(error) = result {
                        engine_log(&format!("audio {}: pcm write failed: {error}", plan.role));
                        break 'stream;
                    }
                }
                if let Err(error) = writer.catch_up() {
                    engine_log(&format!("audio {}: pcm write failed: {error}", plan.role));
                    break 'stream;
                }
            }
            if let Err(error) = client.Stop() {
                engine_log(&format!("audio {}: stop: {error}", plan.role));
            }
            let _ = CloseHandle(HANDLE(event));
            if session_stopped(stop_event) {
                break;
            }
            // Brief pause before re-initializing (the device may be
            // mid-switch; the wait keeps this from ever becoming a spin).
            if WaitForSingleObject(stop_event as *mut c_void, 250) == WAIT_OBJECT_0 {
                break;
            }
        }
    }
}
// ---------------------------------------------------------------------------
// Audio track manager. Owns every WASAPI capture thread for the whole
// recorder-process lifetime: base tracks (system safety mix per mode +
// microphone) start once; per-app tracks start/stop as applications
// begin/finish sounding, driven by the housekeeping rescan. Living in
// `Shared` (outside the capture session) means monitor switches and
// capture respawns never gap the audio timeline.

/// Shared in-RAM block deque for one audio track.
pub(super) type PcmBlocks = Arc<Mutex<VecDeque<clipcap::PcmBlock>>>;

struct AudioTrackHandle {
    role: String,
    /// Owning process for per-app tracks; 0 for device tracks.
    pid: u32,
    stop_event: usize,
    thread: Option<std::thread::JoinHandle<()>>,
    /// The track's captured samples, appended live by its thread.
    blocks: PcmBlocks,
}

#[derive(Default)]
pub(super) struct AudioManager {
    tracks: Vec<AudioTrackHandle>,
    /// (role, label) of every track ever registered, in registration
    /// order. Clip assembly snapshots this so a track that stopped a
    /// few seconds ago still labels its blocks inside the clip window.
    pub(super) known: Vec<(String, String)>,
    /// Block deques of tracks that stopped recently. Kept (and pruned
    /// by age) so a clip pressed right after an app went silent still
    /// picks up that app's audio from inside the clip window — the
    /// in-RAM equivalent of its chunk files surviving on disk.
    retired: Vec<(String, PcmBlocks)>,
}

impl AudioManager {
    /// Snapshot of every block captured for `role` — live tracks plus
    /// recently retired ones — ascending by start time.
    pub(super) fn blocks_snapshot(&self, role: &str) -> Vec<clipcap::PcmBlock> {
        let mut out: Vec<clipcap::PcmBlock> = Vec::new();
        for track in &self.tracks {
            if track.role == role {
                out.extend(track.blocks.lock().unwrap().iter().cloned());
            }
        }
        for (retired_role, blocks) in &self.retired {
            if *retired_role == role {
                out.extend(blocks.lock().unwrap().iter().cloned());
            }
        }
        out.sort_by_key(|block| block.start_us);
        out
    }

    /// Drops blocks ending before `cutoff_us` from every live and
    /// retired track, and forgets retired deques that ran dry.
    pub(super) fn prune_blocks(&mut self, cutoff_us: i64) {
        for track in &self.tracks {
            let mut blocks = track.blocks.lock().unwrap();
            while blocks
                .front()
                .is_some_and(|front| front.end_us() < cutoff_us)
            {
                blocks.pop_front();
            }
        }
        self.retired.retain_mut(|(_, blocks)| {
            let mut blocks = blocks.lock().unwrap();
            while blocks
                .front()
                .is_some_and(|front| front.end_us() < cutoff_us)
            {
                blocks.pop_front();
            }
            !blocks.is_empty()
        });
    }
}

/// Stops one track's thread and returns its block deque, so the caller
/// can archive it (recently-stopped tracks still contribute audio to a
/// clip) or drop it at shutdown.
fn stop_audio_handle(mut handle: AudioTrackHandle) -> PcmBlocks {
    if handle.stop_event != 0 {
        // SAFETY: stop_event is owned by this handle (created in
        // spawn_audio_track); signalled here, closed below after the join.
        unsafe {
            if SetEvent(handle.stop_event as *mut c_void) == 0 {
                warn(format!("audio {} stop event signal failed", handle.role));
            }
        }
    }
    if let Some(thread) = handle.thread.take() {
        if thread.join().is_err() {
            engine_log(&format!("audio {}: capture thread panicked", handle.role));
        }
    }
    if handle.stop_event != 0 {
        // SAFETY: the thread was joined above and this handle owns the
        // event's only reference, so closing here is exactly-once.
        unsafe {
            let _ = CloseHandle(HANDLE(handle.stop_event as *mut c_void));
        };
    }
    Arc::clone(&handle.blocks)
}

fn spawn_audio_track(shared: &Shared, plan: AudioPlan, pid: u32, keep_us: i64) {
    // SAFETY: a null handle returns below with a warning; otherwise the
    // event is owned by the AudioTrackHandle, signalled and closed once
    // in stop_audio_handle after the thread joins.
    let stop_event = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) } as usize;
    if stop_event == 0 {
        warn(format!("audio {}: could not create stop event", plan.role));
        return;
    }
    let render_id = default_endpoint_id(true).unwrap_or_default();
    let role = plan.role.clone();
    let label = plan.label.clone();
    let blocks: PcmBlocks = Arc::new(Mutex::new(VecDeque::new()));
    let thread_blocks = Arc::clone(&blocks);
    let thread = std::thread::spawn(move || {
        audio_thread(plan, render_id, thread_blocks, keep_us, stop_event)
    });
    let mut mgr = shared.audio.lock().unwrap();
    if !mgr.known.iter().any(|(known_role, _)| *known_role == role) {
        mgr.known.push((role.clone(), label));
    }
    mgr.tracks.push(AudioTrackHandle {
        role,
        pid,
        stop_event,
        thread: Some(thread),
        blocks,
    });
}

/// Base (non-app) tracks for a fresh recorder process: the system
/// safety mix unless the mode is apps-only, plus the microphone (with
/// the chosen-device-gone fallback to the default input).
fn base_audio_plans(config: &RecorderConfig) -> Vec<AudioPlan> {
    let mut plans = Vec::new();
    if config.audio_mode != "apps" {
        plans.push(AudioPlan {
            source: AudioSource::DeviceLoopback,
            role: "system".into(),
            label: "System output".into(),
        });
    }
    if config.include_mic {
        let chosen = config.microphone_id.clone();
        let mut label = config.microphone_label.clone();
        if label.trim().is_empty() && !chosen.is_empty() {
            label = list_capture_devices()
                .into_iter()
                .find(|device| device.id == chosen)
                .map(|device| device.label)
                .unwrap_or_default();
        }
        if label.trim().is_empty() {
            label = "Microphone".to_string();
        }
        let sanitized = clipcap::sanitize_label(&label);
        let mut label = if sanitized == "Desktop" && label != "Desktop" {
            "Microphone".to_string()
        } else {
            sanitized
        };
        let mut source = AudioSource::DeviceCapture(chosen.clone());
        if !chosen.is_empty() {
            let render_id = default_endpoint_id(true).unwrap_or_default();
            if probe_audio(&source, &render_id).is_err() {
                warn("chosen microphone unavailable; using the default input");
                source = AudioSource::DeviceCapture(String::new());
                label = "Microphone".to_string();
            }
        }
        plans.push(AudioPlan {
            source,
            role: "microphone".into(),
            label,
        });
    }
    plans
}

/// Unique `app-<slug>` role for a newly tracked process (two PIDs of
/// the same exe — e.g. a browser helper — must not share a PCM role).
fn allocate_app_role(shared: &Shared, stem: &str) -> String {
    let base = format!("app-{}", slugify_stem(stem));
    let mgr = shared.audio.lock().unwrap();
    let mut role = base.clone();
    let mut suffix = 1u32;
    while mgr.tracks.iter().any(|track| track.role == role) {
        suffix += 1;
        role = format!("{base}-{suffix}");
    }
    role
}

/// Brings the live audio track set in line with the config and the
/// applications currently producing sound. Called at capture start and
/// on every housekeeping pass (5 s). Stopping happens outside the
/// manager lock so joins never block clip assembly.
pub(super) fn sync_audio_tracks(shared: &Shared) {
    let config = {
        let guard = shared.engine.lock().unwrap();
        guard.as_ref().map(|engine| engine.config.clone())
    };
    let Some(config) = config else {
        return;
    };
    let keep_us = (config.effective_clip_seconds() as i64 + 5) * 1_000_000;
    if !shared.audio_base_started.swap(true, Ordering::SeqCst) {
        for plan in base_audio_plans(&config) {
            spawn_audio_track(shared, plan, 0, keep_us);
        }
    }
    if config.audio_mode == "system" {
        return;
    }
    let sessions = list_audio_session_apps();
    let discord_pid = if config.include_discord {
        find_process_pid("Discord.exe")
    } else {
        0
    };
    let params = QualifyParams {
        auto_detect: config.audio_auto_detect,
        threshold_linear: db_to_linear(config.audio_threshold_db),
        include: &config.audio_include_apps,
        exclude: &config.audio_exclude_apps,
        include_discord: config.include_discord,
        discord_pid,
        foreground_pid: foreground_label().0,
        own_pid: std::process::id(),
    };
    let desired = desired_app_pids(&sessions, &params);
    let mut stopped: Vec<AudioTrackHandle> = Vec::new();
    let live_pids: Vec<u32> = {
        let mut mgr = shared.audio.lock().unwrap();
        let mut keep = Vec::new();
        for handle in mgr.tracks.drain(..) {
            if handle.pid == 0 || desired.contains(&handle.pid) {
                keep.push(handle);
            } else {
                stopped.push(handle);
            }
        }
        let live = keep
            .iter()
            .filter(|track| track.pid != 0)
            .map(|track| track.pid)
            .collect();
        mgr.tracks = keep;
        live
    };
    for handle in stopped {
        // Archive the stopped track's blocks: a clip pressed right
        // after the app went silent still includes its last seconds
        // (housekeeping prunes the archive by age).
        let role = handle.role.clone();
        let blocks = stop_audio_handle(handle);
        shared.audio.lock().unwrap().retired.push((role, blocks));
    }
    for pid in desired {
        if live_pids.contains(&pid) {
            continue;
        }
        let Some(session) = sessions.iter().find(|candidate| candidate.pid == pid) else {
            continue;
        };
        let (role, label) = if pid == discord_pid && discord_pid != 0 {
            ("discord".to_string(), "Discord".to_string())
        } else {
            (
                allocate_app_role(shared, &session.stem),
                session.label.clone(),
            )
        };
        engine_log(&format!("audio tracking app {} (pid {pid})", session.label));
        spawn_audio_track(
            shared,
            AudioPlan {
                source: AudioSource::ProcessLoopback(pid),
                role,
                label,
            },
            pid,
            keep_us,
        );
    }
}

pub(super) fn stop_all_audio_tracks(shared: &Shared) {
    let handles: Vec<AudioTrackHandle> = {
        let mut mgr = shared.audio.lock().unwrap();
        mgr.retired.clear();
        std::mem::take(&mut mgr.tracks)
    };
    for handle in handles {
        // Shutdown: the returned deques are dropped with the process.
        let _blocks = stop_audio_handle(handle);
    }
    shared.audio_base_started.store(false, Ordering::SeqCst);
}

#[cfg(test)]
mod tests {
    use super::{
        db_to_linear, desired_app_pids, f32le_to_s16le, list_capture_devices, owed_frames,
        slugify_stem, u8_to_s16le, AudioSessionApp, PcmWriter, QualifyParams,
    };

    #[test]
    fn owed_frames_tracks_wall_clock() {
        // 48 kHz: one second of wall time owes 48000 frames.
        assert_eq!(owed_frames(48_000, 1_000_000_000, 0), 48_000);
        // Already written enough → nothing owed.
        assert_eq!(owed_frames(48_000, 1_000_000_000, 60_000), 0);
        // Half a second elapsed with 10 000 frames written → 14 000 owed.
        assert_eq!(owed_frames(48_000, 500_000_000, 10_000), 14_000);
    }

    #[test]
    fn mix_formats_convert_to_s16le() {
        let floats: Vec<u8> = [1.0f32, -1.0, 0.0, 2.0, f32::NAN]
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect();
        let converted = f32le_to_s16le(&floats);
        let samples: Vec<i16> = converted
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        assert_eq!(samples, vec![32767, -32767, 0, 32767, 0]);

        let converted = u8_to_s16le(&[0, 128, 255]);
        let samples: Vec<i16> = converted
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        assert_eq!(samples, vec![-32768, 0, 32512]);
    }

    #[test]
    fn pcm_writer_seals_timestamped_ram_blocks() {
        use std::collections::VecDeque;
        use std::sync::{Arc, Mutex};
        let blocks: Arc<Mutex<VecDeque<cutgut::clipcap::PcmBlock>>> =
            Arc::new(Mutex::new(VecDeque::new()));
        // Generous keep window: nothing prunes during the test.
        let mut writer = PcmWriter::new(Arc::clone(&blocks), i64::MAX / 2, 1000, 1);
        let samples = vec![7u8; 1500 * 2];
        writer.write_s16le(&samples, 1500).unwrap();
        drop(writer);

        let blocks = blocks.lock().unwrap();
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0].sample_rate, 1000);
        assert_eq!(blocks[0].channels, 1);
        assert_eq!(blocks[1].start_us - blocks[0].start_us, 1_000_000);
        // First block sealed at one second; the tail block holds the
        // partial remainder and is visible to assembly immediately.
        assert_eq!(blocks[0].data.len(), 2000);
        assert_eq!(blocks[1].data.len(), 1000);
        assert_eq!(blocks[0].frames(), 1000);
        assert_eq!(blocks[1].end_us() - blocks[1].start_us, 500_000);
    }

    fn session_app(pid: u32, stem: &str, peak: f32) -> AudioSessionApp {
        AudioSessionApp {
            pid,
            stem: stem.to_string(),
            label: stem.to_string(),
            peak,
        }
    }

    #[test]
    fn app_qualification_follows_sounding_and_lists() {
        let threshold = db_to_linear(-45.0);
        assert!((db_to_linear(0.0) - 1.0).abs() < 1e-6);
        assert!(db_to_linear(-20.0) > db_to_linear(-40.0));
        let include = vec!["chrome".to_string()];
        let exclude = vec!["teams".to_string()];
        let params = QualifyParams {
            auto_detect: true,
            threshold_linear: threshold,
            include: &include,
            exclude: &exclude,
            include_discord: true,
            discord_pid: 40,
            foreground_pid: 10,
            own_pid: 999,
        };
        let sessions = vec![
            session_app(10, "deepai-code", 0.0), // silent foreground: no track
            session_app(20, "chrome", 0.0),      // always-included, even silent
            session_app(30, "spotify", 0.5),     // sounding in background: tracked
            session_app(40, "discord", 0.0),     // toggled Discord: tracked silent
            session_app(50, "teams", 0.9),       // excluded wins over loudness
            session_app(60, "quiet-app", threshold * 0.5), // below threshold: silent
            session_app(70, "game", threshold),  // exactly at threshold: sounding
            session_app(999, "self", 1.0),       // own process: never
        ];
        let mut got = desired_app_pids(&sessions, &params);
        got.sort_unstable();
        assert_eq!(got, vec![20, 30, 40, 70]);
        // Auto-detect off: only lists + a *sounding* foreground qualify.
        let params_off = QualifyParams {
            auto_detect: false,
            include_discord: false,
            foreground_pid: 30,
            ..QualifyParams {
                auto_detect: true,
                threshold_linear: threshold,
                include: &include,
                exclude: &exclude,
                include_discord: true,
                discord_pid: 40,
                foreground_pid: 10,
                own_pid: 999,
            }
        };
        let mut got_off = desired_app_pids(&sessions, &params_off);
        got_off.sort_unstable();
        assert_eq!(got_off, vec![20, 30]);
        assert_eq!(slugify_stem("DeepAI Code"), "deepai-code");
        assert_eq!(slugify_stem("--x--"), "x");
        assert_eq!(slugify_stem(""), "app");
    }

    #[test]
    fn app_qualification_caps_tracks_loudest_first() {
        let params = QualifyParams {
            auto_detect: true,
            threshold_linear: 0.01,
            include: &[],
            exclude: &[],
            include_discord: false,
            discord_pid: 0,
            foreground_pid: 0,
            own_pid: 999,
        };
        let sessions: Vec<AudioSessionApp> = (1..=12u32)
            .map(|pid| session_app(pid, &format!("app{pid}"), pid as f32 / 100.0))
            .collect();
        let got = desired_app_pids(&sessions, &params);
        assert_eq!(got.len(), 8);
        assert!(got.contains(&12) && got.contains(&5));
        assert!(!got.contains(&1) && !got.contains(&4));
    }

    #[test]
    fn capture_devices_enumerate_without_panicking() {
        // Real COM enumeration: on any machine with a microphone this
        // returns it; headless/agent sessions may legitimately see none.
        // The picker must survive both.
        let devices = list_capture_devices();
        eprintln!("capture devices: {devices:?}");
        for device in &devices {
            assert!(!device.id.is_empty());
            assert!(
                !device.label.is_empty(),
                "device {} has no label",
                device.id
            );
        }
    }
}
