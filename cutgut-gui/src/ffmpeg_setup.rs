//! First-run FFmpeg setup.
//!
//! FFmpeg is deliberately not embedded: a full build is 120 MB, and most people
//! who already record gameplay have one in PATH. When it is missing, this
//! dialog offers to download the official Windows build into
//! `%APPDATA%\CutGut\ffmpeg\bin`, where the engine searches before PATH.
//! Elsewhere the download is not offered (the pinned archive is a Windows
//! build); the dialog points at the distribution's package and still lets
//! the user point at a folder holding both binaries.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};

use eframe::egui;

use crate::i18n::{t, Lang};
use crate::icons::Icon;
use crate::theme;
use crate::widgets::{self, BtnKind};

/// Pinned FFmpeg build (see `FFMPEG_SHA256`): the versioned essentials
/// archive from the GyanD/codexffmpeg mirror, instead of the rolling
/// `ffmpeg-release-essentials.zip` on gyan.dev.
#[allow(dead_code)] // pinned version; tests assert URL embeds it
#[cfg(windows)]
const FFMPEG_VERSION: &str = "9.1";
#[cfg(windows)]
const URL: &str =
    "https://github.com/GyanD/codexffmpeg/releases/download/9.1/ffmpeg-9.1-essentials_build.zip";
