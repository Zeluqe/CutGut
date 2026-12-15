//! Recorder process (`CutGut.exe --recorder <config.json>`).
//!
//! A hidden-window process that owns the whole capture session:
//!
//! * video comes from FFmpeg's `ddagrab` (DXGI Desktop Duplication — an OS
//!   API, no injection into any game) encoded by a hardware encoder into
//!   half-second segments in a ring folder;
//! * audio comes from WASAPI threads owned here, managed for the whole
//!   process lifetime — the microphone, the system safety mix (output
//!   loopback), and per-application process-loopback tracks for every
//!   app that is actually sounding (live session scan), Discord, and
//!   the always/never lists — each writing one-second s16le PCM chunks
//!   with a wall-clock timestamp in their file name;
//! * the global hotkey (`RegisterHotKey`, no keyboard hook) and stdin IPC
//!   commands arrive on a message-only window and simply trigger the clip
//!   assembly: video segments are stream-copied, and the audio chunks that
//!   overlap the same wall-clock window are rendered into AAC tracks.
//!
//! Everything waits on OS events (window messages, WASAPI event handles,
//! pipe/process handles). There are no polling loops; the only timed wait is
//! the ring housekeeping, which wakes a few times a minute to delete expired
//! segments on a lowest-priority thread.
//!
//! Anticheat stance: official user-mode APIs only, no DLL injection, no
//! hooks, no driver, no process-memory access, no elevation. Process
//! metadata (foreground PID, Discord PID) is read through ordinary
//! limited-information queries; system processes are never touched.
//! This module is deliberately not tested against Vanguard-protected games —
//! the compatibility question goes to Riot Support as a document (see
//! `docs/RIOT_SUPPORT_MESSAGE.md`).

#![allow(dead_code)]

use std::ffi::c_void;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use cutgut::clipcap::{self, ClipManifest, ClipTrack, RawAudioTrack, RecorderConfig};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, HMONITOR, MONITORINFO, MONITORINFOEXW};
use windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation;
use windows::Win32::Media::Audio::{
    eCapture, eMultimedia, eRender, ActivateAudioInterfaceAsync, AudioSessionStateActive,
    IActivateAudioInterfaceAsyncOperation, IActivateAudioInterfaceCompletionHandler,
    IActivateAudioInterfaceCompletionHandler_Impl, IAudioCaptureClient, IAudioClient,
    IAudioSessionControl2, IAudioSessionManager2, IMMDevice, IMMDeviceEnumerator,
    AUDCLNT_SHAREMODE_SHARED, AUDIOCLIENT_ACTIVATION_PARAMS, AUDIOCLIENT_ACTIVATION_PARAMS_0,
    AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK, AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS,
    DEVICE_STATE_ACTIVE, PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
    VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED,
};
use windows_core::{Interface, GUID};

mod assembly;
mod audio_capture;
mod video_capture;

use assembly::{assemble_clip, record_segment_timings};
pub use audio_capture::{
    list_audio_session_apps, list_capture_devices, AudioSessionApp, CaptureDevice,
};
use audio_capture::{stop_all_audio_tracks, sync_audio_tracks, AudioManager};
use video_capture::{
    create_capture_job, foreground_label, maybe_follow_monitor, resolve_monitor, run_ffmpeg_probe,
    spawn_capture_ffmpeg, spawn_capture_watcher, sweep_orphan_captures, teardown_session,
    ProcessEntry32W,
};

const WM_APP: u32 = 0x8000;
const WM_IPC: u32 = WM_APP + 10;
const WM_WAKE: u32 = WM_APP + 11;
const WM_HOTKEY: u32 = 0x0312;
const HOTKEY_ID: i32 = 1;

/// Ring housekeeping cadence. The housekeeping thread blocks on the
/// session stop event between passes (no polling), so at this cadence
/// its steady-state cost is a few Win32 queries and a directory scan
/// twelve times a minute — nothing measurable next to the capture
/// encoder, and no per-frame work at all, so it cannot cost game FPS.
const HOUSEKEEPING_INTERVAL_MS: u32 = 5_000;
/// Minimum seconds between auto-monitor capture switches: alt-tab
/// hopping between displays must not churn capture restarts.
const MONITOR_SWITCH_THROTTLE_SECS: i64 = 15;

static ACTION_TX: OnceLock<Sender<Action>> = OnceLock::new();
static WINDOW_HANDLE: AtomicUsize = AtomicUsize::new(0);
static STDOUT_LOCK: Mutex<()> = Mutex::new(());

#[derive(Debug)]
enum Action {
    Clip,
    Status,
    SetHotkey(String),
    /// Capture ffmpeg died (or per-app audio needs retargeting): tear the
    /// session down and bring it back up instead of exiting.
    RestartCapture,
    Shutdown,
}

fn emit(value: serde_json::Value) {
    if let Ok(guard) = STDOUT_LOCK.lock() {
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "{value}");
        let _ = out.flush();
        drop(guard);
    }
}

