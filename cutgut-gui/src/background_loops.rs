//! Built-in background media lives **on disk**, not in the binary:
//! the preset JPEGs/posters (~19 MB), motion-loop WebMs (~12 MB) and
//! picker thumbnails ship in `assets/backgrounds/` next to the exe
//! (the installer and the portable zip lay the folder down; see
//! `installer/CutGut.iss`). Keeping them out of `include_bytes!`
//! keeps `CutGut.exe` itself lean and avoids paging tens of megabytes
//! of media into memory at startup. When the folder is missing (a
//! bare exe copied somewhere on its own) every lookup simply returns
//! `None` and the UI falls back to a flat canvas — never a crash.

use std::path::PathBuf;

/// The bundled-backgrounds directory: `assets/backgrounds` beside the
/// running exe first (installed/portable layout), then the source
/// tree (`cargo run`, tests), then the exe-relative path anyway so
/// reads fail cleanly as "not found".
pub fn backgrounds_dir() -> PathBuf {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|parent| parent.to_path_buf()));
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(exe_dir) = &exe_dir {
        candidates.push(exe_dir.join("assets").join("backgrounds"));
    }
    candidates.push(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("assets")
            .join("backgrounds"),
    );
    for candidate in &candidates {
        if candidate.is_dir() {
            return candidate.clone();
        }
    }
    candidates
        .into_iter()
        .next()
        .unwrap_or_else(|| PathBuf::from("assets").join("backgrounds"))
}

/// Ids with a built-in motion loop (`motion/<id>.webm` on disk) —
/// exactly the five shipped dark themes (see `theme::BACKGROUND_PRESETS`).
const PRESET_LOOP_IDS: &[&str] = &[
    "aurora-blobs",
    "ember-dusk",
    "halo-veil",
    "light-leak",
    "orchid-dusk",
];

/// Path of a preset's built-in motion loop on disk, when the asset
/// ships beside the exe (or in the source tree during development).
pub fn preset_loop_path(id: &str) -> Option<PathBuf> {
    if !PRESET_LOOP_IDS.contains(&id) {
        return None;
    }
    let path = backgrounds_dir().join("motion").join(format!("{id}.webm"));
    path.is_file().then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_five_dark_themes_have_built_in_loops() {
        for id in [
            "aurora-blobs",
            "ember-dusk",
            "halo-veil",
            "light-leak",
            "orchid-dusk",
        ] {
            assert!(preset_loop_path(id).is_some(), "{id} loop missing on disk");
        }
        // Removed themes never resolve, even if a stray file lingers.
        for id in [
            "crimson-dither",
            "cloud-sky",
            "paper-swirl-default",
            "custom-media",
        ] {
            assert!(preset_loop_path(id).is_none(), "{id}");
        }
    }
}
