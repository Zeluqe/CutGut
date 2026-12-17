//! One CutGut GUI instance per session.
//!
//! The first launch takes a named mutex and creates a named "activate"
//! event; additional launches find the mutex taken, set the event and
//! exit right away. The running instance waits on the event in a
//! background thread and treats it exactly like the tray icon's
//! "open" action (`TrayEvent::Open` plus a paint wake), so relaunching
//! the app brings its window back even when it is hidden to the tray.
//!
//! An older build has no mutex, so a fresh launch that finds an existing
//! CutGut window while the mutex is free activates that window instead
//! of starting a duplicate next to it.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::Sender;
use std::time::Duration;

use eframe::egui;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, HWND, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::System::Threading::{
    CreateEventW, CreateMutexW, OpenEventW, OpenProcess, ResetEvent, SetEvent, WaitForSingleObject,
    EVENT_MODIFY_STATE, PROCESS_SYNCHRONIZE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, SetForegroundWindow, ShowWindow, SW_RESTORE,
};

use crate::tray::TrayEvent;

static ACTIVATE_EVENT: AtomicUsize = AtomicUsize::new(0);

pub(crate) enum Acquire {
    /// This process is the (first) instance. The guard must be kept
    /// alive for the whole process lifetime: it owns the mutex handle.
    First(InstanceGuard),
    /// Another instance is already running (and was signaled); the
    /// caller should exit without starting the GUI or its recorder.
    AlreadyRunning,
}

/// Handles stay open for the process lifetime (the OS reclaims them at
/// exit); the fields exist so `acquire`'s result keeps them referenced.
#[allow(dead_code)]
pub(crate) struct InstanceGuard {
    _mutex: HANDLE,
    _event: HANDLE,
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn instance_names() -> (Vec<u16>, Vec<u16>, String) {
    // The suffix only exists so smoke tests can run an isolated pair of
    // instances next to the user's real one; unset in normal use, when
    // it also enables the older-build window check in `acquire`.
    let suffix = std::env::var("CUTGUT_SINGLE_INSTANCE_SUFFIX").unwrap_or_default();
    (
        wide(&format!("Local\\CutGutSingleInstanceMutex{suffix}")),
        wide(&format!("Local\\CutGutActivateInstance{suffix}")),
        suffix,
    )
}

fn find_main_window() -> Option<HWND> {
    let class_name = wide("Window Class");
    let title = wide("CutGut");
    // SAFETY: both name buffers are NUL-terminated (wide()) and live for
    // the call; a missing window yields None via the checked Result.
    unsafe { FindWindowW(PCWSTR(class_name.as_ptr()), PCWSTR(title.as_ptr())).ok() }
}

/// Last-resort activation for an instance that never listens on the
/// event (an older build): restore and foreground its window directly.
fn activate_window() {
    if let Some(hwnd) = find_main_window() {
        // SAFETY: `hwnd` came from FindWindowW above; if the older window
        // died in between, both calls simply fail on the stale handle.
        // The BOOL results are best-effort here by design — the caller's
        // own log line already records that this fallback was reached.
        unsafe {
            let _ = ShowWindow(hwnd, SW_RESTORE);
            let _ = SetForegroundWindow(hwnd);
        }
        crate::tray::wake_main_window();
    }
}

/// Tell the running instance to show itself, retrying while it is still
/// starting up (mutex taken, but the GUI/event not created yet).
fn signal_existing(event_name: &[u16]) {
    for _ in 0..50 {
        unsafe {
            // SAFETY: `event_name` is the caller's NUL-terminated name
            // buffer, alive for the call; the opened handle is closed
            // exactly once below, after the (checked) SetEvent attempt.
            if let Ok(event) = OpenEventW(EVENT_MODIFY_STATE, false, PCWSTR(event_name.as_ptr())) {
                if SetEvent(event).is_err() {
                    crate::log::write(
                        "single-instance",
                        "SetEvent on the running instance failed; retrying",
                    );
                }
                let _ = CloseHandle(event);
                crate::log::write(
                    "single-instance",
                    "signaled the running instance to show itself",
                );
                return;
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    crate::log::write(
        "single-instance",
        "running instance did not answer; activating its window directly",
    );
    activate_window();
}

/// Flag the portable self-update uses to hand this instance over to its
/// replacement (see `update::install_in_place`). The string is duplicated
/// there because `update` also compiles without the Windows-only
/// single-instance module; keep the two in sync.
pub(crate) const WAIT_FOR_PID_FLAG: &str = "--wait-for-pid";

/// The pid named by `--wait-for-pid <pid>` (or `--wait-for-pid=<pid>`),
/// when present and parseable.
pub(crate) fn wait_pid_from_args(args: &[String]) -> Option<u32> {
    let with_value = format!("{WAIT_FOR_PID_FLAG}=");
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == WAIT_FOR_PID_FLAG {
            if let Some(value) = iter.next().and_then(|value| value.parse().ok()) {
                return Some(value);
            }
        } else if let Some(value) = arg.strip_prefix(&with_value) {
            if let Ok(pid) = value.parse() {
                return Some(pid);
            }
        }
    }
    None
}

/// `args` with every `--wait-for-pid` hand-off removed (both the separate
/// and `=` forms, value included), preserving position 0 and the order of
/// everything else.
///
/// The replacement build is spawned with the flag prepended to the
/// original command line, but positional argv parsing downstream (the
/// "open with" video at index 1, the `--screenshot` layout) must see the
/// argv the user actually launched — otherwise the flag itself is taken
/// for a file path and the real video argument is missed. `update.rs`
/// has a twin of this filter for building the respawn command line; keep
/// the two spellings in sync.
pub(crate) fn strip_wait_for_pid(args: &[String]) -> Vec<String> {
    let with_value = format!("{WAIT_FOR_PID_FLAG}=");
    let mut cleaned = Vec::with_capacity(args.len());
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == WAIT_FOR_PID_FLAG {
            let _ = iter.next();
        } else if !arg.starts_with(&with_value) {
            cleaned.push(arg.clone());
        }
    }
    cleaned
}

/// Block until `pid` exits (bounded), so a freshly spawned replacement
/// build takes the single-instance mutex only after the old instance has
/// released it by exiting. Waiting *before* [`acquire`] matters: acquiring
/// first would signal the still-running old instance to show its window
/// and then bow out as `AlreadyRunning`, losing the restart.
///
/// Fails open in every direction: an unopenable pid (already gone) and a
/// timeout both proceed to `acquire`, matching this module's policy of
/// never bricking the app over its own bookkeeping.
pub(crate) fn wait_for_pid(pid: u32) {
    if pid == 0 || pid == std::process::id() {
        return;
    }
    // SAFETY: PROCESS_SYNCHRONIZE is the only access the wait below needs;
    // the handle is owned here and closed before returning.
    let handle = match unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) } {
        Ok(handle) => handle,
        Err(error) => {
            crate::log::write(
                "single-instance",
                format!("wait-for-pid {pid}: cannot open the old process ({error}); continuing"),
            );
            return;
        }
    };
    // SAFETY: `handle` comes from OpenProcess above and stays valid until
    // the CloseHandle below; the bounded wait only observes termination.
    let waited = unsafe { WaitForSingleObject(handle, 10_000) };
    // SAFETY: same owned handle as above; closed exactly once.
    let _ = unsafe { CloseHandle(handle) };
    if waited == WAIT_OBJECT_0 {
        crate::log::write(
            "single-instance",
            format!("wait-for-pid {pid}: the old process exited"),
        );
    } else {
        debug_assert_eq!(waited, WAIT_TIMEOUT);
        crate::log::write(
            "single-instance",
            format!("wait-for-pid {pid}: still running after 10 s; continuing anyway"),
        );
    }
}

