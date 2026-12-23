//! WASAPI audio capture for the recorder: system/microphone loopback
//! and per-application process-loopback threads, live session scanning,
//! qualification of app tracks, and the rolling one-second PCM chunks.

use super::video_capture::{find_process_pid, process_exe_path};
use super::*;

const AUDCLNT_STREAMFLAGS_EVENTCALLBACK: u32 = 0x0004_0000;
const AUDCLNT_STREAMFLAGS_LOOPBACK: u32 = 0x0002_0000;
const AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY: u32 = 0x1;
const AUDCLNT_BUFFERFLAGS_SILENT: u32 = 0x2;
const AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR: u32 = 0x4;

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

/// A sounding session can disappear for a few seconds between two words or
/// between Java audio buffers. Keep its process-loopback thread alive for a
/// short grace period instead of tearing down and recreating the PCM timeline
/// on every such gap. The next audible session refreshes this deadline.
const APP_TRACK_IDLE_GRACE_SECS: i64 = 30;

/// Serializes housekeeping and the initial audio sync. Capture respawns can
/// overlap for a few milliseconds; without this lock two pass could both spawn
/// the same PID before either one publishes its new handle.
static AUDIO_SYNC_LOCK: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();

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

/// Adds a process that is always included even when Windows has no active
/// render session for it (a silent Discord, for example). Active sessions
/// remain authoritative; this only fills the missing process entry.
fn ensure_audio_session(sessions: &mut Vec<AudioSessionApp>, pid: u32, stem: &str, label: &str) {
    if pid == 0 || sessions.iter().any(|session| session.pid == pid) {
        return;
    }
    sessions.push(AudioSessionApp {
        pid,
        stem: stem.to_string(),
        label: label.to_string(),
        peak: 0.0,
    });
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

/// How often an audio slot wakes to drain packets and check the stop event.
/// Packet timestamps come from WASAPI, not from this polling interval.
const PACE_TICK_MS: u32 = 20;

/// Captures a QPC/SystemTime anchor. `GetBuffer` returns QPC positions in
/// 100 ns units, so this lets the first packet be placed at its actual
/// capture time instead of at the later thread-arrival time.
fn qpc_100ns_now() -> Option<u64> {
    use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
    unsafe {
        let mut frequency = 0i64;
        QueryPerformanceFrequency(&mut frequency).ok()?;
        if frequency <= 0 {
            return None;
        }
        let mut counter = 0i64;
        QueryPerformanceCounter(&mut counter).ok()?;
        if counter < 0 {
            return None;
        }
        Some((counter as u128 * 10_000_000 / frequency as u128) as u64)
    }
}

fn qpc_unix_anchor() -> Option<(u64, i64)> {
    Some((qpc_100ns_now()?, unix_micros_now()))
}

fn qpc_delta_us(delta: i128) -> i64 {
    // One QPC position unit is 100 ns = 0.1 us.
    (delta / 10).clamp(i64::MIN as i128, i64::MAX as i128) as i64
}

fn packet_start_unix(
    anchor: Option<(u64, i64)>,
    qpc_position: Option<u64>,
    fallback_us: i64,
) -> i64 {
    match (anchor, qpc_position) {
        (Some((anchor_qpc, anchor_unix)), Some(position)) => {
            anchor_unix.saturating_add(qpc_delta_us(position as i128 - anchor_qpc as i128))
        }
        _ => fallback_us,
    }
}

/// Accumulates one audio track as rolling one-second s16le blocks in RAM.
/// Each block's `start_us` is derived from the WASAPI device position, not
/// from when a thread happened to run. A delayed packet therefore keeps its
/// original place on the audio timeline, and a real device gap is padded
/// once instead of being repeatedly inferred from wall-clock scheduling.
struct PcmWriter {
    blocks: PcmBlocks,
    keep_us: i64,
    sample_rate: u32,
    channels: u16,
    bytes_per_frame: usize,
    /// Unix time of `origin_device_position` on the audio timeline.
    origin_us: i64,
    origin_device_position: u64,
    clock_anchor: Option<(u64, i64)>,
    initialized: bool,
    /// Whether the tail currently contains speculative idle padding. A late
    /// real packet can replace that padding without being discarded as an
    /// overlap; once a packet is positioned normally, the tail is real again.
    padding_active: bool,
    /// Whether a real WASAPI packet has been positioned by this writer.
    /// Padding may initialize the clock, but it must not make the first
    /// real packet inherit the timeout timestamp.
    has_real_packet: bool,
    block_open: bool,
    /// Frames written since `origin_device_position`, including real gaps.
    written_frames: u64,
    chunk_start_frame: u64,
    chunk_frames: u64,
}

impl PcmWriter {
    fn new(blocks: PcmBlocks, keep_us: i64, sample_rate: u32, channels: u16) -> Self {
        Self {
            blocks,
            keep_us,
            sample_rate: sample_rate.max(1),
            channels: channels.max(1),
            bytes_per_frame: channels.max(1) as usize * 2,
            origin_us: unix_micros_now(),
            origin_device_position: 0,
            clock_anchor: qpc_unix_anchor(),
            initialized: false,
            padding_active: false,
            has_real_packet: false,
            block_open: false,
            written_frames: 0,
            chunk_start_frame: 0,
            chunk_frames: 0,
        }
    }

    fn open_block(&mut self) {
        let start_us = self.origin_us
            + (self.chunk_start_frame as i128 * 1_000_000 / self.sample_rate as i128) as i64;
        self.blocks
            .lock()
            .unwrap()
            .push_back(Arc::new(clipcap::PcmBlock {
                start_us,
                sample_rate: self.sample_rate,
                channels: self.channels,
                data: Vec::new(),
            }));
        self.chunk_frames = 0;
        self.block_open = true;
    }

    fn ensure_block(&mut self) {
        if !self.block_open {
            self.chunk_start_frame = self.written_frames;
            self.open_block();
        }
    }

    fn prune(&self) {
        let cutoff = unix_micros_now() - self.keep_us;
        let mut blocks = self.blocks.lock().unwrap();
        // Never prune the live tail: if the writer has been stalled (or the
        // system clock stepped), an empty deque would make the next append
        // silently lose samples while the timeline counters advance.
        while blocks.len() > 1 && blocks.front().is_some_and(|front| front.end_us() < cutoff) {
            blocks.pop_front();
        }
    }

    fn finish_block_if_full(&mut self) {
        if self.block_open && self.chunk_frames >= self.sample_rate as u64 {
            self.chunk_start_frame += self.sample_rate as u64;
            self.open_block();
            self.prune();
        }
    }

    fn write_s16le(&mut self, mut data: &[u8], mut frames: u64) -> std::io::Result<()> {
        if frames == 0 {
            return Ok(());
        }
        self.ensure_block();
        while frames > 0 {
            self.finish_block_if_full();
            let room = (self.sample_rate as u64 - self.chunk_frames) as usize;
            let take = (frames as usize).min(room);
            let bytes = take * self.bytes_per_frame;
            let mut blocks = self.blocks.lock().unwrap();
            if blocks.back().is_none() {
                drop(blocks);
                self.block_open = false;
                self.ensure_block();
                blocks = self.blocks.lock().unwrap();
            }
            let Some(back) = blocks.back_mut() else {
                drop(blocks);
                return Err(std::io::Error::other("PCM block queue is empty"));
            };
            // Assembly snapshots share blocks through `Arc`. Copy on
            // write only when a snapshot is alive, so taking a snapshot
            // does not clone the whole ring or stall the WASAPI writer.
            Arc::make_mut(back).data.extend_from_slice(&data[..bytes]);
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

    /// Advances an idle track onto the same QPC timeline used for packets.
    /// This is deliberately not the old `Instant::elapsed()` catch-up: the
    /// origin and the current position must use one clock, or delayed audio
    /// would be shifted ahead of the video again.
    fn pad_to_us(&mut self, now_us: i64) -> std::io::Result<()> {
        if !self.initialized {
            self.reanchor(0, now_us);
            return Ok(());
        }
        let elapsed = now_us.saturating_sub(self.origin_us).max(0) as i128;
        let expected =
            (elapsed * self.sample_rate as i128 / 1_000_000).clamp(0, u64::MAX as i128) as u64;
        if expected <= self.written_frames {
            return Ok(());
        }
        let gap = expected - self.written_frames;
        let max_gap_frames =
            (self.keep_us.max(0) as u128).saturating_mul(self.sample_rate as u128) / 1_000_000;
        if gap as u128 > max_gap_frames {
            self.reanchor(0, now_us);
            return Ok(());
        }
        self.padding_active = true;
        self.silence(gap)
    }

    fn pad_to_clock(&mut self) -> std::io::Result<()> {
        let now_us = match (self.clock_anchor, qpc_100ns_now()) {
            (Some(anchor), Some(position)) => {
                packet_start_unix(Some(anchor), Some(position), unix_micros_now())
            }
            _ => unix_micros_now(),
        };
        self.pad_to_us(now_us)
    }

    fn reanchor(&mut self, device_position: u64, start_us: i64) {
        // A device reset can move the position backwards. Keep the old
        // blocks (assembly orders them by timestamp), but start a fresh
        // writer timeline at this packet rather than dropping the stream.
        self.origin_device_position = device_position;
        self.origin_us = start_us;
        self.initialized = true;
        self.padding_active = false;
        self.block_open = false;
        self.written_frames = 0;
        self.chunk_start_frame = 0;
        self.chunk_frames = 0;
    }

    /// Writes one WASAPI packet at its device position. `data == None` is a
    /// silent packet. Overlapping packets are trimmed, real forward gaps
    /// are padded, and delayed packets are never dropped just because the
    /// writer thread was descheduled.
    fn write_packet(
        &mut self,
        data: Option<&[u8]>,
        frames: u64,
        spec_format: &str,
        device_position: u64,
        qpc_position: Option<u64>,
    ) -> std::io::Result<()> {
        if frames == 0 {
            return Ok(());
        }
        let start_us = packet_start_unix(self.clock_anchor, qpc_position, unix_micros_now());
        // Some process-loopback drivers leave both position outputs at zero.
        // Zero is a valid first position, but after initialization it must not
        // make every later packet look like an overlap and get dropped.
        let missing_device_position = self.initialized && device_position == 0;
        if !self.has_real_packet
            || (device_position < self.origin_device_position && !missing_device_position)
        {
            self.reanchor(device_position, start_us);
        }

        let mut expected = if missing_device_position {
            if qpc_position.is_some() {
                let elapsed = start_us.saturating_sub(self.origin_us).max(0) as i128;
                (elapsed * self.sample_rate as i128 / 1_000_000).clamp(0, u64::MAX as i128) as u64
            } else {
                // With no timestamp at all, arrival order is safer than
                // discarding the track's samples as overlapping packets.
                self.written_frames
            }
        } else {
            let relative = device_position as i128 - self.origin_device_position as i128;
            relative as u64
        };
        let had_padding = self.padding_active;
        if had_padding && expected < self.written_frames {
            // Idle padding is speculative. If a delayed packet belongs
            // before the padded tail, start a fresh timeline at that
            // packet instead of discarding it as an overlap. The renderer
            // orders the old padded blocks and this real block by their
            // timestamps, so the padding is replaced only where it overlaps.
            let timeline_us = self.origin_us.saturating_add(
                (expected as i128 * 1_000_000 / self.sample_rate as i128)
                    .clamp(i64::MIN as i128, i64::MAX as i128) as i64,
            );
            let packet_us = if qpc_position.is_some() {
                start_us
            } else {
                timeline_us
            };
            self.reanchor(device_position, packet_us);
            expected = 0;
        } else if missing_device_position {
            // A missing device position must never turn into packet loss.
            // QPC can still supply real gaps; otherwise append in arrival order.
            expected = expected.max(self.written_frames);
        }
        let mut skip = 0u64;
        if expected < self.written_frames {
            skip = self.written_frames - expected;
            if skip >= frames {
                return Ok(());
            }
        } else if expected > self.written_frames {
            let gap = expected - self.written_frames;
            let max_gap_frames =
                (self.keep_us.max(0) as u128).saturating_mul(self.sample_rate as u128) / 1_000_000;
            if gap as u128 > max_gap_frames {
                // There is no reason to materialize audio older than the
                // recorder's retention window. A corrupt/reset position must
                // not turn into an unbounded allocation.
                self.reanchor(device_position, start_us);
            } else {
                // The device advanced without delivering those frames: this
                // is a real capture gap, not wall-clock scheduling noise.
                self.silence(gap)?;
            }
        }
        let frames = frames - skip;
        self.has_real_packet = true;
        // The packet has now been positioned on the real timeline; any
        // earlier idle padding is behind it rather than a live tail to replace.
        self.padding_active = false;
        let Some(data) = data else {
            self.silence(frames)?;
            return Ok(());
        };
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
        let skip_bytes = skip as usize * self.bytes_per_frame;
        self.write_s16le(&bytes[skip_bytes..], frames)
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
    blocks: PcmBlocks,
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
                let timed_out = waited == WAIT_TIMEOUT;
                let mut received_packet = false;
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
                    let mut device_position = 0u64;
                    let mut qpc_position = 0u64;
                    if capture
                        .GetBuffer(
                            &mut data,
                            &mut frames,
                            &mut flags,
                            Some(&mut device_position),
                            Some(&mut qpc_position),
                        )
                        .is_err()
                    {
                        engine_log(&format!("audio {}: get buffer failed", plan.role));
                        break 'stream;
                    }
                    received_packet = true;
                    let bytes = frames as usize * format.block_align as usize;
                    if flags & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY != 0 {
                        // The packet's device position is explicitly
                        // uncorrelated with the previous one. Start a new
                        // writer timeline instead of padding an arbitrary
                        // (possibly enormous) forward jump with silence.
                        writer = PcmWriter::new(
                            Arc::clone(&blocks),
                            keep_us,
                            format.sample_rate,
                            format.channels,
                        );
                    }
                    let qpc_position = (qpc_position != 0
                        && flags & AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR == 0)
                        .then_some(qpc_position);
                    let result = if flags & AUDCLNT_BUFFERFLAGS_SILENT != 0 || data.is_null() {
                        writer.write_packet(
                            None,
                            frames as u64,
                            &format.spec_format,
                            device_position,
                            qpc_position,
                        )
                    } else {
                        writer.write_packet(
                            Some(std::slice::from_raw_parts(data, bytes)),
                            frames as u64,
                            &format.spec_format,
                            device_position,
                            qpc_position,
                        )
                    };
                    let _ = capture.ReleaseBuffer(frames);
                    if let Err(error) = result {
                        engine_log(&format!("audio {}: pcm write failed: {error}", plan.role));
                        break 'stream;
                    }
                }
                if timed_out && !received_packet {
                    // No packet arrived during this wait. Keep an idle or
                    // silent track represented in RAM instead of leaving it
                    // with an empty deque that assembly would skip. Do not
                    // pad after draining packets: a delayed packet may still
                    // belong before the speculative padding.
                    if let Err(error) = writer.pad_to_clock() {
                        engine_log(&format!("audio {}: pcm write failed: {error}", plan.role));
                        break 'stream;
                    }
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
pub(super) type PcmBlocks = Arc<Mutex<VecDeque<Arc<clipcap::PcmBlock>>>>;

struct AudioTrackHandle {
    role: String,
    /// Owning process for per-app tracks; 0 for device tracks.
    pid: u32,
    stop_event: usize,
    thread: Option<std::thread::JoinHandle<()>>,
    /// The track's captured samples, appended live by its thread.
    blocks: PcmBlocks,
    /// Last housekeeping pass in which this app qualified as sounding.
    last_active_unix: i64,
}

/// Whether an existing per-app track should survive this housekeeping pass.
/// Desired tracks always stay; otherwise a live process gets a bounded grace
/// period after its last audible session. A PID whose process is gone is
/// stopped immediately.
fn app_track_should_stay_alive(
    pid: u32,
    desired: &[u32],
    last_active_unix: i64,
    now_unix: i64,
    process_alive: bool,
) -> bool {
    desired.contains(&pid)
        || (process_alive && now_unix.saturating_sub(last_active_unix) < APP_TRACK_IDLE_GRACE_SECS)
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
    /// recently retired ones — ascending by start time. Blocks are shared
    /// through `Arc`; the writer uses copy-on-write before appending, so
    /// this snapshot neither copies the PCM ring nor blocks capture while
    /// assembly clones it.
    pub(super) fn blocks_snapshot(&self, role: &str) -> Vec<Arc<clipcap::PcmBlock>> {
        let mut out: Vec<Arc<clipcap::PcmBlock>> = Vec::new();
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
            // Keep the live tail even when a clock step makes every older
            // block look expired; dropping it would lose the next append.
            while blocks.len() > 1
                && blocks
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
        last_active_unix: unix_now(),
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
    let _sync_guard = AUDIO_SYNC_LOCK
        .get_or_init(Default::default)
        .lock()
        .unwrap();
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
    let mut sessions = list_audio_session_apps();
    let discord_pid = if config.include_discord {
        {
            let pid = find_process_pid("Discord.exe");
            if pid != 0 {
                pid
            } else {
                sessions
                    .iter()
                    .find(|session| session.stem.eq_ignore_ascii_case("discord"))
                    .map(|session| session.pid)
                    .unwrap_or(0)
            }
        }
    } else {
        0
    };
    if config.include_discord {
        ensure_audio_session(&mut sessions, discord_pid, "discord", "Discord");
    }
    // Always-included apps must not depend on a sounding WASAPI session.
    // A silent process still gets a loopback track (and silent PCM blocks),
    // while auto-detected apps keep the existing peak-based behavior.
    for app in &config.audio_include_apps {
        if config
            .audio_exclude_apps
            .iter()
            .any(|excluded| excluded.eq_ignore_ascii_case(app))
            || sessions
                .iter()
                .any(|session| session.stem.eq_ignore_ascii_case(app))
        {
            continue;
        }
        let stem = app.strip_suffix(".exe").unwrap_or(app);
        let pid = find_process_pid(&format!("{stem}.exe"));
        let label = if stem.eq_ignore_ascii_case("discord") {
            "Discord".to_string()
        } else {
            clipcap::sanitize_label(stem)
        };
        ensure_audio_session(&mut sessions, pid, stem, &label);
    }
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
    let now_unix = unix_now();
    let mut stopped: Vec<AudioTrackHandle> = Vec::new();
    let live_pids: Vec<u32> = {
        let mut mgr = shared.audio.lock().unwrap();
        let mut keep = Vec::new();
        for mut handle in mgr.tracks.drain(..) {
            if handle.pid == 0 {
                keep.push(handle);
                continue;
            }
            if desired.contains(&handle.pid) {
                handle.last_active_unix = now_unix;
            }
            let process_alive = process_exe_path(handle.pid).is_some();
            if app_track_should_stay_alive(
                handle.pid,
                &desired,
                handle.last_active_unix,
                now_unix,
                process_alive,
            ) {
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
    let _sync_guard = AUDIO_SYNC_LOCK
        .get_or_init(Default::default)
        .lock()
        .unwrap();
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
        app_track_should_stay_alive, db_to_linear, desired_app_pids, ensure_audio_session,
        f32le_to_s16le, list_capture_devices, packet_start_unix, slugify_stem, u8_to_s16le,
        AudioSessionApp, PcmBlocks, PcmWriter, QualifyParams,
    };

    #[test]
    fn qpc_positions_are_converted_to_unix_microseconds() {
        let anchor = (1_000_000u64, 5_000_000i64);
        // 100 QPC units are 100 ns = 10 us.
        assert_eq!(
            packet_start_unix(Some(anchor), Some(1_000_100), 0),
            5_000_010
        );
        assert_eq!(packet_start_unix(Some(anchor), None, 123), 123);
        assert_eq!(packet_start_unix(None, Some(1_000_100), 456), 456);
    }

    #[test]
    fn app_track_grace_survives_short_audio_session_gaps() {
        // A brief inactive/inaudible WASAPI session must not tear down the
        // existing PCM writer; a desired track remains alive even if a
        // process query happens to fail.
        assert!(app_track_should_stay_alive(42, &[], 100, 110, true));
        assert!(app_track_should_stay_alive(42, &[42], 100, 110, false));
        // Once the grace period expires, an idle track is retired; a dead
        // process is retired immediately rather than waiting for the grace.
        assert!(!app_track_should_stay_alive(42, &[], 100, 130, true));
        assert!(!app_track_should_stay_alive(42, &[], 100, 110, false));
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
        let blocks: PcmBlocks = Arc::new(Mutex::new(VecDeque::new()));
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

    #[test]
    fn pcm_packets_follow_device_positions_without_dropping_delayed_audio() {
        use std::collections::VecDeque;
        use std::sync::{Arc, Mutex};

        let blocks: PcmBlocks = Arc::new(Mutex::new(VecDeque::new()));
        let mut writer = PcmWriter::new(Arc::clone(&blocks), i64::MAX / 2, 1000, 1);
        let packet = |value: i16, frames: usize| value.to_le_bytes().repeat(frames);

        // The second packet arrives after the first one is already on the
        // writer timeline. Its device position, not thread elapsed time,
        // decides where it belongs; it must not be dropped as a burst.
        writer
            .write_packet(Some(&packet(1, 100)), 100, "s16le", 100, None)
            .unwrap();
        writer
            .write_packet(Some(&packet(2, 100)), 100, "s16le", 200, None)
            .unwrap();
        // A genuine device-position jump leaves a 100-frame gap.
        writer
            .write_packet(Some(&packet(3, 100)), 100, "s16le", 400, None)
            .unwrap();

        let blocks = blocks.lock().unwrap();
        assert_eq!(blocks.len(), 1);
        let samples: Vec<i16> = blocks[0]
            .data
            .as_chunks::<2>()
            .0
            .iter()
            .map(|bytes| i16::from_le_bytes([bytes[0], bytes[1]]))
            .collect();
        let mut expected = Vec::new();
        expected.extend(std::iter::repeat_n(1, 100));
        expected.extend(std::iter::repeat_n(2, 100));
        expected.extend(std::iter::repeat_n(0, 100));
        expected.extend(std::iter::repeat_n(3, 100));
        assert_eq!(samples, expected);
    }

    #[test]
    fn pcm_packets_with_zero_device_positions_keep_all_app_samples() {
        use std::collections::VecDeque;
        use std::sync::{Arc, Mutex};

        let blocks: PcmBlocks = Arc::new(Mutex::new(VecDeque::new()));
        let mut writer = PcmWriter::new(Arc::clone(&blocks), i64::MAX / 2, 1000, 1);
        for value in [1i16, 2, 3] {
            writer
                .write_packet(
                    Some(&value.to_le_bytes().repeat(100)),
                    100,
                    "s16le",
                    0,
                    None,
                )
                .unwrap();
        }

        let blocks = blocks.lock().unwrap();
        let frames: u64 = blocks.iter().map(|block| block.frames()).sum();
        assert_eq!(frames, 300, "zero positions must not discard later packets");
    }

    #[test]
    fn pcm_idle_padding_uses_the_packet_timeline() {
        use std::collections::VecDeque;
        use std::sync::{Arc, Mutex};

        let blocks: PcmBlocks = Arc::new(Mutex::new(VecDeque::new()));
        let mut writer = PcmWriter::new(Arc::clone(&blocks), i64::MAX / 2, 1000, 1);
        writer.reanchor(0, 1_000_000);
        writer.pad_to_us(1_100_000).unwrap();
        writer.pad_to_us(1_200_000).unwrap();

        let blocks = blocks.lock().unwrap();
        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0].start_us, 1_000_000);
        assert_eq!(blocks[0].frames(), 200);
        assert!(blocks[0].data.iter().all(|byte| *byte == 0));
    }

    #[test]
    fn pcm_late_packet_replaces_idle_padding_without_loss() {
        use std::collections::VecDeque;
        use std::sync::{Arc, Mutex};

        let blocks: PcmBlocks = Arc::new(Mutex::new(VecDeque::new()));
        let mut writer = PcmWriter::new(Arc::clone(&blocks), i64::MAX / 2, 1000, 1);
        writer
            .write_packet(Some(&1i16.to_le_bytes().repeat(100)), 100, "s16le", 0, None)
            .unwrap();
        let origin_us = writer.origin_us;
        // The device has only advanced to frame 100 when this packet
        // arrives, although the idle timeout observed 200 frames of wall
        // time. The delayed packet must replace the speculative silence.
        writer.pad_to_us(origin_us + 200_000).unwrap();
        writer
            .write_packet(
                Some(&2i16.to_le_bytes().repeat(100)),
                100,
                "s16le",
                100,
                None,
            )
            .unwrap();

        let owned: Vec<cutgut::clipcap::PcmBlock> = blocks
            .lock()
            .unwrap()
            .iter()
            .map(|block| (**block).clone())
            .collect();
        let picked = cutgut::clipcap::pcm_track_blocks(&owned, origin_us, origin_us + 200_000);
        let mut rendered = Vec::new();
        cutgut::clipcap::render_pcm_blocks(&picked, origin_us, 200, 1000, 1, &mut rendered)
            .unwrap();
        let samples: Vec<i16> = rendered
            .as_chunks::<2>()
            .0
            .iter()
            .map(|bytes| i16::from_le_bytes([bytes[0], bytes[1]]))
            .collect();
        let mut expected = vec![1; 100];
        expected.extend(vec![2; 100]);
        assert_eq!(samples, expected);
    }

    #[test]
    fn pcm_first_packet_after_idle_padding_keeps_its_own_timestamp() {
        use std::collections::VecDeque;
        use std::sync::{Arc, Mutex};

        let blocks: PcmBlocks = Arc::new(Mutex::new(VecDeque::new()));
        let mut writer = PcmWriter::new(Arc::clone(&blocks), i64::MAX / 2, 1000, 1);
        writer.clock_anchor = Some((1_000_000, 5_000_000));
        writer.reanchor(0, 4_000_000);
        writer.pad_to_us(4_100_000).unwrap();
        writer
            .write_packet(
                Some(&3i16.to_le_bytes().repeat(100)),
                100,
                "s16le",
                0,
                Some(1_000_100),
            )
            .unwrap();

        let blocks = blocks.lock().unwrap();
        assert_eq!(blocks.back().unwrap().start_us, 5_000_010);
        assert_eq!(blocks.back().unwrap().frames(), 100);
    }

    #[test]
    fn pcm_snapshots_keep_game_discord_and_microphone_together() {
        use super::{AudioManager, AudioTrackHandle};
        use std::collections::VecDeque;
        use std::sync::{Arc, Mutex};

        let make_writer = || {
            let blocks: PcmBlocks = Arc::new(Mutex::new(VecDeque::new()));
            let writer = PcmWriter::new(Arc::clone(&blocks), i64::MAX / 2, 1000, 1);
            (blocks, writer)
        };
        let (game_blocks, mut game) = make_writer();
        let (discord_blocks, mut discord) = make_writer();
        let (mic_blocks, mut mic) = make_writer();
        for (value, writer) in [(1i16, &mut game), (2, &mut discord), (3, &mut mic)] {
            for _ in 0..3 {
                writer
                    .write_packet(
                        Some(&value.to_le_bytes().repeat(100)),
                        100,
                        "s16le",
                        0,
                        None,
                    )
                    .unwrap();
            }
        }
        // Give all three tracks the same deterministic clip window. The
        // app tracks are retired, as happens after a short foreground switch.
        for blocks in [&game_blocks, &discord_blocks, &mic_blocks] {
            for block in blocks.lock().unwrap().iter_mut() {
                Arc::make_mut(block).start_us = 1_000_000;
            }
        }

        let manager = AudioManager {
            known: vec![
                ("app-javaw".into(), "javaw".into()),
                ("discord".into(), "Discord".into()),
                ("microphone".into(), "Mic".into()),
            ],
            tracks: vec![AudioTrackHandle {
                role: "microphone".into(),
                pid: 0,
                stop_event: 0,
                thread: None,
                blocks: mic_blocks,
                last_active_unix: 0,
            }],
            retired: vec![
                ("app-javaw".into(), game_blocks),
                ("discord".into(), discord_blocks),
            ],
        };

        let mut rendered = Vec::new();
        for (role, label) in &manager.known {
            let all_blocks = manager.blocks_snapshot(role);
            let blocks = cutgut::clipcap::pcm_track_blocks(&all_blocks, 1_000_000, 2_000_000);
            let Some(first) = blocks.first() else {
                panic!("missing PCM data for {role}");
            };
            assert_eq!(blocks.iter().map(|block| block.frames()).sum::<u64>(), 300);
            rendered.push((role.clone(), label.clone(), first.channels));
        }
        assert_eq!(rendered.len(), 3);
        assert_eq!(rendered[0].0, "app-javaw");
        assert_eq!(rendered[1].0, "discord");
        assert_eq!(rendered[2].0, "microphone");
    }

    #[test]
    fn pcm_snapshot_shares_blocks_and_survives_writer_append() {
        use std::collections::VecDeque;
        use std::sync::{Arc, Mutex};

        let blocks: PcmBlocks = Arc::new(Mutex::new(VecDeque::new()));
        let mut writer = PcmWriter::new(Arc::clone(&blocks), i64::MAX / 2, 1000, 1);
        writer
            .write_packet(Some(&1i16.to_le_bytes().repeat(100)), 100, "s16le", 0, None)
            .unwrap();
        let snapshot: Vec<Arc<cutgut::clipcap::PcmBlock>> =
            blocks.lock().unwrap().iter().cloned().collect();
        assert_eq!(snapshot.len(), 1);
        assert!(Arc::ptr_eq(&snapshot[0], &blocks.lock().unwrap()[0]));
        let snapshot_len = snapshot[0].data.len();

        writer
            .write_packet(
                Some(&2i16.to_le_bytes().repeat(100)),
                100,
                "s16le",
                100,
                None,
            )
            .unwrap();
        assert_eq!(snapshot[0].data.len(), snapshot_len);
        assert_eq!(blocks.lock().unwrap()[0].data.len(), snapshot_len * 2);
        assert_eq!(snapshot[0].data, 1i16.to_le_bytes().repeat(100));
    }

    #[test]
    fn pcm_gap_beyond_retention_reanchors_instead_of_allocating() {
        use std::collections::VecDeque;
        use std::sync::{Arc, Mutex};

        let blocks: PcmBlocks = Arc::new(Mutex::new(VecDeque::new()));
        // One millisecond of retention at 1 kHz. A one-second forward jump
        // is therefore beyond the useful window and must be reanchored.
        let mut writer = PcmWriter::new(Arc::clone(&blocks), 1_000, 1000, 1);
        writer
            .write_packet(Some(&1i16.to_le_bytes()), 1, "s16le", 0, None)
            .unwrap();
        writer
            .write_packet(Some(&2i16.to_le_bytes()), 1, "s16le", 1000, None)
            .unwrap();
        let blocks = blocks.lock().unwrap();
        let bytes: usize = blocks.iter().map(|block| block.data.len()).sum();
        assert_eq!(bytes, 4, "only the two real samples should be stored");
        assert_eq!(blocks.back().unwrap().data, 2i16.to_le_bytes());
    }

    #[test]
    fn pcm_prune_keeps_the_live_tail_block() {
        use std::collections::VecDeque;
        use std::sync::{Arc, Mutex};

        let block = |start_us| {
            Arc::new(cutgut::clipcap::PcmBlock {
                start_us,
                sample_rate: 1000,
                channels: 1,
                data: vec![0, 0],
            })
        };
        let blocks: PcmBlocks = Arc::new(Mutex::new(VecDeque::from([block(0), block(1)])));
        let writer = PcmWriter::new(Arc::clone(&blocks), 0, 1000, 1);
        writer.prune();
        let blocks = blocks.lock().unwrap();
        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0].start_us, 1);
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
    fn always_included_silent_process_gets_a_track_session() {
        let mut sessions = Vec::new();
        ensure_audio_session(&mut sessions, 40, "discord", "Discord");
        ensure_audio_session(&mut sessions, 40, "discord", "Discord");
        assert_eq!(sessions.len(), 1, "the process entry must be idempotent");
        assert_eq!(sessions[0].peak, 0.0);

        let include = vec!["discord".to_string()];
        let params = QualifyParams {
            auto_detect: true,
            threshold_linear: db_to_linear(-45.0),
            include: &include,
            exclude: &[],
            include_discord: true,
            discord_pid: 40,
            foreground_pid: 0,
            own_pid: 999,
        };
        assert_eq!(desired_app_pids(&sessions, &params), vec![40]);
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