fn warn(message: impl Into<String>) {
    let message = message.into();
    crate::log::write("recorder", &message);
    emit(serde_json::json!({ "event": "warning", "message": message }));
}

fn fail(message: impl Into<String>) {
    let message = message.into();
    crate::log::write("recorder", &message);
    emit(serde_json::json!({ "event": "error", "message": message }));
}

/// RAII guard for a COM apartment on the current thread.
///
/// `CoUninitialize` runs only when `CoInitializeEx` actually initialized
/// this thread (S_OK or S_FALSE) — never for RPC_E_CHANGED_MODE, where
/// the apartment belongs to an earlier initialization this guard does
/// not own (COM calls still work there). Real failures are logged once
/// per call site instead of being silently swallowed.
struct ComApartment;

impl ComApartment {
    fn init(context: &str) -> Option<Self> {
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if hr.is_ok() {
            // S_OK or S_FALSE: this thread's apartment was initialized (or
            // re-entered) — the guard must balance it with CoUninitialize.
            Some(Self)
        } else if hr.0 == 0x8001_0106u32 as i32 {
            // RPC_E_CHANGED_MODE: the thread already has an apartment of the
            // other model. COM calls still work, but it is not ours to close.
            None
        } else {
            warn(format!("COM initialization failed ({context}): {hr:?}"));
            None
        }
    }
}

impl Drop for ComApartment {
    fn drop(&mut self) {
        // SAFETY: paired with the successful CoInitializeEx in init();
        // a guard exists only in that case, so the counts always balance.
        unsafe { CoUninitialize() }
    }
}

// ---------------------------------------------------------------------------
// Raw Win32 (kernel32/user32) — small, stable surface, no generated types.

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateEventW(
        attrs: *const c_void,
        manual_reset: i32,
        initial: i32,
        name: *const u16,
    ) -> *mut c_void;
    fn SetEvent(handle: *mut c_void) -> i32;
    fn WaitForSingleObject(handle: *mut c_void, ms: u32) -> u32;
    fn WaitForMultipleObjects(
        count: u32,
        handles: *const *const c_void,
        wait_all: i32,
        ms: u32,
    ) -> u32;
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
    fn QueryFullProcessImageNameW(
        handle: *mut c_void,
        flags: u32,
        buffer: *mut u16,
        size: *mut u32,
    ) -> i32;
    fn TerminateProcess(handle: *mut c_void, code: u32) -> i32;
    fn CreateJobObjectW(attrs: *const c_void, name: *const u16) -> *mut c_void;
    fn SetInformationJobObject(
        handle: *mut c_void,
        class: u32,
        info: *const c_void,
        len: u32,
    ) -> i32;
    fn AssignProcessToJobObject(job: *mut c_void, process: *mut c_void) -> i32;
    fn GetLastError() -> u32;
    fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> *mut c_void;
    fn Process32FirstW(snapshot: *mut c_void, entry: *mut ProcessEntry32W) -> i32;
    fn Process32NextW(snapshot: *mut c_void, entry: *mut ProcessEntry32W) -> i32;
    fn ReadProcessMemory(
        handle: *mut c_void,
        base: *const c_void,
        buffer: *mut c_void,
        size: usize,
        read: *mut usize,
    ) -> i32;
}

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtQueryInformationProcess(
        handle: *mut c_void,
        class: u32,
        info: *mut c_void,
        len: u32,
        returned: *mut u32,
    ) -> i32;
}

#[link(name = "ole32")]
unsafe extern "system" {
    fn CoTaskMemFree(ptr: *mut c_void);
}

#[repr(C)]
struct WndClassW {
    style: u32,
    proc: Option<unsafe extern "system" fn(*mut c_void, u32, usize, isize) -> isize>,
    cls_extra: i32,
    wnd_extra: i32,
    instance: *mut c_void,
    icon: *mut c_void,
    cursor: *mut c_void,
    background: *mut c_void,
    menu_name: *const u16,
    class_name: *const u16,
}

#[link(name = "user32")]
unsafe extern "system" {
    fn RegisterClassW(class: *const WndClassW) -> u16;
    fn CreateWindowExW(
        ex_style: u32,
        class: *const u16,
        name: *const u16,
        style: u32,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        parent: *mut c_void,
        menu: *mut c_void,
        instance: *mut c_void,
        param: *const c_void,
    ) -> *mut c_void;
    fn DefWindowProcW(hwnd: *mut c_void, msg: u32, wparam: usize, lparam: isize) -> isize;
    fn GetMessageW(msg: *mut Msg, hwnd: *mut c_void, min: u32, max: u32) -> i32;
    fn DispatchMessageW(msg: *const Msg) -> isize;
    fn TranslateMessage(msg: *const Msg) -> i32;
    fn PostMessageW(hwnd: *mut c_void, msg: u32, wparam: usize, lparam: isize) -> i32;
    fn PostQuitMessage(code: i32);
    fn RegisterHotKey(hwnd: *mut c_void, id: i32, modifiers: u32, vk: u32) -> i32;
    fn UnregisterHotKey(hwnd: *mut c_void, id: i32) -> i32;
    fn GetForegroundWindow() -> *mut c_void;
    fn GetWindowThreadProcessId(hwnd: *mut c_void, pid: *mut u32) -> u32;
    fn MonitorFromWindow(hwnd: *mut c_void, flags: u32) -> *mut c_void;
    fn EnumDisplayMonitors(
        dc: *mut c_void,
        rect: *const c_void,
        callback: usize,
        param: isize,
    ) -> i32;
    fn GetModuleHandleW(name: *const u16) -> *mut c_void;
}

