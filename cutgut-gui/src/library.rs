use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::settings::config_dir;

/// One clip's entry in `clip_meta.json`: everything the gallery remembers
/// about a file independently of where it currently sits.
///
/// Keys in the file are paths relative to the clips/gallery roots whenever
/// possible, so moving the whole clips folder (or renaming a parent) keeps
/// favorites and tags attached. Clips outside every root (added through
/// "Add clips", possibly from another drive) fall back to an absolute key.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ClipMeta {
    #[serde(default, skip_serializing_if = "is_false")]
    pub favorite: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// On-disk shape of `clip_meta.json`.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
struct ClipMetaFile {
    #[serde(default = "meta_version")]
    version: u32,
    #[serde(default)]
    clips: BTreeMap<String, ClipMeta>,
}

fn meta_version() -> u32 {
    1
}

fn clip_meta_path() -> PathBuf {
    config_dir().join("clip_meta.json")
}

/// Canonical spelling of a path for metadata keys: `/` separators on every
/// platform, so a file saved on Windows still matches after a move.
pub fn normalize_key(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// Gallery roots, longest first: the most specific root wins when two
/// folders are nested.
fn normalize_roots(roots: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = roots
        .into_iter()
        .filter(|root| !root.as_os_str().is_empty())
        .collect();
    roots.sort_by_key(|root| std::cmp::Reverse(root.components().count()));
    roots.dedup();
    roots
}

/// Path relative to the best matching root, or the absolute normalized path
/// for a clip living outside every root.
fn key_for(path: &Path, roots: &[PathBuf]) -> String {
    for root in roots {
        if let Ok(relative) = path.strip_prefix(root) {
            if relative.as_os_str().is_empty() {
                continue;
            }
            return normalize_key(relative);
        }
    }
    normalize_key(path)
}

/// Turns a stored key back into a path. Relative keys are tried against
/// every root (an existing file wins), then fall back to the first root so a
/// temporarily missing clip keeps its metadata.
fn path_for(key: &str, roots: &[PathBuf]) -> PathBuf {
    let path = Path::new(key);
    if path.is_absolute() {
        return path.to_path_buf();
    }
    for root in roots {
        let candidate = root.join(path);
        if candidate.exists() {
            return candidate;
        }
    }
    roots
        .first()
        .map(|root| root.join(path))
        .unwrap_or_else(|| path.to_path_buf())
}

#[derive(Clone, Default)]
pub struct Library {
    pub imported: BTreeSet<PathBuf>,
    pub favorites: BTreeSet<PathBuf>,
    /// User tags per clip, stored in `clip_meta.json`.
    pub tags: BTreeMap<PathBuf, BTreeSet<String>>,
    pub export_games: BTreeMap<PathBuf, String>,
    /// Game/category the user assigned to a clip. The scan result is only a
    /// guess; this wins over the folder and file-name detection.
    pub game_overrides: BTreeMap<PathBuf, String>,
    /// Custom icon per game/category, stored under `%APPDATA%\CutGut\game-icons`.
    pub game_icons: BTreeMap<String, PathBuf>,
    /// The user's own left-to-right order of the game category chips.
    /// Categories missing here keep their scan order at the end.
    pub category_order: Vec<String>,
    /// Roots that relative `clip_meta.json` keys resolve against. Not
    /// persisted; set from the gallery folders and the clips folder.
    pub roots: Vec<PathBuf>,
}

impl Library {
    /// Loads with no roots, keeping every metadata key absolute. Kept for
    /// callers (and tests) that do not know the gallery folders yet.
    #[allow(dead_code)] // kept as the no-roots entry point for callers/tests
    pub fn load() -> Self {
        Self::load_with_roots(Vec::new())
    }

    pub fn load_with_roots(roots: Vec<PathBuf>) -> Self {
        let mut library = Self {
            roots: normalize_roots(roots),
            ..Self::default()
        };
        library.load_gallery_file();
        library.load_clip_meta();
        library
    }

    /// Sets the roots future saves use for relative keys. In-memory paths
    /// stay absolute, so nothing has to be re-resolved.
    pub fn set_roots(&mut self, roots: Vec<PathBuf>) {
        let new = normalize_roots(roots);
        if new == self.roots {
            return;
        }
        self.roots = new;
        // Relative clip_meta keys resolve against roots. If the clips folder
        // became known after load, re-read so favorites/tags land on the real
        // absolute paths (the storage limit relies on this).
        self.load_clip_meta();
    }

    fn load_gallery_file(&mut self) {
        let path = config_dir().join("gallery.txt");
        let text = std::fs::read_to_string(path).unwrap_or_default();
        for line in text.lines() {
            if let Some((tag, path)) = line.split_once('\t') {
                if tag == "export" {
                    if let Ok((path, game)) = serde_json::from_str::<(PathBuf, String)>(path) {
                        self.export_games.insert(path, game);
                    }
                    continue;
                }
                if tag == "gameassign" {
                    if let Ok((path, game)) = serde_json::from_str::<(PathBuf, String)>(path) {
                        if path.is_absolute() && !game.trim().is_empty() {
                            self.game_overrides.insert(path, game);
                        }
                    }
                    continue;
                }
                if tag == "category_order" {
                    if let Ok(order) = serde_json::from_str::<Vec<String>>(path) {
                        self.category_order = order;
                    }
                    continue;
                }
                if tag == "gameicon" {
                    if let Ok((game, path)) = serde_json::from_str::<(String, PathBuf)>(path) {
                        if path.is_absolute() && !game.trim().is_empty() {
                            self.game_icons.insert(game, path);
                        }
                    }
                    continue;
                }
                let path = PathBuf::from(path);
                if path.is_absolute() {
                    match tag {
                        "import" => self.imported.insert(path),
                        "favorite" => self.favorites.insert(path),
                        _ => false,
                    };
                }
            }
        }
    }

    fn load_clip_meta(&mut self) {
        let path = clip_meta_path();
        let Ok(bytes) = std::fs::read(&path) else {
            return;
        };
        let Ok(file) = serde_json::from_slice::<ClipMetaFile>(&bytes) else {
            return;
        };
        self.apply_clip_meta(file);
    }

    fn apply_clip_meta(&mut self, file: ClipMetaFile) {
        for (key, meta) in file.clips {
            let path = path_for(&key, &self.roots);
            if meta.favorite {
                self.favorites.insert(path.clone());
            }
            if !meta.tags.is_empty() {
                let tags = self.tags.entry(path).or_default();
                for tag in meta.tags {
                    let tag = tag.trim();
                    if !tag.is_empty() {
                        tags.insert(tag.to_owned());
                    }
                }
            }
        }
    }

    /// First run with an existing gallery file: write the shared metadata
    /// file next to it, mapping the old absolute favorites onto relative
    /// keys. `gallery.txt` itself is left untouched.
    pub fn migrate_clip_meta(&self) -> bool {
        if clip_meta_path().exists() || (self.favorites.is_empty() && self.tags.is_empty()) {
            return false;
        }
        self.save_clip_meta().is_ok()
    }

    pub fn save(&self) -> std::io::Result<()> {
        let dir = config_dir();
        std::fs::create_dir_all(&dir)?;
        let pending = dir.join(format!("gallery.{}.tmp", std::process::id()));
        let mut text = String::new();
        for (tag, paths) in [("import", &self.imported), ("favorite", &self.favorites)] {
            use std::fmt::Write as _;
            for path in paths {
                writeln!(text, "{tag}\t{}", path.display()).expect("writing to String");
            }
        }
        for (path, game) in &self.export_games {
            if let Ok(entry) = serde_json::to_string(&(path, game)) {
                text.push_str(&format!("export\t{entry}\n"));
            }
        }
        for (path, game) in &self.game_overrides {
            if let Ok(entry) = serde_json::to_string(&(path, game)) {
                text.push_str(&format!("gameassign\t{entry}\n"));
            }
        }
        if !self.category_order.is_empty() {
            if let Ok(order) = serde_json::to_string(&self.category_order) {
                text.push_str(&format!("category_order\t{order}\n"));
            }
        }
        for (game, path) in &self.game_icons {
            if let Ok(entry) = serde_json::to_string(&(game, path)) {
                text.push_str(&format!("gameicon\t{entry}\n"));
            }
        }
        std::fs::write(&pending, text)?;
        let saved = std::fs::rename(&pending, dir.join("gallery.txt"));
        if saved.is_err() {
            let _ = std::fs::remove_file(&pending);
        }
        // The shared file is the future source of truth for favorites and
        // tags; a failure there must not lose the gallery file that just
        // saved, but it is still reported.
        if let Err(error) = self.save_clip_meta() {
            if saved.is_ok() {
                return Err(error);
            }
        }
        saved
    }

    fn save_clip_meta(&self) -> std::io::Result<()> {
        let dir = config_dir();
        std::fs::create_dir_all(&dir)?;
        let mut clips: BTreeMap<String, ClipMeta> = BTreeMap::new();
        for path in &self.favorites {
            clips
                .entry(key_for(path, &self.roots))
                .or_default()
                .favorite = true;
        }
        for (path, tags) in &self.tags {
            if tags.is_empty() {
                continue;
            }
            clips.entry(key_for(path, &self.roots)).or_default().tags =
                tags.iter().cloned().collect();
        }
        let file = ClipMetaFile { version: 1, clips };
        let bytes = serde_json::to_vec_pretty(&file).map_err(std::io::Error::other)?;
        let pending = dir.join(format!("clip_meta.{}.tmp", std::process::id()));
        std::fs::write(&pending, bytes)?;
        let saved = std::fs::rename(&pending, clip_meta_path());
        if saved.is_err() {
            let _ = std::fs::remove_file(&pending);
        }
        saved
    }

    pub fn replace_path(&mut self, from: &Path, to: Option<&Path>) {
        if let Some(game) = self.export_games.remove(from) {
            if let Some(path) = to {
                self.export_games.insert(path.to_path_buf(), game);
            }
        }
        if let Some(game) = self.game_overrides.remove(from) {
            if let Some(path) = to {
                self.game_overrides.insert(path.to_path_buf(), game);
            }
        }
        if let Some(tags) = self.tags.remove(from) {
            if let Some(path) = to {
                self.tags.insert(path.to_path_buf(), tags);
            }
        }
        for paths in [&mut self.imported, &mut self.favorites] {
            if paths.remove(from) {
                if let Some(path) = to {
                    paths.insert(path.to_path_buf());
                }
            }
        }
    }

    /// Every tag in use, alphabetically (case-insensitive), for the filter row
    /// and the "manage tags" list.
    pub fn all_tags(&self) -> Vec<String> {
        let mut tags: Vec<String> = self
            .tags
            .values()
            .flat_map(|tags| tags.iter().cloned())
            .collect();
        tags.sort_by_key(|tag| tag.to_lowercase());
        tags.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
        tags
    }

    pub fn add_tag(&mut self, path: &Path, tag: &str) {
        let tag = tag.trim();
        if tag.is_empty() {
            return;
        }
        let tags = self.tags.entry(path.to_path_buf()).or_default();
        if !tags.iter().any(|known| known.eq_ignore_ascii_case(tag)) {
            tags.insert(tag.to_owned());
        }
    }

    pub fn remove_tag(&mut self, path: &Path, tag: &str) {
        if let Some(tags) = self.tags.get_mut(path) {
            tags.retain(|known| !known.eq_ignore_ascii_case(tag));
            if tags.is_empty() {
                self.tags.remove(path);
            }
        }
    }

    pub fn has_tag(&self, path: &Path, tag: &str) -> bool {
        self.tags
            .get(path)
            .is_some_and(|tags| tags.iter().any(|known| known.eq_ignore_ascii_case(tag)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clip_meta_file(key: &str, favorite: bool, tags: &[&str]) -> String {
        serde_json::json!({
            "version": 1,
            "clips": {
                key: {
                    "favorite": favorite,
                    "tags": tags,
                }
            }
        })
        .to_string()
    }

    #[test]
    fn keys_are_relative_to_the_best_root_and_normalized() {
        #[cfg(windows)]
        let (base, nested, clip, outside, outside_key) = (
            r"C:\Clips",
            r"C:\Clips\Overwatch 2",
            r"C:\Clips\Overwatch 2\match\clip.mp4",
            r"D:\Elsewhere\clip.mp4",
            "D:/Elsewhere/clip.mp4",
        );
        #[cfg(not(windows))]
        let (base, nested, clip, outside, outside_key) = (
            "/Clips",
            "/Clips/Overwatch 2",
            "/Clips/Overwatch 2/match/clip.mp4",
            "/Elsewhere/clip.mp4",
            "/Elsewhere/clip.mp4",
        );
        let roots = normalize_roots(vec![PathBuf::from(base), PathBuf::from(nested)]);
        assert_eq!(key_for(Path::new(clip), &roots), "match/clip.mp4");
        assert_eq!(key_for(Path::new(outside), &roots), outside_key);
        assert_eq!(
            path_for("match/clip.mp4", &roots),
            PathBuf::from(nested).join("match").join("clip.mp4")
        );
    }

    #[test]
    fn clip_meta_round_trips_favorites_and_tags_through_relative_keys() {
        let file = clip_meta_file("Overwatch 2/match/clip.mp4", true, &["clutch", "funny"]);
        let parsed: ClipMetaFile = serde_json::from_str(&file).unwrap();
        assert_eq!(parsed.version, 1);
        let meta = &parsed.clips["Overwatch 2/match/clip.mp4"];
        assert!(meta.favorite);
        assert_eq!(meta.tags, ["clutch", "funny"]);
        // Relative key resolves under the clips root, never as a cwd path.
        #[cfg(windows)]
        let (root_str, outside_key) = (r"C:\Clips", "D:/Elsewhere/clip.mp4");
        #[cfg(not(windows))]
        let (root_str, outside_key) = ("/Clips", "/Elsewhere/clip.mp4");
        let root = PathBuf::from(root_str);
        assert_eq!(
            path_for("Overwatch 2/match/clip.mp4", std::slice::from_ref(&root)),
            root.join("Overwatch 2").join("match").join("clip.mp4")
        );
        // Absolute fallback keys survive untouched (other drive / added clip).
        assert_eq!(
            path_for(outside_key, std::slice::from_ref(&root)),
            PathBuf::from(outside_key)
        );
    }

    #[test]
    fn moving_a_clip_retargets_its_tags_and_favorites() {
        let old = PathBuf::from(r"C:\Clips\Old\clip.mp4");
        let new = PathBuf::from(r"C:\Clips\New\clip.mp4");
        let mut library = Library::default();
        library.favorites.insert(old.clone());
        library.add_tag(&old, "clutch");
        library.add_tag(&old, "funny");
        library.replace_path(&old, Some(&new));
        assert!(!library.favorites.contains(&old));
        assert!(library.favorites.contains(&new));
        assert!(library.has_tag(&new, "CLUTCH"));
        assert!(!library.has_tag(&old, "clutch"));
        library.replace_path(&new, None);
        assert!(library.tags.is_empty());
        assert!(library.favorites.is_empty());
    }

    #[test]
    fn tags_are_case_insensitive_and_listed_once() {
        let mut library = Library::default();
        let path = PathBuf::from("clip.mp4");
        library.add_tag(&path, "Clutch");
        library.add_tag(&path, "clutch");
        library.add_tag(&path, "funny");
        library.add_tag(&path, "  ");
        assert_eq!(library.all_tags(), ["Clutch", "funny"]);
        library.remove_tag(&path, "CLUTCH");
        assert_eq!(library.all_tags(), ["funny"]);
        library.remove_tag(&path, "funny");
        assert!(library.tags.is_empty());
    }
}
