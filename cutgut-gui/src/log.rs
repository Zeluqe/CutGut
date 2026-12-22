//! Append-only log in `%APPDATA%\CutGut\logs`.
//!
//! Exports hand ffmpeg a long argument list and can fail with a page of stderr;
//! a four-second toast cannot carry that. Every job records what it was asked to
//! do and how it ended, and the error dialog shows the same text plus where the
//! file lives — so a bad export can be diagnosed after the fact.

use std::fs::OpenOptions;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use crate::settings::config_dir;

/// How many daily files are kept before the oldest ones are dropped.
const KEEP_FILES: usize = 7;
/// A daily log larger than this rotates to `<name>.log.1` before the next
/// entry, so one runaway job cannot grow the file without bound.
const MAX_LOG_BYTES: u64 = 5 * 1024 * 1024;
/// How much of the log `diagnostics` reads back: the last 128 KiB.
const DIAGNOSTICS_TAIL_BYTES: u64 = 128 * 1024;
/// Lines of the tail that end up in a bug report.
const DIAGNOSTICS_TAIL_LINES: usize = 60;

fn log_dir() -> PathBuf {
    config_dir().join("logs")
}

fn log_path() -> PathBuf {
    let day = chrono::Local::now().format("%Y-%m-%d");
    log_dir().join(format!("cutgut-{day}.log"))
}

/// Folder holding the logs; the error dialog offers to open it.
pub fn directory() -> PathBuf {
    log_dir()
}

/// Numbered backups retained for each active log. Together with the active
/// file this bounds every log family to four files.
const KEEP_ROTATED_FILES: usize = 3;

static LOG_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

fn log_lock() -> &'static Mutex<()> {
    LOG_LOCK.get_or_init(|| Mutex::new(()))
}

fn rotated_path(path: &Path, index: usize) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(format!(".{index}"));
    PathBuf::from(name)
}

/// Splits `name.log.2` into its active path and rotation index.
fn rotation_parts(path: &Path) -> Option<(PathBuf, usize)> {
    let name = path.file_name()?.to_string_lossy();
    let (base, suffix) = name.rsplit_once('.')?;
    let index = suffix.parse::<usize>().ok()?;
    if index == 0 || !base.ends_with(".log") {
        return None;
    }
    Some((path.with_file_name(base), index))
}

/// Dropped when the log gets too long, so one runaway job cannot fill a disk.
/// Active daily logs use the existing seven-file retention policy; numbered
/// backups are kept only for a live active log and capped per family.
fn trim_old_files() {
    let _guard = log_lock().lock().unwrap_or_else(|error| error.into_inner());
    let Ok(entries) = std::fs::read_dir(log_dir()) else {
        return;
    };
    let files: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| path.is_file())
        .collect();
    let mut active: Vec<PathBuf> = files
        .iter()
        .filter(|path| path.extension().is_some_and(|ext| ext == "log"))
        .cloned()
        .collect();
    active.sort();
    let excess = active.len().saturating_sub(KEEP_FILES);
    for path in active.into_iter().take(excess) {
        let _ = std::fs::remove_file(path);
    }
    for path in files {
        if let Some((base, index)) = rotation_parts(&path) {
            if index > KEEP_ROTATED_FILES || !base.exists() {
                let _ = std::fs::remove_file(path);
            }
        }
    }
}

fn rotate_if_oversized_with_limit(path: &Path, max_bytes: u64) {
    let oversized = std::fs::metadata(path).is_ok_and(|meta| meta.len() > max_bytes);
    if !oversized {
        return;
    }
    // Drop the oldest backup, shift the others one slot up, then rotate the
    // active file. All names stay beside the original, so rename never crosses
    // a volume boundary.
    let _ = std::fs::remove_file(rotated_path(path, KEEP_ROTATED_FILES));
    for index in (1..KEEP_ROTATED_FILES).rev() {
        let source = rotated_path(path, index);
        if !source.is_file() {
            continue;
        }
        let destination = rotated_path(path, index + 1);
        let _ = std::fs::remove_file(&destination);
        let _ = std::fs::rename(source, destination);
    }
    let rotated = rotated_path(path, 1);
    let _ = std::fs::remove_file(&rotated);
    let _ = std::fs::rename(path, rotated);
}

fn rotate_if_oversized(path: &Path) {
    rotate_if_oversized_with_limit(path, MAX_LOG_BYTES);
}

fn open_append(path: &Path) -> std::io::Result<std::fs::File> {
    let _guard = log_lock().lock().unwrap_or_else(|error| error.into_inner());
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        std::fs::create_dir_all(parent)?;
    }
    rotate_if_oversized(path);
    OpenOptions::new().create(true).append(true).open(path)
}

/// Creates/rotates a log before a child process inherits its stderr.
pub(crate) fn prepare_log(path: &Path) -> std::io::Result<()> {
    open_append(path).map(|_| ())
}

/// Appends raw bytes through the same rotation policy as timestamped logs.
/// The file is reopened for each chunk, so rotation also works while a
/// recorder process is running and does not leave a writer on an old inode.
pub(crate) fn append_bytes(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut file = open_append(path)?;
    file.write_all(bytes)
}

/// Drains a child's stderr into a rotating log without ever letting a full
/// pipe block the child. Logging remains best-effort, as with `write` above.
pub(crate) fn pipe_stderr_to_log<R>(mut reader: R, path: PathBuf)
where
    R: Read + Send + 'static,
{
    let _ = std::thread::Builder::new()
        .name("cutgut-log-reader".into())
        .spawn(move || {
            let mut buffer = [0_u8; 64 * 1024];
            loop {
                match reader.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(count) => {
                        let _ = append_bytes(&path, &buffer[..count]);
                    }
                }
            }
        });
}