#[repr(C)]
struct Msg {
    hwnd: *mut c_void,
    message: u32,
    wparam: usize,
    lparam: isize,
    time: u32,
    pt_x: i32,
    pt_y: i32,
}

const HWND_MESSAGE: *mut c_void = -3isize as *mut c_void;
const WAIT_OBJECT_0: u32 = 0;
const WAIT_TIMEOUT: u32 = 0x102;
const INFINITE_WAIT: u32 = u32::MAX;

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn wake_window() {
    let hwnd = WINDOW_HANDLE.load(Ordering::SeqCst) as *mut c_void;
    if !hwnd.is_null() {
        unsafe { PostMessageW(hwnd, WM_WAKE, 0, 0) };
    }
}

fn post_action(action: Action) {
    if let Some(tx) = ACTION_TX.get() {
        if tx.send(action).is_ok() {
            wake_window();
        }
    }
}

// ---------------------------------------------------------------------------
// Process / window identity (limited-information queries only).

pub(super) fn unix_micros(time: SystemTime) -> i64 {
    time.duration_since(UNIX_EPOCH)
        .map(|d| d.as_micros() as i64)
        .unwrap_or(0)
}

pub(super) fn unix_micros_now() -> i64 {
    unix_micros(SystemTime::now())
}

// ---------------------------------------------------------------------------
// Capture engine state shared between the window thread and workers.

struct Engine {
    config: RecorderConfig,
    codec: String,
    label_at_start: String,
    ffmpeg_stdin: Option<std::process::ChildStdin>,
    /// Kept alive for the whole session: dropping `Child` would close the
    /// process handle our stored raw handle (and the watcher thread)
    /// depends on, orphaning a still-running ffmpeg.
    ffmpeg_child: Option<std::process::Child>,
    ffmpeg_handle: usize,
    first_segment_at: Option<SystemTime>,
    /// Per-session stop event: signalled by teardown so this session's
    /// housekeeping/watcher threads wind down independently. (Audio
    /// threads are manager-owned and survive the session.)
    session_stop: usize,
    /// DXGI output the current capture session is actually recording.
    /// (The stored config keeps the requested index - `u32::MAX` for
    /// auto - so a restart can re-resolve it; see `maybe_follow_monitor`.)
    monitor_idx: u32,
}

struct Shared {
    stop_event: usize,
    engine: Mutex<Option<Engine>>,
    started_unix: i64,
    /// Consecutive capture-ffmpeg deaths without a new segment in between;
    /// drives warning throttling for the restart loop.
    fail_streak: AtomicU32,
    /// Highest ring segment index seen by housekeeping; while frames flow
    /// it keeps rising (the file count saturates once the ring is full,
    /// so it cannot show liveness).
    last_max_index: AtomicU64,
    /// Unix time of the last segment growth (or session start); the
    /// starvation watchdog compares against it.
    last_growth_unix: AtomicI64,
    /// Starvation warning already shown for this no-frames episode.
    starve_warned: AtomicBool,
    last_starve_restart_unix: AtomicI64,
    /// Guards against overlapping session starts when the watcher and the
    /// watchdog both ask for a restart at the same time.
    starting: AtomicBool,
    /// Every audio capture thread of this process (base + per-app);
    /// see the audio track manager section.
    audio: Mutex<AudioManager>,
    /// Whether the base tracks (system mix + microphone) were started.
    audio_base_started: AtomicBool,
    /// Unix time of the last auto-monitor switch; throttles follow
    /// restarts when the foreground hops between monitors.
    last_monitor_switch_unix: AtomicI64,
    /// AV1 init segment per ring session: (first segment index, file name).
    /// The ring survives respawns (numbering continues), so clips can span
    /// sessions; pruned together with the segments referencing them.
    ring_inits: Mutex<Vec<(u64, String)>>,
    /// First segment index of every capture session this process has
    /// spawned (both ring formats). A finished session's final segment is
    /// excluded from clips (see `clipcap::drop_session_final_segments`).
    session_starts: Mutex<Vec<u64>>,
    /// Sealed wall-clock spans of closed ring segments, ascending by
    /// index. Housekeeping (and assembly, for segments closed since the
    /// last pass) records each segment's span from its file mtime, so
    /// assembly can cut every track's audio per selected segment and
    /// skip the wall-clock gaps a session restart leaves in the ring,
    /// instead of anchoring one window to the last segment (which
    /// shifted audio forward by every gap inside the clip).
    segment_timings: Mutex<Vec<clipcap::SegmentTiming>>,
    /// Delay before the next respawn after a capture-ffmpeg death; backs
    /// off when sessions die within seconds (exclusive-fullscreen loop).
    respawn_delay_ms: AtomicU64,
    /// Unix time the current capture session spawned.
    spawned_at_unix: AtomicI64,
    /// Codec family (AV1 vs H.264 — different ring containers) of the
    /// current ring; switching families clears the ring.
    codec_family_av1: Mutex<Option<bool>>,
    /// Job object handle (0 = unavailable) owning every capture ffmpeg
    /// this process spawns; see `create_capture_job`.
    capture_job: usize,
}

