//! Recorder process (`CutGut.exe --recorder <config.json>`).
//!
//! A hidden-window process that owns the whole capture session:
//!
//! * video comes from FFmpeg's `ddagrab` (DXGI Desktop Duplication — an OS
//!   API, no injection into any game) encoded by a hardware encoder and
//!   streamed to a pipe, where a reader thread seals it into half-second
//!   bundles in an in-RAM replay buffer — recording never touches the disk;
//! * audio comes from WASAPI threads owned here, managed for the whole
//!   process lifetime — the microphone, the system safety mix (output
//!   loopback), and per-application process-loopback tracks for every
//!   app that is actually sounding (live session scan), Discord, and
//!   the always/never lists — each accumulating one-second s16le PCM
//!   blocks in RAM, stamped with their wall-clock start time;
//! * the global hotkey (`RegisterHotKey`, no keyboard hook) and stdin IPC
//!   commands arrive on a message-only window and simply trigger the clip
//!   assembly: the picked RAM bundles/blocks are materialised into temp
//!   files only for the final mux (video stream-copied, audio rendered
//!   into AAC tracks) and deleted right after.
//!
//! Everything else waits on OS events (window messages, WASAPI event handles,
//! pipe/process handles). The default path has no polling loops; only the
//! opt-in monitor-follow debounce uses a light 250 ms wait, while buffer
//! housekeeping wakes a few times a minute to prune expired RAM blocks.
//!
//! Anticheat stance: official user-mode APIs only, no DLL injection, no
//! hooks, no driver, no process-memory access, no elevation. Process
//! metadata (foreground PID, Discord PID) is read through ordinary
//! limited-information queries; system processes are never touched.
//! This module is deliberately not tested against Vanguard-protected games —
//! the compatibility question goes to Riot Support as a document (see
//! `docs/RIOT_SUPPORT_MESSAGE.md`).

#![allow(dead_code)]

use std::collections::VecDeque;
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
mod dxgi_capture;
mod dxgi_hw;
mod native_thread;
mod video_capture;
pub(crate) use video_capture::dxgi_output_device_names;

