//! Icons for the apps and games CutGut has seen, cached as PNGs under
//! `<config>/app-icons/` and keyed by [`slug`].
//!
//! The gallery paints whatever PNG sits in that folder for a name and
//! falls back to its own art when there is none. Nothing here extracts
//! icons from binaries: the folder is filled by the icons the user picks
//! in the gallery and by the art fetched for detected games.

use std::path::PathBuf;

/// Lowercase slug for an app name or exe stem: alphanumerics kept,
/// everything else becomes `-`. Empty results fall back to `app`.
pub fn slug(name: &str) -> String {
    let mut out = String::new();
    for ch in name.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    let out = out.trim_matches('-').to_owned();
    if out.is_empty() {
        "app".to_owned()
    } else {
        out
    }
}

pub fn cache_dir() -> PathBuf {
    crate::settings::config_dir().join("app-icons")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs_are_stable_and_safe() {
        assert_eq!(slug("Discord"), "discord");
        assert_eq!(slug("Counter-Strike 2"), "counter-strike-2");
        assert_eq!(slug("Overwatch.exe"), "overwatch-exe");
        assert_eq!(slug("  Mic (MCHOSE V9 PRO) "), "mic-mchose-v9-pro");
        assert_eq!(slug(""), "app");
        assert_eq!(slug("---"), "app");
    }
}
