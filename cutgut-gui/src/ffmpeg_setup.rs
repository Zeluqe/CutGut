//! First-run FFmpeg setup.
//!
//! FFmpeg is deliberately not embedded: a full build is 120 MB, and most people
//! who already record gameplay have one in PATH. When it is missing, this
//! dialog offers to download the official Windows build into
//! `%APPDATA%\CutGut\ffmpeg\bin`, where the engine searches before PATH.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};

use eframe::egui;

use crate::i18n::{t, Lang};
use crate::icons::Icon;
use crate::theme;
use crate::widgets::{self, BtnKind};

const URL: &str = "https://www.gyan.dev/ffmpeg/builds/ffmpeg-release-essentials.zip";

enum State {
    Hidden,
    Prompt,
    Downloading,
    Error(String),
}

pub struct FfmpegSetup {
    state: State,
    result: Option<Receiver<Result<(), String>>>,
}

impl FfmpegSetup {
    pub fn new() -> Self {
        let forced = std::env::var_os("CUTGUT_FORCE_FFMPEG_SETUP").is_some();
        let state = if !forced && cutgut::ffmpeg::ffmpeg_available() {
            State::Hidden
        } else {
            State::Prompt
        };
        Self {
            state,
            result: None,
        }
    }

    /// Shows the dialog again from the settings window.
    pub fn prompt(&mut self) {
        if !matches!(self.state, State::Downloading) {
            self.state = State::Prompt;
        }
    }

    pub fn visible(&self) -> bool {
        !matches!(self.state, State::Hidden)
    }

    fn install_dir() -> PathBuf {
        crate::settings::config_dir().join("ffmpeg").join("bin")
    }

    fn finish(&mut self) {
        self.state = State::Hidden;
        self.result = None;
    }

    /// Draws the dialog. Returns true when FFmpeg became available this frame,
    /// so the caller can refresh the gallery and the export plan.
    pub fn ui(&mut self, ctx: &egui::Context, lang: Lang) -> bool {
        let mut terminal = false;
        let mut success = false;
        let mut error = None;
        if let Some(result) = self.result.as_ref() {
            match result.try_recv() {
                Ok(Ok(())) => {
                    terminal = true;
                    success = true;
                }
                Ok(Err(message)) => {
                    terminal = true;
                    error = Some(message);
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    terminal = true;
                    error = Some("The download stopped unexpectedly.".to_owned());
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        if terminal {
            self.result = None;
        }
        if success {
            if cutgut::ffmpeg::ffmpeg_available() {
                self.finish();
                return true;
            }
            self.state = State::Error("FFmpeg was unpacked but is not runnable.".to_owned());
        } else if let Some(message) = error {
            self.state = State::Error(message);
        }
        if matches!(self.state, State::Hidden) {
            return false;
        }

        let downloading = matches!(self.state, State::Downloading);
        let mut download = false;
        let mut locate = false;
        let mut later = false;
        let modal = egui::Modal::new(egui::Id::new("ffmpeg_setup"))
            .frame(theme::dialog(&ctx.style()))
            .show(ctx, |ui| {
                ui.set_width(440.0);
                widgets::heading(ui, Icon::Film, t(lang, "ffmpeg_required"));
                ui.add_space(5.0);
                ui.label(
                    egui::RichText::new(t(lang, "ffmpeg_explain"))
                        .size(12.5)
                        .color(theme::Palette::get(ui).muted),
                );
                ui.add_space(9.0);
                match &self.state {
                    State::Downloading => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(t(lang, "ffmpeg_downloading"));
                        });
                        ui.add_space(3.0);
                        ui.label(
                            egui::RichText::new(t(lang, "ffmpeg_download_hint"))
                                .size(11.5)
                                .color(theme::Palette::get(ui).muted),
                        );
                    }
                    State::Error(message) => {
                        ui.label(
                            egui::RichText::new(message)
                                .size(11.5)
                                .color(theme::Palette::get(ui).danger),
                        );
                        ui.add_space(5.0);
                    }
                    _ => {}
                }
                ui.add_space(8.0);
                if !downloading {
                    ui.horizontal(|ui| {
                        let retry = matches!(self.state, State::Error(_));
                        if widgets::icon_button(
                            ui,
                            Icon::Upload,
                            t(
                                lang,
                                if retry {
                                    "ffmpeg_retry"
                                } else {
                                    "ffmpeg_download"
                                },
                            ),
                            BtnKind::Primary,
                            176.0,
                        )
                        .clicked()
                        {
                            download = true;
                        }
                        if widgets::icon_button(
                            ui,
                            Icon::Folder,
                            t(lang, "ffmpeg_locate"),
                            BtnKind::Secondary,
                            176.0,
                        )
                        .clicked()
                        {
                            locate = true;
                        }
                    });
                    ui.add_space(3.0);
                    if widgets::icon_button(
                        ui,
                        Icon::Close,
                        t(lang, "ffmpeg_later"),
                        BtnKind::Secondary,
                        100.0,
                    )
                    .clicked()
                    {
                        later = true;
                    }
                }
            });

        if download {
            self.start(ctx.clone());
        }
        if locate {
            match locate_ffmpeg() {
                Ok(()) => {
                    self.finish();
                    return true;
                }
                Err(Some(message)) => self.state = State::Error(message),
                Err(None) => {}
            }
        }
        if later {
            self.state = State::Hidden;
        } else if !downloading && modal.should_close() {
            self.state = State::Hidden;
        }
        false
    }

