//! Update check against the GitHub release feed.
//!
//! The check is read-only: it tells the user a newer build exists and renders
//! the release notes. Installing is a second, explicit step — an installer is
//! started in silent mode, while a portable `CutGut.exe` replaces the running
//! file in place, so the Start-menu shortcut keeps opening the newest build.

// Releases ship Windows executables only, so the check path below is kept
// for a future Linux updater but never called.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::time::Duration;

use eframe::egui::{self, FontId, RichText};
use egui::text::{LayoutJob, TextFormat};
use serde_json::Value;

use crate::theme::Palette;

pub const CURRENT: &str = env!("CARGO_PKG_VERSION");
pub const BUILD_DATE: &str = env!("CUTGUT_BUILD_DATE");
pub const BUILD_TIMESTAMP: &str = env!("CUTGUT_BUILD_TIMESTAMP");
pub const BUILD_COMMIT: &str = env!("CUTGUT_BUILD_COMMIT");

/// Optional developer override sitting next to the executable (see
/// `local_version`). Shipped builds carry no such file.
pub const LOCAL_VERSION_FILE: &str = "local-version.txt";
pub const RELEASES: &str = "https://github.com/Zeluqe/CutGut/releases";
const API: &str = "https://api.github.com/repos/Zeluqe/CutGut/releases/latest";
const FEED: &str = "https://api.github.com/repos/Zeluqe/CutGut/releases?per_page=12";

#[derive(Clone, Debug)]
pub struct Release {
    pub version: String,
    pub tag: String,
    pub date: String,
    pub url: String,
    pub notes: String,
    pub asset_url: Option<String>,
    pub asset_name: Option<String>,
    /// Size of the file the button downloads, in bytes.
    pub asset_size: Option<u64>,
    /// Size of the unpacked `CutGut.exe`, so the dialog can show how much the
    /// installed app grows compared with the running build.
    #[allow(dead_code)] // dormant update dialog
    pub app_size: Option<u64>,
    /// Pre-release build, offered only on the beta channel.
    pub prerelease: bool,
}

#[derive(Clone, Debug)]
pub enum Status {
    Idle,
    Checking,
    UpToDate,
    /// The local override version is ahead of the latest GitHub release:
    /// a development build, never a downgrade target.
    LocalAhead,
    Available(Release),
    /// Releases ship Windows executables only, so there is nothing this
    /// build could download and swap itself for.
    Unsupported,
    Failed(String),
}

pub fn current_label() -> String {
    match local_version() {
        Some(version) => format_build_label(&version, true, BUILD_TIMESTAMP, BUILD_COMMIT),
        None => format_build_label(CURRENT, false, BUILD_TIMESTAMP, BUILD_COMMIT),
    }
}

fn format_build_label(version: &str, local: bool, timestamp: &str, commit: &str) -> String {
    let local_prefix = if local { "local • " } else { "" };
    format!("{version} ({local_prefix}{timestamp} • {commit})")
}

/// The version from a `local-version.txt` file next to the running
/// executable, when one is present and its first non-comment line looks
/// like a version. This is the developer's escape hatch while a newer
/// build exists only locally: set the file above the GitHub latest
/// (e.g. `0.2.2-local`) and the updater reports the local build as
/// ahead instead of offering the older published release. Deleting the
/// file (or shipping a build without one) restores the embedded version.
pub fn local_version() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    let path = exe.parent()?.join(LOCAL_VERSION_FILE);
    let text = std::fs::read_to_string(path).ok()?;
    parse_local_version(&text)
}

fn parse_local_version(text: &str) -> Option<String> {
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let version = line.trim_start_matches('v');
        let valid = version
            .chars()
            .next()
            .is_some_and(|first| first.is_ascii_digit())
            && version
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'));
        return valid.then(|| version.to_owned());
    }
    None
}

/// Effective current version: the local override when present, else the
/// version embedded at compile time.
pub fn effective_current() -> String {
    local_version().unwrap_or_else(|| CURRENT.to_owned())
}

pub fn check(ctx: egui::Context, beta: bool) -> Receiver<Status> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        // The in-app updater replaces a running Windows executable; there
        // is no such asset to fetch elsewhere, so the feed is not queried.
        #[cfg(not(windows))]
        let status = {
            let _ = beta;
            Ok(Status::Unsupported)
        };
        // The fake-release hook exists only in debug/QA builds (see
        // `crate::app::qa_env`); a shipped binary always hits the real feed.
        #[cfg(windows)]
        #[cfg(any(debug_assertions, feature = "qa"))]
        let status = match crate::app::qa_env("CUTGUT_FAKE_UPDATE") {
            Some(fake) => fake_release(&fake),
            None => real_status(beta),
        };
        #[cfg(windows)]
        #[cfg(not(any(debug_assertions, feature = "qa")))]
        let status = real_status(beta);
        let _ = tx.send(status.unwrap_or_else(Status::Failed));
        ctx.request_repaint();
    });
    rx
}

fn real_status(beta: bool) -> Result<Status, String> {
    fetch_latest(beta).map(|release| {
        let local = local_version();
        let current = local.as_deref().unwrap_or(CURRENT);
        if is_newer(current, &release.tag) {
            Status::Available(release)
        } else if local.is_some() && is_ahead(current, &release.tag) {
            Status::LocalAhead
        } else {
            Status::UpToDate
        }
    })
}

#[cfg(any(debug_assertions, feature = "qa"))]
fn fake_release(version: &str) -> Result<Status, String> {
    let version = version.trim().trim_start_matches('v').to_owned();
    // Optional test hook: point the fake release at a local setup or a test
    // asset, e.g. CUTGUT_FAKE_UPDATE_ASSET=file:///D:/build/CutGut-Setup.exe.
    let asset_url =
        crate::app::qa_env("CUTGUT_FAKE_UPDATE_ASSET").filter(|url| !url.trim().is_empty());
    let asset_name = asset_url.as_deref().and_then(|url| {
        url.rsplit(['/', '\\'])
            .next()
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
    });
    let notes = crate::app::qa_env("CUTGUT_FAKE_UPDATE_NOTES")
        .and_then(|path| std::fs::read_to_string(path).ok())
        .unwrap_or_else(default_fake_notes);
    Ok(Status::Available(Release {
        tag: format!("v{version}"),
        version: version.clone(),
        date: "test build".to_owned(),
        url: RELEASES.to_owned(),
        notes,
        asset_url,
        asset_name,
        // Plausible numbers so the update dialog can be screenshotted locally.
        asset_size: Some(31_500_000),
        app_size: Some(62_000_000),
        prerelease: false,
    }))
}

