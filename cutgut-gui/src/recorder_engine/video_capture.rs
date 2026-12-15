//! Video capture supervision for the recorder: process/monitor identity
//! helpers, the capture job object, orphan sweeping, the `ddagrab`
//! ffmpeg launch and death watcher, monitor following, and session
//! teardown.

use super::*;

#[repr(C)]
pub(super) struct ProcessEntry32W {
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
pub(super) fn sweep_orphan_captures(ring_dir: &Path) {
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
pub(super) fn create_capture_job() -> usize {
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

/// Full image path of `pid` (limited-information query), or `None`
/// when the process is gone or not accessible to us.
pub(super) fn process_exe_path(pid: u32) -> Option<PathBuf> {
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

pub(super) fn process_name(pid: u32) -> Option<String> {
    let full = process_exe_path(pid)?;
    Some(
        full.file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| full.to_string_lossy().into_owned()),
    )
}

pub(super) fn foreground_pid() -> u32 {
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

pub(super) fn foreground_label() -> (u32, String) {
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

pub(super) fn resolve_monitor(config: &RecorderConfig) -> u32 {
    if config.monitor_idx != u32::MAX {
        return config.monitor_idx;
    }
    foreground_monitor_idx().unwrap_or(0)
}

pub(super) fn find_process_pid(exe_name: &str) -> u32 {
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
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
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

pub(super) fn run_ffmpeg_probe(ffmpeg: &str, codec: &str) -> bool {
    let args = clipcap::encoder_probe_args(codec);
    match cutgut::ffmpeg::command(ffmpeg).args(&args).output() {
        Ok(output) => output.status.success(),
        Err(_) => false,
    }
}

/// Spawns the `ddagrab` capture ffmpeg for one session and enrols it in
/// the capture job object. On spawn failure the session stop event is
/// signalled and closed, a shutdown is posted, and `None` is returned
/// (audio threads belong to the manager and keep running).
pub(super) fn spawn_capture_ffmpeg(
    shared: &Shared,
    ffmpeg_path: &str,
    args: &[String],
    session_stop: usize,
) -> Option<std::process::Child> {
    let log_path = crate::settings::config_dir().join("recorder-ffmpeg.log");
    let ffmpeg_stderr = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path);
    let mut command = cutgut::ffmpeg::command(ffmpeg_path);
    command
        .args(args)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null());
    if let Ok(file) = ffmpeg_stderr {
        command.stderr(std::process::Stdio::from(file));
    }
    engine_log("spawning capture ffmpeg");
    let child = match command.spawn() {
        Ok(child) => {
            assign_capture_to_job(shared, &child);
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
            return None;
        }
    };
    Some(child)
}

/// Watches one capture ffmpeg process handle: a genuine death (the
/// classic case being Desktop Duplication access lost inside an
/// exclusive-fullscreen game) schedules a restart with backoff; an
/// intentional teardown is told apart via the stop/session events.
pub(super) fn spawn_capture_watcher(
    shared: Arc<Shared>,
    ffmpeg_handle: usize,
    session_stop: usize,
) {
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

pub(super) fn maybe_follow_monitor(shared: &Shared) {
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

/// Ends the current capture session (audio threads, housekeeping, ffmpeg)
/// while keeping the engine record (config, codec, labels) so a restart
/// can bring the same session back up. The session stop event is signalled
/// *before* ffmpeg is touched, which is how the watcher thread tells an
/// intentional teardown from a genuine ffmpeg death.
pub(super) fn teardown_session(shared: &Shared) {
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

#[cfg(test)]
mod tests {
    use super::{dxgi_index_for_device, monitor_follow_decision};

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
}
