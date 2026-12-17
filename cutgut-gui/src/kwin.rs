//! Hide-to-tray on Wayland.
//!
//! winit cannot unmap a Wayland window (`set_visible` is a no-op and
//! `set_minimized(false)` is ignored), so the window can leave the screen but
//! never come back on its own. KWin's scripting API on the session bus can do
//! both, so the window asks the compositor to minimize it and drop it from the
//! taskbar and the switcher, and to undo all three when the tray reopens it.
//!
//! `show_if_minimized` is what wakes a hidden window: a minimized surface gets
//! no frame callbacks, so egui cannot run the frame that would handle a tray
//! event until the compositor has raised the window again.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// What the compositor did with a request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// KWin ran the script over this process' windows.
    Applied,
    /// No KWin scripting to talk to (`dbus-send` missing, no `org.kde.KWin`
    /// on the bus, or no answer in time).
    Unavailable,
}

/// Whether this process runs on a Wayland session, where winit can neither
/// unmap nor un-minimize the window on its own.
pub fn wayland_session() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some()
}

/// Undoes `hide`. KWin 6 has no `workspace_setActiveWindow`; assigning
/// `workspace.activeWindow` is what raises and focuses the window.
const SHOW: &str = "w.skipTaskbar = false; w.skipSwitcher = false; w.minimized = false; workspace.activeWindow = w;";

pub fn hide() -> Outcome {
    if !wayland_session() {
        return Outcome::Unavailable;
    }
    run("w.skipTaskbar = true; w.skipSwitcher = true; w.minimized = true;")
}

pub fn show() -> Outcome {
    if !wayland_session() {
        return Outcome::Unavailable;
    }
    run(SHOW)
}

/// `show` for a window that may already be on screen: a visible window is left
/// alone, so waking the app never steals focus from whatever the user is doing.
pub fn show_if_minimized() -> Outcome {
    if !wayland_session() {
        return Outcome::Unavailable;
    }
    run(&format!("if (w.minimized) {{ {SHOW} }}"))
}

fn run(actions: &str) -> Outcome {
    let Ok(path) = write_script(actions) else {
        return Outcome::Unavailable;
    };
    // A fresh plugin name per run: KWin refuses to load a second script under
    // a name that is still loaded.
    let name = format!("cutgut-window-{}", unique());
    let loaded = call("loadScript", &[&path.to_string_lossy(), &name]);
    let started = if loaded == Some(true) {
        call("start", &[])
    } else {
        None
    };
    let _ = call("unloadScript", &[&name]);
    let _ = std::fs::remove_file(&path);
    if started == Some(true) {
        Outcome::Applied
    } else {
        Outcome::Unavailable
    }
}

fn write_script(actions: &str) -> std::io::Result<PathBuf> {
    let path = std::env::temp_dir().join(format!(
        "cutgut-kwin-{}-{}.js",
        std::process::id(),
        unique()
    ));
    let body = format!(
        "const pid = {};\nfor (const w of workspace.windowList()) {{\n    if (w.pid === pid) {{ {actions} }}\n}}\n",
        std::process::id()
    );
    std::fs::write(&path, body)?;
    Ok(path)
}

fn unique() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|since| since.as_nanos())
        .unwrap_or_default()
}

/// One `dbus-send` call, bounded so a hung compositor cannot freeze the UI.
fn call(method: &str, args: &[&str]) -> Option<bool> {
    let mut command = Command::new("dbus-send");
    command
        .arg("--session")
        .arg("--print-reply")
        .arg("--dest=org.kde.KWin")
        .arg("/Scripting")
        .arg(format!("org.kde.kwin.Scripting.{method}"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    for arg in args {
        command.arg(format!("string:{arg}"));
    }
    let mut child = command.spawn().ok()?;
    let deadline = Instant::now() + Duration::from_millis(1500);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status.success()),
            Ok(None) => {}
            Err(_) => return None,
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}
