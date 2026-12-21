#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod app_icons;
#[cfg(windows)]
mod audio;
mod background_loops;
mod background_motion;
mod drag_out;
mod ffmpeg_setup;
mod gallery;
#[cfg(target_os = "linux")]
mod game_detect;
mod game_icons;
mod i18n;
mod icons;
mod image_loader;
#[cfg(not(windows))]
mod instance_guard;
mod keybinds;
mod keyline_icons;
#[cfg(not(windows))]
mod kwin;
mod library;
mod log;
#[cfg(not(windows))]
mod notify_sound;
mod player;
mod process;
#[cfg(windows)]
mod recorder_engine;
#[cfg(not(windows))]
#[path = "recorder_engine_linux.rs"]
mod recorder_engine;
#[cfg(target_os = "linux")]
mod recorder_hotkey;
mod recorder_service;
mod scrub;
mod settings;
mod shell;
mod shutdown;
#[cfg(windows)]
mod single_instance;
mod steam_icons;
mod still_preview;
mod theme;
mod timeline_lod;
mod tray;
mod update;
mod widgets;

use app::CutGutApp;

pub(crate) fn app_icon() -> eframe::egui::IconData {
    eframe::icon_data::from_png_bytes(include_bytes!("../assets/cutgut.png"))
        .expect("embedded CutGut icon must be a valid PNG")
}

fn main() -> eframe::Result<()> {
    // Recorder mode: same binary, hidden capture process (see
    // `recorder_engine`). The GUI owns it through `recorder_service` and
    // talks over stdin/stdout JSON lines; there is no window to show.
    let args: Vec<String> = std::env::args().collect();
    if let Some(position) = args.iter().position(|arg| arg == "--recorder") {
        let code = match args.get(position + 1) {
            Some(path) => recorder_engine::run(std::path::Path::new(path)),
            None => 2,
        };
        std::process::exit(code);
    }
    // Portable self-update hand-off: the replacement build was spawned by the
    // old instance with `--wait-for-pid <old pid>` (see
    // `update::install_in_place`). Wait for that process to exit before
    // touching the single-instance guard below, or this copy would signal the
    // dying instance to show itself and exit instead of taking over.
    #[cfg(windows)]
    if let Some(pid) = crate::single_instance::wait_pid_from_args(&args) {
        crate::single_instance::wait_for_pid(pid);
    }
    // One GUI instance per session: a second launch signals the running one to
    // show itself (window or tray) and exits immediately, so its recorder is
    // never duplicated. The guard lives until process exit.
    #[cfg(windows)]
    let _instance_guard = match crate::single_instance::acquire() {
        crate::single_instance::Acquire::First(guard) => Some(guard),
        crate::single_instance::Acquire::AlreadyRunning => return Ok(()),
    };
    // Same on Linux, over a Unix socket in the config dir: a second launch
    // (start menu, autostart entry) asks the instance that owns it to come
    // forward and leaves before it creates a window or a recorder.
    #[cfg(not(windows))]
    let _instance_guard = match instance_guard::acquire() {
        Some(guard) => guard,
        None => return Ok(()),
    };
    // The 1 ms Windows timer is raised by Player/ScrubCache only while
    // playback or scrubbing is active; keeping it for the whole process
    // would add wakeups even when the app is idle in the tray.
    log::startup();
    shutdown::install();
    // QA hook: CUTGUT_QA_SIZE=WxH picks the startup window size so
    // tall modals fit the screenshot frame.
    #[allow(unused_mut)] // reassigned by the QA hook below when that cfg is on
    let mut qa_inner_size = [1240.0, 860.0];
    #[cfg(any(debug_assertions, feature = "qa"))]
    if let Ok(size) = std::env::var("CUTGUT_QA_SIZE") {
        let mut parts = size.split('x');
        let w = parts.next().and_then(|v| v.parse().ok());
        let h = parts.next().and_then(|v| v.parse().ok());
        if let (Some(w), Some(h)) = (w, h) {
            qa_inner_size = [w, h];
        }
    }
    // `--autostart` (written into the HKCU Run entry on Windows, the XDG
    // autostart entry on Linux) launches straight into the tray: the window is
    // created invisible and the tray icon becomes the way back in (see
    // `CutGutApp::new`). Without a tray there is nothing to come back to, so
    // `sync_tray` shows the window again.
    let autostart_hidden = std::env::args().any(|arg| arg == "--autostart");
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size(qa_inner_size)
            .with_min_inner_size([900.0, 620.0])
            .with_decorations(false)
            .with_visible(!autostart_hidden)
            .with_icon(app_icon())
            // winit sets no window icon on Wayland, so the taskbar resolves it
            // from the `cutgut.desktop` entry this id names.
            .with_app_id("cutgut")
            .with_title("CutGut"),
        ..Default::default()
    };

    eframe::run_native(
        "CutGut",
        options,
        Box::new(|cc| Ok(Box::new(CutGutApp::new(cc)))),
    )
}
