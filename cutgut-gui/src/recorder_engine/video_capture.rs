//! Video capture supervision for the recorder: process/monitor identity
//! helpers, the capture job object, orphan sweeping, the `ddagrab`
//! fallback ffmpeg launch and death watcher, native DXGI capture selection,
//! monitor following, and session teardown.

use super::*;
use windows::Win32::System::Threading::GetExitCodeProcess;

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
                        // Native DXGI capture feeds `-f rawvideo` into the same
                        // capture ffmpeg; match both input spellings, always
                        // together with this ring's ownership marker.
                        if (normalized.contains("ddagrab") || normalized.contains("rawvideo"))
                            && normalized.contains(&needle)
                        {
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
pub(crate) fn dxgi_output_device_names() -> Vec<String> {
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

/// Native coded size of DXGI output `idx` (`DesktopCoordinates`),
/// the same numbering `ddagrab`'s `output_idx` uses. `None` when the
/// output cannot be described — callers then code at whatever size
/// the session produces and let assembly reconcile.
pub(super) fn dxgi_output_resolution(idx: u32) -> Option<(u32, u32)> {
    // SAFETY: factory/adapter/output are COM smart pointers owned by
    // this fn and dropped at return.
    let factory = unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }.ok()?;
    let adapter = unsafe { factory.EnumAdapters(0) }.ok()?;
    let output = unsafe { adapter.EnumOutputs(idx) }.ok()?;
    let desc = unsafe { output.GetDesc() }.ok()?;
    let rect = desc.DesktopCoordinates;
    (rect.right > rect.left && rect.bottom > rect.top).then_some((
        (rect.right - rect.left) as u32,
        (rect.bottom - rect.top) as u32,
    ))
}

/// Normalized process key used by game detection: lowercase, `.exe`
/// stripped. `include` entries may be typed as `Chrome.exe` or `chrome`.
fn normalized_process_key(name: &str) -> String {
    let lower = name.trim().to_ascii_lowercase();
    lower
        .strip_suffix(".exe")
        .unwrap_or(&lower)
        .trim()
        .to_string()
}

/// Browsers, chat/companion apps, CutGut itself and launchers/shells:
/// they can cover a monitor (fullscreen video, maximized browser, Big
/// Picture) without being the game we want to capture. Explicitly never
/// a game, even when the user put one of them in `include`.
const NON_GAME_PROCESSES: &[&str] = &[
    // Browsers: YouTube, Gemini PWA, etc.
    "chrome",
    "google chrome",
    "msedge",
    "microsoft edge",
    "firefox",
    "opera",
    "brave",
    "vivaldi",
    "chromium",
    "arc",
    "iexplore",
    "waterfox",
    "librewolf",
    "zen",
    // Chat / companion apps.
    "discord",
    "discordptb",
    "discordcanary",
    "gemini",
    "spotify",
    // CutGut's own windows/processes.
    "cutgut-gui",
    "cutgut_gui",
    "cutgut_game",
    "cutgut",
    // Shell/desktop and game launchers that can go fullscreen.
    "explorer",
    "applicationframehost",
    "searchhost",
    "startmenuexperiencehost",
    "shellexperiencehost",
    "textinputhost",
    "steam",
    "steamwebhelper",
    "epicgameslauncher",
    "battle.net",
    "battle.net launcher",
    "riotclientux",
    "riotclientservices",
    "galaxyclient",
    "goggalaxy",
];

/// Known game executables (lowercase stems, no `.exe`). A process from
/// this list counts as a game even when its window is not fullscreen
/// (e.g. Overwatch in borderless windowed or a small launcher window).
const KNOWN_GAME_PROCESSES: &[&str] = &[
    "overwatch",
    "overwatch 2",
    "valorant",
    "valorant-win64-shipping",
    "cs2",
    "counter-strike 2",
    "minecraft",
    "javaw",
    "minecraftlauncher",
    "aimlabs",
    "aim lab",
    "among us",
    "paladins",
    "r5apex",
    "apex",
    "apexlegends",
    "fortnite",
    "fortniteclient-win64-shipping",
    "fortnitelauncher",
    "cyberpunk2077",
    "eldenring",
    "ffxiv",
    "ffxiv_dx11",
    "gta5",
    "gta3_de",
    "gtavc_de",
    "gta_sa_de",
    "league of legends",
    "leagueclient",
    "roblox",
    "robloxplayerbeta",
    "witcher3",
    "wow",
    "wowclassic",
    "dota2",
    "dota",
    "hl2",
    "how to fish",
    "aska",
    "rv there yet",
    "shift at midnight",
];

fn is_non_game_process(key: &str) -> bool {
    super::is_own_app_label(key) || NON_GAME_PROCESSES.contains(&key)
}

/// Whether a foreground window belongs to a game for monitor locking.
///
/// A process from the known-game table counts as a game; so does a
/// window covering its monitor (fullscreen or borderless). Browsers,
/// Discord, Gemini, Spotify, CutGut's own window and launchers are
/// explicitly excluded even if they are fullscreen. The per-app audio
/// include list (`audio_include_apps`) is deliberately NOT consulted
/// here: adding Spotify to audio capture must not make it a game that
/// blocks monitor switching. Pure, so the rules are unit-testable.
fn foreground_process_is_game(stem: &str, covers_monitor: bool) -> bool {
    let key = normalized_process_key(stem);
    if key.is_empty() {
        // Unknown/protected process name: only a full-monitor window is
        // a positive signal (the desktop and shell have readable names).
        return covers_monitor;
    }
    if is_non_game_process(&key) {
        return false;
    }
    if KNOWN_GAME_PROCESSES.contains(&key.as_str()) {
        return true;
    }
    covers_monitor
}

/// Window rectangle covers the monitor (fullscreen/borderless). A small
/// tolerance absorbs Windows' invisible maximized-window borders.
fn rect_covers_monitor(window: (i32, i32, i32, i32), monitor: (i32, i32, i32, i32)) -> bool {
    const TOLERANCE: i32 = 8;
    let (wl, wt, wr, wb) = window;
    let (ml, mt, mr, mb) = monitor;
    wr > wl
        && wb > wt
        && mr > ml
        && mb > mt
        && wl <= ml + TOLERANCE
        && wt <= mt + TOLERANCE
        && wr >= mr - TOLERANCE
        && wb >= mb - TOLERANCE
}

/// DXGI output index of the monitor containing `hwnd` — the same
/// numbering `ddagrab`'s `output_idx` uses, matched by device name
/// (`\\.\DISPLAYn` is identical in GDI and DXGI) rather than by
/// enumeration position, whose order differs between the two APIs.
/// `None` when there is no window to ask.
fn monitor_idx_for_window(hwnd: *mut c_void) -> Option<u32> {
    if hwnd.is_null() {
        return None;
    }
    // SAFETY: hwnd is non-null; MONITORINFOEXW.cbSize is preset; the
    // EnumDisplayMonitors callback receives &mut Vec<usize> (stack,
    // below) that outlives the call.
    unsafe {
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

/// DXGI output index of the monitor the foreground window is on.
fn foreground_monitor_idx() -> Option<u32> {
    let hwnd = unsafe { GetForegroundWindow() };
    monitor_idx_for_window(hwnd)
}

/// Whether the foreground window covers its monitor (fullscreen or
/// borderless). `false` when there is no foreground window or the
/// rectangle/monitor cannot be queried.
fn foreground_window_covers_monitor() -> bool {
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.is_null() {
        return false;
    }
    // SAFETY: hwnd is the live foreground window; GetMonitorInfoW fills
    // info and GetWindowRect fills rect.
    unsafe {
        let hmonitor = MonitorFromWindow(hwnd, 2 /* MONITOR_DEFAULTTONEAREST */);
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        if !GetMonitorInfoW(
            HMONITOR(hmonitor),
            &mut info as *mut MONITORINFOEXW as *mut MONITORINFO,
        )
        .as_bool()
        {
            return false;
        }
        let mut rect = WindowRect::default();
        if GetWindowRect(hwnd, &mut rect) == 0 {
            return false;
        }
        let monitor = info.monitorInfo.rcMonitor;
        rect_covers_monitor(
            (rect.left, rect.top, rect.right, rect.bottom),
            (monitor.left, monitor.top, monitor.right, monitor.bottom),
        )
    }
}

fn process_stem_lower(pid: u32) -> String {
    process_name(pid)
        .map(|name| normalized_process_key(&name))
        .unwrap_or_default()
}

fn own_process_stem() -> String {
    process_stem_lower(std::process::id())
}

fn foreground_is_own_process(pid: u32, stem_lower: &str, own_stem: &str) -> bool {
    pid == 0
        || pid == std::process::id()
        || super::is_own_app_label(stem_lower)
        || (!own_stem.is_empty() && stem_lower == own_stem)
}

/// DXGI output index of the monitor of the foreground game, if the
/// foreground window currently is a game. Used at session start so a
/// game already in front (or released from games-only gating) anchors
/// capture on its own monitor without waiting for a restart cycle.
pub(super) fn foreground_game_monitor() -> Option<u32> {
    let pid = foreground_pid();
    if pid == 0 {
        return None;
    }
    let own_stem = own_process_stem();
    let stem = process_stem_lower(pid);
    if foreground_is_own_process(pid, &stem, &own_stem) {
        return None;
    }
    let covers_monitor = foreground_window_covers_monitor();
    if !foreground_process_is_game(&stem, covers_monitor) {
        return None;
    }
    foreground_monitor_idx()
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

const CAPTURE_STDERR_TAIL_BYTES: usize = 64 * 1024;
const CAPTURE_STDERR_LOG_LINES: usize = 30;
const CAPTURE_STDERR_DRAIN_TIMEOUT: Duration = Duration::from_millis(500);

/// Stderr is drained continuously so FFmpeg cannot block on a full pipe.
/// Keep only a bounded tail in memory for the unexpected-exit report.
#[derive(Debug, Default)]
pub(super) struct CaptureStderrState {
    tail: Vec<u8>,
    done: bool,
}

impl CaptureStderrState {
    fn reset(&mut self) {
        self.tail.clear();
        self.done = false;
    }

    fn push(&mut self, bytes: &[u8]) {
        self.tail.extend_from_slice(bytes);
        if self.tail.len() > CAPTURE_STDERR_TAIL_BYTES {
            let excess = self.tail.len() - CAPTURE_STDERR_TAIL_BYTES;
            self.tail.drain(..excess);
        }
    }

    fn finish(&mut self) {
        self.done = true;
    }
}

fn pipe_capture_stderr(
    mut reader: std::process::ChildStderr,
    log_path: PathBuf,
    state: Arc<Mutex<CaptureStderrState>>,
) {
    use std::io::Read as _;
    let _ = std::thread::Builder::new()
        .name("cutgut-capture-stderr".into())
        .spawn(move || {
            let mut buffer = [0u8; 64 * 1024];
            loop {
                match reader.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(count) => {
                        let _ = crate::log::append_bytes(&log_path, &buffer[..count]);
                        state.lock().unwrap().push(&buffer[..count]);
                    }
                }
            }
            state.lock().unwrap().finish();
        });
}

/// Returns the last stderr lines, waiting briefly for the reader to reach
/// EOF after process death. The deadline is important if a grandchild
/// inherited the pipe and keeps it open.
fn capture_stderr_tail(shared: &Shared) -> String {
    let deadline = std::time::Instant::now() + CAPTURE_STDERR_DRAIN_TIMEOUT;
    let bytes = loop {
        let state = shared.capture_stderr.lock().unwrap();
        if state.done || std::time::Instant::now() >= deadline {
            break state.tail.clone();
        }
        drop(state);
        std::thread::sleep(Duration::from_millis(10));
    };
    let text = String::from_utf8_lossy(&bytes);
    let mut lines: Vec<&str> = text.lines().collect();
    // If the byte cap truncated the stream, the first line may be a
    // fragment; do not present it as a complete FFmpeg diagnostic.
    if bytes.len() >= CAPTURE_STDERR_TAIL_BYTES && !lines.is_empty() {
        lines.remove(0);
    }
    let skip = lines.len().saturating_sub(CAPTURE_STDERR_LOG_LINES);
    lines[skip..].join("\n")
}

fn log_capture_stderr(shared: &Shared, context: &str) {
    let tail = capture_stderr_tail(shared);
    if tail.is_empty() {
        engine_log(&format!("{context}; stderr: <empty>"));
    } else {
        engine_log(&format!("{context}; stderr tail:\n{tail}"));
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
    shared.capture_stderr.lock().unwrap().reset();
    let mut command = cutgut::ffmpeg::command(ffmpeg_path);
    command
        .args(args)
        .stdin(std::process::Stdio::piped())
        // The encoded stream is read from the pipe by the capture reader
        // thread and buffered in RAM — recording writes nothing to disk.
        .stdout(std::process::Stdio::piped())
        // Always drain stderr, even when the rotating log cannot be
        // written: a full pipe must never stall the capture process.
        .stderr(std::process::Stdio::piped());
    engine_log("spawning capture ffmpeg");
    let child = match command.spawn() {
        Ok(mut child) => {
            if let Some(stderr) = child.stderr.take() {
                pipe_capture_stderr(stderr, log_path, Arc::clone(&shared.capture_stderr));
            } else {
                shared.capture_stderr.lock().unwrap().finish();
            }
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

/// One sealed unit of the in-RAM replay buffer: a fragmented-MP4
/// fragment (`moof`+`mdat`, AV1/HEVC) or a ~0.5 s MPEG-TS bundle
/// (H.264), with the wall-clock span `[start_us, end_us)` it covers.
/// AV1 bundles also carry their capture session's header (`ftyp` +
/// `moov`, shared via `Arc`) so assembly can rebuild standalone
/// segment files at clip time; `session_start` is the ring index of
/// the session's first bundle (its `init-<session_start>.mp4` name).
#[derive(Clone)]
pub(super) struct VideoBundle {
    pub(super) index: u64,
    pub(super) session_start: u64,
    pub(super) start_us: i64,
    pub(super) end_us: i64,
    /// Coded size of this bundle's session (the buffer target when
    /// the session scaled to it, else the monitor's native size;
    /// 0 when the DXGI size query failed). Assembly compares sizes
    /// across picked bundles as a safety net against a mid-clip
    /// resolution change.
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) header: Option<Arc<Vec<u8>>>,
    pub(super) data: Arc<Vec<u8>>,
}

/// Boxes the capture pipe in order: session header (`ftyp`, `moov`, plus
/// anything else before the first fragment) is collected once, then every
/// `moof`+`mdat` pair is emitted as one fragment tagged with a clone of
/// the header. Feeds may split boxes anywhere; an incomplete tail box
/// waits for the next feed (and is dropped at EOF). The 64-bit largesize
/// form is understood; a corrupt size resyncs by dropping one byte.
/// One emitted fMP4 fragment: the session header to pair with it (if
/// the init segment arrived) and the `moof`+`mdat` bytes.
type Fmp4Fragment = (Option<Arc<Vec<u8>>>, Vec<u8>);

struct Fmp4Parser {
    buf: Vec<u8>,
    header_bytes: Vec<u8>,
    header: Option<Arc<Vec<u8>>>,
    fragment: Vec<u8>,
    in_fragment: bool,
}

impl Fmp4Parser {
    fn new() -> Self {
        Self {
            buf: Vec::new(),
            header_bytes: Vec::new(),
            header: None,
            fragment: Vec::new(),
            in_fragment: false,
        }
    }

    fn feed(&mut self, data: &[u8]) -> Vec<Fmp4Fragment> {
        self.buf.extend_from_slice(data);
        let mut emitted = Vec::new();
        loop {
            if self.buf.len() < 8 {
                break;
            }
            let size32 = u32::from_be_bytes([self.buf[0], self.buf[1], self.buf[2], self.buf[3]]);
            let (size, header_len) = if size32 == 1 {
                if self.buf.len() < 16 {
                    break;
                }
                let large = u64::from_be_bytes(self.buf[8..16].try_into().unwrap());
                (large as usize, 16usize)
            } else if size32 == 0 {
                // Box extends to EOF — never in a live fragment stream;
                // wait for more (it will be dropped at EOF).
                break;
            } else {
                (size32 as usize, 8usize)
            };
            if size < header_len {
                // Corrupt size: resync by one byte rather than wedging.
                self.buf.drain(..1);
                continue;
            }
            if self.buf.len() < size {
                break;
            }
            let ty = [self.buf[4], self.buf[5], self.buf[6], self.buf[7]];
            let body: Vec<u8> = self.buf.drain(..size).collect();
            match &ty {
                b"ftyp" => {
                    if self.in_fragment {
                        self.fragment.extend_from_slice(&body);
                    } else {
                        // A fresh init segment: any earlier header is stale.
                        self.header_bytes.clear();
                        self.header = None;
                        self.header_bytes.extend_from_slice(&body);
                    }
                }
                b"moov" => {
                    if self.in_fragment {
                        self.fragment.extend_from_slice(&body);
                    } else {
                        self.header_bytes.extend_from_slice(&body);
                        self.header = Some(Arc::new(std::mem::take(&mut self.header_bytes)));
                    }
                }
                b"moof" => {
                    self.in_fragment = true;
                    self.fragment.extend_from_slice(&body);
                }
                b"mdat" => {
                    self.fragment.extend_from_slice(&body);
                    if self.in_fragment {
                        emitted.push((self.header.clone(), std::mem::take(&mut self.fragment)));
                    } else {
                        self.fragment.clear();
                    }
                    self.in_fragment = false;
                }
                _ => {
                    if self.in_fragment || self.header.is_some() {
                        self.fragment.extend_from_slice(&body);
                    } else {
                        self.header_bytes.extend_from_slice(&body);
                    }
                }
            }
        }
        emitted
    }
}

/// Cuts the H.264 MPEG-TS pipe into ~0.5 s bundles at packet boundaries.
/// Timestamps inside the TS stream are continuous (no reset), so the
/// bundles reassemble byte-for-byte at clip time; bundles only need
/// wall-clock spans for audio cutting. A partial packet at EOF is
/// dropped.
struct TsBundler {
    buf: Vec<u8>,
    since_us: Option<i64>,
}

const TS_PACKET_BYTES: usize = 188;

impl TsBundler {
    fn new() -> Self {
        Self {
            buf: Vec::new(),
            since_us: None,
        }
    }

    fn feed(&mut self, data: &[u8], now_us: i64) -> Vec<Vec<u8>> {
        if self.buf.is_empty() {
            self.since_us = Some(now_us);
        }
        self.buf.extend_from_slice(data);
        let mut sealed = Vec::new();
        while self.buf.len() >= TS_PACKET_BYTES {
            let started = self.since_us.unwrap_or(now_us);
            if now_us - started < clipcap::SEGMENT_US {
                break;
            }
            let whole = self.buf.len() / TS_PACKET_BYTES * TS_PACKET_BYTES;
            sealed.push(self.buf.drain(..whole).collect());
            self.since_us = if self.buf.is_empty() {
                None
            } else {
                Some(now_us)
            };
        }
        sealed
    }

    /// The unsealed tail at session end: whole packets buffered but
    /// not yet worth a half-second bundle. Returns them as one final
    /// bundle; a trailing partial packet is dropped (it can never be
    /// completed). The caller seals this only on a clean stop — on
    /// an error death the tail may end mid-PES and stays dropped.
    fn finish(&mut self) -> Option<Vec<u8>> {
        let whole = self.buf.len() / TS_PACKET_BYTES * TS_PACKET_BYTES;
        self.since_us = None;
        if whole == 0 {
            None
        } else {
            Some(self.buf.drain(..whole).collect())
        }
    }
}

/// Seals one complete bundle into the shared RAM buffer: assigns its
/// ring index, stamps the wall-clock span against the previous
/// bundle's end, records the `SegmentTiming`, and prunes bundles
/// older than the keep window (time-based, then the byte ceiling).
#[allow(clippy::too_many_arguments)]
fn seal_bundle(
    shared: &Shared,
    session_start: &mut Option<u64>,
    prev_end_us: &mut Option<i64>,
    keep_us: i64,
    width: u32,
    height: u32,
    header: Option<Arc<Vec<u8>>>,
    data: Vec<u8>,
) {
    let end_us = unix_micros_now();
    record_foreground_sample(shared, end_us, keep_us);
    let index = shared.next_video_index.fetch_add(1, Ordering::SeqCst);
    let start_of_session = *session_start.get_or_insert(index);
    let start_us = prev_end_us.unwrap_or(end_us - clipcap::SEGMENT_US);
    *prev_end_us = Some(end_us);
    let bundle = VideoBundle {
        index,
        session_start: start_of_session,
        start_us,
        end_us,
        width,
        height,
        header,
        data: Arc::new(data),
    };
    shared
        .segment_timings
        .lock()
        .unwrap()
        .push(clipcap::SegmentTiming {
            index,
            start_us,
            end_us,
        });
    let mut bundles = shared.video_bundles.lock().unwrap();
    bundles.push_back(bundle);
    let cutoff = unix_micros_now() - keep_us;
    while bundles.front().is_some_and(|front| front.end_us < cutoff) {
        bundles.pop_front();
    }
    // Hard byte ceiling on top of the time window.
    prune_to_byte_cap(&mut bundles, RAM_BUFFER_MAX_BYTES);
}

/// Drains one capture session's stdout pipe into the shared RAM buffer:
/// seals each fragment/bundle with its wall-clock span, records the
/// matching `SegmentTiming`, and prunes bundles older than the keep
/// window. Runs until the pipe closes (ffmpeg exit or teardown); the
/// death watcher owns restart decisions.
///
/// At pipe close the unsealed tail is kept only when the session
/// ended cleanly (teardown signalled `session_stop` before stopping
/// ffmpeg — monitor switch, Smart Idle Pause, recorder stop) and the
/// watcher did not record this session as failed: the TS bundler's
/// buffered whole packets seal as one short final bundle, so a clean
/// restart no longer truncates the last fraction of a second. On an
/// error death (access lost, unexpected exit) the tail may end
/// mid-PES and is dropped, and assembly additionally excludes the
/// failed session's last sealed bundle. AV1 fragments need no such
/// flush: the muxer completes the in-flight fragment before a clean
/// exit, so anything the parser still holds at EOF is incomplete.
#[allow(clippy::too_many_arguments)]
pub(super) fn spawn_capture_reader(
    shared: Arc<Shared>,
    mut stdout: std::process::ChildStdout,
    av1: bool,
    keep_us: i64,
    session_stop: usize,
    session_start_index: u64,
    width: u32,
    height: u32,
) {
    std::thread::spawn(move || {
        use std::io::Read;
        let mut parser = Fmp4Parser::new();
        let mut bundler = TsBundler::new();
        let mut session_start: Option<u64> = None;
        let mut prev_end_us: Option<i64> = None;
        let mut chunk = vec![0u8; 64 * 1024];
        loop {
            let read = match stdout.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => n,
                Err(error) => {
                    engine_log(&format!("capture reader: pipe read failed: {error}"));
                    break;
                }
            };
            let now_us = unix_micros_now();
            let sealed: Vec<Fmp4Fragment> = if av1 {
                parser.feed(&chunk[..read])
            } else {
                bundler
                    .feed(&chunk[..read], now_us)
                    .into_iter()
                    .map(|bytes| (None, bytes))
                    .collect()
            };
            for (header, data) in sealed {
                seal_bundle(
                    &shared,
                    &mut session_start,
                    &mut prev_end_us,
                    keep_us,
                    width,
                    height,
                    header,
                    data,
                );
            }
        }
        // SAFETY: session_stop is this session's event, signalled by
        // teardown before ffmpeg is stopped and closed only after the
        // session is reaped; a zero-timeout probe here is read-only.
        let teardown_signalled =
            unsafe { WaitForSingleObject(session_stop as *mut c_void, 0) } == WAIT_OBJECT_0;
        let recorded_failed = shared
            .failed_session_starts
            .lock()
            .unwrap()
            .contains(&session_start_index);
        if teardown_signalled && !recorded_failed && !av1 {
            if let Some(bytes) = bundler.finish() {
                let kept = bytes.len();
                seal_bundle(
                    &shared,
                    &mut session_start,
                    &mut prev_end_us,
                    keep_us,
                    width,
                    height,
                    None,
                    bytes,
                );
                engine_log(&format!(
                    "capture reader: clean stop, sealed {kept} tail bytes as the final bundle"
                ));
            }
        }
        engine_log("capture reader: pipe closed");
    });
}

/// Whether a foreground window counts as "the desktop" for games-only
/// recording: no foreground window, the shell itself, or an
/// unidentified pid. Pure, so the table is unit-testable.
fn is_desktop_label(pid: u32, stem: &str) -> bool {
    pid == 0 || stem.is_empty() || stem.eq_ignore_ascii_case("explorer")
}

/// True while nothing a user would call a game/app is in the foreground.
pub(super) fn foreground_is_desktop() -> bool {
    let (pid, stem) = foreground_label();
    is_desktop_label(pid, &stem)
}

/// Hard ceiling for the in-RAM video buffer, on top of the time-based
/// keep window: at high bitrates (long clip setting, 4K) 512 MB
/// arrives well before the time window does. Oldest bundles drop
/// first — the take is always the newest footage.
pub(super) const RAM_BUFFER_MAX_BYTES: u64 = 512 * 1024 * 1024;

fn bundle_bytes(bundle: &VideoBundle) -> u64 {
    bundle.data.len() as u64
        + bundle
            .header
            .as_ref()
            .map_or(0, |header| header.len() as u64)
}

/// Drops oldest bundles until the buffer fits `cap` bytes. Returns
/// how many bundles were dropped.
pub(super) fn prune_to_byte_cap(bundles: &mut VecDeque<VideoBundle>, cap: u64) -> usize {
    let mut total: u64 = bundles.iter().map(bundle_bytes).sum();
    let mut dropped = 0;
    while total > cap {
        let Some(front) = bundles.pop_front() else {
            break;
        };
        total -= bundle_bytes(&front);
        dropped += 1;
    }
    dropped
}

/// Detector tick: the cheap checks (last input, foreground, lock
/// state) run at this cadence; the WASAPI scans run every fifth tick
/// (500 ms) and their result is cached between scans.
const IDLE_TICK_MS: u32 = 100;
const IDLE_AUDIO_SCAN_EVERY_TICKS: u32 = 5;
/// Inactivity tolerated before capture pauses (Smart Idle Pause).
const IDLE_PAUSE_AFTER_MS: i64 = 15_000;
/// Audio at/above this level counts as activity: a Discord voice
/// call (render side), game audio, or the user speaking into the
/// mic (capture side). -50 dBFS sits well above meter noise and
/// silence padding, well below speech.
const IDLE_AUDIO_THRESHOLD_DB: f32 = -50.0;

/// Monotonic millisecond tick — the same clock `LASTINPUTINFO::dwTime`
/// is measured in.
fn tick_count_ms() -> i64 {
    // SAFETY: plain tick query, no arguments.
    unsafe { windows::Win32::System::SystemInformation::GetTickCount64() as i64 }
}

/// Milliseconds since the last keyboard/mouse input, or `None` when
/// the query fails. The subtraction wraps in 32 bits so the age
/// stays correct across the 49-day tick wrap.
fn last_input_age_ms(now_ms: i64) -> Option<i64> {
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    let mut info = LASTINPUTINFO {
        cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    // SAFETY: info is a valid, correctly-sized out-param slot.
    let ok = unsafe { GetLastInputInfo(&mut info) };
    if ok.as_bool() {
        Some((now_ms as u32).wrapping_sub(info.dwTime) as i64)
    } else {
        None
    }
}

/// Whether the interactive session is locked (Win+L / secure
/// desktop): the input desktop is then the "Winlogon" desktop.
fn workstation_locked() -> bool {
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::StationsAndDesktops::{
        CloseDesktop, GetUserObjectInformationW, OpenInputDesktop, DESKTOP_ACCESS_FLAGS,
        DESKTOP_CONTROL_FLAGS, UOI_NAME,
    };
    // SAFETY: the desktop handle comes from OpenInputDesktop (Err on
    // failure), is used only inside this call, and is closed exactly
    // once; the name buffer is sized from the first call's reported
    // requirement. HDESK and HANDLE wrap the same pointer type.
    unsafe {
        let Ok(desktop) =
            OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_ACCESS_FLAGS(0))
        else {
            return false;
        };
        let hobj = HANDLE(desktop.0);
        let mut needed = 0u32;
        let _ = GetUserObjectInformationW(hobj, UOI_NAME, None, 0, Some(&mut needed));
        let mut wide = vec![0u16; (needed as usize / 2) + 1];
        let locked = GetUserObjectInformationW(
            hobj,
            UOI_NAME,
            Some(wide.as_mut_ptr() as *mut c_void),
            needed,
            Some(&mut needed),
        )
        .is_ok()
            && String::from_utf16_lossy(&wide)
                .trim_end_matches('\0')
                .eq_ignore_ascii_case("Winlogon");
        let _ = CloseDesktop(desktop);
        locked
    }
}

/// What the idle detector decided this tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum IdleAction {
    None,
    /// Stop the capture process (GPU may idle), keep the RAM buffer.
    Pause,
    /// Activity returned: restart capture at full FPS.
    Wake,
}

/// Pure Smart Idle Pause state machine (the clock is injected, so
/// the pause/wake timing is unit-testable). `active_now` is the OR
/// of every activity signal (recent input, foreground game/app,
/// audible output, mic signal); a locked session overrides it.
struct IdleTracker {
    last_active_ms: i64,
    paused: bool,
}

impl IdleTracker {
    fn new(now_ms: i64) -> Self {
        Self {
            last_active_ms: now_ms,
            paused: false,
        }
    }

    fn tick(
        &mut self,
        now_ms: i64,
        enabled: bool,
        has_child: bool,
        active_now: bool,
        locked: bool,
    ) -> IdleAction {
        if !enabled {
            // Feature off: never pause; a tracker paused by an
            // earlier enabled period wakes immediately.
            self.last_active_ms = now_ms;
            if self.paused {
                self.paused = false;
                return IdleAction::Wake;
            }
            return IdleAction::None;
        }
        if active_now && !locked {
            self.last_active_ms = now_ms;
            if self.paused {
                self.paused = false;
                return IdleAction::Wake;
            }
            return IdleAction::None;
        }
        if self.paused || !has_child {
            // Already paused, or no capture process to pause (a
            // gated games-only session waiting for focus is owned
            // by the housekeeping retry, not by this detector).
            return IdleAction::None;
        }
        if locked || now_ms - self.last_active_ms >= IDLE_PAUSE_AFTER_MS {
            self.paused = true;
            IdleAction::Pause
        } else {
            IdleAction::None
        }
    }
}

/// Smart Idle Pause detector (process-lifetime thread). Every 100 ms
/// it asks whether the machine is active — input within 15 s, a
/// game/app in the foreground, audible render audio (Discord voice,
/// game audio) or mic signal above -50 dBFS. After 15 s without any
/// of those, or when the session locks, it stops the capture FFmpeg
/// so the GPU can drop to idle (P8) — the RAM buffer is kept
/// untouched. The next activity (mouse move, a voice on Discord,
/// speaking into the mic) wakes capture at full FPS and new bundles
/// splice onto the buffered footage.
pub(super) fn spawn_idle_detector(shared: Arc<Shared>) {
    let stop_event = shared.stop_event;
    // SAFETY: the thread waits only on the Shared-owned stop event
    // (signalled at shutdown); every other query is a plain Win32 /
    // WASAPI call whose COM apartment the audio helpers own.
    std::thread::spawn(move || {
        let threshold = super::audio_capture::db_to_linear(IDLE_AUDIO_THRESHOLD_DB);
        let mut tracker = IdleTracker::new(tick_count_ms());
        let mut audio_active = false;
        let mut tick_no = 0u32;
        loop {
            let waited = unsafe { WaitForSingleObject(stop_event as *mut c_void, IDLE_TICK_MS) };
            if waited == WAIT_OBJECT_0 {
                break;
            }
            tick_no += 1;
            let snapshot = {
                let guard = shared.engine.lock().unwrap();
                guard.as_ref().map(|engine| {
                    (
                        engine.config.pause_on_idle,
                        engine.config.microphone_id.clone(),
                        engine.ffmpeg_child.is_some(),
                    )
                })
            };
            let Some((enabled, mic_id, has_child)) = snapshot else {
                continue;
            };
            if tick_no.is_multiple_of(IDLE_AUDIO_SCAN_EVERY_TICKS) {
                // WASAPI scans are the expensive checks; 500 ms is
                // far below human perception for a wake, and the
                // capture restart itself takes longer than that.
                audio_active = super::audio_capture::list_audio_session_apps()
                    .iter()
                    .any(|session| session.peak >= threshold)
                    || super::audio_capture::capture_peak_linear(&mic_id)
                        .is_some_and(|peak| peak >= threshold);
            }
            let now_ms = tick_count_ms();
            let input_recent =
                last_input_age_ms(now_ms).is_some_and(|age| age < IDLE_PAUSE_AFTER_MS);
            let (fg_pid, fg_stem) = foreground_label();
            let fg_active = !is_desktop_label(fg_pid, &fg_stem);
            let active_now = input_recent || fg_active || audio_active;
            match tracker.tick(now_ms, enabled, has_child, active_now, workstation_locked()) {
                IdleAction::Pause => {
                    engine_log(
                        "idle pause: 15 s without input or audio activity (or locked); stopping capture, RAM buffer kept",
                    );
                    post_action(Action::PauseCapture);
                }
                IdleAction::Wake => {
                    // The respawn backoff is for dying encoders, not
                    // for a deliberate wake: resume promptly.
                    shared.respawn_delay_ms.store(250, Ordering::SeqCst);
                    engine_log("activity detected: resuming capture at full FPS");
                    post_action(Action::RestartCapture);
                }
                IdleAction::None => {}
            }
        }
    });
}

/// Watches one capture ffmpeg process handle: a genuine death (the
/// classic case being Desktop Duplication access lost inside an
/// exclusive-fullscreen game) schedules a restart with backoff; an
/// intentional teardown is told apart via the stop/session events.
pub(super) fn spawn_capture_watcher(
    shared: Arc<Shared>,
    ffmpeg_handle: usize,
    session_stop: usize,
    session_start: u64,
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
            // Record the failed session BEFORE posting the restart:
            // the pump's teardown then signals this session's stop
            // event, and both the reader's tail decision and clip
            // assembly rely on this list already naming the session.
            // Assembly drops its final sealed bundle (the tail the
            // dying encoder may have truncated on the pipe).
            {
                let mut failed = shared_watcher.failed_session_starts.lock().unwrap();
                if !failed.contains(&session_start) {
                    failed.push(session_start);
                }
            }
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
            let mut exit_code = 0u32;
            let exit_status =
                GetExitCodeProcess(HANDLE(watcher_handle as *mut c_void), &mut exit_code)
                    .map(|_| exit_code.to_string())
                    .unwrap_or_else(|error| format!("unavailable: {error}"));
            engine_log(&format!(
                "capture ffmpeg exited unexpectedly (streak {streak}, exit status {exit_status}); scheduling restart"
            ));
            log_capture_stderr(&shared_watcher, "capture ffmpeg");
            if streak == 1 {
                warn(
                    "Desktop capture stopped (exclusive-fullscreen games can block it). Retrying automatically; if clips stay empty in that mode, switch the game to borderless windowed.",
                );
            }
            post_action(Action::RestartCapture);
        }
    });
}

/// State for auto-monitor locking. A candidate is valid only while the
/// same foreground window remains on the same different monitor and the
/// capture session has not changed monitors. `game_lock_monitor` pins
/// capture to the monitor of the game once a game was seen there; a
/// non-game Alt-Tab (browser/Discord/Gemini/editor on another monitor)
/// must not move capture away.
#[derive(Debug, Default)]
pub(super) struct MonitorFollowState {
    candidate: Option<MonitorFollowCandidate>,
    game_lock_monitor: Option<u32>,
}

#[derive(Debug)]
struct MonitorFollowCandidate {
    current_monitor: u32,
    target_monitor: u32,
    since_us: i64,
    is_game: bool,
}

impl MonitorFollowState {
    /// Clears only the transient debounce candidate; the game monitor
    /// lock survives session restarts (switching to the game's monitor
    /// tears down and respawns capture on the same engine record).
    pub(super) fn clear(&mut self) {
        self.candidate = None;
    }

    pub(super) fn locked_game_monitor(&self) -> Option<u32> {
        self.game_lock_monitor
    }
}

/// Game-aware auto-monitor decision.
///
/// Two independent states:
/// * `game_lock_monitor` remembers where the game lives and is only set
///   by a foreground game — a Discord/browser visit never overwrites it.
/// * the transient `candidate` debounce can temporarily move capture to
///   another **clicked/focused** foreground window (never pointer hover;
///   this function only sees foreground-window changes) when the native
///   DXGI backend is active (`native_hot_switch`), after 2 s of
///   uninterrupted focus. Returning to the game on `game_lock_monitor`
///   switches back after the short 400 ms game debounce.
///
/// In legacy `ddagrab` mode (`native_hot_switch == false`) a game lock
/// still prevents non-game moves, and without a lock the opt-in
/// `follow_focus` keeps the old 3 s debounce + 15 s throttle — no extra
/// restart gaps on clicks into Discord.
/// * CutGut's own window is always ignored.
#[allow(clippy::too_many_arguments)]
fn monitor_lock_decision(
    state: &mut MonitorFollowState,
    auto: bool,
    follow_focus: bool,
    native_hot_switch: bool,
    foreground_is_own_window: bool,
    foreground_is_game: bool,
    foreground_monitor: Option<u32>,
    current_monitor: u32,
    now_us: i64,
    last_switch_us: i64,
) -> Option<u32> {
    if !auto {
        state.clear();
        return None;
    }
    let Some(fg_monitor) = foreground_monitor else {
        state.clear();
        return None;
    };
    if foreground_is_own_window {
        state.clear();
        return None;
    }

    if foreground_is_game {
        if fg_monitor == current_monitor {
            state.game_lock_monitor = Some(fg_monitor);
            state.clear();
            return None;
        }
        let candidate_matches = state.candidate.as_ref().is_some_and(|candidate| {
            candidate.current_monitor == current_monitor
                && candidate.target_monitor == fg_monitor
                && candidate.is_game
                && now_us >= candidate.since_us
        });
        if !candidate_matches {
            state.candidate = Some(MonitorFollowCandidate {
                current_monitor,
                target_monitor: fg_monitor,
                since_us: now_us,
                is_game: true,
            });
            return None;
        }
        let since_us = state
            .candidate
            .as_ref()
            .map(|candidate| candidate.since_us)
            .unwrap_or(now_us);
        // Game switches deliberately ignore the 15 s non-game throttle.
        if now_us.saturating_sub(since_us) >= GAME_MONITOR_DEBOUNCE_US {
            state.clear();
            state.game_lock_monitor = Some(fg_monitor);
            return Some(fg_monitor);
        }
        return None;
    }

    // Non-game foreground. Native DXGI mode can temporarily follow the
    // clicked window to another monitor without touching the game lock;
    // legacy ddagrab keeps the previous game-lock stay / opt-in follow.
    if native_hot_switch {
        if fg_monitor == current_monitor {
            state.clear();
            return None;
        }
        let candidate_matches = state.candidate.as_ref().is_some_and(|candidate| {
            candidate.current_monitor == current_monitor
                && candidate.target_monitor == fg_monitor
                && !candidate.is_game
                && now_us >= candidate.since_us
        });
        if !candidate_matches {
            state.candidate = Some(MonitorFollowCandidate {
                current_monitor,
                target_monitor: fg_monitor,
                since_us: now_us,
                is_game: false,
            });
            return None;
        }
        let since_us = state
            .candidate
            .as_ref()
            .map(|candidate| candidate.since_us)
            .unwrap_or(now_us);
        if now_us.saturating_sub(since_us) >= TEMP_MONITOR_DEBOUNCE_US {
            state.clear();
            // Deliberately do not modify `game_lock_monitor`.
            return Some(fg_monitor);
        }
        return None;
    }

    // Legacy ddagrab: a game lock keeps capture on the game's monitor.
    if state.game_lock_monitor.is_some() {
        state.clear();
        return None;
    }

    if !follow_focus || fg_monitor == current_monitor {
        state.clear();
        return None;
    }

    let candidate_matches = state.candidate.as_ref().is_some_and(|candidate| {
        candidate.current_monitor == current_monitor
            && candidate.target_monitor == fg_monitor
            && !candidate.is_game
            && now_us >= candidate.since_us
    });
    if !candidate_matches {
        state.candidate = Some(MonitorFollowCandidate {
            current_monitor,
            target_monitor: fg_monitor,
            since_us: now_us,
            is_game: false,
        });
        return None;
    }
    let since_us = state
        .candidate
        .as_ref()
        .map(|candidate| candidate.since_us)
        .unwrap_or(now_us);
    let debounce_elapsed = now_us.saturating_sub(since_us) >= MONITOR_FOLLOW_DEBOUNCE_US;
    // Zero means that no switch has happened yet (also keeps deterministic
    // tests with small synthetic timestamps useful).
    let throttle_elapsed =
        last_switch_us <= 0 || now_us.saturating_sub(last_switch_us) >= MONITOR_SWITCH_THROTTLE_US;
    if debounce_elapsed && throttle_elapsed {
        state.clear();
        Some(fg_monitor)
    } else {
        None
    }
}

pub(super) fn maybe_follow_monitor(shared: &Shared) {
    let (auto, follow_focus, native_hot_switch, current, has_child) = {
        let mut guard = shared.engine.lock().unwrap();
        match guard.as_mut() {
            Some(engine) => {
                let native_hot_switch = engine.native_capture.is_some();
                // Only the DXGI thread's confirmed active output counts;
                // a requested switch is not treated as complete early.
                if let Some(native) = engine.native_capture.as_ref() {
                    let active = native.active_output_idx();
                    if active != engine.monitor_idx {
                        engine.monitor_idx = active;
                    }
                }
                (
                    engine.config.monitor_idx == u32::MAX,
                    engine.config.monitor_follow_focus,
                    native_hot_switch,
                    engine.monitor_idx,
                    engine.ffmpeg_child.is_some(),
                )
            }
            None => return,
        }
    };
    if !auto {
        shared.monitor_follow.lock().unwrap().clear();
        return;
    }
    // A gated games-only session has no capture to move yet; following
    // now would only churn restarts before the first game appears.
    if !has_child {
        shared.monitor_follow.lock().unwrap().clear();
        return;
    }
    let fg_pid = foreground_pid();
    let own_stem = own_process_stem();
    let fg_stem = process_stem_lower(fg_pid);
    let foreground_is_own_window = foreground_is_own_process(fg_pid, &fg_stem, &own_stem);
    let fg_monitor = foreground_monitor_idx();
    let foreground_is_game = !foreground_is_own_window
        && foreground_process_is_game(&fg_stem, foreground_window_covers_monitor());
    let now_us = unix_micros_now();
    // If native DXGI capture is active and foreground returns to the currently captured output while a switch is pending, cancel the pending switch.
    let should_cancel = {
        let mut guard = shared.engine.lock().unwrap();
        match guard.as_mut() {
            Some(engine) => {
                native_hot_switch && fg_monitor == Some(current) && engine.native_capture.is_some()
            }
            None => false,
        }
    };
    if should_cancel {
        let cancelled = {
            let guard = shared.engine.lock().unwrap();
            guard
                .as_ref()
                .and_then(|engine| engine.native_capture.as_ref())
                .is_some_and(|native| native.cancel_pending_output_switch(current))
        };
        if cancelled {
            engine_log(&format!(
                "auto monitor: foreground returned to current output {}; cancelling pending switch",
                current
            ));
            shared
                .last_monitor_switch_us
                .store(now_us, Ordering::SeqCst);
        }
        return;
    }
    let target = {
        let mut state = shared.monitor_follow.lock().unwrap();
        monitor_lock_decision(
            &mut state,
            auto,
            follow_focus,
            native_hot_switch,
            foreground_is_own_window,
            foreground_is_game,
            fg_monitor,
            current,
            now_us,
            shared.last_monitor_switch_us.load(Ordering::SeqCst),
        )
    };
    let Some(fg_monitor) = target else {
        return;
    };
    shared
        .last_monitor_switch_us
        .store(now_us, Ordering::SeqCst);
    let reason = if foreground_is_game {
        "game"
    } else {
        "temporary window"
    };
    // Native DXGI capture hot-switches its output_idx in place: FFmpeg
    // keeps running, the QPC timeline stays anchored and the last frame
    // is repeated while the new duplication is created.
    let hot_switched = {
        let mut guard = shared.engine.lock().unwrap();
        match guard.as_mut() {
            Some(engine) => {
                if let Some(native) = engine.native_capture.as_ref() {
                    native.request_output_switch(fg_monitor);
                    // Do NOT overwrite engine.monitor_idx here: the DXGI
                    // thread publishes active_output_idx only after the
                    // new duplication is actually installed (or rolled back).
                    true
                } else {
                    false
                }
            }
            None => false,
        }
    };
    if hot_switched {
        engine_log(&format!(
            "auto monitor: {reason} is on output {fg_monitor}, capture was on {current}; requesting native DXGI hot-switch"
        ));
        return;
    }
    // Legacy ddagrab path: restart the capture session (the ring splices
    // over it); only game switches or opted-in follow reach here.
    engine_log(&format!(
        "auto monitor: {reason} is on output {fg_monitor}, capture was on {current}; restarting capture there"
    ));
    post_action(Action::RestartCapture);
}

/// Polls the auto-monitor path. Housekeeping remains at its cheap 5 s
/// cadence; this thread makes the 400 ms game / 3 s non-game debounce
/// actual elapsed time.
pub(super) fn spawn_monitor_follow(shared: Arc<Shared>, session_stop: usize) {
    std::thread::spawn(move || {
        loop {
            // SAFETY: the session event is owned by the capture session and
            // remains alive until teardown signals it; a closed/failed wait
            // ends this thread instead of spinning.
            let waited =
                unsafe { WaitForSingleObject(session_stop as *mut c_void, MONITOR_FOLLOW_POLL_MS) };
            if waited != WAIT_TIMEOUT {
                break;
            }
            maybe_follow_monitor(&shared);
        }
    });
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
    let (session_stop, stdin, child, mut native) = {
        let mut guard = shared.engine.lock().unwrap();
        match guard.as_mut() {
            Some(engine) => (
                std::mem::replace(&mut engine.session_stop, 0),
                engine.ffmpeg_stdin.take(),
                engine.ffmpeg_child.take(),
                engine.native_capture.take(),
            ),
            None => (0, None, None, None),
        }
    };
    if let Some(native) = native.as_ref() {
        native.signal_stop();
    }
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
    // The native DXGI feeder owns FFmpeg's stdin; join it only after the
    // child is gone so a blocked pipe write cannot hold teardown open.
    if let Some(mut native) = native.take() {
        native.join();
    }
    if session_stop != 0 {
        unsafe {
            let _ = CloseHandle(HANDLE(session_stop as *mut c_void));
        };
    }
}

#[cfg(test)]
mod tests {
    use super::{
        dxgi_index_for_device, foreground_process_is_game, is_desktop_label, monitor_lock_decision,
        prune_to_byte_cap, rect_covers_monitor, Fmp4Parser, IdleAction, IdleTracker,
        MonitorFollowState, TsBundler, VideoBundle, TS_PACKET_BYTES,
    };
    use std::collections::VecDeque;
    use std::sync::Arc;

    fn bx(ty: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut out = ((payload.len() + 8) as u32).to_be_bytes().to_vec();
        out.extend_from_slice(ty);
        out.extend_from_slice(payload);
        out
    }

    #[test]
    fn fmp4_parser_pairs_fragments_with_session_header_across_splits() {
        let ftyp = bx(b"ftyp", b"isomiso2");
        let moov = bx(b"moov", b"mvhd\0\0\0\0");
        let frag1 = [bx(b"moof", b"\x01\x02"), bx(b"mdat", b"AAAA")].concat();
        let frag2 = [bx(b"moof", b"\x03"), bx(b"mdat", b"BBBBBB")].concat();
        let mut stream = ftyp.clone();
        stream.extend_from_slice(&moov);
        stream.extend_from_slice(&frag1);
        stream.extend_from_slice(&frag2);
        // Feed in awkward 7-byte chunks: boxes split mid-header and
        // mid-payload must still parse into exactly header+fragment.
        let mut parser = Fmp4Parser::new();
        let mut emitted = Vec::new();
        for chunk in stream.chunks(7) {
            emitted.extend(parser.feed(chunk));
        }
        assert_eq!(emitted.len(), 2);
        let mut expect_header = ftyp;
        expect_header.extend_from_slice(&moov);
        assert_eq!(
            emitted[0].0.as_deref().map(|v| v.as_slice()),
            Some(expect_header.as_slice())
        );
        assert_eq!(emitted[0].1, frag1);
        assert_eq!(emitted[1].1, frag2);
        assert_eq!(
            emitted[1].0.as_deref().map(|v| v.as_slice()),
            Some(expect_header.as_slice())
        );
    }

    #[test]
    fn fmp4_parser_holds_incomplete_tail_until_completed() {
        let mut parser = Fmp4Parser::new();
        let moof = bx(b"moof", b"x");
        let mdat = bx(b"mdat", b"yy");
        let mut stream = bx(b"ftyp", b"f");
        stream.extend_from_slice(&bx(b"moov", b"m"));
        stream.extend_from_slice(&moof);
        stream.extend_from_slice(&mdat[..5]);
        // Partial mdat: nothing emitted yet (the stream stays open).
        assert!(parser.feed(&stream).is_empty());
        let emitted = parser.feed(&mdat[5..]);
        assert_eq!(emitted.len(), 1);
        let mut expect_frag = moof;
        expect_frag.extend_from_slice(&mdat);
        assert_eq!(emitted[0].1, expect_frag);
    }

    #[test]
    fn ts_bundler_finish_seals_the_unsealed_tail() {
        let packet = |tag: u8| {
            let mut p = vec![0x47u8; TS_PACKET_BYTES];
            p[1] = tag;
            p
        };
        let mut bundler = TsBundler::new();
        // 0.3 s of packets: nothing seals on the half-second grid…
        assert!(bundler.feed(&packet(7), 0).is_empty());
        assert!(bundler.feed(&packet(8), 300_000).is_empty());
        // …but finish() returns both whole packets as the final
        // bundle (the clean-stop path seals it instead of truncating
        // the last fraction of a second before a monitor switch).
        let tail = bundler.finish().expect("tail");
        assert_eq!(tail.len(), 2 * TS_PACKET_BYTES);
        assert_eq!(tail[1], 7);
        assert_eq!(tail[TS_PACKET_BYTES + 1], 8);
        // A partial packet never seals, and an empty bundler has no tail.
        assert!(bundler.feed(&packet(9)[..50], 900_000).is_empty());
        assert_eq!(bundler.finish(), None);
    }

    #[test]
    fn ts_bundler_seals_whole_packets_after_half_a_second() {
        let packet = |tag: u8| {
            let mut p = vec![0x47u8; TS_PACKET_BYTES];
            p[1] = tag;
            p
        };
        let mut bundler = TsBundler::new();
        assert!(bundler.feed(&packet(1), 0).is_empty());
        assert!(bundler.feed(&packet(2), 400_000).is_empty());
        // Past the 0.5 s mark the buffered whole packets seal as one
        // bundle, partial trailing packet excluded.
        let partial = &packet(4)[..100];
        let sealed = bundler.feed(&[packet(3), partial.to_vec()].concat(), 600_000);
        assert_eq!(sealed.len(), 1);
        assert_eq!(sealed[0].len(), 3 * TS_PACKET_BYTES);
        assert_eq!(sealed[0][1], 1);
        assert_eq!(sealed[0][TS_PACKET_BYTES + 1], 2);
        assert_eq!(sealed[0][2 * TS_PACKET_BYTES + 1], 3);
        // The remainder (100 bytes of packet 4 plus packet 5) seals
        // once another half second has passed, at a packet boundary
        // measured from the original stream start: only whole packets
        // come out, so the 100-byte stub delays packet 5's sealing
        // until it is completed by a later feed.
        assert!(bundler.feed(&packet(5), 800_000).is_empty());
        let sealed = bundler.feed(&packet(6), 1_200_000);
        assert_eq!(sealed.len(), 1);
        // Bundles cut at 188-byte multiples of the buffered bytes, so
        // concatenated bundles reproduce the exact TS stream even
        // though a bundle boundary can fall mid-packet. Packet 4's
        // sync+tag lead this bundle.
        assert_eq!(sealed[0].len(), TS_PACKET_BYTES * 2);
        assert_eq!(sealed[0][0], 0x47);
        assert_eq!(sealed[0][1], 4);
    }

    #[test]
    fn desktop_label_table() {
        assert!(is_desktop_label(0, ""));
        assert!(is_desktop_label(0, "game"));
        assert!(is_desktop_label(1234, ""));
        assert!(is_desktop_label(1234, "explorer"));
        assert!(is_desktop_label(1234, "Explorer"));
        assert!(!is_desktop_label(1234, "Counter-Strike 2"));
        assert!(!is_desktop_label(1234, "explorer.exe"));
    }

    #[test]
    fn idle_tracker_pause_wake_table() {
        // (now, enabled, has_child, active_now, locked) -> action
        let mut tracker = IdleTracker::new(0);
        let tick =
            |t: &mut IdleTracker, now: i64, active: bool| t.tick(now, true, true, active, false);
        // Activity keeps resetting the idle clock.
        assert_eq!(tick(&mut tracker, 0, true), IdleAction::None);
        assert_eq!(tick(&mut tracker, 5_000, true), IdleAction::None);
        // 14.999 s of silence: still capturing.
        assert_eq!(tick(&mut tracker, 19_999, false), IdleAction::None);
        // 15 s+ of silence: pause exactly once.
        assert_eq!(tick(&mut tracker, 20_000, false), IdleAction::Pause);
        assert_eq!(tick(&mut tracker, 30_000, false), IdleAction::None);
        // Any activity (mouse, voice, mic) wakes immediately.
        assert_eq!(tick(&mut tracker, 31_000, true), IdleAction::Wake);
        assert_eq!(tick(&mut tracker, 32_000, true), IdleAction::None);
        // Second sleep/wake cycle behaves the same.
        assert_eq!(tick(&mut tracker, 47_000, false), IdleAction::Pause);
        assert_eq!(tick(&mut tracker, 48_000, true), IdleAction::Wake);
    }

    #[test]
    fn idle_tracker_lock_and_disabled_overrides() {
        let mut tracker = IdleTracker::new(0);
        assert_eq!(tracker.tick(0, true, true, true, false), IdleAction::None);
        // Locked pauses at once even with activity signals present.
        assert_eq!(
            tracker.tick(1_000, true, true, true, true),
            IdleAction::Pause
        );
        // Still locked + active: stays paused (lock wins).
        assert_eq!(
            tracker.tick(2_000, true, true, true, true),
            IdleAction::None
        );
        // Unlock with activity: wake.
        assert_eq!(
            tracker.tick(3_000, true, true, true, false),
            IdleAction::Wake
        );
        // Pause again via silence, then disabling wakes.
        assert_eq!(
            tracker.tick(20_000, true, true, false, false),
            IdleAction::Pause
        );
        assert_eq!(
            tracker.tick(21_000, false, true, false, false),
            IdleAction::Wake
        );
        assert_eq!(
            tracker.tick(60_000, false, true, false, false),
            IdleAction::None
        );
        // No capture process (gated games-only wait): never pauses.
        let mut gated = IdleTracker::new(0);
        assert_eq!(
            gated.tick(1_000_000, true, false, false, false),
            IdleAction::None
        );
    }

    #[test]
    fn prune_to_byte_cap_drops_oldest_first() {
        fn sized(index: u64, bytes: usize, header_bytes: Option<usize>) -> VideoBundle {
            VideoBundle {
                index,
                start_us: 0,
                end_us: 0,
                session_start: 0,
                width: 1920,
                height: 1080,
                header: header_bytes.map(|n| Arc::new(vec![0u8; n])),
                data: Arc::new(vec![0u8; bytes]),
            }
        }
        // 4 x 300 B data + one 400 B header = 1600 B total; cap 800
        // must drop the two oldest (1000 B incl. header) and keep
        // header bytes counted.
        let mut bundles: VecDeque<VideoBundle> = vec![
            sized(0, 300, Some(400)),
            sized(1, 300, None),
            sized(2, 300, None),
            sized(3, 300, None),
        ]
        .into();
        assert_eq!(prune_to_byte_cap(&mut bundles, 800), 2);
        let kept: Vec<u64> = bundles.iter().map(|b| b.index).collect();
        assert_eq!(kept, vec![2, 3]);
        // Under the cap: nothing drops.
        assert_eq!(prune_to_byte_cap(&mut bundles, 10_000), 0);
        assert_eq!(bundles.len(), 2);
    }

    #[test]
    fn game_detection_excludes_browsers_discord_gemini_and_cutdown() {
        // Fullscreen browsers/chat/own window are never games, even when
        // listed in the audio include list (that list is deliberately not
        // part of game detection).
        assert!(!foreground_process_is_game("Chrome.exe", true));
        assert!(!foreground_process_is_game("msedge", true));
        assert!(!foreground_process_is_game("firefox", true));
        assert!(!foreground_process_is_game("discord", true));
        assert!(!foreground_process_is_game("Gemini", true));
        assert!(!foreground_process_is_game("cutgut-gui", true));
        assert!(!foreground_process_is_game("cutgut_game", true));
        // Spotify in audio include must not block the monitor as a game,
        // whether windowed or maximized/fullscreen.
        assert!(!foreground_process_is_game("Spotify.exe", false));
        assert!(!foreground_process_is_game("Spotify", true));
        // Known games count even without fullscreen; a full-monitor
        // unknown app counts via the fullscreen heuristic.
        assert!(foreground_process_is_game("Overwatch.exe", false));
        assert!(foreground_process_is_game("UnknownGame", true));
        assert!(!foreground_process_is_game("UnknownApp", false));
    }

    #[test]
    fn fullscreen_window_coverage_tolerates_maximized_borders() {
        assert!(rect_covers_monitor((0, 0, 1920, 1080), (0, 0, 1920, 1080)));
        // A maximized window extends slightly outside the monitor.
        assert!(rect_covers_monitor(
            (-8, -8, 1928, 1088),
            (0, 0, 1920, 1080)
        ));
        assert!(!rect_covers_monitor((0, 0, 1280, 720), (0, 0, 1920, 1080)));
        // A window on the other monitor does not cover this one.
        assert!(!rect_covers_monitor(
            (1920, 0, 3840, 1080),
            (0, 0, 1920, 1080)
        ));
    }

    #[test]
    fn browser_on_monitor_2_then_game_on_monitor_1_switches() {
        let mut state = MonitorFollowState::default();
        // Initial session: only the desktop/YouTube browser on monitor 2.
        assert_eq!(
            monitor_lock_decision(
                &mut state,
                true,
                false,
                false,
                false,
                false,
                Some(2),
                2,
                0,
                0
            ),
            None
        );
        // User starts/clicks a game on monitor 1: short 400 ms debounce,
        // then capture moves there and locks.
        assert_eq!(
            monitor_lock_decision(
                &mut state,
                true,
                false,
                false,
                false,
                true,
                Some(1),
                2,
                1_000_000,
                0
            ),
            None
        );
        assert_eq!(
            monitor_lock_decision(
                &mut state,
                true,
                false,
                false,
                false,
                true,
                Some(1),
                2,
                1_399_999,
                0
            ),
            None
        );
        assert_eq!(
            monitor_lock_decision(
                &mut state,
                true,
                false,
                false,
                false,
                true,
                Some(1),
                2,
                1_400_000,
                0
            ),
            Some(1)
        );
        assert_eq!(state.locked_game_monitor(), Some(1));
    }

    #[test]
    fn legacy_ddagrab_game_lock_ignores_clicked_discord_on_other_monitor() {
        let mut state = MonitorFollowState::default();
        // Legacy ddagrab path: game on monitor 1 is captured there.
        assert_eq!(
            monitor_lock_decision(&mut state, true, true, false, false, true, Some(1), 1, 0, 0),
            None
        );
        assert_eq!(state.locked_game_monitor(), Some(1));
        // Clicking Discord/YT/Gemini on monitor 2 must not move capture
        // (a restart would leave a gap in the replay ring).
        for now_us in [1_000_000, 4_000_000, 10_000_000, 20_000_000] {
            assert_eq!(
                monitor_lock_decision(
                    &mut state,
                    true,
                    true,
                    false,
                    false,
                    false,
                    Some(2),
                    1,
                    now_us,
                    0
                ),
                None
            );
            assert_eq!(state.locked_game_monitor(), Some(1));
        }
        // CutGut's own window on monitor 2 is ignored as well.
        assert_eq!(
            monitor_lock_decision(
                &mut state,
                true,
                true,
                false,
                true,
                false,
                Some(2),
                1,
                21_000_000,
                0
            ),
            None
        );
        assert_eq!(state.locked_game_monitor(), Some(1));
    }

    #[test]
    fn native_hot_switch_follows_clicked_discord_then_returns_to_game() {
        let mut state = MonitorFollowState::default();
        // Game on monitor 0: lock it. Battle.net (non-game) on the same
        // monitor keeps capture there.
        assert_eq!(
            monitor_lock_decision(&mut state, true, false, true, false, true, Some(0), 0, 0, 0),
            None
        );
        assert_eq!(state.locked_game_monitor(), Some(0));
        assert_eq!(
            monitor_lock_decision(
                &mut state,
                true,
                false,
                true,
                false,
                false,
                Some(0),
                0,
                1_000_000,
                0
            ),
            None
        );
        assert_eq!(state.locked_game_monitor(), Some(0));

        // Click Discord on monitor 1: temporary hot-switch after 2 s of
        // uninterrupted focus, without overwriting the game lock.
        assert_eq!(
            monitor_lock_decision(
                &mut state,
                true,
                false,
                true,
                false,
                false,
                Some(1),
                0,
                10_000_000,
                0
            ),
            None
        );
        assert_eq!(
            monitor_lock_decision(
                &mut state,
                true,
                false,
                true,
                false,
                false,
                Some(1),
                0,
                11_999_999,
                0
            ),
            None
        );
        assert_eq!(
            monitor_lock_decision(
                &mut state,
                true,
                false,
                true,
                false,
                false,
                Some(1),
                0,
                12_000_000,
                0
            ),
            Some(1)
        );
        assert_eq!(state.locked_game_monitor(), Some(0));

        // Staying on Discord monitor 1 after the temporary switch does
        // not schedule another move.
        assert_eq!(
            monitor_lock_decision(
                &mut state,
                true,
                false,
                true,
                false,
                false,
                Some(1),
                1,
                13_000_000,
                12_000_000
            ),
            None
        );

        // Returning to the game on monitor 0 switches back in 400 ms.
        assert_eq!(
            monitor_lock_decision(
                &mut state,
                true,
                false,
                true,
                false,
                true,
                Some(0),
                1,
                20_000_000,
                12_000_000
            ),
            None
        );
        assert_eq!(
            monitor_lock_decision(
                &mut state,
                true,
                false,
                true,
                false,
                true,
                Some(0),
                1,
                20_399_999,
                12_000_000
            ),
            None
        );
        assert_eq!(
            monitor_lock_decision(
                &mut state,
                true,
                false,
                true,
                false,
                true,
                Some(0),
                1,
                20_400_000,
                12_000_000
            ),
            Some(0)
        );
        assert_eq!(state.locked_game_monitor(), Some(0));
    }

    #[test]
    fn game_switch_bypasses_non_game_follow_throttle() {
        let mut state = MonitorFollowState::default();
        // Legacy non-game follow switches to monitor 1 at t = 5 s.
        assert_eq!(
            monitor_lock_decision(
                &mut state,
                true,
                true,
                false,
                false,
                false,
                Some(1),
                0,
                2_000_000,
                0
            ),
            None
        );
        assert_eq!(
            monitor_lock_decision(
                &mut state,
                true,
                true,
                false,
                false,
                false,
                Some(1),
                0,
                5_000_000,
                0
            ),
            Some(1)
        );
        let current = 1;
        let last_switch_us = 5_000_000;
        // A game on monitor 0 appears 500 ms later: the 15 s throttle
        // from the non-game switch must not hold it back.
        assert_eq!(
            monitor_lock_decision(
                &mut state,
                true,
                true,
                false,
                false,
                true,
                Some(0),
                current,
                5_500_000,
                last_switch_us
            ),
            None
        );
        assert_eq!(
            monitor_lock_decision(
                &mut state,
                true,
                true,
                false,
                false,
                true,
                Some(0),
                current,
                5_900_000,
                last_switch_us
            ),
            Some(0)
        );
        assert_eq!(state.locked_game_monitor(), Some(0));
    }

    #[test]
    fn cutgut_own_window_never_moves_capture() {
        let mut state = MonitorFollowState::default();
        for now_us in [0, 1_000_000, 4_000_000, 10_000_000] {
            assert_eq!(
                monitor_lock_decision(
                    &mut state,
                    true,
                    true,
                    true,
                    true,
                    false,
                    Some(2),
                    0,
                    now_us,
                    0
                ),
                None
            );
        }
        assert_eq!(state.locked_game_monitor(), None);
    }

    #[test]
    fn non_game_focus_never_moves_capture_with_follow_off() {
        let mut state = MonitorFollowState::default();
        // Legacy default (follow off): even a non-game window that
        // remains on monitor 1 must never request a restart — only a
        // game can move capture.
        for now_us in [0, 1_000_000, 2_000_000, 3_000_000, 10_000_000] {
            assert_eq!(
                monitor_lock_decision(
                    &mut state,
                    true,
                    false,
                    false,
                    false,
                    false,
                    Some(1),
                    0,
                    now_us,
                    0
                ),
                None
            );
        }
    }

    #[test]
    fn monitor_follow_requires_three_continuous_seconds() {
        let mut state = MonitorFollowState::default();
        let decide = |state: &mut MonitorFollowState, now_us| {
            monitor_lock_decision(
                state,
                true,
                true,
                false,
                false,
                false,
                Some(1),
                0,
                now_us,
                0,
            )
        };
        assert_eq!(decide(&mut state, 0), None);
        assert_eq!(decide(&mut state, 1_000_000), None);
        assert_eq!(decide(&mut state, 2_000_000), None);
        assert_eq!(decide(&mut state, 2_999_999), None);
        assert_eq!(decide(&mut state, 3_000_000), Some(1));
    }

    #[test]
    fn monitor_follow_debounce_resets_when_focus_leaves() {
        let mut state = MonitorFollowState::default();
        assert_eq!(
            monitor_lock_decision(
                &mut state,
                true,
                true,
                false,
                false,
                false,
                Some(1),
                0,
                0,
                0
            ),
            None
        );
        assert_eq!(
            monitor_lock_decision(
                &mut state,
                true,
                true,
                false,
                false,
                false,
                Some(1),
                0,
                2_000_000,
                0
            ),
            None
        );
        // Returning to the captured monitor cancels the candidate. The
        // next visit to monitor 1 starts a fresh 3 s interval.
        assert_eq!(
            monitor_lock_decision(
                &mut state,
                true,
                true,
                false,
                false,
                false,
                Some(0),
                0,
                2_500_000,
                0
            ),
            None
        );
        assert_eq!(
            monitor_lock_decision(
                &mut state,
                true,
                true,
                false,
                false,
                false,
                Some(1),
                0,
                3_000_000,
                0
            ),
            None
        );
        assert_eq!(
            monitor_lock_decision(
                &mut state,
                true,
                true,
                false,
                false,
                false,
                Some(1),
                0,
                5_999_999,
                0
            ),
            None
        );
        assert_eq!(
            monitor_lock_decision(
                &mut state,
                true,
                true,
                false,
                false,
                false,
                Some(1),
                0,
                6_000_000,
                0
            ),
            Some(1)
        );
    }

    #[test]
    fn monitor_follow_throttle_still_prevents_restart_churn() {
        let mut state = MonitorFollowState::default();
        let mut current = 0;
        let mut last_switch_us = 0;
        let mut switches = Vec::new();
        for now_s in (100..=130).step_by(5) {
            let fg = if now_s < 120 { 1 } else { 0 };
            let now_us = now_s * 1_000_000;
            if let Some(target) = monitor_lock_decision(
                &mut state,
                true,
                true,
                false,
                false,
                false,
                Some(fg),
                current,
                now_us,
                last_switch_us,
            ) {
                switches.push(now_s);
                last_switch_us = now_us;
                current = target;
            }
        }
        // Five-second samples turn the 3 s debounce into a switch on the
        // next sample; the 15 s throttle still holds the return switch.
        assert_eq!(switches, vec![105, 125]);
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