pub(crate) fn acquire() -> Acquire {
    let (mutex_name, event_name, suffix) = instance_names();
    // SAFETY: name buffers are NUL-terminated (wide()) and live for the
    // whole block. CreateMutexW distinguishes created-vs-opened via
    // GetLastError == ERROR_ALREADY_EXISTS; every path below either closes
    // its handle exactly once (AlreadyRunning / older-window bow-out) or
    // moves it into InstanceGuard for the process lifetime (First). A
    // failed CreateEventW stores a null handle, which spawn_listener
    // treats as "no listener" — fail-open by design.
    unsafe {
        match CreateMutexW(None, false, PCWSTR(mutex_name.as_ptr())) {
            Ok(mutex) if GetLastError() == ERROR_ALREADY_EXISTS => {
                let _ = CloseHandle(mutex);
                signal_existing(&event_name);
                Acquire::AlreadyRunning
            }
            Ok(mutex) => {
                // The mutex was free, so no current build is running —
                // but an older one (which predates the mutex) may be.
                // Its window is already on screen; focus it and bow out
                // rather than open a second copy next to it.
                if suffix.is_empty() && find_main_window().is_some() {
                    crate::log::write(
                        "single-instance",
                        "existing CutGut window found; focusing it instead of launching a copy",
                    );
                    activate_window();
                    let _ = CloseHandle(mutex);
                    return Acquire::AlreadyRunning;
                }
                let event = CreateEventW(None, true, false, PCWSTR(event_name.as_ptr()))
                    .unwrap_or_default();
                ACTIVATE_EVENT.store(event.0 as usize, Ordering::SeqCst);
                Acquire::First(InstanceGuard {
                    _mutex: mutex,
                    _event: event,
                })
            }
            Err(error) => {
                // Fail open: a broken mutex must not brick the app.
                crate::log::write(
                    "single-instance",
                    format!("CreateMutexW failed ({error}); launching without the guard"),
                );
                Acquire::First(InstanceGuard {
                    _mutex: HANDLE::default(),
                    _event: HANDLE::default(),
                })
            }
        }
    }
}