use assembly::assemble_clip;
pub use audio_capture::{
    list_audio_session_apps, list_capture_devices, AudioSessionApp, CaptureDevice,
};
use audio_capture::{stop_all_audio_tracks, sync_audio_tracks, AudioManager};
use video_capture::{
    create_capture_job, dxgi_output_resolution, foreground_game_monitor, foreground_is_desktop,
    foreground_label, prune_to_byte_cap, resolve_monitor, run_ffmpeg_probe, spawn_capture_ffmpeg,
    spawn_capture_reader, spawn_capture_watcher, spawn_idle_detector, spawn_monitor_follow,
    sweep_orphan_captures, teardown_session, CaptureStderrState, MonitorFollowState,
    ProcessEntry32W, VideoBundle, RAM_BUFFER_MAX_BYTES,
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
/// Minimum time between auto-monitor capture switches for non-game
/// follow (the game-aware path has its own short debounce and bypasses
/// this throttle when a game takes the foreground).
const MONITOR_SWITCH_THROTTLE_US: i64 = 15_000_000;
/// A foreground window must remain on the same different monitor for
/// this long before an opted-in non-game follow switch is allowed.
const MONITOR_FOLLOW_DEBOUNCE_US: i64 = 3_000_000;
/// A game window only needs a short debounce before capture switches to
/// its monitor: 400 ms (checked by the 250 ms monitor poll, so the
/// effective switch lands within ~0.5 s).
const GAME_MONITOR_DEBOUNCE_US: i64 = 400_000;
/// A clicked/focused non-game window on another monitor becomes a
/// temporary capture target in native DXGI mode after this long; the
/// game lock stays untouched so returning to the game switches back in
/// 400 ms. Never applied in the legacy `ddagrab` path.
const TEMP_MONITOR_DEBOUNCE_US: i64 = 2_000_000;
/// The opt-in follow path polls lightly so the debounce is real time,
/// rather than being quantized by the 5 s housekeeping pass. Auto mode
/// now always runs this light poll for game-aware monitor locking.
const MONITOR_FOLLOW_POLL_MS: u32 = 250;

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
    /// Smart Idle Pause: the detector saw 15 s without activity (or a
    /// locked session). Stop the capture process only — the engine
    /// record and the whole RAM buffer stay; the next activity wakes
    /// capture via `RestartCapture`.
    PauseCapture,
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
    fn ResetEvent(handle: *mut c_void) -> i32;
    fn SetEvent(handle: *mut c_void) -> i32;
    fn CreateNamedPipeW(
        name: *const u16,
        open_mode: u32,
        pipe_mode: u32,
        max_instances: u32,
        out_buffer_size: u32,
        in_buffer_size: u32,
        default_timeout: u32,
        security_attrs: *const c_void,
    ) -> *mut c_void;
    fn ConnectNamedPipe(handle: *mut c_void, overlapped: *mut c_void) -> i32;
    fn DisconnectNamedPipe(handle: *mut c_void) -> i32;
    fn WriteFile(
        handle: *mut c_void,
        buffer: *const c_void,
        len: u32,
        written: *mut u32,
        overlapped: *mut c_void,
    ) -> i32;
    fn GetOverlappedResult(
        handle: *mut c_void,
        overlapped: *const c_void,
        transferred: *mut u32,
        wait: i32,
    ) -> i32;
    fn CancelIoEx(handle: *mut c_void, overlapped: *const c_void) -> i32;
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
    fn NtSetInformationProcess(
        handle: *mut c_void,
        class: u32,
        info: *const c_void,
        len: u32,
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
    fn GetWindowRect(hwnd: *mut c_void, rect: *mut WindowRect) -> i32;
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
#[derive(Clone, Copy, Debug, Default)]
struct WindowRect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ForegroundSample {
    pub at_us: i64,
    pub pid: u32,
    pub label: String,
}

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
    /// Experimental native DXGI Desktop Duplication feeder thread; it
    /// owns FFmpeg's stdin when the `dxgi` capture backend is active.
    native_capture: Option<native_thread::NativeCaptureThread>,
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
    /// Unix time (microseconds) of the last auto-monitor switch; throttles
    /// follow restarts when the foreground hops between monitors.
    last_monitor_switch_us: AtomicI64,
    /// Candidate monitor and its uninterrupted foreground start time for
    /// the opt-in 3 s follow debounce.
    monitor_follow: Mutex<MonitorFollowState>,
    /// AV1 init segment per ring session: (first bundle index, file
    /// name). The buffer survives respawns (numbering continues), so
    /// clips can span sessions; pruned together with the bundles
    /// referencing them. Only the names live here — the header bytes
    /// travel inside the bundles themselves.
    ring_inits: Mutex<Vec<(u64, String)>>,
    /// First bundle index of every capture session this process has
    /// spawned (both formats). Only the starts of sessions that ended
    /// in error appear in `failed_session_starts`; assembly excludes
    /// a failed session's final bundle (see
    /// `clipcap::drop_failed_session_final_indices`) while cleanly
    /// ended sessions keep theirs.
    session_starts: Mutex<Vec<u64>>,
    /// First bundle indices of capture sessions whose ffmpeg died
    /// unexpectedly (access lost / unexpected exit), recorded by the
    /// death watcher before it posts the restart. Their final sealed
    /// bundle can hold a truncated tail and is excluded from clips;
    /// the reader also refuses to seal its unsealed tail.
    failed_session_starts: Mutex<Vec<u64>>,
    /// Coded resolution target of the current replay buffer: the
    /// first capturing session's monitor size. Later sessions on a
    /// differently sized monitor scale to it, so the buffer never
    /// splices two coded sizes together. Reset when the ring is
    /// cleared (codec-family switch or recorder stop).
    buffer_target_resolution: Mutex<Option<(u32, u32)>>,
    /// Sealed wall-clock spans of closed ring bundles, ascending by
    /// index. The reader thread seals each bundle's span the moment it
    /// completes on the capture pipe, so assembly can cut every track's
    /// audio per selected bundle and skip the wall-clock gaps a
    /// session restart leaves in the buffer, instead of anchoring one
    /// window to the last bundle (which shifted audio forward by every
    /// gap inside the clip).
    segment_timings: Mutex<Vec<clipcap::SegmentTiming>>,
    /// Foreground observations used to label a clip by its longest-lived
    /// application rather than by whichever window happens to be active at
    /// assembly time. Samples are change points, not per-frame work.
    foreground_samples: Mutex<Vec<ForegroundSample>>,
    /// In-RAM replay buffer of sealed video bundles, ascending by
    /// index (front = oldest). The reader thread appends and prunes;
    /// assembly snapshots the `Arc` payloads it needs. Nothing here
    /// ever touches the disk while recording.
    video_bundles: Mutex<VecDeque<VideoBundle>>,
    /// Next ring index to assign (monotonic across session respawns,
    /// like the old segment file numbering; reset only on a
    /// codec-family switch or engine stop).
    next_video_index: AtomicU64,
    /// Delay before the next respawn after a capture-ffmpeg death; backs
    /// off when sessions die within seconds (exclusive-fullscreen loop).
    respawn_delay_ms: AtomicU64,
    /// Unix time the current capture session spawned.
    spawned_at_unix: AtomicI64,
    /// Codec family (AV1 vs H.264 — different ring containers) of the
    /// current ring; switching families clears the ring.
    codec_family_av1: Mutex<Option<bool>>,
    /// Bounded stderr tail and EOF state for the current capture process.
    /// The reader thread updates it while also appending raw stderr to the
    /// rotating log; the watcher uses it when reporting an unexpected exit.
    capture_stderr: Arc<Mutex<CaptureStderrState>>,
    /// Job object handle (0 = unavailable) owning every capture ffmpeg
    /// this process spawns; see `create_capture_job`.
    capture_job: usize,
}

fn engine_log(message: &str) {
    crate::log::write("recorder", message);
}

/// Names of CutGut's own windows/processes. They are never a clip label
/// candidate (pressing the hotkey by focusing the editor must not name
/// the clip `cutgut-gui` / `cutgut_game`) and never count as a game for
/// monitor locking.
fn is_own_app_label(label: &str) -> bool {
    let lower = label.trim().to_ascii_lowercase();
    let key = lower.strip_suffix(".exe").unwrap_or(&lower).trim();
    matches!(key, "cutgut-gui" | "cutgut_gui" | "cutgut_game" | "cutgut")
}

/// Records a foreground change point for clip labeling. CutGut's own window
/// and empty process names are ignored: returning to the editor must not
/// replace the application that was actually being recorded. Only changes
/// are stored; the last observation remains valid until the next one.
fn record_foreground_sample(shared: &Shared, at_us: i64, keep_us: i64) {
    let (pid, label) = foreground_label();
    if pid == std::process::id() || label.trim().is_empty() || is_own_app_label(&label) {
        return;
    }
    let mut samples = shared.foreground_samples.lock().unwrap();
    if samples
        .last()
        .is_some_and(|last| last.pid == pid && last.label == label)
    {
        return;
    }
    samples.push(ForegroundSample { at_us, pid, label });
    samples.sort_by_key(|sample| sample.at_us);

    // Keep one sample before the retention boundary so an interval that
    // starts before the oldest retained sample still has a label.
    let cutoff = at_us.saturating_sub(keep_us.max(0));
    let first_retained = samples
        .iter()
        .position(|sample| sample.at_us >= cutoff)
        .unwrap_or(samples.len());
    let keep_from = first_retained.saturating_sub(1);
    if keep_from > 0 {
        samples.drain(..keep_from);
    }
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
    let (mut config, existing_codec, previous_monitor, has_previous_session) = {
        let guard = shared.engine.lock().unwrap();
        match &*guard {
            Some(engine) => (
                engine.config.clone(),
                engine.codec.clone(),
                engine.monitor_idx,
                engine.first_segment_at.is_some() || !engine.codec.is_empty(),
            ),
            None => return,
        }
    };
    // Keep the requested auto sentinel in the stored config. In auto mode
    // the game-aware lock decides the target: an explicit game lock wins,
    // otherwise a game currently in the foreground wins (even before the
    // monitor thread ran, e.g. after a gated games-only release), then the
    // previous session's monitor when follow is off, or the foreground
    // monitor when follow is on. This keeps Alt-Tabs to a browser on the
    // other monitor from moving capture, while a game launch does.
    let requested_monitor = config.monitor_idx;
    if requested_monitor == u32::MAX {
        let locked_game_monitor = shared.monitor_follow.lock().unwrap().locked_game_monitor();
        let game_monitor = locked_game_monitor.or_else(foreground_game_monitor);
        if has_previous_session && !config.monitor_follow_focus {
            config.monitor_idx = game_monitor.unwrap_or(previous_monitor);
        } else if let Some(monitor) = game_monitor {
            config.monitor_idx = monitor;
        } else {
            config.monitor_idx = resolve_monitor(&config);
        }
    } else {
        config.monitor_idx = resolve_monitor(&config);
    }
    shared.monitor_follow.lock().unwrap().clear();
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

    // The RAM buffer survives session restarts: bundle numbering
    // continues where the previous session stopped, so buffered
    // footage is kept across respawns (retarget, watchdog,
    // access-lost recovery) and assembly splices over the restart.
    // Only a codec-family switch (AV1 <-> H.264 containers differ)
    // clears it.
    let ring_path = Path::new(&resolved.ring_dir);
    let family_av1 = clipcap::is_av1_codec(&codec);
    {
        let mut family = shared.codec_family_av1.lock().unwrap();
        if family.is_some_and(|prev| prev != family_av1) {
            clear_ring(ring_path);
            shared.ring_inits.lock().unwrap().clear();
            shared.session_starts.lock().unwrap().clear();
            shared.failed_session_starts.lock().unwrap().clear();
            *shared.buffer_target_resolution.lock().unwrap() = None;
            shared.segment_timings.lock().unwrap().clear();
            shared.foreground_samples.lock().unwrap().clear();
            shared.video_bundles.lock().unwrap().clear();
            shared.next_video_index.store(0, Ordering::SeqCst);
        }
        *family = Some(family_av1);
    }
    // Numbering continues where the previous session stopped (the
    // in-RAM counter), so this session's bundles splice onto the
    // buffered footage instead of restarting at zero.
    let segment_start = shared.next_video_index.load(Ordering::SeqCst);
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
    // Games-only mode: while the bare desktop (or no window) is in the
    // foreground the capture session does not start at all — no
    // ddagrab, no encoder. The engine record and housekeeping thread
    // still come up (below), and housekeeping posts a restart the
    // moment a game/app window takes the foreground.
    let gated = resolved.only_in_games && foreground_is_desktop();
    // Buffer resolution anchor: the first capturing session's monitor
    // size becomes the target every later session codes at (scaled
    // when its monitor differs), so a follow-monitor switch mid-clip
    // never splices a second coded size into the buffer. A gated
    // start does not anchor — the first real capture does.
    let native_resolution = dxgi_output_resolution(resolved.monitor_idx);
    let scale_to = {
        let mut slot = shared.buffer_target_resolution.lock().unwrap();
        let plan = clipcap::capture_resolution_plan(native_resolution, *slot);
        if !gated {
            *slot = plan.target;
        }
        plan.scale_to
    };
    let (coded_width, coded_height) = match scale_to.or(native_resolution) {
        Some((width, height)) => (width, height),
        None => (0, 0),
    };
    if let Some((width, height)) = scale_to {
        engine_log(&format!(
            "capture scaling: monitor {native_resolution:?} -> buffer target {width}x{height}"
        ));
    }
    let mut args = clipcap::capture_args_scaled(&resolved, &codec, scale_to);
    let mut native_capture: Option<native_thread::NativeCapture> = None;
    if !gated {
        match dxgi_capture::capture_backend_from_config(&config.capture_backend) {
            dxgi_capture::CaptureBackend::Ddagrabb => {
                engine_log("capture backend: ddagrab (ffmpeg fallback)");
            }
            dxgi_capture::CaptureBackend::DxgiHw => {
                if !matches!(codec.as_str(), "h264_nvenc" | "av1_nvenc") {
                    warn(format!(
                        "dxgi_hw supports only h264_nvenc or av1_nvenc (resolved {codec}); falling back to ddagrab"
                    ));
                } else {
                    match dxgi_hw::DxgiHwCapture::new(
                        resolved.monitor_idx,
                        coded_width,
                        coded_height,
                        resolved.effective_fps(),
                        resolved.effective_bitrate_mbps(),
                        &codec,
                    ) {
                        Ok(capture) => {
                            engine_log(&format!(
                                "capture backend: dxgi_hw (D3D11→NV12→{codec}→NUT; output_idx={})",
                                resolved.monitor_idx
                            ));
                            args = clipcap::capture_args_nut_remux(&resolved, &codec);
                            native_capture = Some(native_thread::NativeCapture::Hardware(capture));
                        }
                        Err(error) => {
                            warn(format!(
                                "native dxgi_hw capture unavailable ({error}); falling back to ddagrab"
                            ));
                        }
                    }
                }
            }
            dxgi_capture::CaptureBackend::Dxgi => {
                match dxgi_capture::DxgiCapture::new(resolved.monitor_idx, resolved.effective_fps())
                {
                    Ok(capture) => {
                        engine_log(&format!(
                            "capture backend: native DXGI Desktop Duplication (output_idx={}, pixel_format={})",
                            resolved.monitor_idx,
                            capture.pixel_format()
                        ));
                        args = clipcap::capture_args_rawvideo_scaled(
                            &resolved,
                            &codec,
                            capture.width(),
                            capture.height(),
                            scale_to,
                            capture.pixel_format(),
                        );
                        native_capture = Some(native_thread::NativeCapture::Readback(capture));
                    }
                    Err(error) => {
                        warn(format!(
                            "native DXGI capture unavailable ({error}); falling back to ddagrab"
                        ));
                    }
                }
            }
        }
    }
    engine_log(&format!(
        "ffmpeg capture: {} {}",
        config.ffmpeg_path,
        args.join(" ")
    ));
    let mut native_thread: Option<native_thread::NativeCaptureThread> = None;
    let (ffmpeg_child, ffmpeg_stdin, ffmpeg_handle) = if gated {
        engine_log("only in games: desktop in foreground, capture session waiting");
        (None, None, 0)
    } else {
        let Some(mut child) =
            spawn_capture_ffmpeg(&shared, &config.ffmpeg_path, &args, session_stop)
        else {
            return;
        };
        shared.spawned_at_unix.store(unix_now(), Ordering::SeqCst);
        shared.respawn_delay_ms.store(3_000, Ordering::SeqCst);
        let ffmpeg_stdin = if let Some(capture) = native_capture.take() {
            match child.stdin.take() {
                Some(stdin) => match native_thread::NativeCaptureThread::start(
                    capture,
                    stdin,
                    resolved.effective_fps(),
                ) {
                    Ok(thread) => {
                        native_thread = Some(thread);
                        None
                    }
                    Err(error) => {
                        warn(format!(
                            "native DXGI capture thread failed to start ({error}); \
                             next session falls back to ddagrab"
                        ));
                        None
                    }
                },
                None => {
                    warn("native DXGI capture: capture ffmpeg stdin unavailable");
                    None
                }
            }
        } else {
            child.stdin.take()
        };
        let ffmpeg_handle = {
            use std::os::windows::io::AsRawHandle;
            child.as_raw_handle() as usize
        };
        if let Some(stdout) = child.stdout.take() {
            spawn_capture_reader(
                Arc::clone(&shared),
                stdout,
                family_av1,
                (resolved.effective_clip_seconds() as i64 + 5) * 1_000_000,
                session_stop,
                segment_start,
                coded_width,
                coded_height,
            );
        }
        spawn_capture_watcher(
            Arc::clone(&shared),
            ffmpeg_handle,
            session_stop,
            segment_start,
        );
        (Some(child), ffmpeg_stdin, ffmpeg_handle)
    };

    let shared_house = Arc::clone(&shared);
    let house_session_stop = session_stop;
    let _housekeeping = std::thread::spawn(move || {
        // Housekeeping on a slow cadence: prune RAM bundles/blocks
        // beyond the configured window, report how much buffer is
        // filled, and notice when per-app audio should retarget to a
        // newly focused game (or a gated games-only session should
        // finally start capturing).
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
            let clip_seconds = shared_house
                .engine
                .lock()
                .unwrap()
                .as_ref()
                .map_or(60, |e| e.config.effective_clip_seconds());
            // Prune sealed video bundles older than the keep window
            // (clip length + 5 s grace, so a clip requested right after
            // a long idle still finds its oldest footage). The reader
            // thread prunes on every seal too; this pass also covers a
            // dead session whose reader is gone.
            let now_us = unix_micros_now();
            let video_cutoff = now_us - (clip_seconds as i64 + 5) * 1_000_000;
            let oldest_index = {
                let mut bundles = shared_house.video_bundles.lock().unwrap();
                while bundles
                    .front()
                    .is_some_and(|front| front.end_us < video_cutoff)
                {
                    bundles.pop_front();
                }
                // Hard byte ceiling on top of the time window.
                prune_to_byte_cap(&mut bundles, RAM_BUFFER_MAX_BYTES);
                bundles.front().map(|front| front.index)
            };
            // Audio blocks live on the same wall-clock window. Live
            // writers prune on seal; retired tracks only get pruned here.
            let audio_cutoff = now_us - (clip_seconds as i64 + 5) * 1_000_000;
            shared_house
                .audio
                .lock()
                .unwrap()
                .prune_blocks(audio_cutoff);
            // Prune session bookkeeping no surviving bundle references.
            if let Some(oldest) = oldest_index {
                shared_house
                    .segment_timings
                    .lock()
                    .unwrap()
                    .retain(|timing| timing.index >= oldest);
                // A session start only matters while its predecessor
                // bundle may survive.
                shared_house
                    .session_starts
                    .lock()
                    .unwrap()
                    .retain(|start| *start > oldest);
                // A failed marker matters while its session's final
                // bundle may still survive: that is, while the marker
                // start is >= oldest, or its successor session starts
                // after oldest (the final bundle sits right before
                // that successor). Starts were just pruned to >
                // oldest, so any successor still listed qualifies.
                let starts_snapshot = shared_house.session_starts.lock().unwrap().clone();
                shared_house
                    .failed_session_starts
                    .lock()
                    .unwrap()
                    .retain(|start| {
                        *start >= oldest || starts_snapshot.iter().any(|next| *next > *start)
                    });
                // Keep the init covering the oldest surviving bundle and
                // all later ones (the header bytes live in the bundles;
                // these names only label playlist groups at mux time).
                let mut inits = shared_house.ring_inits.lock().unwrap();
                let cover = inits
                    .iter()
                    .map(|(start, _)| *start)
                    .filter(|start| *start <= oldest)
                    .max();
                if let Some(cover) = cover {
                    inits.retain(|(start, _)| *start >= cover);
                }
            } else {
                shared_house.segment_timings.lock().unwrap().clear();
                shared_house.session_starts.lock().unwrap().clear();
                shared_house.failed_session_starts.lock().unwrap().clear();
            }
            // A gated games-only session (no child yet) is waiting, not
            // starving: the watchdog below must not warn/restart it.
            let gated_now = {
                let guard = shared_house.engine.lock().unwrap();
                matches!(&*guard, Some(engine) if engine.ffmpeg_child.is_none() && engine.config.only_in_games)
            };
            let max_index = shared_house.next_video_index.load(Ordering::SeqCst);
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
            } else if !gated_now
                && shared_house.engine.lock().unwrap().is_some()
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
            // Games-only gate release: post one restart as soon as a
            // game/app window holds the foreground. Teardown signals
            // this thread's session event, so it cannot post twice.
            if gated_now && !foreground_is_desktop() {
                engine_log("only in games: foreground is a game/app, starting capture");
                post_action(Action::RestartCapture);
            }
            let buffered = (shared_house.video_bundles.lock().unwrap().len()
                / clipcap::SEGMENTS_PER_SECOND as usize) as u32;
            emit(serde_json::json!({ "event": "buffering", "seconds": buffered }));
            sync_audio_tracks(&shared_house);
        }
    });

    // Auto mode always runs the light monitor poll: game-aware locking
    // switches to a game's monitor and then stays there across Alt-Tabs.
    // Opting into monitor_follow_focus additionally follows non-game focus.
    if requested_monitor == u32::MAX {
        spawn_monitor_follow(Arc::clone(&shared), session_stop);
    }

    {
        let mut guard = shared.engine.lock().unwrap();
        if let Some(engine) = guard.as_mut() {
            engine.codec = codec.clone();
            engine.ffmpeg_stdin = ffmpeg_stdin;
            engine.ffmpeg_child = ffmpeg_child;
            engine.ffmpeg_handle = ffmpeg_handle;
            engine.native_capture = native_thread.take();
            engine.first_segment_at = Some(SystemTime::now());
            let mut stored = resolved.clone();
            stored.monitor_idx = requested_monitor;
            engine.config = stored;
            engine.monitor_idx = resolved.monitor_idx;
            engine.label_at_start = if fg_label.is_empty() || is_own_app_label(&fg_label) {
                "Desktop".into()
            } else {
                fg_label
            };
            engine.session_stop = session_stop;
        }
    }
    record_foreground_sample(
        &shared,
        unix_micros_now(),
        (config.effective_clip_seconds() as i64 + 5) * 1_000_000,
    );
    shared.last_max_index.store(0, Ordering::SeqCst);
    shared.last_growth_unix.store(unix_now(), Ordering::SeqCst);
    emit(serde_json::json!({
        "event": "ready",
        "encoder": codec,
        "monitor": resolved.monitor_idx,
    }));
}

