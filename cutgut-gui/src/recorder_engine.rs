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

const AUDCLNT_STREAMFLAGS_EVENTCALLBACK: u32 = 0x0004_0000;
const AUDCLNT_STREAMFLAGS_LOOPBACK: u32 = 0x0002_0000;
const AUDCLNT_BUFFERFLAGS_SILENT: u32 = 0x2;

const CLSID_MMDEVICE_ENUMERATOR: GUID = GUID::from_u128(0xbcde0395_e52f_467c_8e3d_c4579291692e);
const IID_IAUDIO_CLIENT: GUID = GUID::from_u128(0x1cb9ad4c_dbfa_4c32_b178_c2f568a703b2);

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

#[repr(C)]
struct ProcessEntry32W {
    size: u32,
    usage: u32,
    process_id: u32,
    default_heap_id: usize,
    module_id: u32,
    thread_count: u32,
    parent_process_id: u32,
    base_priority: i32,
    // PROCESSENTRY32W is 568 bytes with szExeFile at offset 44 on
    // current Windows (560 / offset 40 in older SDKs); the snapshot
    // APIs reject a mismatched dwSize outright.
    _name_pad: u32,
    exe_file: [u16; 260],
}

#[repr(C)]
struct ProcessBasicInformation {
    exit_status: i64,
    peb_base_address: *mut c_void,
    affinity_mask: usize,
    base_priority: i32,
    unique_process_id: usize,
    inherited_from_unique_process_id: usize,
}

#[repr(C)]
struct UnicodeStringView {
    length: u16,
    maximum_length: u16,
    _pad: u32,
    buffer: *mut u16,
}

// SAFETY: callers pass an open PROCESS_VM_READ handle to a live process
// and a plain-old-data `T`; the buffer is zero-initialized and a value is
// returned only after a full `size_of::<T>()` read.
unsafe fn read_process_memory<T>(handle: *mut c_void, address: usize) -> Option<T> {
    let mut value: T = std::mem::zeroed();
    let mut read = 0usize;
    let ok = unsafe {
        ReadProcessMemory(
            handle,
            address as *const c_void,
            &mut value as *mut T as *mut c_void,
            std::mem::size_of::<T>(),
            &mut read,
        )
    };
    (ok != 0 && read == std::mem::size_of::<T>()).then_some(value)
}

/// The target process's command line via its PEB (x64 offsets:
/// ProcessParameters at PEB+0x20, CommandLine UNICODE_STRING at +0x70).
// SAFETY (for the unsafe blocks inside): `handle` must be an open
// PROCESS_VM_READ | PROCESS_QUERY_INFORMATION handle to a live process.
// The PEB offsets used (+0x20 ProcessParameters, +0x70 CommandLine) are
// the stable x64 layout; the target-supplied length is a u16, bounding
// the scratch allocation to 64 KiB.
unsafe fn process_command_line(handle: *mut c_void) -> Option<String> {
    let mut basic: ProcessBasicInformation = std::mem::zeroed();
    let status = unsafe {
        NtQueryInformationProcess(
            handle,
            0, // ProcessBasicInformation
            &mut basic as *mut ProcessBasicInformation as *mut c_void,
            std::mem::size_of::<ProcessBasicInformation>() as u32,
            std::ptr::null_mut(),
        )
    };
    if status != 0 || basic.peb_base_address.is_null() {
        return None;
    }
    let params: usize =
        unsafe { read_process_memory(handle, basic.peb_base_address as usize + 0x20)? };
    let command: UnicodeStringView = unsafe { read_process_memory(handle, params + 0x70)? };
    if command.buffer.is_null() || command.length == 0 {
        return None;
    }
    let mut units = vec![0u16; (command.length / 2) as usize];
    let mut read = 0usize;
    let ok = unsafe {
        ReadProcessMemory(
            handle,
            command.buffer as *const c_void,
            units.as_mut_ptr() as *mut c_void,
            command.length as usize,
            &mut read,
        )
    };
    (ok != 0).then(|| String::from_utf16_lossy(&units))
}

