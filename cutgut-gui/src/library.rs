use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::settings::config_dir;

#[derive(Clone, Default)]
pub struct Library {
    pub imported: BTreeSet<PathBuf>,
    pub favorites: BTreeSet<PathBuf>,
    pub export_games: BTreeMap<PathBuf, String>,
    /// Game/category the user assigned to a clip. The scan result is only a
    /// guess; this wins over the folder and file-name detection.
    pub game_overrides: BTreeMap<PathBuf, String>,
    /// Custom icon per game/category, stored under `%APPDATA%\CutGut\game-icons`.
    pub game_icons: BTreeMap<String, PathBuf>,
    /// The user's own left-to-right order of the game category chips.
    /// Categories missing here keep their scan order at the end.
    pub category_order: Vec<String>,
}

impl Library {
    pub fn load() -> Self {
        let path = config_dir().join("gallery.txt");
        let text = std::fs::read_to_string(path).unwrap_or_default();
        let mut library = Self::default();
        for line in text.lines() {
            if let Some((tag, path)) = line.split_once('\t') {
                if tag == "export" {
                    if let Ok((path, game)) = serde_json::from_str::<(PathBuf, String)>(path) {
                        library.export_games.insert(path, game);
                    }
                    continue;
                }
                if tag == "gameassign" {
                    if let Ok((path, game)) = serde_json::from_str::<(PathBuf, String)>(path) {
                        if path.is_absolute() && !game.trim().is_empty() {
                            library.game_overrides.insert(path, game);
                        }
                    }
                    continue;
                }
                if tag == "category_order" {
                    if let Ok(order) = serde_json::from_str::<Vec<String>>(path) {
                        library.category_order = order;
                    }
                    continue;
                }
                if tag == "gameicon" {
                    if let Ok((game, path)) = serde_json::from_str::<(String, PathBuf)>(path) {
                        if path.is_absolute() && !game.trim().is_empty() {
                            library.game_icons.insert(game, path);
                        }
                    }
                    continue;
                }
                let path = PathBuf::from(path);
                if path.is_absolute() {
                    match tag {
                        "import" => library.imported.insert(path),
                        "favorite" => library.favorites.insert(path),
                        _ => false,
                    };
                }
            }
        }
        library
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
        for paths in [&mut self.imported, &mut self.favorites] {
            if paths.remove(from) {
                if let Some(path) = to {
                    paths.insert(path.to_path_buf());
                }
            }
        }
    }
}