#[cfg(any(debug_assertions, feature = "qa"))]
fn default_fake_notes() -> String {
    r#"This is a local test of the update window for **CutGut**.

### Fixes

- The notes are rendered as headings, **bold** text and `inline code`.
- The card scrolls on its own; the gallery behind it stays still.

### Files

- `CutGut.exe` — the editor and gallery.
- `cutgut-cli.zip` — the command-line build (`cutgut.exe`).
"#
    .to_owned()
}

fn fetch_json(url: &str) -> Result<Value, String> {
    // System32 curl, https-only (initial request and redirects) and capped
    // at 8 MiB so a hostile or broken endpoint cannot grow `output` without
    // bound before the JSON parse.
    let output = cutgut::ffmpeg::curl_command()
        .args([
            "-sL",
            "--fail",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--connect-timeout",
            "3",
            "--max-time",
            "12",
            "--max-filesize",
            "8388608",
            "-H",
            "User-Agent: CutGut",
        ])
        .arg(url)
        .output()
        .map_err(|error| format!("Could not run curl: {error}"))?;
    if !output.status.success() {
        return Err("The GitHub release feed could not be reached.".to_owned());
    }
    serde_json::from_slice(&output.stdout)
        .map_err(|error| format!("The release feed was not valid JSON: {error}"))
}

fn fetch_latest(beta: bool) -> Result<Release, String> {
    if beta {
        let value = fetch_json(FEED)?;
        let release = value
            .as_array()
            .and_then(|items| {
                items
                    .iter()
                    .find(|item| !item["draft"].as_bool().unwrap_or(false))
            })
            .and_then(release_from_json);
        return release.ok_or_else(|| "The release feed had no usable release.".to_owned());
    }
    let value = fetch_json(API)?;
    release_from_json(&value).ok_or_else(|| "The release feed had no usable release.".to_owned())
}

/// The release history for the timeline: newest first, drafts skipped.
pub fn history(ctx: egui::Context) -> Receiver<Vec<Release>> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let releases = fetch_json(FEED)
            .ok()
            .and_then(|value| value.as_array().cloned())
            .map(|items| {
                items
                    .iter()
                    .filter(|item| !item["draft"].as_bool().unwrap_or(false))
                    .filter_map(release_from_json)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let _ = tx.send(releases);
        ctx.request_repaint();
    });
    rx
}

/// Bullets for the compact changelog. File lists from the release body are
/// dropped (the app already picks the right asset), and long sentences end on
/// a word boundary with an ellipsis instead of being cut mid-word.
pub fn summary_bullets(notes: &str, max: usize, limit: usize) -> Vec<String> {
    // A markdown bullet may wrap over several source lines; they are glued
    // back together so the card never shows a sentence that stops half-way.
    let mut bullets: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut skipping = false;
    fn flush(bullets: &mut Vec<String>, current: &mut String, limit: usize) {
        let text = current.trim();
        if !text.is_empty() && !is_asset_line(text) {
            bullets.push(shorten(text, limit));
        }
        current.clear();
    }
    for line in notes.lines() {
        let text = line.trim();
        if text.is_empty() {
            flush(&mut bullets, &mut current, limit);
            continue;
        }
        if let Some((_, title)) = heading(text) {
            flush(&mut bullets, &mut current, limit);
            skipping = is_asset_title(title);
            continue;
        }
        if skipping {
            continue;
        }
        let cleaned = text.replace("**", "").replace('`', "");
        let cleaned = cleaned.trim();
        if let Some(item) = bullet(cleaned) {
            flush(&mut bullets, &mut current, limit);
            if bullets.len() >= max {
                break;
            }
            current.push_str(item.trim());
        } else if !current.is_empty() && !cleaned.starts_with('|') {
            current.push(' ');
            current.push_str(cleaned);
        }
    }
    flush(&mut bullets, &mut current, limit);
    bullets.truncate(max);
    bullets
}

/// Sections of a release body that only list the packaged files.
fn is_asset_title(title: &str) -> bool {
    let lower = title.to_ascii_lowercase();
    ["download", "asset", "file", "pacz", "plik"]
        .iter()
        .any(|word| lower.contains(word))
}

fn is_asset_line(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    [".exe", ".zip", ".7z", ".sha256", "sha256", "cutgut-cli"]
        .iter()
        .any(|word| lower.contains(word))
}

fn shorten(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_owned();
    }
    let mut short = String::new();
    let mut width = 0;
    for word in text.split_whitespace() {
        let next = width + word.chars().count() + usize::from(!short.is_empty());
        if next > limit {
            break;
        }
        if !short.is_empty() {
            short.push(' ');
        }
        short.push_str(word);
        width = next;
    }
    short.push('…');
    short
}

fn release_from_json(value: &Value) -> Option<Release> {
    let tag = value["tag_name"].as_str()?.to_owned();
    let version = tag
        .trim_start_matches('v')
        .split(['-', '+'])
        .next()
        .unwrap_or_default()
        .to_owned();
    if version.is_empty() {
        return None;
    }
    let date = tag
        .split_once('-')
        .map(|(_, date)| date.to_owned())
        .or_else(|| {
            value["published_at"]
                .as_str()
                .and_then(|date| date.get(..10))
                .map(str::to_owned)
        })
        .unwrap_or_default()
        // Tags write the date as 2026.11.22; the UI shows one format only.
        .replace('.', "-");
    let assets = release_assets(value);
    let chosen = pick_asset(&assets);
    Some(Release {
        version,
        tag: tag.clone(),
        date,
        url: value["html_url"].as_str().unwrap_or(RELEASES).to_owned(),
        notes: value["body"].as_str().unwrap_or_default().to_owned(),
        asset_name: chosen.map(|asset| asset.name.clone()),
        asset_url: chosen.map(|asset| asset.url.clone()),
        asset_size: chosen.map(|asset| asset.size).filter(|size| *size > 0),
        app_size: assets
            .iter()
            .find(|asset| asset.name.eq_ignore_ascii_case("CutGut.exe"))
            .map(|asset| asset.size)
            .filter(|size| *size > 0),
        prerelease: value["prerelease"].as_bool().unwrap_or(false),
    })
}