fn engine_log(message: &str) {
    crate::log::write("recorder", message);
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn start_engine(shared: Arc<Shared>) {
    if shared.starting.swap(true, Ordering::SeqCst) {
        return;
    }
    start_engine_inner(Arc::clone(&shared));
    shared.starting.store(false, Ordering::SeqCst);
}

fn start_engine_inner(shared: Arc<Shared>) {
    let mut config = {
        let guard = shared.engine.lock().unwrap();
        match &*guard {
            Some(engine) => engine.config.clone(),
            None => return,
        }
    };
    let existing_codec = shared
        .engine
        .lock()
        .unwrap()
        .as_ref()
        .map(|engine| engine.codec.clone())
        .unwrap_or_default();
    // Kept aside: an auto (MAX) request stays auto in the stored config,
    // so a later restart re-resolves against the then-foreground monitor
    // instead of freezing the first one for the whole session.
    let requested_monitor = config.monitor_idx;
    config.monitor_idx = resolve_monitor(&config);
    let mut resolved = config.clone();
    resolved.monitor_idx = config.monitor_idx;

    let (_fg_pid, fg_label) = foreground_label();
    // Audio tracks are owned by the process-lifetime manager (base
    // tracks + per-app tracks for whatever is actually sounding); the
    // capture session below no longer builds audio plans. The first
    // sync happens where the old per-session spawn loop was.

    // Encoder selection: reuse the codec that already proved itself in
    // this process (capture restarts), else the first candidate that
    // probe-encodes cleanly.
    let mut chosen: Option<String> = if existing_codec.is_empty() {
        None
    } else {
        Some(existing_codec)
    };
    if chosen.is_none() {
        for candidate in clipcap::encoder_candidates(&config.encoder, config.video_format == "av1")
        {
            if run_ffmpeg_probe(&config.ffmpeg_path, candidate) {
                chosen = Some(candidate.to_string());
                break;
            }
        }
    }
    let Some(codec) = chosen else {
        fail("No working video encoder found (tried NVENC/AMF/QSV/CPU).");
        post_action(Action::Shutdown);
        return;
    };
    if !clipcap::is_hardware_encoder(&codec) && config.encoder == "auto" {
        warn("No hardware encoder responded; falling back to CPU encoding (higher game load).");
    }

    let ring_dir = PathBuf::from(&config.ring_dir);
    if let Err(error) = std::fs::create_dir_all(&ring_dir) {
        fail(format!("ring dir: {error}"));
        post_action(Action::Shutdown);
        return;
    }
    // NOTE: the ring is deliberately NOT cleared here — it survives
    // respawns (numbering continues, assembly splices). A previous
    // process's leftovers are cleared once in run() before first start.

    // One stop event per capture session: teardown signals it so this
    // session's threads wind down without touching the next session.
    // SAFETY: a null handle is handled immediately below (fail + shutdown);
    // ownership passes to the engine record and the event is closed exactly
    // once, in teardown_session (or the ffmpeg-spawn failure path).
    let session_stop = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) } as usize;
    if session_stop == 0 {
        fail("could not create capture session event");
        post_action(Action::Shutdown);
        return;
    }

    // Audio first: the manager starts base tracks (system safety mix +
    // microphone) on first sync and per-app tracks for everything
    // currently sounding. Threads stamp their own wall-clock timeline
    // and never feed the video process, so an audio hiccup cannot
    // stall capture; later respawns leave them untouched.
    sync_audio_tracks(&shared);

    // The ring survives session restarts: segment numbering continues
    // where the previous session stopped, so buffered footage is kept
    // across respawns (retarget, watchdog, access-lost recovery) and
    // assembly splices over the restart. Only a codec-family switch
    // (AV1 <-> H.264 containers differ) clears it.
    let ring_path = Path::new(&resolved.ring_dir);
    let family_av1 = clipcap::is_av1_codec(&codec);
    {
        let mut family = shared.codec_family_av1.lock().unwrap();
        if family.is_some_and(|prev| prev != family_av1) {
            clear_ring(ring_path);
            shared.ring_inits.lock().unwrap().clear();
            shared.session_starts.lock().unwrap().clear();
            shared.segment_timings.lock().unwrap().clear();
        }
        *family = Some(family_av1);
    }
    let segment_start = clipcap::list_segment_files(ring_path)
        .last()
        .map(|(index, _)| *index + 1)
        .unwrap_or(0);
    {
        let mut starts = shared.session_starts.lock().unwrap();
        if !starts.contains(&segment_start) {
            starts.push(segment_start);
        }
    }
    if family_av1 {
        let name = format!("init-{segment_start}.mp4");
        let mut inits = shared.ring_inits.lock().unwrap();
        if !inits.iter().any(|(start, _)| *start == segment_start) {
            inits.push((segment_start, name));
        }
    }
    let args = clipcap::capture_args(&resolved, &codec, segment_start);
    engine_log(&format!(
        "ffmpeg capture: {} {}",
        config.ffmpeg_path,
        args.join(" ")
    ));
    let Some(mut child) = spawn_capture_ffmpeg(&shared, &config.ffmpeg_path, &args, session_stop)
    else {
        return;
    };
    shared.spawned_at_unix.store(unix_now(), Ordering::SeqCst);
    shared.respawn_delay_ms.store(3_000, Ordering::SeqCst);
    let ffmpeg_stdin = child.stdin.take();
    let ffmpeg_handle = {
        use std::os::windows::io::AsRawHandle;
        child.as_raw_handle() as usize
    };
    spawn_capture_watcher(Arc::clone(&shared), ffmpeg_handle, session_stop);

    let shared_house = Arc::clone(&shared);
    let house_session_stop = session_stop;
    let _housekeeping = std::thread::spawn(move || {
        // Housekeeping on a slow cadence: prune ring segments beyond the
        // configured window, report how much buffer is filled, and notice
        // when per-app audio should retarget to a newly focused game.
        // Waits on the session event, so idle cost is zero between passes
        // and the thread ends with its capture session.
        loop {
            // SAFETY: house_session_stop is the live session event; teardown
            // signals it (and closes it only after the session's ffmpeg is
            // reaped), which is how this thread is told to exit.
            let waited = unsafe {
                WaitForSingleObject(house_session_stop as *mut c_void, HOUSEKEEPING_INTERVAL_MS)
            };
            if waited == WAIT_OBJECT_0 {
                break;
            }
            let segments = clipcap::list_segment_files(&ring_dir);
            record_segment_timings(&shared_house, &segments);
            let keep = shared_house
                .engine
                .lock()
                .unwrap()
                .as_ref()
                .map_or(130, |e| {
                    e.config.effective_clip_seconds() as usize
                        * clipcap::SEGMENTS_PER_SECOND as usize
                        + 10
                });
            if segments.len() > keep {
                let remove_up_to = segments.len() - keep;
                for (_, file) in &segments[..remove_up_to] {
                    let _ = std::fs::remove_file(file);
                }
            }
            // PCM chunks live on the same wall-clock window. Keep a little
            // extra so a clip requested right after a long idle still finds
            // the audio for the oldest surviving segment.
            let audio_keep_us = shared_house
                .engine
                .lock()
                .unwrap()
                .as_ref()
                .map_or(70, |e| e.config.effective_clip_seconds() as i64 + 10)
                * 1_000_000;
            let pcm_cutoff = unix_micros_now() - audio_keep_us;
            for chunk in clipcap::list_pcm_chunks(&ring_dir) {
                if chunk.start_us < pcm_cutoff {
                    let _ = std::fs::remove_file(&chunk.path);
                }
            }
            // Prune init segments no surviving segment references: keep the
            // init covering the oldest surviving segment and all later ones.
            if !segments.is_empty() {
                let oldest =
                    segments[segments.len().saturating_sub(keep).min(segments.len() - 1)].0;
                let mut inits = shared_house.ring_inits.lock().unwrap();
                let cover = inits
                    .iter()
                    .map(|(start, _)| *start)
                    .filter(|start| *start <= oldest)
                    .max();
                if let Some(cover) = cover {
                    let mut kept = Vec::new();
                    for (start, name) in inits.drain(..) {
                        if start >= cover {
                            kept.push((start, name));
                        } else {
                            let _ = std::fs::remove_file(ring_dir.join(&name));
                        }
                    }
                    *inits = kept;
                }
                // Same lifetime rule for session starts: a start only
                // matters while its predecessor segment may survive.
                shared_house
                    .session_starts
                    .lock()
                    .unwrap()
                    .retain(|start| *start > oldest);
            }
            let max_index = segments.last().map(|(index, _)| *index).unwrap_or(0);
            let now = unix_now();
            if max_index
                > shared_house
                    .last_max_index
                    .swap(max_index, Ordering::SeqCst)
            {
                // New footage is flowing: death/starvation streaks are over.
                shared_house.last_growth_unix.store(now, Ordering::SeqCst);
                shared_house.fail_streak.store(0, Ordering::SeqCst);
                shared_house.starve_warned.store(false, Ordering::SeqCst);
            } else if shared_house.engine.lock().unwrap().is_some()
                && now - shared_house.last_growth_unix.load(Ordering::SeqCst) > 15
            {
                // ffmpeg is alive but producing no segments: Desktop
                // Duplication is starved (the classic cause is a game in
                // exclusive-fullscreen, which no user-mode API can capture,
                // or a secure desktop). Warn once per episode. Only
                // restart when the drought is long (45 s): the ring now
                // survives a restart (assembly splices over it), but an
                // in-session recovery keeps the timeline perfectly
                // continuous, and a brief occlusion (alt-tab to check
                // settings, a paused single-player game) usually resolves
                // on its own and the buffer survives intact; capture then
                // continues in the same session. A truly wedged
                // duplication recovers at the 45 s restart instead.
                let starved_for = now - shared_house.last_growth_unix.load(Ordering::SeqCst);
                if !shared_house.starve_warned.swap(true, Ordering::SeqCst) {
                    engine_log("capture starved: no new segments for 15 s");
                    warn("No frames are being captured right now (exclusive-fullscreen games and secure desktops block capture). Switch the game to borderless windowed; recording resumes by itself.");
                }
                if starved_for >= 45
                    && now - shared_house.last_starve_restart_unix.load(Ordering::SeqCst) >= 45
                {
                    shared_house
                        .last_starve_restart_unix
                        .store(now, Ordering::SeqCst);
                    engine_log("capture starved for 45 s: restarting session");
                    post_action(Action::RestartCapture);
                }
            }
            let buffered =
                (segments.len().saturating_sub(1) / clipcap::SEGMENTS_PER_SECOND as usize) as u32;
            emit(serde_json::json!({ "event": "buffering", "seconds": buffered }));
            sync_audio_tracks(&shared_house);
            maybe_follow_monitor(&shared_house);
        }
    });

    {
        let mut guard = shared.engine.lock().unwrap();
        if let Some(engine) = guard.as_mut() {
            engine.codec = codec.clone();
            engine.ffmpeg_stdin = ffmpeg_stdin;
            engine.ffmpeg_child = Some(child);
            engine.ffmpeg_handle = ffmpeg_handle;
            engine.first_segment_at = Some(SystemTime::now());
            let mut stored = resolved.clone();
            stored.monitor_idx = requested_monitor;
            engine.config = stored;
            engine.monitor_idx = resolved.monitor_idx;
            engine.label_at_start = if fg_label.is_empty() {
                "Desktop".into()
            } else {
                fg_label
            };
            engine.session_stop = session_stop;
        }
    }
    shared.last_max_index.store(0, Ordering::SeqCst);
    shared.last_growth_unix.store(unix_now(), Ordering::SeqCst);
    emit(serde_json::json!({
        "event": "ready",
        "encoder": codec,
        "monitor": resolved.monitor_idx,
    }));
}

