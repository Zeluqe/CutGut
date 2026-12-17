mod app;
mod app_icons;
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
mod keybinds;
mod kwin;
mod library;
mod log;
mod notify_sound;
mod player;
mod process;
#[path = "recorder_engine_linux.rs"]
mod recorder_engine;
#[cfg(target_os = "linux")]
mod recorder_hotkey;
mod recorder_service;
mod scrub;
mod settings;
mod shell;
mod steam_icons;
mod still_preview;
mod theme;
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
    log::startup();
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
    // `--autostart` (written into the autostart entry) launches straight
    // into the tray: the window is created invisible and the tray icon
    // becomes the way back in (see `CutGutApp::new`). Without a tray there
    // is nothing to come back to, so `sync_tray` shows the window again.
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
