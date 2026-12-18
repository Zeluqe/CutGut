//! Leaving with the session.
//!
//! Shutting the machine down or logging out sends SIGTERM to every process in
//! the session, and the compositor closes the windows on its way out. Answering
//! that close with hide-to-tray is what makes CutGut look hung: the hide asks a
//! compositor that is already going away to run a script, and the window stays
//! on screen until the desktop gives up and offers to force it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

use eframe::egui;

static REQUESTED: AtomicBool = AtomicBool::new(false);
static CONTEXT: OnceLock<egui::Context> = OnceLock::new();

/// Whether the session asked this process to go away.
pub fn requested() -> bool {
    REQUESTED.load(Ordering::Relaxed)
}

/// Hands the UI context to the watchdog, so a signal can wake a window that
/// is hidden in the tray.
pub fn attach(ctx: &egui::Context) {
    let _ = CONTEXT.set(ctx.clone());
}

#[cfg(target_os = "linux")]
pub fn install() {
    use std::time::{Duration, Instant};

    /// How long the UI gets to close itself before the process leaves anyway.
    const GRACE: Duration = Duration::from_millis(1500);

    extern "C" fn on_signal(_signal: libc::c_int) {
        REQUESTED.store(true, Ordering::Relaxed);
    }

    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = on_signal as *const () as libc::sighandler_t;
        libc::sigemptyset(&mut action.sa_mask);
        for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
            libc::sigaction(signal, &action, std::ptr::null_mut());
        }
    }

    std::thread::spawn(|| {
        let mut requested_at = None;
        loop {
            std::thread::sleep(Duration::from_millis(60));
            if !requested() {
                continue;
            }
            if let Some(ctx) = CONTEXT.get() {
                ctx.request_repaint();
            }
            let since = *requested_at.get_or_insert_with(Instant::now);
            if since.elapsed() >= GRACE {
                crate::log::write(
                    "app",
                    "session is ending: leaving without waiting for the UI",
                );
                // The recorder child sees its stdin close and shuts the capture
                // down itself, so nothing has to be signalled from here.
                std::process::exit(0);
            }
        }
    });
}

#[cfg(not(target_os = "linux"))]
pub fn install() {}