/// Kills capture ffmpeg processes left behind by a previous recorder
/// incarnation (crash or force-kill): they keep writing segments into
/// this ring and hold DXGI duplication sessions, so every new session
/// then died instantly ("Too many open duplication sessions"). Matches
/// the ffmpeg image plus this ring's path and `ddagrab` in the command
/// line only — unrelated ffmpeg work is never touched. Runs before the
/// ring is cleared; this process has not spawned its own capture yet.
fn sweep_orphan_captures(ring_dir: &Path) {
    let needle = ring_dir.to_string_lossy().replace('\\', "/").to_lowercase();
    // SAFETY: the snapshot handle is validated (null / INVALID_HANDLE_VALUE)
    // and closed exactly once below; entry.dwSize is set before First/Next
    // (with the 560-byte fallback on ERROR_BAD_LENGTH); every OpenProcess
    // handle is closed after use.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(0x2, 0); // TH32CS_SNAPPROCESS
        if snapshot.is_null() || snapshot as isize == -1 {
            return;
        }
        let mut entry: ProcessEntry32W = std::mem::zeroed();
        entry.size = std::mem::size_of::<ProcessEntry32W>() as u32;
        let mut found = Process32FirstW(snapshot, &mut entry);
        if found == 0 && GetLastError() == 24 {
            // ERROR_BAD_LENGTH: this Windows wants the 560-byte layout.
            entry.size = 560;
            found = Process32FirstW(snapshot, &mut entry);
        }
        while found != 0 {
            let exe = String::from_utf16_lossy(&entry.exe_file)
                .trim_end_matches('\0')
                .to_lowercase();
            let pid = entry.process_id;
            entry.exe_file = [0; 260];
            if exe == "ffmpeg.exe" && pid != std::process::id() {
                // PROCESS_TERMINATE | PROCESS_QUERY_INFORMATION | PROCESS_VM_READ
                let handle = OpenProcess(0x411, 0, pid);
                if !handle.is_null() {
                    if let Some(command) = process_command_line(handle) {
                        let normalized = command.replace('\\', "/").to_lowercase();
                        if normalized.contains("ddagrab") && normalized.contains(&needle) {
                            warn(format!(
                                "killing orphaned capture ffmpeg pid={pid} from a previous recorder"
                            ));
                            TerminateProcess(handle, 1);
                        }
                    }
                    let _ = CloseHandle(HANDLE(handle));
                }
            }
            found = Process32NextW(snapshot, &mut entry);
        }
        let _ = CloseHandle(HANDLE(snapshot));
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct JobObjectBasicLimitInformation {
    per_process_user_time_limit: i64,
    per_job_user_time_limit: i64,
    limit_flags: u32,
    minimum_working_set_size: usize,
    maximum_working_set_size: usize,
    active_process_limit: u32,
    affinity: usize,
    priority_class: u32,
    scheduling_class: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct IoCounters {
    read_operation_count: u64,
    write_operation_count: u64,
    other_operation_count: u64,
    read_transfer_count: u64,
    write_transfer_count: u64,
    other_transfer_count: u64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct JobObjectExtendedLimitInformation {
    basic_limit_information: JobObjectBasicLimitInformation,
    io_info: IoCounters,
    process_memory_limit: usize,
    job_memory_limit: usize,
    peak_process_memory_used: usize,
    peak_job_memory_used: usize,
}

const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x0000_2000;

/// Creates the capture job: capture ffmpeg processes assigned to it are
/// terminated by the OS when the job handle closes — including when this
/// recorder process is force-killed, which otherwise orphans ffmpeg
/// holding DXGI duplication sessions (later sessions then die with "Too
/// many open duplication sessions"). Returns 0 when unavailable;
/// session teardown still kills the child the graceful way.
fn create_capture_job() -> usize {
    // SAFETY: the job handle is null-checked before use; on setup failure
    // it is closed before returning 0. On success ownership moves to
    // Shared.capture_job, closed once at recorder exit.
    unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job.is_null() {
            return 0;
        }
        let mut info: JobObjectExtendedLimitInformation = std::mem::zeroed();
        info.basic_limit_information.limit_flags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let ok = SetInformationJobObject(
            job,
            2, // JobObjectExtendedLimitInformation
            &info as *const JobObjectExtendedLimitInformation as *const c_void,
            std::mem::size_of::<JobObjectExtendedLimitInformation>() as u32,
        );
        if ok == 0 {
            warn(format!(
                "capture job setup failed (error {})",
                GetLastError()
            ));
            let _ = CloseHandle(HANDLE(job));
            return 0;
        }
        job as usize
    }
}

fn assign_capture_to_job(shared: &Shared, child: &std::process::Child) {
    if shared.capture_job == 0 {
        return;
    }
    use std::os::windows::io::AsRawHandle;
    // SAFETY: capture_job != 0 was checked above and `child` is alive for
    // the call; on success the job holds the process until it exits/closes.
    let ok = unsafe {
        AssignProcessToJobObject(shared.capture_job as *mut c_void, child.as_raw_handle())
    };
    if ok == 0 {
        warn(format!(
            "assign capture ffmpeg to job failed (error {})",
            unsafe { GetLastError() }
        ));
    }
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

/// Full image path of `pid` (limited-information query), or `None`
/// when the process is gone or not accessible to us.
fn process_exe_path(pid: u32) -> Option<PathBuf> {
    if pid == 0 {
        return None;
    }
    // SAFETY: the OpenProcess handle is null-checked and closed exactly
    // once before any return; the API clamps `size` to the 1024-u16 buffer.
    unsafe {
        let handle = OpenProcess(0x1000 /* PROCESS_QUERY_LIMITED_INFORMATION */, 0, pid);
        if handle.is_null() {
            return None;
        }
        let mut buffer = vec![0u16; 1024];
        let mut size = buffer.len() as u32;
        let ok = QueryFullProcessImageNameW(handle, 0, buffer.as_mut_ptr(), &mut size);
        let _ = CloseHandle(HANDLE(handle));
        if ok == 0 {
            return None;
        }
        buffer.truncate(size as usize);
        Some(PathBuf::from(String::from_utf16_lossy(&buffer)))
    }
}

fn process_name(pid: u32) -> Option<String> {
    let full = process_exe_path(pid)?;
    Some(
        full.file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| full.to_string_lossy().into_owned()),
    )
}

fn foreground_pid() -> u32 {
    // SAFETY: a null foreground window is rejected first; the pid
    // out-param is a valid stack slot for the call.
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_null() {
            return 0;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        pid
    }
}

fn foreground_label() -> (u32, String) {
    let pid = foreground_pid();
    let exe = process_exe_path(pid);
    let name = exe
        .as_ref()
        .and_then(|path| path.file_name())
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let stem = name
        .strip_suffix(".exe")
        .unwrap_or(&name)
        .trim()
        .to_string();
    // First sight of an app: cache its native exe icon for the GUI.
    if !stem.is_empty() {
        if let Some(exe) = &exe {
            crate::app_icons::ensure_cached(&stem, exe);
        }
    }
    (pid, stem)
}

extern "system" fn enum_monitors_proc(
    monitor: *mut c_void,
    _dc: *mut c_void,
    _rect: *const c_void,
    param: isize,
) -> i32 {
    // SAFETY: `param` is the &mut Vec<usize> from foreground_monitor_idx,
    // valid for the whole EnumDisplayMonitors call; the push stays in-bounds.
    unsafe {
        let list = &mut *(param as *mut Vec<usize>);
        list.push(monitor as usize);
    }
    1
}

/// Pure name match between a GDI monitor device name (`\\.\DISPLAY2`)
/// and the DXGI output device names, in DXGI output order.
fn dxgi_index_for_device(device: &str, dxgi_devices: &[String]) -> Option<u32> {
    dxgi_devices
        .iter()
        .position(|name| name.eq_ignore_ascii_case(device.trim()))
        .map(|index| index as u32)
}

/// Device names (`\\.\DISPLAYn`) of the primary adapter's DXGI
/// outputs, in `output_idx` order — the numbering `ddagrab` (and the
/// settings monitor picker) uses. Enumerated fresh on each call: a
/// factory plus output walk costs about a millisecond, and this runs
/// at session starts and on the 5 s housekeeping tick at most.
fn dxgi_output_device_names() -> Vec<String> {
    let mut names = Vec::new();
    // SAFETY: factory/adapter/outputs are COM smart pointers owned by this
    // fn and dropped at return; DeviceName is read within its array bounds.
    let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else {
        return names;
    };
    let Ok(adapter) = (unsafe { factory.EnumAdapters(0) }) else {
        return names;
    };
    let mut index = 0u32;
    while let Ok(output) = unsafe { adapter.EnumOutputs(index) } {
        // Push even on a failed GetDesc so positions stay aligned.
        let name = match unsafe { output.GetDesc() } {
            Ok(desc) => {
                let end = desc
                    .DeviceName
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(desc.DeviceName.len());
                String::from_utf16_lossy(&desc.DeviceName[..end])
            }
            Err(_) => String::new(),
        };
        names.push(name);
        index += 1;
    }
    names
}

/// DXGI output index of the monitor the foreground window is on — the
/// same numbering `ddagrab`'s `output_idx` uses, matched by device
/// name (`\\.\DISPLAYn` is identical in GDI and DXGI) rather than by
/// enumeration position, whose order differs between the two APIs.
/// `None` when there is no foreground window to ask.
fn foreground_monitor_idx() -> Option<u32> {
    // SAFETY: hwnd is null-checked first; MONITORINFOEXW.cbSize is preset;
    // the EnumDisplayMonitors callback receives &mut Vec<usize> (stack,
    // below) that outlives the call.
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_null() {
            return None;
        }
        let hmonitor = MonitorFromWindow(hwnd, 2 /* MONITOR_DEFAULTTONEAREST */);
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(
            HMONITOR(hmonitor),
            &mut info as *mut MONITORINFOEXW as *mut MONITORINFO,
        )
        .as_bool()
        {
            let end = info
                .szDevice
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(info.szDevice.len());
            let device = String::from_utf16_lossy(&info.szDevice[..end]);
            if let Some(idx) = dxgi_index_for_device(&device, &dxgi_output_device_names()) {
                return Some(idx);
            }
        }
        // Fallback: GDI enumeration position (the legacy behaviour,
        // used only if DXGI enumeration or the name match fails).
        let target = hmonitor as usize;
        let mut monitors: Vec<usize> = Vec::new();
        EnumDisplayMonitors(
            std::ptr::null_mut(),
            std::ptr::null(),
            enum_monitors_proc as *const () as usize,
            &mut monitors as *mut Vec<usize> as isize,
        );
        monitors
            .iter()
            .position(|&m| m == target)
            .map(|index| index as u32)
    }
}

fn resolve_monitor(config: &RecorderConfig) -> u32 {
    if config.monitor_idx != u32::MAX {
        return config.monitor_idx;
    }
    foreground_monitor_idx().unwrap_or(0)
}

fn find_process_pid(exe_name: &str) -> u32 {
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    // SAFETY: the snapshot handle is closed exactly once on every path;
    // entry.dwSize is set before Process32FirstW, and szExeFile is only
    // read within its fixed array bounds.
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return 0;
        };
        let mut entry = PROCESSENTRY32W::default();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut found = 0u32;
        if Process32FirstW(snapshot, std::ptr::addr_of_mut!(entry)).is_ok() {
            loop {
                let name = String::from_utf16_lossy(&entry.szExeFile)
                    .trim_end_matches('\0')
                    .to_string();
                if name.eq_ignore_ascii_case(exe_name) {
                    found = entry.th32ProcessID;
                    break;
                }
                if Process32NextW(snapshot, std::ptr::addr_of_mut!(entry)).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snapshot);
        found
    }
}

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