/// Empties the ring: segment files, AV1 HLS extras (init segments and the
/// muxer playlist), the raw PCM chunks and temporary rendered tracks.
fn clear_ring(dir: &Path) {
    for (_, file) in clipcap::list_segment_files(dir) {
        let _ = std::fs::remove_file(file);
    }
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let temporary = (name.starts_with("init") && name.ends_with(".mp4"))
                || (name.starts_with("pcm-") && name.ends_with(".raw"))
                || (name.starts_with("track-") && name.ends_with(".raw"));
            if temporary {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    let _ = std::fs::remove_file(dir.join("ring.m3u8"));
}

fn register_current_hotkey(hwnd: *mut c_void, shared: &Shared) {
    // SAFETY: hwnd is the recorder's message-only window; unregistering
    // before registering keeps exactly one HOTKEY_ID registration.
    unsafe { UnregisterHotKey(hwnd, HOTKEY_ID) };
    let binding = shared
        .engine
        .lock()
        .unwrap()
        .as_ref()
        .map(|engine| engine.config.hotkey.clone())
        .unwrap_or_else(|| "ctrl+alt+f9".into());
    match crate::keybinds::Binding::decode(&binding).and_then(crate::keybinds::vk_for_binding) {
        Some((modifiers, vk)) => {
            if unsafe { RegisterHotKey(hwnd, HOTKEY_ID, modifiers, vk) } == 0 {
                warn(format!(
                    "hotkey {binding} is already in use by another app; recording continues"
                ));
            }
        }
        None => warn(format!(
            "hotkey {binding} cannot be registered; recording continues"
        )),
    }
}

// SAFETY: plain OS callback — hwnd/msg/wparam/lparam come from the
// window manager; anything not handled forwards to DefWindowProcW below.
extern "system" fn window_proc(hwnd: *mut c_void, msg: u32, wparam: usize, lparam: isize) -> isize {
    match msg {
        WM_HOTKEY if wparam as i32 == HOTKEY_ID => {
            post_action(Action::Clip);
            0
        }
        WM_WAKE => {
            // Drain queued actions. The sender side lives in statics because
            // the window procedure is a plain C callback.
            if let Some(tx) = ACTION_TX.get() {
                // Actions are consumed by the pump below via a thread-local
                // take; here we only need the wakeup, handled in run loop
                // through the message itself.
                let _ = tx;
            }
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn stop_engine(shared: &Shared) {
    // SAFETY: the stop event is created once in run() and never closed
    // during the process lifetime; signalling it is idempotent.
    unsafe {
        if SetEvent(shared.stop_event as *mut c_void) == 0 {
            warn("recorder stop event signal failed");
        }
    }
    teardown_session(shared);
    stop_all_audio_tracks(shared);
    let ring_dir = {
        let mut guard = shared.engine.lock().unwrap();
        let ring = guard
            .as_ref()
            .map(|engine| PathBuf::from(&engine.config.ring_dir));
        *guard = None;
        ring
    };
    // Clear ring segments so a disabled recorder leaves nothing behind.
    if let Some(ring_dir) = ring_dir {
        clear_ring(&ring_dir);
    }
    // Segment numbering restarts at 0 on the next start; stale inits or
    // session starts would mislabel the new ring's segments.
    shared.ring_inits.lock().unwrap().clear();
    shared.session_starts.lock().unwrap().clear();
    shared.segment_timings.lock().unwrap().clear();
}

pub fn run(config_path: &Path) -> i32 {
    let started_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let config_text = match std::fs::read_to_string(config_path) {
        Ok(text) => text,
        Err(error) => {
            fail(format!("recorder config: {error}"));
            return 2;
        }
    };
    let config: RecorderConfig = match serde_json::from_str(&config_text) {
        Ok(config) => config,
        Err(error) => {
            fail(format!("recorder config parse: {error}"));
            return 2;
        }
    };

    // SAFETY: _com holds the MTA apartment for this (pump) thread for
    // the rest of run(); CoUninitialize runs exactly once, when it returns.
    let _com = ComApartment::init("recorder");
    // SAFETY: a null handle is checked immediately below; the event lives
    // in Shared for the whole process and is signalled at shutdown.
    let stop_event = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
    if stop_event.is_null() {
        fail("could not create stop event");
        return 2;
    }
    let stop_event = stop_event as usize;

    let (tx, rx) = mpsc::channel::<Action>();
    let _ = ACTION_TX.set(tx);
    let shared = Arc::new(Shared {
        stop_event,
        engine: Mutex::new(Some(Engine {
            config: config.clone(),
            codec: String::new(),
            label_at_start: String::new(),
            ffmpeg_stdin: None,
            ffmpeg_child: None,
            ffmpeg_handle: 0,
            first_segment_at: None,
            session_stop: 0,
            monitor_idx: 0,
        })),
        audio: Mutex::new(AudioManager::default()),
        audio_base_started: AtomicBool::new(false),
        started_unix,
        fail_streak: AtomicU32::new(0),
        last_max_index: AtomicU64::new(0),
        last_growth_unix: AtomicI64::new(0),
        starve_warned: AtomicBool::new(false),
        last_starve_restart_unix: AtomicI64::new(0),
        starting: AtomicBool::new(false),
        last_monitor_switch_unix: AtomicI64::new(0),
        ring_inits: Mutex::new(Vec::new()),
        session_starts: Mutex::new(Vec::new()),
        segment_timings: Mutex::new(Vec::new()),
        respawn_delay_ms: AtomicU64::new(3_000),
        spawned_at_unix: AtomicI64::new(0),
        codec_family_av1: Mutex::new(None),
        capture_job: create_capture_job(),
    });

    // Hidden message-only window for the hotkey and IPC wakeups.
    // SAFETY: class/window name buffers from wide() are NUL-terminated and
    // live for both calls; a null module name means this EXE's own handle.
    let hwnd = unsafe {
        let instance = GetModuleHandleW(std::ptr::null());
        let class_name = wide("CutGutRecorderWindow");
        let class = WndClassW {
            style: 0,
            proc: Some(window_proc),
            cls_extra: 0,
            wnd_extra: 0,
            instance,
            icon: std::ptr::null_mut(),
            cursor: std::ptr::null_mut(),
            background: std::ptr::null_mut(),
            menu_name: std::ptr::null(),
            class_name: class_name.as_ptr(),
        };
        RegisterClassW(&class);
        let window_name = wide("CutGut Recorder");
        CreateWindowExW(
            0,
            class_name.as_ptr(),
            window_name.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            std::ptr::null_mut(),
            instance,
            std::ptr::null(),
        )
    };
    if hwnd.is_null() {
        fail("could not create the recorder window");
        return 2;
    }
    WINDOW_HANDLE.store(hwnd as usize, Ordering::SeqCst);
    register_current_hotkey(hwnd, &shared);

    // Stdin IPC: blocks on read_line; EOF (GUI gone) shuts the recorder down.
    std::thread::spawn(|| {
        use std::io::BufRead;
        let stdin = std::io::stdin();
        for line in stdin.lock().lines() {
            let Ok(line) = line else { break };
            let Ok(value) = serde_json::from_str::<serde_json::Value>(&line) else {
                continue;
            };
            match value.get("cmd").and_then(|v| v.as_str()) {
                Some("clip") => post_action(Action::Clip),
                Some("status") => post_action(Action::Status),
                Some("set_hotkey") => post_action(Action::SetHotkey(
                    value
                        .get("binding")
                        .and_then(|v| v.as_str())
                        .unwrap_or_default()
                        .to_string(),
                )),
                Some("shutdown") => post_action(Action::Shutdown),
                _ => {}
            }
        }
        post_action(Action::Shutdown);
    });

    // A previous recorder process may have crashed mid-session; its ring
    // belongs to a dead timeline (unknown init segments), so clear it
    // once here. Later respawns within this process preserve the ring.
    // Its capture ffmpeg may also have survived as an orphan holding
    // duplication sessions — sweep those first so they stop writing
    // into the ring being cleared.
    sweep_orphan_captures(Path::new(&config.ring_dir));
    clear_ring(Path::new(&config.ring_dir));

    // Capture bring-up on its own thread so the window pump stays responsive.
    let shared_start = Arc::clone(&shared);
    std::thread::spawn(move || start_engine(shared_start));

    // Message pump: sleeps in GetMessage until a hotkey, IPC wakeup or quit.
    let mut quit = false;
    while !quit {
        let mut msg = Msg {
            hwnd: std::ptr::null_mut(),
            message: 0,
            wparam: 0,
            lparam: 0,
            time: 0,
            pt_x: 0,
            pt_y: 0,
        };
        // SAFETY: msg is re-zeroed every iteration; got <= 0 (error or quit)
        // breaks out before the message is translated/dispatched.
        let got = unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) };
        if got <= 0 {
            break;
        }
        // SAFETY: &msg is valid for both calls; the message was just
        // returned by GetMessageW above.
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        if msg.message == WM_WAKE {
            while let Ok(action) = rx.try_recv() {
                match action {
                    Action::Clip => {
                        let shared_clip = Arc::clone(&shared);
                        std::thread::spawn(move || assemble_clip(shared_clip));
                    }
                    Action::Status => {
                        let (ready, seconds) = {
                            let guard = shared.engine.lock().unwrap();
                            match &*guard {
                                Some(engine) => (
                                    !engine.codec.is_empty(),
                                    engine
                                        .first_segment_at
                                        .map(|at| {
                                            at.elapsed().map(|d| d.as_secs()).unwrap_or(0) as u32
                                        })
                                        .unwrap_or(0),
                                ),
                                None => (false, 0),
                            }
                        };
                        emit(serde_json::json!({
                            "event": "status",
                            "ready": ready,
                            "seconds": seconds,
                        }));
                    }
                    Action::SetHotkey(binding) => {
                        {
                            let mut guard = shared.engine.lock().unwrap();
                            if let Some(engine) = guard.as_mut() {
                                engine.config.hotkey = binding;
                            }
                        }
                        register_current_hotkey(hwnd, &shared);
                    }
                    Action::RestartCapture => {
                        if shared.engine.lock().unwrap().is_some() {
                            teardown_session(&shared);
                            engine_log("capture restarting");
                            let shared_retry = Arc::clone(&shared);
                            let retry_stop = shared.stop_event;
                            let delay_ms = shared.respawn_delay_ms.load(Ordering::SeqCst) as u32;
                            std::thread::spawn(move || {
                                let stopped = unsafe {
                                    WaitForSingleObject(retry_stop as *mut c_void, delay_ms)
                                } == WAIT_OBJECT_0;
                                if !stopped {
                                    start_engine(shared_retry);
                                }
                            });
                        }
                    }
                    Action::Shutdown => {
                        stop_engine(&shared);
                        quit = true;
                        unsafe { PostQuitMessage(0) };
                        break;
                    }
                }
            }
        }
    }
    if shared.capture_job != 0 {
        // Closing the job terminates any capture ffmpeg still assigned
        // (graceful teardown already reaped it in the normal path).
        unsafe {
            let _ = CloseHandle(HANDLE(shared.capture_job as *mut c_void));
        };
    }
    0
}

// Keep the receiver type referenced for the pump's channel documentation.
#[allow(dead_code)]
fn _receiver_marker(_rx: Receiver<Action>) {}

#[cfg(test)]
mod tests {
    use super::{HOUSEKEEPING_INTERVAL_MS, MONITOR_SWITCH_THROTTLE_SECS};

    #[test]
    fn housekeeping_cadence_stays_cheap() {
        // Perf contract: the housekeeping thread blocks between passes
        // (no polling) and wakes only a few times a minute, so its
        // steady-state cost is a handful of Win32 queries — it does no
        // per-frame work and cannot eat game FPS. Pin the cadence and
        // the switch throttle so a future edit cannot silently turn
        // this into a hot loop.
        assert_eq!(HOUSEKEEPING_INTERVAL_MS, 5_000);
        assert_eq!(MONITOR_SWITCH_THROTTLE_SECS, 15);
    }
}