/// Empties the ring directory of leftovers: legacy segment files and
/// AV1 HLS extras from older builds, raw PCM chunk files, transient
/// assembly scratch dirs, rendered tracks. Recording itself is
/// disk-free now (in-RAM buffers); this only sweeps files a previous
/// process incarnation may have left behind.
fn clear_ring(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if path.is_dir() {
            if name.starts_with("assemble-") {
                let _ = std::fs::remove_dir_all(&path);
            }
            continue;
        }
        let legacy = (name.starts_with("seg") && (name.ends_with(".ts") || name.ends_with(".mp4")))
            || (name.starts_with("init") && name.ends_with(".mp4"))
            || (name.starts_with("pcm-") && name.ends_with(".raw"))
            || (name.starts_with("track-") && name.ends_with(".raw"))
            || (name.starts_with("concat-") && name.ends_with(".ts"))
            || (name.starts_with("playlist-") && name.ends_with(".m3u8"))
            || name == "ring.m3u8";
        if legacy {
            let _ = std::fs::remove_file(&path);
        }
    }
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
    shared.failed_session_starts.lock().unwrap().clear();
    *shared.buffer_target_resolution.lock().unwrap() = None;
    shared.segment_timings.lock().unwrap().clear();
    shared.foreground_samples.lock().unwrap().clear();
    shared.video_bundles.lock().unwrap().clear();
    shared.next_video_index.store(0, Ordering::SeqCst);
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
            native_capture: None,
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
        last_monitor_switch_us: AtomicI64::new(0),
        monitor_follow: Mutex::new(MonitorFollowState::default()),
        ring_inits: Mutex::new(Vec::new()),
        session_starts: Mutex::new(Vec::new()),
        failed_session_starts: Mutex::new(Vec::new()),
        buffer_target_resolution: Mutex::new(None),
        segment_timings: Mutex::new(Vec::new()),
        foreground_samples: Mutex::new(Vec::new()),
        video_bundles: Mutex::new(VecDeque::new()),
        next_video_index: AtomicU64::new(0),
        respawn_delay_ms: AtomicU64::new(3_000),
        spawned_at_unix: AtomicI64::new(0),
        codec_family_av1: Mutex::new(None),
        capture_stderr: Arc::new(Mutex::new(CaptureStderrState::default())),
        capture_job: create_capture_job(),
    });
    // Process-lifetime Smart Idle Pause detector: pauses/wakes the
    // capture process across sessions; session-scoped threads
    // (housekeeping/watcher) come and go with each start.
    spawn_idle_detector(Arc::clone(&shared));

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
                    Action::PauseCapture => {
                        // Teardown only: the engine record, the RAM
                        // buffer and the audio tracks survive for the
                        // wake; the session housekeeping thread exits
                        // with its session event.
                        teardown_session(&shared);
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
    use super::{
        GAME_MONITOR_DEBOUNCE_US, HOUSEKEEPING_INTERVAL_MS, MONITOR_FOLLOW_DEBOUNCE_US,
        MONITOR_FOLLOW_POLL_MS, MONITOR_SWITCH_THROTTLE_US, TEMP_MONITOR_DEBOUNCE_US,
    };

    #[test]
    fn housekeeping_cadence_stays_cheap() {
        // Perf contract: default housekeeping blocks between passes and
        // wakes only a few times a minute. Only the auto-monitor path has
        // a light polling thread; pin its debounce, game debounce and the
        // switch throttle so a future edit cannot silently turn either
        // into a hot loop.
        assert_eq!(HOUSEKEEPING_INTERVAL_MS, 5_000);
        assert_eq!(MONITOR_FOLLOW_DEBOUNCE_US, 3_000_000);
        assert_eq!(GAME_MONITOR_DEBOUNCE_US, 400_000);
        assert_eq!(TEMP_MONITOR_DEBOUNCE_US, 2_000_000);
        assert_eq!(MONITOR_FOLLOW_POLL_MS, 250);
        assert_eq!(MONITOR_SWITCH_THROTTLE_US, 15_000_000);
    }
}