fn db_to_linear(db: f32) -> f32 {
    10f32.powf(db / 20.0)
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

fn unix_micros(time: SystemTime) -> i64 {
    time.duration_since(UNIX_EPOCH)
        .map(|d| d.as_micros() as i64)
        .unwrap_or(0)
}

fn unix_micros_now() -> i64 {
    unix_micros(SystemTime::now())
}

/// Writes one audio role as rolling one-second s16le chunk files. File names
/// carry the wall-clock time of their first sample, which is the only clock
/// clip assembly needs: video segments anchor the window, these chunks fill
/// the same wall-clock interval.
struct PcmWriter {
    role: String,
    dir: PathBuf,
    sample_rate: u32,
    channels: u16,
    bytes_per_frame: usize,
    origin_us: i64,
    started: std::time::Instant,
    /// Total frames written since `origin_us` (chunk frames included).
    written_frames: u64,
    chunk_start_frame: u64,
    chunk_frames: u64,
    file: Option<std::fs::File>,
}

impl PcmWriter {
    fn new(role: &str, dir: &Path, sample_rate: u32, channels: u16) -> std::io::Result<Self> {
        let mut writer = Self {
            role: role.to_string(),
            dir: dir.to_path_buf(),
            sample_rate: sample_rate.max(1),
            channels: channels.max(1),
            bytes_per_frame: channels.max(1) as usize * 2,
            origin_us: unix_micros_now(),
            started: std::time::Instant::now(),
            written_frames: 0,
            chunk_start_frame: 0,
            chunk_frames: 0,
            file: None,
        };
        writer.open_chunk()?;
        Ok(writer)
    }

    fn open_chunk(&mut self) -> std::io::Result<()> {
        let start_us = self.origin_us
            + (self.chunk_start_frame as i128 * 1_000_000 / self.sample_rate as i128) as i64;
        let name = clipcap::pcm_chunk_name(&self.role, self.sample_rate, self.channels, start_us);
        // Direct writes (no user-space buffering): a clip can be requested at
        // any moment and must see every sample that has already been captured.
        self.file = Some(std::fs::File::create(self.dir.join(name))?);
        self.chunk_frames = 0;
        Ok(())
    }

    fn finish_chunk_if_full(&mut self) -> std::io::Result<()> {
        if self.chunk_frames >= self.sample_rate as u64 {
            self.chunk_start_frame += self.sample_rate as u64;
            self.open_chunk()?;
        }
        Ok(())
    }

    fn write_s16le(&mut self, mut data: &[u8], mut frames: u64) -> std::io::Result<()> {
        while frames > 0 {
            self.finish_chunk_if_full()?;
            let room = (self.sample_rate as u64 - self.chunk_frames) as usize;
            let take = (frames as usize).min(room);
            let bytes = take * self.bytes_per_frame;
            if let Some(file) = self.file.as_mut() {
                file.write_all(&data[..bytes])?;
            }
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
    for sample in data.chunks_exact(4) {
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
fn audio_thread(plan: AudioPlan, render_id: String, ring_dir: PathBuf, stop_event: usize) {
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
            let mut writer =
                match PcmWriter::new(&plan.role, &ring_dir, format.sample_rate, format.channels) {
                    Ok(writer) => writer,
                    Err(error) => {
                        engine_log(&format!("audio {}: pcm writer: {error}", plan.role));
                        if let Err(error) = client.Stop() {
                            engine_log(&format!("audio {}: stop: {error}", plan.role));
                        }
                        let _ = CloseHandle(HANDLE(event));
                        if WaitForSingleObject(stop_event as *mut c_void, 1_000) == WAIT_OBJECT_0 {
                            break;
                        }
                        continue 'reconnect;
                    }
                };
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

struct AudioTrackHandle {
    role: String,
    /// Owning process for per-app tracks; 0 for device tracks.
    pid: u32,
    stop_event: usize,
    thread: Option<std::thread::JoinHandle<()>>,
}

#[derive(Default)]
struct AudioManager {
    tracks: Vec<AudioTrackHandle>,
    /// (role, label) of every track ever registered, in registration
    /// order. Clip assembly snapshots this so a track that stopped a
    /// few seconds ago still labels its chunks inside the clip window.
    known: Vec<(String, String)>,
}

fn stop_audio_handle(mut handle: AudioTrackHandle) {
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
}

fn spawn_audio_track(shared: &Shared, plan: AudioPlan, pid: u32, ring_dir: &Path) {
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
    let ring_dir = ring_dir.to_path_buf();
    let thread = std::thread::spawn(move || audio_thread(plan, render_id, ring_dir, stop_event));
    let mut mgr = shared.audio.lock().unwrap();
    if !mgr.known.iter().any(|(known_role, _)| *known_role == role) {
        mgr.known.push((role.clone(), label));
    }
    mgr.tracks.push(AudioTrackHandle {
        role,
        pid,
        stop_event,
        thread: Some(thread),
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
fn sync_audio_tracks(shared: &Shared) {
    let config = {
        let guard = shared.engine.lock().unwrap();
        guard.as_ref().map(|engine| engine.config.clone())
    };
    let Some(config) = config else {
        return;
    };
    let ring_dir = PathBuf::from(&config.ring_dir);
    if !shared.audio_base_started.swap(true, Ordering::SeqCst) {
        for plan in base_audio_plans(&config) {
            spawn_audio_track(shared, plan, 0, &ring_dir);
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
        stop_audio_handle(handle);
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
            &ring_dir,
        );
    }
}

fn stop_all_audio_tracks(shared: &Shared) {
    let handles: Vec<AudioTrackHandle> = {
        let mut mgr = shared.audio.lock().unwrap();
        mgr.tracks.drain(..).collect()
    };
    for handle in handles {
        stop_audio_handle(handle);
    }
    shared.audio_base_started.store(false, Ordering::SeqCst);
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

fn run_ffmpeg_probe(ffmpeg: &str, codec: &str) -> bool {
    let args = clipcap::encoder_probe_args(codec);
    match cutgut::ffmpeg::command(ffmpeg).args(&args).output() {
        Ok(output) => output.status.success(),
        Err(_) => false,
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
    let log_path = crate::settings::config_dir().join("recorder-ffmpeg.log");
    let ffmpeg_stderr = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path);
    let mut command = cutgut::ffmpeg::command(&config.ffmpeg_path);
    command
        .args(&args)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null());
    if let Ok(file) = ffmpeg_stderr {
        command.stderr(std::process::Stdio::from(file));
    }
    engine_log("spawning capture ffmpeg");
    let mut child = match command.spawn() {
        Ok(child) => {
            assign_capture_to_job(&shared, &child);
            child
        }
        Err(error) => {
            fail(format!("ffmpeg spawn: {error}"));
            // Audio threads belong to the manager and keep running;
            // only this capture session winds down before shutdown.
            // SAFETY: this session's event, closed on the next line and
            // nowhere else on this path, so signalling stays exactly-once.
            unsafe {
                if SetEvent(session_stop as *mut c_void) == 0 {
                    warn("capture session stop event signal failed");
                }
            }
            unsafe {
                let _ = CloseHandle(HANDLE(session_stop as *mut c_void));
            };
            post_action(Action::Shutdown);
            return;
        }
    };
    shared.spawned_at_unix.store(unix_now(), Ordering::SeqCst);
    shared.respawn_delay_ms.store(3_000, Ordering::SeqCst);
    let ffmpeg_stdin = child.stdin.take();
    let ffmpeg_handle = {
        use std::os::windows::io::AsRawHandle;
        child.as_raw_handle() as usize
    };
    // Keep the Child alive in the shared state; the watcher thread waits on
    // its process handle (a pure OS wait, no polling).
    let watcher_handle = ffmpeg_handle;
    let stop_event = shared.stop_event;
    let watcher_session_stop = session_stop;
    let shared_watcher = Arc::clone(&shared);
    // SAFETY: the closure waits on raw handle values owned by Shared/engine
    // state — the ffmpeg Child (kept alive in Shared.engine until teardown
    // reaps it) and the session stop event, which is signalled before it
    // is closed. Probes use a zero timeout; the only blocking wait is on
    // the process handle, which teardown guarantees dies.
    std::thread::spawn(move || unsafe {
        WaitForSingleObject(watcher_handle as *mut c_void, INFINITE_WAIT);
        // Intentional teardown (restart/shutdown) signals the session
        // event before touching ffmpeg, so only a genuine death — the
        // classic case being Desktop Duplication access lost inside an
        // exclusive-fullscreen game — lands here.
        let intentional = WaitForSingleObject(stop_event as *mut c_void, 0) == WAIT_OBJECT_0
            || WaitForSingleObject(watcher_session_stop as *mut c_void, 0) == WAIT_OBJECT_0;
        if !intentional {
            let streak = shared_watcher.fail_streak.fetch_add(1, Ordering::SeqCst) + 1;
            // Respawning into a still-blocking exclusive-fullscreen game
            // dies again within seconds; back off so the loop cannot churn
            // (the buffer survives restarts now, so a slower retry costs
            // nothing). A session that lived a while retries quickly.
            let alive_for = unix_now() - shared_watcher.spawned_at_unix.load(Ordering::SeqCst);
            let delay_ms = if alive_for < 15 {
                match streak {
                    1 => 3_000,
                    2 => 10_000,
                    _ => 30_000,
                }
            } else {
                3_000
            };
            shared_watcher
                .respawn_delay_ms
                .store(delay_ms, Ordering::SeqCst);
            engine_log(&format!(
                "capture ffmpeg exited unexpectedly (streak {streak}); scheduling restart"
            ));
            if streak == 1 {
                warn(
                    "Desktop capture stopped (exclusive-fullscreen games can block it). Retrying automatically; if clips stay empty in that mode, switch the game to borderless windowed.",
                );
            }
            post_action(Action::RestartCapture);
        }
    });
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

/// In auto-monitor mode with the follow option enabled, the captured
/// output follows the foreground window's monitor: when the user
/// moves to another display (chat on
/// the second monitor, then the game on the first), capture restarts
/// there and the ring splices over the restart, so a clip shows the
/// switch instead of staying on the monitor that was active when the
/// recorder started - the end of a clip always comes from the monitor
/// active at the press. Throttled so alt-tab hopping between displays
/// cannot churn restarts; CutGut's own windows (the GUI shares the exe
/// name) never count as a reason to move. A pinned monitor never moves.
/// Pure decision for one housekeeping pass of the auto-monitor
/// follow: switch only in auto mode with the follow option enabled,
/// only when a real (non-CutGut) window is in the foreground on a
/// *different* monitor, and only once the throttle since the last
/// switch has elapsed.
fn monitor_follow_decision(
    auto: bool,
    foreground_is_own_window: bool,
    foreground_monitor: Option<u32>,
    current_monitor: u32,
    now_unix: i64,
    last_switch_unix: i64,
) -> bool {
    if !auto || foreground_is_own_window {
        return false;
    }
    let Some(fg_monitor) = foreground_monitor else {
        return false;
    };
    if fg_monitor == current_monitor {
        return false;
    }
    now_unix - last_switch_unix >= MONITOR_SWITCH_THROTTLE_SECS
}

fn maybe_follow_monitor(shared: &Shared) {
    let (auto, current) = {
        let guard = shared.engine.lock().unwrap();
        match &*guard {
            Some(engine) => (
                engine.config.monitor_idx == u32::MAX && engine.config.monitor_follow_focus,
                engine.monitor_idx,
            ),
            None => return,
        }
    };
    let fg_pid = foreground_pid();
    let stem_of = |pid: u32| {
        process_name(pid)
            .map(|name| {
                name.strip_suffix(".exe")
                    .unwrap_or(&name)
                    .trim()
                    .to_ascii_lowercase()
            })
            .unwrap_or_default()
    };
    let own_stem = stem_of(std::process::id());
    let foreground_is_own_window = fg_pid == 0
        || fg_pid == std::process::id()
        || (!own_stem.is_empty() && stem_of(fg_pid) == own_stem);
    let fg_monitor = foreground_monitor_idx();
    let now = unix_now();
    if !monitor_follow_decision(
        auto,
        foreground_is_own_window,
        fg_monitor,
        current,
        now,
        shared.last_monitor_switch_unix.load(Ordering::SeqCst),
    ) {
        return;
    }
    let fg_monitor = fg_monitor.unwrap_or(current);
    shared.last_monitor_switch_unix.store(now, Ordering::SeqCst);
    engine_log(&format!(
        "auto monitor: foreground is on output {fg_monitor}, capture was on {current}; restarting capture there"
    ));
    post_action(Action::RestartCapture);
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

/// Seals wall-clock timings for every closed segment in `segments`
/// (all but the newest, still being written) from its file mtime —
/// the moment the segment muxer finished that segment. Segments keep
/// their first sealing; entries for segments that have left the ring
/// listing are pruned.
fn record_segment_timings(shared: &Shared, segments: &[(u64, PathBuf)]) {
    if segments.len() < 2 {
        return;
    }
    let mut timings = shared.segment_timings.lock().unwrap();
    for (index, path) in &segments[..segments.len() - 1] {
        if timings.iter().any(|timing| timing.index == *index) {
            continue;
        }
        if let Ok(meta) = std::fs::metadata(path) {
            if let Ok(modified) = meta.modified() {
                timings.push(clipcap::SegmentTiming::from_end_us(
                    *index,
                    unix_micros(modified),
                ));
            }
        }
    }
    timings.sort_by_key(|timing| timing.index);
    let first = segments[0].0;
    timings.retain(|timing| timing.index >= first);
}

fn assemble_clip(shared: Arc<Shared>) {
    // Track (role, label) pairs come from the audio manager registry:
    // it also remembers tracks that stopped recently, whose chunks are
    // still inside the clip window.
    let known_tracks = shared.audio.lock().unwrap().known.clone();
    let snapshot = {
        let guard = shared.engine.lock().unwrap();
        guard.as_ref().map(|engine| {
            (
                engine.config.clone(),
                engine.codec.clone(),
                engine.label_at_start.clone(),
                engine.monitor_idx,
                known_tracks,
            )
        })
    };
    let Some((config, codec, start_label, current_monitor, tracks)) = snapshot else {
        warn("clip requested before the recorder was ready");
        return;
    };
    let ring_dir = Path::new(&config.ring_dir);
    let mut segments = clipcap::list_segment_files(ring_dir);
    // Let the segment containing the press moment finish writing (at most
    // ~0.5 s), so the clip really ends at the press instead of up to a
    // segment early. The newest file in the listing is always the
    // still-open one; wait until a newer index appears.
    if let Some(&(max_index, _)) = segments.last() {
        let deadline = std::time::Instant::now() + Duration::from_millis(750);
        while std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
            let current = clipcap::list_segment_files(ring_dir);
            if current.last().map(|(index, _)| *index).unwrap_or(0) > max_index {
                segments = current;
                break;
            }
        }
    }
    // A finished session's final segment may hold its flushed audio
    // backlog (tens of seconds queued while video was starved in
    // exclusive fullscreen); including it stretches the clip's audio
    // timeline past its video and desyncs everything after the splice.
    let session_starts = shared.session_starts.lock().unwrap().clone();
    let segments = clipcap::drop_session_final_segments(&segments, &session_starts);
    // Seal timings for segments closed since the last housekeeping pass
    // so every picked segment below has a wall-clock span to cut to.
    record_segment_timings(&shared, &segments);
    let mut picked = clipcap::select_clip_segments(&segments, config.effective_clip_seconds());
    if clipcap::is_av1_codec(&codec) {
        // Segments whose owning init segment never landed (session died
        // before writing it) would fail the whole assembly inside
        // ffmpeg; drop those groups and clip what remains instead.
        let inits = shared.ring_inits.lock().unwrap().clone();
        picked = clipcap::drop_segments_missing_inits(picked, &inits, |name| {
            ring_dir.join(name).is_file()
        });
    }
    if picked.is_empty() {
        warn("not enough buffered footage yet — let the buffer fill for a few seconds");
        return;
    }
    let seconds = ((picked.len() as u32) / clipcap::SEGMENTS_PER_SECOND).max(1);
    // The last closed segment's mtime is when its final frame was written,
    // i.e. the wall-clock end of the clip. It anchors the fallback
    // window instead of an arbitrary "now" sampled by the assembly thread.
    let end_us = picked
        .last()
        .and_then(|path| std::fs::metadata(path).ok())
        .and_then(|meta| meta.modified().ok())
        .map(unix_micros)
        .unwrap_or_else(unix_micros_now);
    let window_us = picked.len() as i64 * clipcap::SEGMENT_US;
    let start_us = end_us - window_us;
    // Audio is cut per picked segment against its sealed wall-clock
    // span: a restart gap inside the picked range (the capture session
    // died and respawned seconds later, so the segments cover more
    // wall time than their summed duration) is skipped instead of
    // shifting the sound ahead of the picture by the gap's length.
    // The contiguous window above remains the fallback anchor for any
    // segment whose timing never sealed.
    let picked_indices: Vec<u64> = picked
        .iter()
        .filter_map(|path| clipcap::segment_index(path))
        .collect();
    let windows = if picked_indices.len() == picked.len() {
        let timings = shared.segment_timings.lock().unwrap().clone();
        clipcap::segment_windows(&picked_indices, &timings, start_us)
    } else {
        (0..picked.len())
            .map(|i| {
                let start = start_us + i as i64 * clipcap::SEGMENT_US;
                (start, start + clipcap::SEGMENT_US)
            })
            .collect()
    };
    let gaps = windows
        .windows(2)
        .filter(|pair| pair[1].0 > pair[0].1)
        .count();
    let union_start_us = windows.first().map(|w| w.0).unwrap_or(start_us);
    let union_end_us = windows.last().map(|w| w.1).unwrap_or(end_us);
    let pcm_chunks = clipcap::list_pcm_chunks(ring_dir);

    let (fg_pid, fg_name) = foreground_label();
    let own_name = process_name(std::process::id()).unwrap_or_default();
    let own_stem = own_name
        .strip_suffix(".exe")
        .unwrap_or(&own_name)
        .to_string();
    let label_raw = if fg_pid == std::process::id()
        || fg_name.is_empty()
        || fg_name.eq_ignore_ascii_case(&own_stem)
    {
        start_label.clone()
    } else if fg_name.eq_ignore_ascii_case("explorer") {
        "Desktop".to_string()
    } else {
        fg_name
    };
    let label = clipcap::sanitize_label(&label_raw);
    let source_kind = if label == "Desktop" {
        "desktop"
    } else {
        "game"
    };
    let now = chrono::Local::now();
    let stamp = now.format("%Y%m%d-%H%M%S").to_string();
    // NVIDIA-style layout: one subfolder per game/app inside the clips
    // folder, unless the user turned organization off.
    let dir = if config.organize_by_app {
        Path::new(&config.clips_dir).join(&label)
    } else {
        PathBuf::from(&config.clips_dir)
    };
    if let Err(error) = std::fs::create_dir_all(&dir) {
        fail(format!("clips dir: {error}"));
        return;
    }
    let final_path = dir.join(format!("{label}_{stamp}_{seconds}s.mkv"));
    // Unique temp names: two presses within the same second must not race
    // on the same intermediate files.
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let part_path = dir.join(format!("{label}_{stamp}_{seconds}s-{unique}.mkv.part"));
    // Build the assembly input. H.264 ring: byte-concatenate the TS
    // segments into one temp stream — their timestamps are continuous by
    // construction, so the assembly remux is a plain stream copy with no
    // per-segment offset math (which is what used to stretch clips past
    // their length and judder every second). AV1 ring (TS cannot carry
    // AV1): generate a playlist over the picked fMP4 segments and let
    // the HLS demuxer walk their continuous timeline instead — still a
    // pure stream copy.
    let input_path = if clipcap::is_av1_codec(&codec) {
        let picked_idx: Vec<(u64, String)> = picked
            .iter()
            .filter_map(|path| {
                Some((
                    clipcap::segment_index(path)?,
                    path.file_name()?.to_string_lossy().into_owned(),
                ))
            })
            .collect();
        let inits = shared.ring_inits.lock().unwrap().clone();
        let playlist_path = ring_dir.join(format!("playlist-{}-{unique}.m3u8", std::process::id()));
        let text = clipcap::hls_playlist_text(&picked_idx, &inits);
        if let Err(error) = std::fs::write(&playlist_path, text) {
            fail(format!("write playlist: {error}"));
            return;
        }
        playlist_path
    } else {
        let concat_path = ring_dir.join(format!("concat-{}-{unique}.ts", std::process::id()));
        let concat_result = (|| -> std::io::Result<()> {
            let mut out_file = std::fs::File::create(&concat_path)?;
            for segment in &picked {
                let mut in_file = std::fs::File::open(segment)?;
                std::io::copy(&mut in_file, &mut out_file)?;
            }
            Ok(())
        })();
        if let Err(error) = concat_result {
            let _ = std::fs::remove_file(&concat_path);
            fail(format!("concat segments: {error}"));
            return;
        }
        concat_path
    };
    // Render each role's PCM chunks onto the picked segments' wall-clock
    // windows, concatenated in segment order. Raw tracks are always
    // s16le; ffmpeg turns them into AAC while the video itself is
    // stream-copied.
    let mut raw_tracks: Vec<RawAudioTrack> = Vec::new();
    let mut rendered_roles: Vec<(String, String)> = Vec::new();
    let mut render_error: Option<String> = None;
    for (role, track_label) in &tracks {
        let chunks = clipcap::pcm_track_chunks(&pcm_chunks, role, union_start_us, union_end_us);
        let Some(first) = chunks.first() else {
            continue;
        };
        let sample_rate = first.sample_rate;
        let channels = first.channels;
        let index = raw_tracks.len();
        let path = ring_dir.join(format!("track-{index}-{role}-{unique}.raw"));
        let rendered = std::fs::File::create(&path)
            .map_err(|error| error.to_string())
            .and_then(|mut file| {
                clipcap::render_pcm_track_windows(
                    &chunks,
                    &windows,
                    sample_rate,
                    channels,
                    &mut file,
                )
                .map_err(|error| error.to_string())
            });
        if let Err(error) = rendered {
            render_error = Some(format!("render audio {role}: {error}"));
            let _ = std::fs::remove_file(&path);
            break;
        }
        raw_tracks.push(RawAudioTrack {
            path,
            sample_rate,
            channels,
            title: track_label.clone(),
        });
        rendered_roles.push((role.clone(), track_label.clone()));
    }
    if let Some(error) = render_error {
        for track in &raw_tracks {
            let _ = std::fs::remove_file(&track.path);
        }
        let _ = std::fs::remove_file(&input_path);
        fail(error);
        return;
    }
    let args = clipcap::clip_assemble_args(&input_path, &part_path, &label, &raw_tracks);
    engine_log(&format!(
        "clip window {start_us}..{end_us} us ({} audio track(s), {gaps} restart gap(s) skipped); {}",
        raw_tracks.len(),
        args.join(" ")
    ));
    let output = cutgut::ffmpeg::command(&config.ffmpeg_path)
        .args(&args)
        .output();
    let _ = std::fs::remove_file(&input_path);
    for track in &raw_tracks {
        let _ = std::fs::remove_file(&track.path);
    }
    match output {
        Ok(out) if out.status.success() && part_path.is_file() => {
            if let Err(error) = std::fs::rename(&part_path, &final_path) {
                fail(format!("finalize clip: {error}"));
                let _ = std::fs::remove_file(&part_path);
                return;
            }
            let ended = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            let manifest = ClipManifest {
                label: label.clone(),
                source_kind: source_kind.to_string(),
                monitor_idx: current_monitor,
                width: 0,
                height: 0,
                fps: config.effective_fps(),
                encoder: codec,
                seconds,
                started_unix: ended - seconds as i64,
                ended_unix: ended,
                tracks: rendered_roles
                    .iter()
                    .enumerate()
                    .map(|(index, (role, track_label))| ClipTrack {
                        role: role.clone(),
                        label: track_label.clone(),
                        stream_index: index,
                    })
                    .collect(),
            };
            let manifest_path = final_path.with_extension("cutgut.json");
            if let Ok(text) = serde_json::to_string_pretty(&manifest) {
                let _ = std::fs::write(&manifest_path, text);
            }
            emit(serde_json::json!({
                "event": "clip_ready",
                "path": final_path.to_string_lossy(),
                "seconds": seconds,
            }));
        }
        Ok(out) => {
            let _ = std::fs::remove_file(&part_path);
            fail(format!(
                "clip assembly failed: {}",
                String::from_utf8_lossy(&out.stderr)
                    .lines()
                    .last()
                    .unwrap_or_default()
            ));
        }
        Err(error) => {
            let _ = std::fs::remove_file(&part_path);
            fail(format!("clip assembly: {error}"));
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

/// Ends the current capture session (audio threads, housekeeping, ffmpeg)
/// while keeping the engine record (config, codec, labels) so a restart
/// can bring the same session back up. The session stop event is signalled
/// *before* ffmpeg is touched, which is how the watcher thread tells an
/// intentional teardown from a genuine ffmpeg death.
fn teardown_session(shared: &Shared) {
    // Audio threads are deliberately NOT touched here: they belong to
    // the process-lifetime manager and survive capture-session
    // respawns (only stop_engine ends them).
    let (session_stop, stdin, child) = {
        let mut guard = shared.engine.lock().unwrap();
        match guard.as_mut() {
            Some(engine) => (
                std::mem::replace(&mut engine.session_stop, 0),
                engine.ffmpeg_stdin.take(),
                engine.ffmpeg_child.take(),
            ),
            None => (0, None, None),
        }
    };
    if session_stop != 0 {
        // SAFETY: mem::replace above moved ownership here, so this signal
        // and the close below happen exactly once per session.
        unsafe {
            if SetEvent(session_stop as *mut c_void) == 0 {
                warn("capture session stop event signal failed");
            }
        }
    }
    if let Some(mut stdin) = stdin {
        let _ = stdin.write_all(b"q");
        let _ = stdin.flush();
    }
    if let Some(mut child) = child {
        use std::os::windows::io::AsRawHandle;
        let handle = child.as_raw_handle() as usize;
        let waited = unsafe { WaitForSingleObject(handle as *mut c_void, 2_000) };
        if waited == WAIT_TIMEOUT {
            unsafe { TerminateProcess(handle as *mut c_void, 1) };
        }
        let _ = child.wait();
    }
    if session_stop != 0 {
        unsafe {
            let _ = CloseHandle(HANDLE(session_stop as *mut c_void));
        };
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
            loop {
                let action = match rx.try_recv() {
                    Ok(action) => action,
                    Err(_) => break,
                };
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
    use super::{
        db_to_linear, desired_app_pids, dxgi_index_for_device, f32le_to_s16le,
        list_capture_devices, monitor_follow_decision, owed_frames, slugify_stem, u8_to_s16le,
        AudioSessionApp, PcmWriter, QualifyParams, HOUSEKEEPING_INTERVAL_MS,
        MONITOR_SWITCH_THROTTLE_SECS,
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
            .chunks_exact(2)
            .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        assert_eq!(samples, vec![32767, -32767, 0, 32767, 0]);

        let converted = u8_to_s16le(&[0, 128, 255]);
        let samples: Vec<i16> = converted
            .chunks_exact(2)
            .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        assert_eq!(samples, vec![-32768, 0, 32512]);
    }

    #[test]
    fn pcm_writer_rotates_timestamped_chunks() {
        let dir = std::env::temp_dir().join(format!(
            "cutgut-pcm-writer-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let mut writer = PcmWriter::new("microphone", &dir, 1000, 1).unwrap();
        let samples = vec![7u8; 1500 * 2];
        writer.write_s16le(&samples, 1500).unwrap();
        drop(writer);

        let chunks = cutgut::clipcap::list_pcm_chunks(&dir);
        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks[0].role, "microphone");
        assert_eq!(chunks[0].sample_rate, 1000);
        assert_eq!(chunks[0].channels, 1);
        assert_eq!(chunks[1].start_us - chunks[0].start_us, 1_000_000);
        assert_eq!(std::fs::metadata(&chunks[0].path).unwrap().len(), 2000);
        assert_eq!(std::fs::metadata(&chunks[1].path).unwrap().len(), 1000);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn monitor_follow_decision_table() {
        // Auto + foreground moved to another monitor + throttle elapsed:
        // switch (the clip's end then comes from the active monitor).
        assert!(monitor_follow_decision(true, false, Some(1), 0, 100, 0));
        // A pinned monitor never moves.
        assert!(!monitor_follow_decision(false, false, Some(1), 0, 100, 0));
        // CutGut's own windows never count as a reason to move.
        assert!(!monitor_follow_decision(true, true, Some(1), 0, 100, 0));
        // No foreground window to ask: stay.
        assert!(!monitor_follow_decision(true, false, None, 0, 100, 0));
        // Foreground still on the captured monitor: stay.
        assert!(!monitor_follow_decision(true, false, Some(0), 0, 100, 0));
        // Moved, but inside the throttle window: stay (checked again on
        // the next housekeeping pass).
        assert!(!monitor_follow_decision(true, false, Some(1), 0, 114, 100));
        // Exactly at the throttle boundary: switch.
        assert!(monitor_follow_decision(true, false, Some(1), 0, 115, 100));
    }

    #[test]
    fn monitor_follow_throttle_holds_across_housekeeping_passes() {
        // Simulated 5 s housekeeping passes: the foreground moves to
        // monitor 1 at t=1000 (capture follows), back to monitor 0 at
        // t=1020. The throttle holds the second switch until at least
        // t=1015 has passed, and once capture matches the foreground
        // monitor no further switches fire — no restart churn.
        let mut current = 0;
        let mut last_switch = 0;
        let mut switches = Vec::new();
        for now in (1000..=1030).step_by(5) {
            let fg = if now < 1020 { 1 } else { 0 };
            if monitor_follow_decision(true, false, Some(fg), current, now, last_switch) {
                switches.push(now);
                last_switch = now;
                current = fg;
            }
        }
        assert_eq!(switches, vec![1000, 1020]);
    }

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
    fn dxgi_index_matches_by_device_name() {
        let names = vec![
            "\\\\.\\DISPLAY1".to_string(),
            "\\\\.\\DISPLAY2".to_string(),
            "\\\\.\\DISPLAY3".to_string(),
        ];
        assert_eq!(dxgi_index_for_device("\\\\.\\DISPLAY1", &names), Some(0));
        assert_eq!(dxgi_index_for_device("\\\\.\\DISPLAY2", &names), Some(1));
        // Case-insensitive, like the GDI/DXGI device names themselves.
        assert_eq!(dxgi_index_for_device("\\\\.\\display3", &names), Some(2));
        // Unknown or unenumerated displays fall back to the caller.
        assert_eq!(dxgi_index_for_device("\\\\.\\DISPLAY9", &names), None);
        assert_eq!(dxgi_index_for_device("\\\\.\\DISPLAY1", &[]), None);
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