/// SHA-256 of the pinned archive (matches gyan.dev's published
/// `ffmpeg-release-essentials.zip.sha256` for 9.1).
#[cfg(windows)]
const FFMPEG_SHA256: &str = "b9bbbb3acece000cbeec994f856649354e52c773807841e78908374b24d658fd";
/// Hard ceiling for the download, via curl's `--max-filesize`.
#[cfg(windows)]
const MAX_DOWNLOAD_BYTES: u64 = 300 * 1024 * 1024;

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
        cutgut::ffmpeg::managed_binary_dir()
            .unwrap_or_else(|| crate::settings::config_dir().join("ffmpeg").join("bin"))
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
        let retry = matches!(self.state, State::Error(_));
        let palette = theme::Palette::for_context(ctx, ctx.style().visuals.dark_mode);
        let mut download = false;
        let mut locate = false;
        let mut later = false;
        let modal = widgets::modal("ffmpeg_setup", palette).show(ctx, |ui| {
            ui.set_width(440.0);
            ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
            widgets::modal_header(ui, Icon::Film, t(lang, "ffmpeg_required"), None);
            widgets::modal_body(ui, |ui| {
                ui.label(
                    egui::RichText::new(t(
                        lang,
                        if cfg!(windows) {
                            "ffmpeg_explain"
                        } else {
                            "ffmpeg_explain_unix"
                        },
                    ))
                    .size(12.5)
                    .color(palette.muted),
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
                                .color(palette.muted),
                        );
                    }
                    State::Error(message) => {
                        ui.label(
                            egui::RichText::new(message)
                                .size(11.5)
                                .color(palette.danger),
                        );
                        ui.add_space(5.0);
                    }
                    _ => {}
                }
            });
            if !downloading {
                // The pinned archive is a Windows build; elsewhere the
                // distribution's package is the way in.
                let mut actions = Vec::with_capacity(3);
                if cfg!(windows) {
                    actions.push(widgets::ModalAction::new(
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
                    ));
                }
                actions.push(widgets::ModalAction::new(
                    Icon::Folder,
                    t(lang, "ffmpeg_locate"),
                    if cfg!(windows) {
                        BtnKind::Secondary
                    } else {
                        BtnKind::Primary
                    },
                ));
                actions.push(widgets::ModalAction::new(
                    Icon::Close,
                    t(lang, "ffmpeg_later"),
                    BtnKind::Ghost,
                ));
                let clicked = widgets::modal_actions(ui, &actions);
                if cfg!(windows) {
                    download = clicked == Some(0);
                    locate = clicked == Some(1);
                    later = clicked == Some(2);
                } else {
                    locate = clicked == Some(0);
                    later = clicked == Some(1);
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
        if later || (!downloading && modal.should_close()) {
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
    let mut dialog = rfd::FileDialog::new();
    if cfg!(windows) {
        dialog = dialog.add_filter("ffmpeg.exe", &["exe"]);
    }
    let Some(selected) = dialog.pick_file() else {
        return Err(None);
    };
    let directory = selected
        .parent()
        .ok_or_else(|| Some("That file has no folder.".to_owned()))?;
    let ffmpeg = directory.join(binary_name("ffmpeg"));
    let ffprobe = directory.join(binary_name("ffprobe"));
    if !ffmpeg.is_file() || !ffprobe.is_file() {
        return Err(Some(format!(
            "Pick the folder that contains both {} and {}.",
            binary_name("ffmpeg"),
            binary_name("ffprobe")
        )));
    }
    install(&ffmpeg, &ffprobe).map_err(Some)
}

/// The on-disk name of an FFmpeg binary on this platform.
fn binary_name(stem: &str) -> String {
    if cfg!(windows) {
        format!("{stem}.exe")
    } else {
        stem.to_owned()
    }
}

#[cfg(not(windows))]
fn download() -> Result<(), String> {
    Err("The bundled FFmpeg download is a Windows build; install FFmpeg from your distribution's packages instead.".to_owned())
}

#[cfg(windows)]
fn download() -> Result<(), String> {
    // Random temp directory: a predictable `cutgut-ffmpeg-<pid>` path would
    // let another local process pre-plant files (or a symlink) there.
    let work = tempfile::Builder::new()
        .prefix("cutgut-ffmpeg-")
        .tempdir()
        .map_err(|error| error.to_string())?;
    let zip = work.path().join("ffmpeg.zip");
    let archive = work.path().join("archive");
    std::fs::create_dir_all(&archive).map_err(|error| error.to_string())?;

    download_file(&zip)?;
    verify_sha256(&zip)?;
    extract(&zip, &archive)?;
    let ffmpeg = find_named(&archive, "ffmpeg.exe", 4)
        .ok_or_else(|| "The downloaded archive did not contain ffmpeg.exe.".to_owned())?;
    let ffprobe = find_named(&archive, "ffprobe.exe", 4)
        .ok_or_else(|| "The downloaded archive did not contain ffprobe.exe.".to_owned())?;
    let result = install(&ffmpeg, &ffprobe);
    drop(work);
    result
}

/// Quotes a value for a single-quoted PowerShell string. A single quote
/// inside the value is escaped by doubling it.
#[cfg(windows)]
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

#[cfg(windows)]
fn parse_sha256_output(text: &str) -> Option<String> {
    text.lines().map(str::trim).find_map(|line| {
        let lower = line.to_ascii_lowercase();
        (lower.len() == 64 && lower.chars().all(|ch| ch.is_ascii_hexdigit())).then_some(lower)
    })
}

#[cfg(windows)]
fn sha256_hex(path: &Path) -> Result<String, String> {
    let output = cutgut::ffmpeg::system32_command("certutil.exe")
        .arg("-hashfile")
        .arg(path)
        .arg("SHA256")
        .output()
        .map_err(|error| error.to_string())?;
    if !output.status.success() {
        return Err("Could not verify the downloaded FFmpeg archive.".to_owned());
    }
    parse_sha256_output(&String::from_utf8_lossy(&output.stdout))
        .ok_or_else(|| "Could not read the archive checksum.".to_owned())
}

#[cfg(windows)]
fn verify_sha256(path: &Path) -> Result<(), String> {
    let actual = sha256_hex(path)?;
    if actual == FFMPEG_SHA256 {
        Ok(())
    } else {
        Err(format!(
            "The downloaded FFmpeg archive failed its SHA-256 check (expected {FFMPEG_SHA256}, got {actual})."
        ))
    }
}

#[cfg(windows)]
fn powershell_download_script(zip: &Path) -> String {
    // ResponseHeadersRead is essential: Invoke-WebRequest -OutFile buffers the
    // response and cannot enforce a ceiling while bytes are arriving. This
    // script uses the .NET stream API available in Windows PowerShell 5.1.
    r##"
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
Add-Type -AssemblyName System.Net.Http
$maxBytes = [int64]__CUTGUT_MAX_BYTES__
$client = New-Object System.Net.Http.HttpClient
$client.Timeout = [TimeSpan]::FromSeconds(600)
$response = $client.GetAsync(__CUTGUT_URL__, [System.Net.Http.HttpCompletionOption]::ResponseHeadersRead).GetAwaiter().GetResult()
try {
    if (-not $response.IsSuccessStatusCode) {
        throw "FFmpeg download returned HTTP $($response.StatusCode)"
    }
    $contentLength = $response.Content.Headers.ContentLength
    if ($null -ne $contentLength -and $contentLength -gt $maxBytes) {
        throw 'The downloaded FFmpeg archive exceeds the 300 MB limit.'
    }
    $source = $response.Content.ReadAsStreamAsync().GetAwaiter().GetResult()
    $fileStream = [System.IO.File]::Create(__CUTGUT_PATH__)
    $buffer = New-Object byte[] 81920
    $total = [int64]0
    try {
        while (($read = $source.Read($buffer, 0, $buffer.Length)) -gt 0) {
            # Check before writing: the partial file never grows past the cap.
            if ($total + $read -gt $maxBytes) {
                throw 'The downloaded FFmpeg archive exceeds the 300 MB limit.'
            }
            $fileStream.Write($buffer, 0, $read)
            $total += $read
        }
    } finally {
        $fileStream.Dispose()
        $source.Dispose()
    }
} finally {
    $response.Dispose()
    $client.Dispose()
}
"##
    .replace("__CUTGUT_URL__", &ps_quote(URL))
    .replace("__CUTGUT_PATH__", &ps_quote(&zip.display().to_string()))
    .replace("__CUTGUT_MAX_BYTES__", &MAX_DOWNLOAD_BYTES.to_string())
}

#[cfg(windows)]
fn download_with_powershell(zip: &Path) -> Result<(), String> {
    let script = powershell_download_script(zip);
    let output = match cutgut::ffmpeg::system32_command("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .output()
    {
        Ok(output) => output,
        Err(error) => {
            let _ = std::fs::remove_file(zip);
            return Err(format!("Could not start PowerShell download: {error}"));
        }
    };
    if !output.status.success() || !zip.is_file() {
        let _ = std::fs::remove_file(zip);
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr
            .lines()
            .last()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .unwrap_or("PowerShell download failed");
        return Err(format!("Could not download FFmpeg: {detail}"));
    }
    Ok(())
}

#[cfg(windows)]
fn download_file(zip: &Path) -> Result<(), String> {
    let max_filesize = MAX_DOWNLOAD_BYTES.to_string();
    let curl = cutgut::ffmpeg::curl_command()
        .args([
            "-L",
            "--fail",
            "--silent",
            "--show-error",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--connect-timeout",
            "10",
            "--max-time",
            "600",
        ])
        .args(["--max-filesize", &max_filesize, "--output"])
        .arg(zip)
        .arg(URL)
        .status();
    if !curl.is_ok_and(|status| status.success()) {
        // Windows 10 has curl.exe, but an older image or a stripped PATH may not.
        download_with_powershell(zip)?;
    }
    // curl enforces its ceiling via `--max-filesize`; the PowerShell fallback
    // enforces the same ceiling in its read loop. Keep this final check as
    // defense in depth for either helper.
    if let Ok(metadata) = std::fs::metadata(zip) {
        if metadata.len() > MAX_DOWNLOAD_BYTES {
            let _ = std::fs::remove_file(zip);
            return Err("The downloaded FFmpeg archive was unexpectedly large.".to_owned());
        }
    }
    Ok(())
}

#[cfg(windows)]
fn extract(zip: &Path, destination: &Path) -> Result<(), String> {
    let tar = cutgut::ffmpeg::system32_command("tar.exe")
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
    let powershell = cutgut::ffmpeg::system32_command("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .status();
    if powershell.is_ok_and(|status| status.success()) {
        Ok(())
    } else {
        Err("Could not unpack the downloaded FFmpeg archive.".to_owned())
    }
}

#[cfg(windows)]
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
    std::fs::copy(ffmpeg, directory.join(binary_name("ffmpeg")))
        .map_err(|error| error.to_string())?;
    std::fs::copy(ffprobe, directory.join(binary_name("ffprobe")))
        .map_err(|error| error.to_string())?;
    if cutgut::ffmpeg::ffmpeg_available() {
        Ok(())
    } else {
        Err("FFmpeg was copied but could not be started.".to_owned())
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn certutil_output_yields_the_hash_line() {
        let text = "SHA256 hash of C:\\tmp\\ffmpeg.zip:\r\nB9BBBB3ACECE000CBEEC994F856649354E52C773807841E78908374B24D658FD\r\nCertUtil: -hashfile command completed successfully.\r\n";
        assert_eq!(parse_sha256_output(text).as_deref(), Some(FFMPEG_SHA256));
        assert_eq!(parse_sha256_output("no hash here"), None);
    }

    #[test]
    fn the_pinned_version_matches_the_url() {
        assert!(URL.contains(&format!("/download/{FFMPEG_VERSION}/")));
        assert!(URL.contains(&format!("ffmpeg-{FFMPEG_VERSION}-essentials_build.zip")));
    }

    #[test]
    fn powershell_fallback_streams_and_checks_every_chunk() {
        let script = powershell_download_script(Path::new("C:\\Temp\\ffmpeg.zip"));
        assert!(script.contains("ResponseHeadersRead"));
        assert!(script.contains("$source.Read($buffer"));
        assert!(script.contains("$total + $read -gt $maxBytes"));
        assert!(!script.contains("__CUTGUT_MAX_BYTES__"));
        assert!(!script.contains("Invoke-WebRequest"));
    }
}
