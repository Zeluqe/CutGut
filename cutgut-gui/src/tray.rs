//! Tray icon surface for the app.
//!
//! The Windows build owns a notification-area icon; on Linux the same four
//! actions live in a StatusNotifierItem (ksni), which every desktop that
//! implements the spec shows in its own tray. The icon is present for as
//! long as the app runs, so closing the window only hides it and the tray
//! menu is the way back in.

use std::process::Command;
use std::sync::mpsc::Sender;
use std::sync::OnceLock;

use eframe::egui;
use ksni::blocking::{Handle, TrayMethods};
use ksni::menu::{MenuItem, StandardItem};

#[derive(Debug)]
pub enum TrayEvent {
    Open,
    SaveClip,
    /// Enable clips when they are off, disable them when recording.
    ToggleRecorder,
    /// Quit CutGut for real (also stops the recorder process).
    ExitApp,
}

#[derive(Clone, Copy)]
enum Action {
    Open,
    SaveClip,
    ToggleRecorder,
    ExitApp,
}

impl Action {
    fn event(self) -> TrayEvent {
        match self {
            Self::Open => TrayEvent::Open,
            Self::SaveClip => TrayEvent::SaveClip,
            Self::ToggleRecorder => TrayEvent::ToggleRecorder,
            Self::ExitApp => TrayEvent::ExitApp,
        }
    }
}

/// Repaint hook for `wake_main_window`; the tray thread is the only place
/// that can reach egui while the window is hidden.
static CONTEXT: OnceLock<egui::Context> = OnceLock::new();

struct Tray {
    tx: Sender<TrayEvent>,
    labels: [String; 4],
    tip: String,
    icons: Vec<ksni::Icon>,
}

impl Tray {
    fn send(&self, action: Action) {
        if self.tx.send(action.event()).is_ok() {
            wake_main_window();
        }
    }
}

impl ksni::Tray for Tray {
    fn id(&self) -> String {
        "cutgut".to_owned()
    }

    fn title(&self) -> String {
        "CutGut".to_owned()
    }

    fn icon_name(&self) -> String {
        "cutgut".to_owned()
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        self.icons.clone()
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            icon_name: "cutgut".to_owned(),
            icon_pixmap: self.icons.clone(),
            title: "CutGut".to_owned(),
            description: self.tip.clone(),
        }
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        self.send(Action::Open);
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let actions = [
            Action::Open,
            Action::SaveClip,
            Action::ToggleRecorder,
            Action::ExitApp,
        ];
        let mut items = Vec::with_capacity(actions.len() + 1);
        for (index, action) in actions.into_iter().enumerate() {
            if index == actions.len() - 1 {
                items.push(MenuItem::Separator);
            }
            items.push(MenuItem::Standard(StandardItem {
                label: self.labels[index].clone(),
                activate: Box::new(move |tray: &mut Tray| tray.send(action)),
                ..Default::default()
            }));
        }
        items
    }
}

/// Tray icons at the sizes a panel picks from.
///
/// The asset is a white mark on an opaque black tile; a tray wants the mark
/// alone, so the tile's brightness becomes the alpha channel and every
/// pixel keeps the mark's white.
fn icon_pixmaps() -> Vec<ksni::Icon> {
    let source = image::load_from_memory_with_format(
        include_bytes!("../assets/cutgut.png"),
        image::ImageFormat::Png,
    )
    .expect("embedded CutGut icon must be a valid PNG");
    [22u32, 32, 48, 64]
        .iter()
        .map(|size| {
            let image = source
                .resize(*size, *size, image::imageops::FilterType::Lanczos3)
                .into_rgba8();
            let (width, height) = image.dimensions();
            let mut data = image.into_vec();
            for pixel in data.as_chunks_mut::<4>().0 {
                let alpha = pixel[0].max(pixel[1]).max(pixel[2]);
                pixel.copy_from_slice(&[255, 255, 255, alpha]);
                // The spec wants ARGB32, the buffer is RGBA.
                pixel.rotate_right(1);
            }
            ksni::Icon {
                width: width as i32,
                height: height as i32,
                data,
            }
        })
        .collect()
}

pub struct TrayIcon {
    handle: Handle<Tray>,
}

impl TrayIcon {
    pub fn new(tx: Sender<TrayEvent>, ctx: egui::Context) -> Result<Self, String> {
        let _ = CONTEXT.set(ctx);
        let tray = Tray {
            tx,
            labels: std::array::from_fn(|_| String::new()),
            tip: "CutGut".to_owned(),
            icons: icon_pixmaps(),
        };
        let handle = tray.spawn().map_err(|error| error.to_string())?;
        Ok(Self { handle })
    }

    pub fn set_labels(&self, labels: [String; 4]) {
        self.handle.update(|tray| tray.labels = labels);
    }

    pub fn show(&mut self, tip: &str) {
        self.handle.update(|tray| tray.tip = tip.to_owned());
    }

    pub fn set_tip(&self, tip: &str) {
        self.handle.update(|tray| tray.tip = tip.to_owned());
    }

    /// Desktop notification through the freedesktop notifier; the tray item
    /// itself carries no balloon on this platform.
    pub fn notify(&mut self, title: &str, body: &str) {
        match Command::new("notify-send").arg(title).arg(body).spawn() {
            Ok(mut child) => {
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
            }
            Err(error) => crate::log::write("tray", format!("notify-send failed: {error}")),
        }
    }
}

/// Asks egui for a frame; used while the window is hidden to the tray.
/// A minimized Wayland surface gets no frame callbacks, so the repaint alone
/// cannot run the frame that would handle a queued tray event: the compositor
/// has to raise the window first, and only when it really is minimized, so a
/// tray action on a visible window does not steal focus.
pub fn wake_main_window() {
    if let Some(ctx) = CONTEXT.get() {
        ctx.request_repaint();
    }
    crate::kwin::show_if_minimized();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_icons_ship_panel_sizes_with_the_mark_on_a_transparent_tile() {
        let icons = icon_pixmaps();
        let sizes: Vec<i32> = icons.iter().map(|icon| icon.width).collect();
        assert_eq!(sizes, [22, 32, 48, 64]);
        for icon in &icons {
            assert_eq!(icon.width, icon.height);
            assert_eq!(icon.data.len(), (icon.width * icon.height * 4) as usize);
            // ARGB: the corner is the tile, which must not paint anything.
            assert_eq!(icon.data[0], 0);
            // The mark itself stays opaque white.
            assert!(icon.data.as_chunks::<4>().0.contains(&[255, 255, 255, 255]));
        }
    }
}