    fn start(&mut self, ctx: egui::Context) {
        self.state = State::Downloading;
        let (tx, rx) = mpsc::channel();
        self.result = Some(rx);
        std::thread::spawn(move || {
            let result = download();
            let _ = tx.send(result);
            ctx.request_repaint();
        });
    }
}

/// `None` means the file dialog was cancelled, which is not an error.
fn locate_ffmpeg() -> Result<(), Option<String>> {
    let Some(selected) = rfd::FileDialog::new()
        .add_filter("ffmpeg.exe", &["exe"])
        .pick_file()
    else {
        return Err(None);
    };
    let directory = selected
        .parent()
        .ok_or_else(|| Some("That file has no folder.".to_owned()))?;
    let ffmpeg = directory.join("ffmpeg.exe");
    let ffprobe = directory.join("ffprobe.exe");
    if !ffmpeg.is_file() || !ffprobe.is_file() {
        return Err(Some(
            "Pick the folder that contains both ffmpeg.exe and ffprobe.exe.".to_owned(),
        ));
    }
    install(&ffmpeg, &ffprobe).map_err(Some)
}

fn download() -> Result<(), String> {
    let work = std::env::temp_dir().join(format!("cutgut-ffmpeg-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work).map_err(|error| error.to_string())?;
    let zip = work.join("ffmpeg.zip");
    let archive = work.join("archive");
    std::fs::create_dir_all(&archive).map_err(|error| error.to_string())?;

    download_file(&zip)?;
    extract(&zip, &archive)?;
    let ffmpeg = find_named(&archive, "ffmpeg.exe", 4)
        .ok_or_else(|| "The downloaded archive did not contain ffmpeg.exe.".to_owned())?;
    let ffprobe = find_named(&archive, "ffprobe.exe", 4)
        .ok_or_else(|| "The downloaded archive did not contain ffprobe.exe.".to_owned())?;
    let result = install(&ffmpeg, &ffprobe);
    let _ = std::fs::remove_dir_all(&work);
    result
}

/// Quotes a value for a single-quoted PowerShell string. A single quote
/// inside the value is escaped by doubling it.
fn ps_quote(value: &str) -> String {
    let quote = char::from_u32(0x27).expect("quote");
    let mut out = String::new();
    out.push(quote);
    for ch in value.chars() {
        if ch == quote {
            out.push(quote);
        }
        out.push(ch);
    }
    out.push(quote);
    out
}

fn download_file(zip: &Path) -> Result<(), String> {
    let curl = cutgut::ffmpeg::command("curl.exe")
        .args(["-L", "--fail", "--silent", "--show-error", "--output"])
        .arg(zip)
        .arg(URL)
        .status();
    if curl.is_ok_and(|status| status.success()) {
        return Ok(());
    }

    // Windows 10 has curl.exe, but an older image or a stripped PATH may not.
    let script = format!(
        "$ProgressPreference='SilentlyContinue'; Invoke-WebRequest -Uri {} -OutFile {}",
        ps_quote(URL),
        ps_quote(&zip.display().to_string())
    );
    let powershell = cutgut::ffmpeg::command("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .status();
    if powershell.is_ok_and(|status| status.success()) && zip.is_file() {
        Ok(())
    } else {
        Err("Could not download FFmpeg. Check the connection and try again.".to_owned())
    }
}

fn extract(zip: &Path, destination: &Path) -> Result<(), String> {
    let tar = cutgut::ffmpeg::command("tar.exe")
        .args(["-xf"])
        .arg(zip)
        .arg("-C")
        .arg(destination)
        .status();
    if tar.is_ok_and(|status| status.success()) {
        return Ok(());
    }
    let script = format!(
        "Expand-Archive -LiteralPath {} -DestinationPath {} -Force",
        ps_quote(&zip.display().to_string()),
        ps_quote(&destination.display().to_string())
    );
    let powershell = cutgut::ffmpeg::command("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .status();
    if powershell.is_ok_and(|status| status.success()) {
        Ok(())
    } else {
        Err("Could not unpack the downloaded FFmpeg archive.".to_owned())
    }
}

fn find_named(directory: &Path, name: &str, depth: usize) -> Option<PathBuf> {
    if depth == 0 {
        return None;
    }
    let entries = std::fs::read_dir(directory).ok()?;
    let mut children = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file() && path.file_name().is_some_and(|file| file == name) {
            return Some(path);
        }
        if path.is_dir() {
            children.push(path);
        }
    }
    children
        .into_iter()
        .find_map(|child| find_named(&child, name, depth - 1))
}

fn install(ffmpeg: &Path, ffprobe: &Path) -> Result<(), String> {
    let directory = FfmpegSetup::install_dir();
    std::fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
    std::fs::copy(ffmpeg, directory.join("ffmpeg.exe")).map_err(|error| error.to_string())?;
    std::fs::copy(ffprobe, directory.join("ffprobe.exe")).map_err(|error| error.to_string())?;
    if cutgut::ffmpeg::ffmpeg_available() {
        Ok(())
    } else {
        Err("FFmpeg was copied but could not be started.".to_owned())
    }
}