/// Writes one timestamped line. Never fails the app: a log that cannot be
/// written is not worth interrupting an export for.
pub fn write(category: &str, text: impl AsRef<str>) {
    static PRUNED: OnceLock<()> = OnceLock::new();
    if PRUNED.set(()).is_ok() {
        trim_old_files();
    }
    let line = format!(
        "{} [{category}] {}\n",
        chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.3f"),
        text.as_ref().replace('\n', "\n    ")
    );
    let _ = append_bytes(&log_path(), line.as_bytes());
}

/// ffmpeg build string, filled in once in the background: asking for it costs a
/// process start, which is too much for the UI thread and too useful to skip.
static VERSION: OnceLock<Mutex<String>> = OnceLock::new();

fn version_slot() -> &'static Mutex<String> {
    VERSION.get_or_init(|| Mutex::new(String::new()))
}

pub fn ffmpeg_version() -> String {
    version_slot().lock().unwrap().clone()
}

/// Records the environment once per run and warms the ffmpeg version.
pub fn startup() {
    write(
        "app",
        format!(
            "CutGut {} · {} · settings in {}",
            env!("CARGO_PKG_VERSION"),
            std::env::consts::OS,
            config_dir().display()
        ),
    );
    std::thread::spawn(|| {
        let path = cutgut::ffmpeg::ffmpeg_path();
        let version = cutgut::ffmpeg::run_process(
            &path,
            &["-hide_banner".to_string(), "-version".to_string()],
        )
        .ok()
        .map(|out| {
            String::from_utf8_lossy(&out.stdout)
                .lines()
                .next()
                .unwrap_or("")
                .to_string()
        })
        .unwrap_or_default();
        let line = if version.is_empty() {
            format!("ffmpeg not usable: {path}")
        } else {
            format!("{path} · {version}")
        };
        *version_slot().lock().unwrap() = line.clone();
        write("app", line);
    });
}

/// The last [`DIAGNOSTICS_TAIL_LINES`] lines of `bytes`. When the bytes were
/// seeked from mid-file, the first line is a fragment and is dropped.
fn tail_text(bytes: &[u8], seeked: bool) -> String {
    let text = String::from_utf8_lossy(bytes);
    let mut lines: Vec<&str> = text.lines().collect();
    if seeked && !lines.is_empty() {
        lines.remove(0);
    }
    let skip = lines.len().saturating_sub(DIAGNOSTICS_TAIL_LINES);
    lines[skip..].join("\n")
}

/// Reads only the tail of the log: `diagnostics` runs on the UI thread, and a
/// day's log can be megabytes while a bug report needs the last lines.
fn read_tail(path: &Path) -> String {
    let Ok(mut file) = std::fs::File::open(path) else {
        return String::new();
    };
    let len = file.metadata().map(|meta| meta.len()).unwrap_or(0);
    let seeked = len > DIAGNOSTICS_TAIL_BYTES;
    if seeked
        && file
            .seek(SeekFrom::End(-(DIAGNOSTICS_TAIL_BYTES as i64)))
            .is_err()
    {
        return String::new();
    }
    let mut bytes = Vec::new();
    let _ = file.read_to_end(&mut bytes);
    tail_text(&bytes, seeked)
}

/// Header for a bug report: environment plus the tail of today's log.
pub fn diagnostics() -> String {
    let dir = log_dir();
    let tail = read_tail(&log_path());
    format!(
        "CutGut {}\n{}\nffmpeg: {}\nlog: {}\n\n{}",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        ffmpeg_version(),
        dir.display(),
        tail
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_seeked_tail_drops_its_partial_first_line() {
        let bytes = b"fragment of a line\nsecond\nthird\n";
        assert_eq!(tail_text(bytes, true), "second\nthird");
        assert_eq!(tail_text(bytes, false), "fragment of a line\nsecond\nthird");
    }

    #[test]
    fn the_tail_keeps_only_the_last_lines() {
        let mut text = String::new();
        for index in 0..(DIAGNOSTICS_TAIL_LINES + 10) {
            text.push_str(&format!("line {index}\n"));
        }
        let tail = tail_text(text.as_bytes(), false);
        let lines: Vec<&str> = tail.lines().collect();
        assert_eq!(lines.len(), DIAGNOSTICS_TAIL_LINES);
        assert_eq!(lines[0], "line 10");
        assert_eq!(lines[lines.len() - 1], "line 69");
    }

    #[test]
    fn rotation_renames_an_oversized_log() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cutgut-2026-12-13.log");
        std::fs::write(&path, vec![b'x'; (MAX_LOG_BYTES + 1) as usize]).unwrap();
        rotate_if_oversized(&path);
        assert!(!path.exists());
        assert_eq!(
            std::fs::metadata(path.with_extension("log.1"))
                .unwrap()
                .len(),
            MAX_LOG_BYTES + 1
        );
    }

    #[test]
    fn rotation_keeps_several_backups_and_drops_the_oldest() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("recorder.log");
        for generation in 0..(KEEP_ROTATED_FILES + 1) {
            std::fs::write(&path, vec![generation as u8; 32]).unwrap();
            rotate_if_oversized_with_limit(&path, 16);
        }
        assert!(!path.exists());
        for index in 1..=KEEP_ROTATED_FILES {
            let backup = rotated_path(&path, index);
            let expected = (KEEP_ROTATED_FILES + 1 - index) as u8;
            assert_eq!(std::fs::read(backup).unwrap(), vec![expected; 32]);
        }
        assert!(!rotated_path(&path, KEEP_ROTATED_FILES + 1).exists());
    }
}