struct Asset {
    name: String,
    url: String,
    size: u64,
}

fn release_assets(value: &Value) -> Vec<Asset> {
    value["assets"]
        .as_array()
        .map(|assets| {
            assets
                .iter()
                .filter_map(|asset| {
                    Some(Asset {
                        name: asset["name"].as_str()?.to_owned(),
                        url: asset["browser_download_url"].as_str()?.to_owned(),
                        size: asset["size"].as_u64().unwrap_or_default(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn pick_asset(assets: &[Asset]) -> Option<&Asset> {
    let lower = |name: &str| name.to_ascii_lowercase();
    assets
        .iter()
        .find(|asset| lower(&asset.name).contains("setup") && lower(&asset.name).ends_with(".exe"))
        .or_else(|| {
            assets
                .iter()
                .find(|asset| asset.name.eq_ignore_ascii_case("CutGut.exe"))
        })
        .or_else(|| {
            assets.iter().find(|asset| {
                let name = lower(&asset.name);
                name.ends_with(".exe") && !name.contains("cli")
            })
        })
}

/// Size of the running executable, so the dialog can show how much the
/// installed app grows compared with this build.
#[allow(dead_code)] // dormant update dialog UI
pub fn installed_size() -> Option<u64> {
    std::env::current_exe()
        .ok()?
        .metadata()
        .ok()
        .map(|metadata| metadata.len())
        .filter(|size| *size > 0)
}

/// A background download: the receiver reports where it saved the file, and
/// `bytes` is updated while curl writes so the button can show progress.
pub struct Download {
    pub rx: Receiver<Result<PathBuf, String>>,
    pub bytes: Arc<AtomicU64>,
}

/// Downloads the release asset into the user's Downloads folder.
pub fn download(release: &Release, ctx: egui::Context) -> Download {
    let release = release.clone();
    let (tx, rx) = mpsc::channel();
    let bytes = Arc::new(AtomicU64::new(0));
    let counter = bytes.clone();
    std::thread::spawn(move || {
        let result = download_asset(&release, &counter, &ctx);
        if let Ok(path) = &result {
            if let Ok(meta) = std::fs::metadata(path) {
                counter.store(meta.len(), Ordering::Relaxed);
            }
        }
        let _ = tx.send(result);
        ctx.request_repaint();
    });
    Download { rx, bytes }
}

/// Hard ceiling for an update download, whatever the feed claims.
const MAX_UPDATE_BYTES: u64 = 250 * 1024 * 1024;

/// Curl `--max-filesize` for the update asset: the size advertised in the
/// feed plus 1 MiB of slack, clamped to `MAX_UPDATE_BYTES`.
fn download_max_filesize(asset_size: Option<u64>) -> u64 {
    asset_size
        .filter(|size| *size > 0)
        .map(|size| size.saturating_add(1024 * 1024))
        .unwrap_or(MAX_UPDATE_BYTES)
        .min(MAX_UPDATE_BYTES)
}

fn parse_sha256(text: &str) -> Option<String> {
    text.lines().map(str::trim).find_map(|line| {
        let candidate = line.split_whitespace().next()?;
        (candidate.len() == 64 && candidate.chars().all(|ch| ch.is_ascii_hexdigit()))
            .then(|| candidate.to_ascii_lowercase())
    })
}

fn sha256_hex(path: &Path) -> Result<String, String> {
    #[cfg(windows)]
    let output = cutgut::ffmpeg::system32_command("certutil.exe")
        .arg("-hashfile")
        .arg(path)
        .arg("SHA256")
        .output()
        .map_err(|error| error.to_string())?;
    #[cfg(not(windows))]
    let output = cutgut::ffmpeg::command("sha256sum")
        .arg(path)
        .output()
        .map_err(|error| error.to_string())?;
    if !output.status.success() {
        return Err("Could not hash the downloaded update.".to_owned());
    }
    parse_sha256(&String::from_utf8_lossy(&output.stdout))
        .ok_or_else(|| "Could not read the downloaded update hash.".to_owned())
}

/// Verify an asset against its release sidecar. A failed check removes the
/// asset so an incomplete or tampered download cannot be installed.
fn verify_sha256(asset: &Path, checksum: &Path) -> Result<(), String> {
    let result: Result<(), String> = (|| {
        let text = std::fs::read_to_string(checksum)
            .map_err(|_| "Could not read the release SHA-256 checksum.".to_owned())?;
        let expected = parse_sha256(&text)
            .ok_or_else(|| "The release SHA-256 checksum is invalid.".to_owned())?;
        let actual = sha256_hex(asset)?;
        if actual == expected {
            Ok(())
        } else {
            Err(format!(
                "The downloaded update failed its SHA-256 check (expected {expected}, got {actual})."
            ))
        }
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(asset);
    }
    result
}

fn download_checksum(url: &str, path: &Path) -> Result<(), String> {
    let status = cutgut::ffmpeg::curl_command()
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
            "30",
            "--max-filesize",
            "4096",
            "--output",
        ])
        .arg(path)
        .arg(url)
        .status()
        .map_err(|error| format!("Could not download the release checksum: {error}"))?;
    if !status.success() || !path.is_file() {
        let _ = std::fs::remove_file(path);
        return Err("Could not download the release SHA-256 checksum.".to_owned());
    }
    Ok(())
}

/// Stops and joins the partial-file watcher on every exit path.
///
/// `curl` is spawned with `?`, so a spawn error would otherwise skip the
/// explicit stop/join below and leave the watcher alive until the process ends.
struct DownloadWatcherGuard {
    finished: Arc<AtomicBool>,
    watcher: Option<std::thread::JoinHandle<()>>,
}

impl DownloadWatcherGuard {
    fn stop(&mut self) {
        self.finished.store(true, Ordering::Relaxed);
        if let Some(watcher) = self.watcher.take() {
            let _ = watcher.join();
        }
    }
}

impl Drop for DownloadWatcherGuard {
    fn drop(&mut self) {
        self.stop();
    }
}

fn download_asset(
    release: &Release,
    bytes: &Arc<AtomicU64>,
    ctx: &egui::Context,
) -> Result<PathBuf, String> {
    let url = release
        .asset_url
        .as_deref()
        .ok_or_else(|| "This release has no downloadable executable.".to_owned())?;
    let directory = downloads_dir();
    std::fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
    let asset = release
        .asset_name
        .clone()
        .unwrap_or_else(|| format!("CutGut-{}.exe", release.version));
    let asset = if asset.eq_ignore_ascii_case("CutGut.exe") {
        format!("CutGut-{}.exe", release.version)
    } else {
        asset
    };
    let path = match unique_path(directory.join(asset)) {
        Some(path) => path,
        None => return Err("Could not find a free file name in the downloads folder.".to_owned()),
    };
    // Keep the partial file out of the way until curl finishes: a broken
    // download must never leave a runnable-looking .exe behind.
    let partial = path.with_extension("part");
    // Watch the partial file so the button fills up while curl writes it.
    let watch = partial.clone();
    let counter = bytes.clone();
    let repaint = ctx.clone();
    let finished = Arc::new(AtomicBool::new(false));
    let stop = finished.clone();
    let watcher = std::thread::spawn(move || {
        while !stop.load(Ordering::Relaxed) {
            if let Ok(meta) = std::fs::metadata(&watch) {
                counter.store(meta.len(), Ordering::Relaxed);
                repaint.request_repaint();
            }
            std::thread::sleep(Duration::from_millis(120));
        }
    });
    let mut watcher_guard = DownloadWatcherGuard {
        finished,
        watcher: Some(watcher),
    };
    let max_filesize = download_max_filesize(release.asset_size).to_string();
    let status = cutgut::ffmpeg::curl_command()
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
            "300",
        ])
        .args(["--max-filesize", &max_filesize, "--output"])
        .arg(&partial)
        .arg(url)
        .status()
        .map_err(|error| format!("Could not run curl: {error}"))?;
    watcher_guard.stop();
    if !status.success() || !partial.is_file() {
        let _ = std::fs::remove_file(&partial);
        return Err("Check the connection and try again.".to_owned());
    }
    // Fetch the sidecar from the same release and verify before renaming the
    // asset. A missing checksum or a mismatch leaves no runnable download.
    let checksum_dir = match tempfile::tempdir() {
        Ok(dir) => dir,
        Err(error) => {
            let _ = std::fs::remove_file(&partial);
            return Err(format!("Could not create a checksum workspace: {error}"));
        }
    };
    let checksum_path = checksum_dir.path().join("update.sha256");
    if let Err(error) = download_checksum(&format!("{url}.sha256"), &checksum_path) {
        let _ = std::fs::remove_file(&partial);
        return Err(error);
    }
    if let Err(error) = verify_sha256(&partial, &checksum_path) {
        let _ = std::fs::remove_file(&path);
        return Err(error);
    }
    std::fs::rename(&partial, &path).map_err(|error| {
        let _ = std::fs::remove_file(&partial);
        format!("Could not save the update: {error}")
    })?;
    Ok(path)
}

fn unique_path(path: PathBuf) -> Option<PathBuf> {
    if !path.exists() {
        return Some(path);
    }
    let stem = path
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_else(|| "CutGut".to_owned());
    let extension = path
        .extension()
        .map(|extension| extension.to_string_lossy().into_owned())
        .unwrap_or_else(|| "exe".to_owned());
    for index in 2.. {
        let candidate = path.with_file_name(format!("{stem}-{index}.{extension}"));
        if !candidate.exists() {
            return Some(candidate);
        }
    }
    None
}

fn downloads_dir() -> PathBuf {
    if let Some(profile) = std::env::var_os("USERPROFILE") {
        let directory = PathBuf::from(profile).join("Downloads");
        if std::fs::create_dir_all(&directory).is_ok() && directory.is_dir() {
            return directory;
        }
    }
    std::env::temp_dir()
}

pub fn show_in_folder(path: &Path) {
    let _ = cutgut::ffmpeg::command("explorer")
        .arg(format!("/select,{}", path.display()))
        .spawn();
}

/// The in-app update prefers the Inno Setup asset, which also refreshes the
/// Start-menu shortcut; a portable build is installed by `install_in_place`.
pub fn is_installer(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .map(|name| {
            let name = name.to_ascii_lowercase();
            name.contains("setup") && name.ends_with(".exe")
        })
        .unwrap_or(false)
}

/// Starts the downloaded installer and lets it close this copy. The setup uses
/// the same AppId and install directory, so it replaces the old build and its
/// Start-menu shortcut instead of adding a second entry. CutGut.iss deliberately
/// omits `skipifsilent`: its post-install entry starts the new executable after
/// `/SILENT`, while this process exits.
pub fn run_installer(path: &Path) -> Result<(), String> {
    if !is_installer(path) {
        return Err("The downloaded file is not an installer.".to_owned());
    }
    let mut command = std::process::Command::new(path);
    command.args([
        "/SILENT",
        "/CLOSEAPPLICATIONS",
        "/FORCECLOSEAPPLICATIONS",
        "/NORESTART",
    ]);
    if let Some(parent) = path.parent() {
        command.current_dir(parent);
    }
    command
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("Could not start the installer: {error}"))
}

/// Smallest file that can plausibly be a CutGut build; guards against an
/// error page saved as `.exe`.
const MIN_BUILD_BYTES: u64 = 1_000_000;

/// A portable build: a bare `CutGut.exe` that can replace this one.
pub fn is_build(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("exe"))
        && !is_installer(path)
}

/// Flag handed to the restarted copy so it waits for this process to exit
/// before taking the single-instance mutex (see
/// `single_instance::wait_for_pid`). Duplicated there because the
/// single-instance module is Windows-only and this one is not; keep the
/// two spellings in sync.
const WAIT_FOR_PID_FLAG: &str = "--wait-for-pid";

/// Replaces the running executable with the downloaded build and restarts
/// into it. Windows lets a process rename its own image, and the path does
/// not change, so the Start-menu shortcut that opened this copy keeps
/// pointing at CutGut; the previous file stays next to it as `<name>.old`.
///
/// The new copy is spawned with `--wait-for-pid <this pid>`: it blocks in
/// `wait_for_pid` *before* acquiring the single-instance guard, and the
/// caller then exits, which releases the mutex and lets the waiting copy
/// take over. Without the wait the new copy would signal this process to
/// show its window and bow out, and the user would be left hunting for the
/// shortcut after clicking "Download & restart".
pub fn install_in_place(downloaded: &Path) -> Result<(), String> {
    let exe = std::env::current_exe()
        .map_err(|error| format!("Could not locate the running CutGut: {error}"))?;
    replace_exe(&exe, downloaded)?;
    // The binary was swapped in place, but keep the autostart entry
    // pointed at the placed copy explicitly (the restarted build also
    // re-syncs on launch; this covers a path change during the swap).
    if crate::settings::Settings::load().launch_on_startup {
        crate::app::system::sync_autostart_at(true, &exe);
    }
    restart_self(&exe)
}

/// Spawns the build now sitting at `exe` (the replacement just moved into
/// place) and tells it to wait for this process to exit first. Dropping
/// the `Child` handle does not terminate the detached copy.
fn restart_self(exe: &Path) -> Result<(), String> {
    let own_args: Vec<String> = std::env::args().collect();
    let mut args = vec![
        WAIT_FOR_PID_FLAG.to_string(),
        std::process::id().to_string(),
    ];
    args.extend(forwarded_args(&own_args));
    let mut command = std::process::Command::new(exe);
    command.args(&args);
    if let Some(parent) = exe.parent() {
        command.current_dir(parent);
    }
    command.spawn().map(|_| ()).map_err(|error| {
        format!("The new build is in place, but CutGut could not be restarted: {error}")
    })
}

/// The arguments to forward to the restarted copy: everything this
/// instance was launched with, except any `--wait-for-pid` hand-off
/// (ours names a pid that is about to be gone, and forwarding it would
/// make the copy wait on a stranger) and the program name.
fn forwarded_args(args: &[String]) -> Vec<String> {
    let joined_prefix = format!("{WAIT_FOR_PID_FLAG}=");
    let mut forwarded = Vec::new();
    let mut index = 1;
    while index < args.len() {
        let arg = &args[index];
        if arg == WAIT_FOR_PID_FLAG {
            index += 2;
        } else if arg.starts_with(&joined_prefix) {
            index += 1;
        } else {
            forwarded.push(arg.clone());
            index += 1;
        }
    }
    forwarded
}

/// Drops the downloaded copy once it is in place. Antivirus scanners can hold
/// a fresh `.exe` for a moment, so retry briefly before giving up.
pub fn remove_downloaded(path: &Path) {
    for _ in 0..8 {
        if std::fs::remove_file(path).is_ok() || !path.exists() {
            return;
        }
        std::thread::sleep(Duration::from_millis(150));
    }
}

fn replace_exe(exe: &Path, downloaded: &Path) -> Result<(), String> {
    let meta = std::fs::metadata(downloaded)
        .map_err(|error| format!("Could not read the update: {error}"))?;
    if meta.len() < MIN_BUILD_BYTES {
        return Err("The downloaded file looks incomplete.".to_owned());
    }
    let mut magic = [0_u8; 2];
    if let Ok(mut file) = std::fs::File::open(downloaded) {
        use std::io::Read;
        if file.read_exact(&mut magic).is_err() || &magic != b"MZ" {
            return Err("The downloaded file is not a CutGut build.".to_owned());
        }
    }
    let name = exe
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("CutGut.exe")
        .to_owned();
    let fresh = exe.with_file_name(format!("{name}.new"));
    let old = exe.with_file_name(format!("{name}.old"));
    std::fs::copy(downloaded, &fresh)
        .map_err(|error| format!("Could not stage the update: {error}"))?;
    let _ = std::fs::remove_file(&old);
    std::fs::rename(exe, &old).map_err(|error| {
        let _ = std::fs::remove_file(&fresh);
        format!("Could not close the old build: {error}")
    })?;
    std::fs::rename(&fresh, exe).map_err(|error| {
        // Never leave the folder without a runnable CutGut.
        let _ = std::fs::rename(&old, exe);
        format!("Could not place the new build: {error}")
    })?;
    Ok(())
}

/// A deliberately small Markdown renderer for release notes: headings, bullet
/// lists, **bold** and `inline code`. It is enough for the GitHub release body
/// and avoids pulling a full Markdown/HTML stack into the binary.
#[allow(dead_code)] // dormant update dialog UI
pub fn release_notes_ui(ui: &mut egui::Ui, notes: &str) {
    let palette = Palette::get(ui);
    let mut lines = notes.lines().peekable();
    while let Some(line) = lines.next() {
        let text = line.trim();
        if text.is_empty() {
            ui.add_space(5.0);
            continue;
        }
        if let Some((level, heading)) = heading(text) {
            let size = match level {
                1 => 23.0,
                2 => 18.5,
                _ => 15.5,
            };
            ui.add_space(if level <= 2 { 6.0 } else { 5.0 });
            ui.label(
                RichText::new(heading)
                    .size(size)
                    .strong()
                    .color(palette.accent),
            );
            ui.add_space(2.0);
            continue;
        }
        if let Some(item) = bullet(text) {
            // GitHub wraps long bullets across source lines; keep the
            // continuation with the bullet instead of turning it into a
            // separate paragraph at the left edge.
            let mut item = item.to_owned();
            while let Some(next) = lines.peek() {
                let next = next.trim();
                if next.is_empty() || heading(next).is_some() || bullet(next).is_some() {
                    break;
                }
                item.push(' ');
                item.push_str(next);
                lines.next();
            }
            ui.horizontal_top(|ui| {
                ui.label(RichText::new("•").size(14.5).color(palette.accent));
                ui.add(egui::Label::new(inline_job(&item, 13.5, &palette)).wrap());
            });
            ui.add_space(2.0);
            continue;
        }
        // Join soft-wrapped Markdown paragraphs until the next block.
        let mut paragraph = text.to_owned();
        while let Some(next) = lines.peek() {
            let next = next.trim();
            if next.is_empty() || heading(next).is_some() || bullet(next).is_some() {
                break;
            }
            paragraph.push(' ');
            paragraph.push_str(next);
            lines.next();
        }
        ui.add(egui::Label::new(inline_job(&paragraph, 13.5, &palette)).wrap());
        ui.add_space(3.0);
    }
}

fn heading(line: &str) -> Option<(usize, &str)> {
    let level = line
        .chars()
        .take_while(|character| *character == '#')
        .count();
    if level == 0 || level > 6 {
        return None;
    }
    let rest = line[level..].strip_prefix(' ')?.trim();
    if rest.is_empty() {
        None
    } else {
        Some((level, rest))
    }
}

fn bullet(line: &str) -> Option<&str> {
    line.strip_prefix("- ")
        .or_else(|| line.strip_prefix("* "))
        .or_else(|| line.strip_prefix("• "))
        .map(str::trim)
}

#[allow(dead_code)] // dormant update dialog UI
fn inline_job(text: &str, size: f32, palette: &Palette) -> LayoutJob {
    let normal = TextFormat {
        font_id: FontId::proportional(size),
        color: palette.text,
        ..Default::default()
    };
    let bold = TextFormat {
        font_id: FontId::proportional(size),
        color: palette.accent,
        ..Default::default()
    };
    let code = TextFormat {
        font_id: FontId::monospace(size - 0.5),
        color: palette.text,
        background: palette.raised,
        ..Default::default()
    };
    let mut job = LayoutJob::default();
    let mut index = 0;
    while index < text.len() {
        let rest = &text[index..];
        if let Some(code_text) = rest.strip_prefix('`') {
            if let Some(end) = code_text.find('`') {
                job.append(&code_text[..end], 0.0, code.clone());
                index += end + 2;
                continue;
            }
        }
        if let Some(bold_text) = rest.strip_prefix("**") {
            if let Some(end) = bold_text.find("**") {
                job.append(&bold_text[..end], 0.0, bold.clone());
                index += end + 4;
                continue;
            }
        }
        let next = rest
            .find(['`', '*'])
            .filter(|next| *next > 0)
            .unwrap_or(rest.len());
        job.append(&rest[..next], 0.0, normal.clone());
        index += next;
    }
    job
}

/// Numeric compare of the `MAJOR.MINOR.PATCH` part. When the version is equal,
/// a later build date still counts as an update, because the release scheme puts
/// the date in the tag.
pub fn is_newer(current: &str, latest_tag: &str) -> bool {
    let latest = latest_tag.trim_start_matches('v');
    let (latest_core, latest_date) = latest.split_once('-').unwrap_or((latest, ""));
    if core(latest_core) > core(current) {
        return true;
    }
    if core(latest_core) < core(current) {
        return false;
    }
    !latest_date.is_empty() && latest_date > BUILD_DATE
}

/// True when `current`'s core version is strictly above the release
/// tag's - the local build is ahead of anything GitHub has published,
/// so updating would be a downgrade. Equal cores fall through to the
/// build-date rule in `is_newer`, which is how a later published build
/// of the same version becomes an update again.
fn is_ahead(current: &str, latest_tag: &str) -> bool {
    let latest = latest_tag.trim_start_matches('v');
    let (latest_core, _) = latest.split_once('-').unwrap_or((latest, ""));
    core(current) > core(latest_core)
}

fn core(version: &str) -> (u64, u64, u64) {
    let mut parts = version.split('.').map(|part| {
        part.chars()
            .take_while(char::is_ascii_digit)
            .collect::<String>()
            .parse()
            .unwrap_or(0)
    });
    (
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
    )
}

/// Only this project's own release pages may be handed to `cmd /C start`:
/// the URL otherwise comes from a feed response, and a value such as
/// `.../releases/x&calc` would be interpreted by the shell. The character
/// ban also rejects whitespace/control characters and `%`, which cmd would
/// expand before `start` ever sees the URL.
fn is_allowed_release_url(url: &str) -> bool {
    const RELEASE_URL_PREFIX: &str = "https://github.com/Zeluqe/CutGut/releases/";
    (url == RELEASES || url.starts_with(RELEASE_URL_PREFIX))
        && !url.chars().any(|ch| {
            ch.is_control()
                || ch.is_whitespace()
                || matches!(ch, '"' | '\'' | '&' | '|' | '<' | '>' | '^' | '%' | ';')
        })
}

pub fn open(url: &str) {
    if !is_allowed_release_url(url) {
        return;
    }
    let _ = cutgut::ffmpeg::command("cmd")
        .args(["/C", "start", "", url])
        .spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_label_contains_timestamp_and_short_commit() {
        assert_eq!(
            format_build_label("0.4.2-beta2", true, "2026-12-21 23:55:00", "a1b2c3d"),
            "0.4.2-beta2 (local • 2026-12-21 23:55:00 • a1b2c3d)"
        );
        assert_eq!(
            format_build_label("0.4.2", false, "2026-12-21 23:55:00", "a1b2c3d"),
            "0.4.2 (2026-12-21 23:55:00 • a1b2c3d)"
        );
    }

    #[test]
    fn a_newer_version_is_an_update() {
        assert!(is_newer("0.2.1", "v0.3.0-2026-12-01"));
        assert!(is_newer("0.9.9", "v1.0.0"));
        assert!(!is_newer("0.2.1", &format!("v0.2.1-{BUILD_DATE}")));
        assert!(!is_newer("0.2.1", "v0.2.0-2026-11-22"));
    }

    #[test]
    fn the_download_cap_tracks_the_feed_size_with_a_hard_ceiling() {
        assert_eq!(
            download_max_filesize(Some(31_500_000)),
            31_500_000 + 1024 * 1024
        );
        assert_eq!(download_max_filesize(None), 250 * 1024 * 1024);
        assert_eq!(download_max_filesize(Some(0)), 250 * 1024 * 1024);
        assert_eq!(
            download_max_filesize(Some(300 * 1024 * 1024)),
            250 * 1024 * 1024
        );
    }

    #[test]
    fn only_own_release_urls_reach_the_shell() {
        assert!(is_allowed_release_url(RELEASES));
        assert!(is_allowed_release_url(
            "https://github.com/Zeluqe/CutGut/releases/tag/v0.3.0"
        ));
        assert!(!is_allowed_release_url(
            "https://evil.test/releases/tag/v0.3.0"
        ));
        assert!(!is_allowed_release_url(
            "http://github.com/Zeluqe/CutGut/releases/tag/v0.3.0"
        ));
        assert!(!is_allowed_release_url(
            "https://github.com/Zeluqe/CutGut/releases/tag/v0.3.0&calc"
        ));
        assert!(!is_allowed_release_url(
            "https://github.com/Zeluqe/CutGut/releases/tag/%PATH%"
        ));
    }

    #[test]
    fn a_local_version_ahead_of_github_is_not_an_update() {
        assert!(is_ahead("0.2.2-local", "v0.2.1-2026-11-22"));
        assert!(!is_newer("0.2.2-local", "v0.2.1-2026-11-22"));
        assert!(!is_ahead("0.2.1", "v0.2.1-2026-11-22"));
        assert!(!is_ahead("0.2.0", "v0.2.1-2026-11-22"));
        // Once the same core is published with a later date, it updates again.
        assert!(is_newer("0.2.2-local", "v0.2.2-9999-12-31"));
    }

    #[test]
    fn the_local_version_file_parses_its_first_version_line() {
        let text = "# CutGut local version\n# bump above GitHub latest\n\n0.2.2-local\n";
        assert_eq!(parse_local_version(text).as_deref(), Some("0.2.2-local"));
        assert_eq!(parse_local_version(" v0.3.0 \n").as_deref(), Some("0.3.0"));
        assert_eq!(parse_local_version("# only comments\n\n"), None);
        assert_eq!(parse_local_version("not a version\n0.2.2\n"), None);
    }

    #[test]
    fn a_later_build_of_the_same_version_is_an_update() {
        assert!(is_newer("0.2.1", "v0.2.1-9999-12-31"));
        assert!(!is_newer("0.2.1", "v0.2.1"));
    }

    #[test]
    fn tag_date_is_used_for_the_release_label() {
        let value: Value = serde_json::from_str(
            r#"{"tag_name":"v0.3.0-2026-12-01","html_url":"https://example.test","body":"notes"}"#,
        )
        .unwrap();
        let release = release_from_json(&value).unwrap();
        assert_eq!(release.version, "0.3.0");
        assert_eq!(release.date, "2026-12-01");
    }

    #[test]
    fn dotted_tag_dates_are_shown_with_dashes() {
        let value: Value = serde_json::from_str(
            r#"{"tag_name":"v0.2.1-2026.11.22","html_url":"https://example.test","body":"notes"}"#,
        )
        .unwrap();
        let release = release_from_json(&value).unwrap();
        assert_eq!(release.date, "2026-11-22");
    }

    #[test]
    fn the_changelog_drops_file_lists_and_ends_on_a_word() {
        let notes = concat!(
            "### Changes\n",
            "- **Performance:** Re-encoded the 26 motion loops to 960x540 for faster decoding.\n",
            "- **Backgrounds:** One pipeline for built-in and custom images.\n\n",
            "### Downloads\n",
            "- `CutGut.exe` - the editor and gallery.\n",
            "- `cutgut-cli.zip` - the command-line build.\n",
        );
        let bullets = summary_bullets(notes, 3, 44);
        assert_eq!(bullets.len(), 2, "asset bullets must be dropped");
        assert!(bullets[0].starts_with("Performance:"));
        assert!(bullets[0].ends_with('…'), "long lines are cut with a word");
        assert!(!bullets[0].contains("  "), "the cut lands between words");
        assert_eq!(bullets[1], "Backgrounds: One pipeline for built-in and…");
    }

    #[test]
    fn the_update_asset_prefers_the_installer_and_ignores_the_cli_zip() {
        let value: Value = serde_json::from_str(
            r#"{
                "tag_name": "v0.3.0-2026-12-01",
                "assets": [
                    {"name":"cutgut-cli.zip","browser_download_url":"https://example.test/cli.zip","size":900},
                    {"name":"CutGut.exe","browser_download_url":"https://example.test/CutGut.exe","size":62000000},
                    {"name":"CutGut-Setup-0.3.0.exe","browser_download_url":"https://example.test/setup.exe","size":31500000}
                ]
            }"#,
        )
        .unwrap();
        let assets = release_assets(&value);
        let chosen = pick_asset(&assets).expect("an installer should be picked");
        assert_eq!(chosen.name, "CutGut-Setup-0.3.0.exe");
        assert_eq!(chosen.url, "https://example.test/setup.exe");
        assert_eq!(chosen.size, 31_500_000);
        // The dialog compares this with the running executable.
        let release = release_from_json(&value).unwrap();
        assert_eq!(release.asset_size, Some(31_500_000));
        assert_eq!(release.app_size, Some(62_000_000));
    }

    #[test]
    fn setup_assets_are_recognized_as_installers() {
        assert!(is_installer(Path::new(
            "C:/Downloads/CutGut-Setup-0.3.0.exe"
        )));
        assert!(is_installer(Path::new("C:/Downloads/CutGutSetup.exe")));
        assert!(!is_installer(Path::new("C:/Downloads/CutGut-0.3.0.exe")));
    }

    #[test]
    fn portable_builds_replace_the_running_file() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("CutGut.exe");
        let fresh = dir.path().join("CutGut-9.9.9.exe");
        std::fs::write(&exe, b"MZ old build").unwrap();
        let mut bytes = vec![0_u8; MIN_BUILD_BYTES as usize];
        bytes[..2].copy_from_slice(b"MZ");
        std::fs::write(&fresh, &bytes).unwrap();
        replace_exe(&exe, &fresh).unwrap();
        assert_eq!(std::fs::read(&exe).unwrap().len(), bytes.len());
        assert_eq!(
            std::fs::read(dir.path().join("CutGut.exe.old")).unwrap(),
            b"MZ old build"
        );
        assert!(!dir.path().join("CutGut.exe.new").exists());
        // The guard keeps an error page from becoming the new build.
        let junk = dir.path().join("CutGut-9.9.9.exe");
        std::fs::write(&junk, vec![b'<'; MIN_BUILD_BYTES as usize]).unwrap();
        assert!(replace_exe(&exe, &junk).is_err());
        assert_eq!(std::fs::read(&exe).unwrap().len(), bytes.len());
    }

    #[test]
    fn silent_installer_launches_the_new_build() {
        let script = include_str!("../../installer/CutGut.iss");
        let run = script
            .lines()
            .find(|line| line.contains("MyAppExeName") && line.contains("Flags:"))
            .expect("installer post-install entry");
        assert!(run.contains("postinstall"), "{run}");
        assert!(!run.contains("skipifsilent"), "{run}");
    }

    #[test]
    fn release_packages_include_license_notices() {
        let installer = include_str!("../../installer/CutGut.iss");
        for source in [
            "..\\LICENSE",
            "..\\cutgut-gui\\assets\\Geist-OFL.txt",
            "..\\licenses\\keyline-icons-MIT.txt",
            "..\\cutgut-gui\\assets\\games\\SOURCES.md",
        ] {
            assert!(
                installer.contains(&format!("Source: \"{source}\"")),
                "missing installer license source {source}"
            );
        }
        assert_eq!(installer.matches("DestDir: \"{app}\\licenses\"").count(), 4);

        let workflow = include_str!("../../.github/workflows/ci.yml");
        for notice in [
            "licenses\\LICENSE",
            "licenses\\Geist-OFL.txt",
            "licenses\\keyline-icons-MIT.txt",
            "licenses\\SOURCES.md",
        ] {
            assert!(
                workflow.contains(notice),
                "missing CI license notice {notice}"
            );
        }
        for notice in [
            "linux-package/licenses/LICENSE",
            "linux-package/licenses/Geist-OFL.txt",
            "linux-package/licenses/keyline-icons-MIT.txt",
            "linux-package/licenses/SOURCES.md",
        ] {
            assert!(
                workflow.contains(notice),
                "missing Linux package license notice {notice}"
            );
        }
        assert!(workflow.contains("cutgut-gui cutgut assets licenses"));
        assert!(workflow.contains("assets, licenses"));
        assert!(workflow.contains("CutGut-licenses.zip"));

        let build = include_str!("../../installer/build.ps1");
        assert!(build.contains("%LOCALAPPDATA%\\Programs\\CutGut"));
    }

    #[test]
    fn sha256_parser_accepts_release_sidecars_and_certutil_output() {
        let hash = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert_eq!(
            parse_sha256(&format!("{hash}  CutGut.exe\n")).as_deref(),
            Some(hash)
        );
        let certutil = format!("SHA256 hash of update:\r\n{}\r\n", hash.to_uppercase());
        assert_eq!(parse_sha256(&certutil).as_deref(), Some(hash));
        assert_eq!(parse_sha256("not a checksum"), None);
    }

    #[test]
    fn sha256_verification_checks_hash_and_removes_bad_files() {
        let dir = tempfile::tempdir().unwrap();
        let asset = dir.path().join("asset.exe");
        let checksum = dir.path().join("asset.sha256");
        let hash = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        std::fs::write(&asset, b"abc").unwrap();
        std::fs::write(&checksum, format!("{hash}  asset.exe\n")).unwrap();
        verify_sha256(&asset, &checksum).unwrap();
        assert!(asset.is_file());

        std::fs::write(&checksum, format!("{}  asset.exe\n", "0".repeat(64))).unwrap();
        assert!(verify_sha256(&asset, &checksum).is_err());
        assert!(!asset.exists());

        std::fs::write(&asset, b"abc").unwrap();
        let missing = dir.path().join("missing.sha256");
        assert!(verify_sha256(&asset, &missing).is_err());
        assert!(!asset.exists());
        assert!(sha256_hex(&dir.path().join("missing.exe")).is_err());
    }

    #[test]
    fn restart_args_drop_the_wait_for_pid_handoff() {
        let separate = vec![
            "CutGut.exe".to_string(),
            WAIT_FOR_PID_FLAG.to_string(),
            "4242".to_string(),
            "--some-flag".to_string(),
            "value".to_string(),
        ];
        assert_eq!(
            forwarded_args(&separate),
            vec!["--some-flag".to_string(), "value".to_string()]
        );
        let joined = vec![
            "CutGut.exe".to_string(),
            format!("{WAIT_FOR_PID_FLAG}=4242"),
        ];
        assert!(forwarded_args(&joined).is_empty());
    }

    #[test]
    fn markdown_headings_and_bullets_are_recognized() {
        assert_eq!(heading("### Files"), Some((3, "Files")));
        assert_eq!(heading("####### no"), None);
        assert_eq!(
            bullet("- `CutGut.exe` — editor"),
            Some("`CutGut.exe` — editor")
        );
    }

    #[test]
    fn download_watcher_guard_stops_and_joins_on_drop() {
        let finished = Arc::new(AtomicBool::new(false));
        let stopped = Arc::new(AtomicBool::new(false));
        let watch_stop = finished.clone();
        let watch_stopped = stopped.clone();
        let watcher = std::thread::spawn(move || {
            while !watch_stop.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(1));
            }
            watch_stopped.store(true, Ordering::Relaxed);
        });

        drop(DownloadWatcherGuard {
            finished,
            watcher: Some(watcher),
        });

        assert!(stopped.load(Ordering::Relaxed));
    }
}
