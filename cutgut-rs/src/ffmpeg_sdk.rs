//! Discovery only. Loading the FFmpeg DLLs stays in the opt-in `dxgi_hw`
//! backend; ordinary `ddagrab` must not acquire a shared-SDK dependency.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const SDK_ENV: &str = "FFMPEG_SDK";

/// Search the per-call override, portable executable directory, then the
/// newest matching SDK under `%LOCALAPPDATA%\CutGut\ffmpeg-sdk`.
pub fn locate_ffmpeg_sdk() -> Option<PathBuf> {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."));
    match std::env::var_os("LOCALAPPDATA") {
        Some(local) => locate_ffmpeg_sdk_in(
            std::env::var_os(SDK_ENV).as_deref(),
            &exe_dir,
            Path::new(&local),
        ),
        None => locate_ffmpeg_sdk_in(
            std::env::var_os(SDK_ENV).as_deref(),
            &exe_dir,
            Path::new(""),
        ),
    }
}

/// Deterministic resolver useful to tests and settings UIs. It only examines
/// filesystem metadata; it never loads a DLL. `local_app_data` is the value of
/// LOCALAPPDATA, not its CutGut child. The returned directory actually holds
/// avcodec/avformat/avutil DLLs (usually the SDK's `bin`).
pub fn locate_ffmpeg_sdk_in(
    override_dir: Option<&OsStr>,
    exe_dir: &Path,
    local_app_data: &Path,
) -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(path) = override_dir.filter(|value| !value.is_empty()) {
        candidates.push(PathBuf::from(path));
    }
    candidates.push(exe_dir.to_path_buf());
    candidates.push(exe_dir.join("ffmpeg-sdk"));

    let roots = local_app_data.join("CutGut").join("ffmpeg-sdk");
    candidates.extend(newest_sdk_folders(&roots));
    candidates.push(roots);

    candidates.into_iter().find_map(|candidate| {
        [candidate.clone(), candidate.join("bin")]
            .into_iter()
            .find(|path| has_ffmpeg_libraries(path))
    })
}

fn has_ffmpeg_libraries(dir: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    let files: Vec<String> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().to_ascii_lowercase())
        .filter(|name| name.ends_with(".dll"))
        .collect();
    ["avcodec", "avformat", "avutil"]
        .iter()
        .all(|prefix| files.iter().any(|name| name.starts_with(prefix)))
}

fn newest_sdk_folders(root: &Path) -> Vec<PathBuf> {
    let mut children: Vec<PathBuf> = match std::fs::read_dir(root) {
        Ok(entries) => entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.is_dir())
            .filter(|path| {
                [path.clone(), path.join("bin")]
                    .into_iter()
                    .any(|candidate| has_ffmpeg_libraries(&candidate))
            })
            .collect(),
        Err(_) => Vec::new(),
    };
    children.sort_by(|left, right| {
        let left_time = modified(left);
        let right_time = modified(right);
        right_time
            .cmp(&left_time)
            .then_with(|| right.file_name().cmp(&left.file_name()))
    });
    children
}

fn modified(path: &Path) -> SystemTime {
    std::fs::metadata(path)
        .and_then(|metadata| metadata.modified())
        .unwrap_or(UNIX_EPOCH)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sdk(root: &Path) {
        let bin = root.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        for name in ["avcodec-63.dll", "avformat-63.dll", "avutil-61.dll"] {
            std::fs::write(bin.join(name), b"metadata-only fixture").unwrap();
        }
    }

    #[test]
    fn override_then_adjacent_dlls_take_precedence() {
        let dir = tempfile::tempdir().unwrap();
        let env = dir.path().join("env");
        let exe = dir.path().join("exe");
        let local = dir.path().join("local");
        sdk(&env);
        sdk(&exe);
        sdk(&local.join("CutGut").join("ffmpeg-sdk").join("random-sdk"));
        assert_eq!(
            locate_ffmpeg_sdk_in(Some(env.as_os_str()), &exe, &local),
            Some(env.join("bin"))
        );
        assert_eq!(
            locate_ffmpeg_sdk_in(None, &exe, &local),
            Some(exe.join("bin"))
        );
    }

    #[test]
    fn incomplete_paths_do_not_win_over_a_valid_newest_installation() {
        let dir = tempfile::tempdir().unwrap();
        let local = dir.path().join("local");
        let roots = local.join("CutGut").join("ffmpeg-sdk");
        let older = roots.join("ffmpeg-old");
        let newer = roots.join("ffmpeg-new");
        sdk(&older);
        // Use path names as a deterministic tie-break in case the filesystem
        // has coarse timestamps; newer also gets the later actual timestamp.
        std::thread::sleep(std::time::Duration::from_millis(30));
        sdk(&newer);
        std::fs::write(newer.join("bin").join("avutil-61.dll"), b"newer").unwrap();
        let found = locate_ffmpeg_sdk_in(Some(OsStr::new("")), &dir.path().join("exe"), &local)
            .expect("newest complete SDK");
        assert_eq!(found, newer.join("bin"));
        assert_eq!(
            locate_ffmpeg_sdk_in(Some(OsStr::new("")), dir.path(), &local.join("absent"),),
            None
        );
    }
}