/// Background thread of the first instance: each activation signal
/// becomes the same `Open` the tray icon sends, so a relaunch unhides
/// the window from the tray and focuses it when visible.
pub(crate) fn spawn_listener(tx: Sender<TrayEvent>, ctx: egui::Context) {
    let raw = ACTIVATE_EVENT.load(Ordering::SeqCst);
    if raw == 0 {
        return;
    }
    std::thread::spawn(move || {
        // SAFETY: `raw` is the activation event handle created in
        // `acquire` and kept open for the process lifetime by
        // InstanceGuard, so waiting/resetting it here cannot dangle while
        // the app runs. The event is manual-reset; ResetEvent below
        // consumes each signal before handling.
        let event = HANDLE(raw as *mut std::ffi::c_void);
        loop {
            let signaled = unsafe { WaitForSingleObject(event, u32::MAX) } == WAIT_OBJECT_0;
            if !signaled {
                std::thread::sleep(Duration::from_millis(50));
                continue;
            }
            // Consume the signal first so a launch landing while we
            // handle this one is not lost.
            if unsafe { ResetEvent(event) }.is_err() {
                crate::log::write(
                    "single-instance",
                    "ResetEvent failed; activation signal may repeat",
                );
                std::thread::sleep(Duration::from_millis(50));
            }
            if tx.send(TrayEvent::Open).is_err() {
                break;
            }
            ctx.request_repaint();
            crate::tray::wake_main_window();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wait_for_pid_parses_both_flag_forms() {
        let separate = vec![
            "CutGut.exe".to_string(),
            WAIT_FOR_PID_FLAG.to_string(),
            "4242".to_string(),
        ];
        assert_eq!(wait_pid_from_args(&separate), Some(4242));
        let joined = vec![
            "CutGut.exe".to_string(),
            format!("{WAIT_FOR_PID_FLAG}=4242"),
        ];
        assert_eq!(wait_pid_from_args(&joined), Some(4242));
        assert_eq!(wait_pid_from_args(&["CutGut.exe".to_string()]), None);
        assert_eq!(
            wait_pid_from_args(&["CutGut.exe".to_string(), WAIT_FOR_PID_FLAG.to_string()]),
            None
        );
        assert_eq!(
            wait_pid_from_args(&[
                "CutGut.exe".to_string(),
                WAIT_FOR_PID_FLAG.to_string(),
                "not-a-pid".to_string()
            ]),
            None
        );
    }

    #[test]
    fn strip_wait_for_pid_restores_the_original_argv_positions() {
        let exe = "CutGut.exe".to_string();
        // "Open with" a video, restarted by the updater: the video must be
        // back at index 1, where the app's positional parsing looks for it.
        let restarted = vec![
            exe.clone(),
            WAIT_FOR_PID_FLAG.to_string(),
            "4242".to_string(),
            "clip.mp4".to_string(),
        ];
        assert_eq!(
            strip_wait_for_pid(&restarted),
            vec![exe.clone(), "clip.mp4".to_string()]
        );
        // The joined form drops as a single token.
        let joined = vec![
            exe.clone(),
            format!("{WAIT_FOR_PID_FLAG}=4242"),
            "clip.mp4".to_string(),
        ];
        assert_eq!(
            strip_wait_for_pid(&joined),
            vec![exe.clone(), "clip.mp4".to_string()]
        );
        // The --screenshot layout (out at 2, subject at 3) survives intact.
        let shot = vec![
            exe.clone(),
            WAIT_FOR_PID_FLAG.to_string(),
            "4242".to_string(),
            "--screenshot".to_string(),
            "out.png".to_string(),
            "clip.mp4".to_string(),
        ];
        assert_eq!(
            strip_wait_for_pid(&shot),
            vec![
                exe.clone(),
                "--screenshot".to_string(),
                "out.png".to_string(),
                "clip.mp4".to_string()
            ]
        );
        // A plain restart leaves only the program name; untouched argv is
        // returned unchanged.
        let plain = vec![
            exe.clone(),
            WAIT_FOR_PID_FLAG.to_string(),
            "4242".to_string(),
        ];
        assert_eq!(strip_wait_for_pid(&plain), vec![exe.clone()]);
        let untouched = vec![
            exe.clone(),
            "--screenshot".to_string(),
            "out.png".to_string(),
        ];
        assert_eq!(strip_wait_for_pid(&untouched), untouched);
    }
}
