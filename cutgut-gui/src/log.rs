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

/// Dropped when the log gets too long, so one runaway job cannot fill a disk.
fn trim_old_files() {
    let Ok(entries) = std::fs::read_dir(log_dir()) else {
        return;
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "log"))
        .collect();
    if files.len() <= KEEP_FILES {
        return;
    }
    files.sort();
    let excess = files.len() - KEEP_FILES;
    for path in files.into_iter().take(excess) {
        let _ = std::fs::remove_file(path);
    }
}

fn rotate_if_oversized(path: &Path) {
    let oversized = std::fs::metadata(path).is_ok_and(|meta| meta.len() > MAX_LOG_BYTES);
    if !oversized {
        return;
    }
    let rotated = path.with_extension("log.1");
    let _ = std::fs::remove_file(&rotated);
    let _ = std::fs::rename(path, rotated);
}

/// Writes one timestamped line. Never fails the app: a log that cannot be
/// written is not worth interrupting an export for.
pub fn write(category: &str, text: impl AsRef<str>) {
    static PRUNED: OnceLock<()> = OnceLock::new();
    if PRUNED.set(()).is_ok() {
        trim_old_files();
    }
    let dir = log_dir();
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    rotate_if_oversized(&log_path());
    let line = format!(
        "{} [{category}] {}\n",
        chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.3f"),
        text.as_ref().replace('\n', "\n    ")
    );
    if let Ok(mut file) = OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path())
    {
        let _ = file.write_all(line.as_bytes());
    }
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
}
