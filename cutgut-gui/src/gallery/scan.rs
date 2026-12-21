//! Library scanning and group ordering for the gallery.
//!
//! Extracted from `gallery/mod.rs`: probing folders into grouped clips,
//! merging the export-output folder back in, applying game/category
//! overrides, and the chip drag-insertion maths. Everything here is a
//! free function over plain data; the `Gallery` state that consumes the
//! results stays in the parent module.

use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;

use cutgut::media::{self, Clip};
use eframe::egui::{Pos2, Rect};

use crate::game_icons;

use super::usage::clip_sidecar_path;
use super::{dated_name, original_export_name, GalleryScan, GameCache, Groups, OUTPUT_GROUP};

pub(super) fn scan_gallery(
    roots: &[PathBuf],
    output: &Path,
    export_games: &BTreeMap<PathBuf, String>,
    cache_dir: &Path,
    cancel: &AtomicBool,
    mut publish: impl FnMut(GalleryScan, bool) -> bool,
) {
    // Several folders merge into one library; categories are keyed by game name,
    // so clips from different roots simply land in the same group.
    let mut groups: Vec<(String, Vec<Clip>)> = Vec::new();
    let mut seen = HashSet::new();
    for root in roots {
        for (name, mut clips) in media::scan_gallery_media(root) {
            clips.retain(|clip| seen.insert(clip.path.clone()));
            if clips.is_empty() {
                continue;
            }
            match groups.iter_mut().find(|(known, _)| *known == name) {
                Some((_, existing)) => existing.extend(clips),
                None => groups.push((name, clips)),
            }
        }
        if cancel.load(Ordering::Relaxed) {
            return;
        }
    }
    if cancel.load(Ordering::Relaxed) {
        return;
    }
    let groups = regroup_by_recorded_game(groups);
    let exports = if output.as_os_str().is_empty() {
        Vec::new()
    } else {
        media::scan_gallery_media(output)
    };
    let mut hasher = DefaultHasher::new();
    output.hash(&mut hasher);
    let cache_file = cache_dir.join(format!("games-{:016x}.json", hasher.finish()));
    let mut cache: GameCache = std::fs::read(&cache_file)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    let missing: Vec<_> = exports
        .iter()
        .flat_map(|(_, clips)| clips)
        .filter(|clip| {
            !media::is_gallery_image(&clip.path)
                && !cache
                    .get(&clip.path)
                    .is_some_and(|(mtime, size, _)| (*mtime, *size) == (clip.mtime, clip.size))
        })
        .collect();

    let first = scan_with_output(
        groups.clone(),
        exports.clone(),
        output,
        export_games,
        &cache,
    );
    if !publish(first, missing.is_empty()) || missing.is_empty() {
        return;
    }
    let mut found = Vec::new();
    std::thread::scope(|scope| {
        let (tx, rx) = mpsc::channel();
        let workers = 4;
        for i in 0..workers {
            let tx = tx.clone();
            let missing = &missing;
            scope.spawn(move || {
                for clip in missing.iter().skip(i).step_by(workers) {
                    if cancel.load(Ordering::Relaxed) {
                        break;
                    }
                    if let Ok(game) = media::probe_cutgut_game(&clip.path) {
                        if tx
                            .send((clip.path.clone(), (clip.mtime, clip.size, game)))
                            .is_err()
                        {
                            break;
                        }
                    }
                }
            });
        }
        drop(tx);
        found.extend(rx);
    });
    cache.extend(found);
    // A superseded scan must not write its (now irrelevant) cache file.
    if cancel.load(Ordering::Relaxed) {
        return;
    }
    cache.retain(|path, _| {
        exports
            .iter()
            .flat_map(|(_, clips)| clips)
            .any(|clip| &clip.path == path)
    });
    use std::io::Write as _;
    if std::fs::create_dir_all(cache_dir).is_ok() {
        if let Ok(mut file) = tempfile::NamedTempFile::new_in(cache_dir) {
            if serde_json::to_writer(&mut file, &cache).is_ok() && file.flush().is_ok() {
                let _ = file.persist(cache_file);
            }
        }
    }
    publish(
        scan_with_output(groups, exports, output, export_games, &cache),
        true,
    );
}

pub(super) fn scan_with_output(
    mut groups: Groups,
    exports: Groups,
    output: &Path,
    export_games: &BTreeMap<PathBuf, String>,
    cache: &GameCache,
) -> GalleryScan {
    let mut paths = HashSet::new();
    let mut grouped_exports = Vec::new();
    let root_folder = output.file_name();
    for (_, clips) in exports {
        for clip in clips {
            if !paths.insert(clip.path.clone()) {
                continue;
            }
            let stem = clip
                .path
                .file_stem()
                .and_then(|name| name.to_str())
                .unwrap_or_default();
            let original = original_export_name(stem);
            let game = cache
                .get(&clip.path)
                .filter(|(mtime, size, _)| (*mtime, *size) == (clip.mtime, clip.size))
                .and_then(|(_, _, game)| game.clone())
                .or_else(|| export_games.get(&clip.path).cloned())
                .or_else(|| {
                    dated_name(original).map(|(name, _)| game_icons::game_name(name).to_owned())
                })
                .or_else(|| {
                    (Some(std::ffi::OsStr::new(&clip.group)) != root_folder)
                        .then(|| clip.group.clone())
                })
                .unwrap_or_else(|| OUTPUT_GROUP.to_owned());
            grouped_exports.push((game, vec![clip]));
        }
    }
    for (_, clips) in &mut groups {
        clips.retain(|clip| !paths.contains(&clip.path));
    }
    groups.retain(|(_, clips)| !clips.is_empty());
    groups.extend(grouped_exports);
    (group_games(groups), paths)
}

pub(super) fn apply_game_overrides(
    groups: Groups,
    overrides: &BTreeMap<PathBuf, String>,
) -> Groups {
    if overrides.is_empty() {
        return groups;
    }
    // Keep the spelling an existing category already uses. A case-only
    // duplicate (`chrome` next to `Chrome`) is folded into it instead of
    // creating a second chip, and old user assignments keep their name.
    let mut spellings: Vec<String> = Vec::new();
    for (name, _) in &groups {
        if !spellings
            .iter()
            .any(|known| known.eq_ignore_ascii_case(name))
        {
            spellings.push(name.clone());
        }
    }
    let mut target_for = |requested: &str| {
        let canonical = game_icons::game_name(requested);
        if let Some(existing) = spellings
            .iter()
            .find(|known| known.eq_ignore_ascii_case(canonical))
        {
            return existing.clone();
        }
        spellings.push(canonical.to_owned());
        canonical.to_owned()
    };
    let mut buckets: BTreeMap<String, Vec<Clip>> = BTreeMap::new();
    for (_, clips) in groups {
        for mut clip in clips {
            let requested = overrides.get(&clip.path).unwrap_or(&clip.group);
            let target = target_for(requested);
            if clip.group != target {
                clip.group = target.clone();
            }
            buckets.entry(target).or_default().push(clip);
        }
    }
    for clips in buckets.values_mut() {
        clips.sort_by(|a, b| b.mtime.cmp(&a.mtime).then_with(|| a.path.cmp(&b.path)));
    }
    let unknown_exports = buckets.remove(OUTPUT_GROUP);
    buckets
        .into_iter()
        .chain(unknown_exports.map(|clips| (OUTPUT_GROUP.to_owned(), clips)))
        .collect()
}

/// Splits the groups into the output pseudo-group (with its slots) and the
/// real game categories, so ordering helpers can shuffle the games without
/// disturbing where the output group sits.
/// `split_groups` result: output entries keep their original index so
/// the pseudo-group can be re-inserted at its exact slot later.
type SplitGroups = (Vec<(usize, (String, Vec<Clip>))>, Vec<(String, Vec<Clip>)>);

fn split_groups(groups: &mut Groups) -> SplitGroups {
    let mut outputs = Vec::new();
    let mut games = Vec::new();
    for (index, entry) in groups.drain(..).enumerate() {
        if entry.0 == OUTPUT_GROUP {
            outputs.push((index, entry));
        } else {
            games.push(entry);
        }
    }
    (outputs, games)
}

fn merge_groups(
    mut games: Vec<(String, Vec<Clip>)>,
    outputs: Vec<(usize, (String, Vec<Clip>))>,
) -> Groups {
    for (index, entry) in outputs {
        games.insert(index.min(games.len()), entry);
    }
    games
}

/// Sorts the game categories into the user's saved chip order. Categories
/// the user never placed keep their scan order at the end (stable sort).
pub(super) fn apply_category_order(groups: &mut Groups, order: &[String]) {
    if order.is_empty() {
        return;
    }
    let rank = |name: &str| {
        order
            .iter()
            .position(|n| n.eq_ignore_ascii_case(name))
            .unwrap_or(usize::MAX)
    };
    let (outputs, mut games) = split_groups(groups);
    games.sort_by_key(|(name, _)| rank(name));
    *groups = merge_groups(games, outputs);
}

/// Moves one game category to `insertion` (counted among the other games),
/// which is how the category row reorders itself while a chip is dragged.
pub(super) fn move_group(groups: &mut Groups, name: &str, insertion: usize) {
    let (outputs, mut games) = split_groups(groups);
    if let Some(at) = games.iter().position(|(n, _)| n == name) {
        let entry = games.remove(at);
        let at = insertion.min(games.len());
        games.insert(at, entry);
    }
    *groups = merge_groups(games, outputs);
}

/// Where a dragged chip belongs, given the previous frame's chip rects:
/// the index among the other games at which the dragged one should sit.
pub(super) fn chip_insertion_index(rects: &[(String, Rect)], center: Pos2, dragged: &str) -> usize {
    let others: Vec<&Rect> = rects
        .iter()
        .filter(|(name, _)| name.as_str() != dragged)
        .map(|(_, rect)| rect)
        .collect();
    for (index, rect) in others.iter().enumerate() {
        if center.y < rect.top() {
            return index;
        }
        if center.y <= rect.bottom() {
            if center.x < rect.center().x {
                return index;
            }
            // Past this chip: keep scanning while the row continues,
            // otherwise the drop lands right after it.
            let next_in_row = others
                .get(index + 1)
                .is_some_and(|next| (next.center().y - rect.center().y).abs() < 1.0);
            if !next_in_row {
                return index + 1;
            }
        }
    }
    others.len()
}

/// A clip CutGut recorded knows which game was in front when it was saved;
/// the folder it happens to sit in says nothing about that. Clips without a
/// manifest keep the folder they were found in.
fn regroup_by_recorded_game(folders: Vec<(String, Vec<Clip>)>) -> Vec<(String, Vec<Clip>)> {
    let mut buckets: Vec<(String, Vec<Clip>)> = Vec::new();
    for (folder, clips) in folders {
        for mut clip in clips {
            let name = recorded_game(&clip.path).unwrap_or_else(|| folder.clone());
            clip.group = name.clone();
            match buckets.iter_mut().find(|(known, _)| *known == name) {
                Some((_, existing)) => existing.push(clip),
                None => buckets.push((name, vec![clip])),
            }
        }
    }
    buckets
}

/// The game label the recorder wrote next to the clip.
pub(crate) fn recorded_game(path: &Path) -> Option<String> {
    let bytes = std::fs::read(clip_sidecar_path(path)).ok()?;
    let manifest: cutgut::clipcap::ClipManifest = serde_json::from_slice(&bytes).ok()?;
    let label = manifest.label.trim();
    (!label.is_empty()).then(|| label.to_owned())
}

/// Fills audio track titles from the `.cutgut.json` sidecar so the Linux
/// recorder can rename GSR's output straight into place without a second
/// `ffmpeg -c copy` remux.
#[cfg(not(windows))]
pub(crate) fn apply_sidecar_tracks(path: &Path, info: &mut cutgut::plan::VideoInfo) {
    let Ok(bytes) = std::fs::read(clip_sidecar_path(path)) else {
        return;
    };
    let Ok(manifest) = serde_json::from_slice::<cutgut::clipcap::ClipManifest>(&bytes) else {
        return;
    };
    for stream in &mut info.audio_streams {
        if let Some(track) = manifest
            .tracks
            .iter()
            .find(|t| t.stream_index == stream.ordinal as usize)
        {
            let label = track.label.trim();
            if !label.is_empty() {
                stream.title = label.to_owned();
            }
        }
    }
}

pub(super) fn group_games(folders: Vec<(String, Vec<Clip>)>) -> Vec<(String, Vec<Clip>)> {
    let mut groups: BTreeMap<String, Vec<Clip>> = BTreeMap::new();
    for (folder, clips) in folders {
        let name = game_icons::game_name(&folder);
        let game = groups.entry(name.to_owned()).or_default();
        game.extend(clips.into_iter().map(|mut clip| {
            if clip.group != name {
                clip.group = name.to_owned();
            }
            clip
        }));
    }
    for clips in groups.values_mut() {
        clips.sort_by(|a, b| b.mtime.cmp(&a.mtime).then_with(|| a.path.cmp(&b.path)));
    }
    let unknown_exports = groups.remove(OUTPUT_GROUP);
    groups
        .into_iter()
        .chain(unknown_exports.map(|clips| (OUTPUT_GROUP.to_owned(), clips)))
        .collect()
}
#[cfg(test)]
mod category_order_tests {
    use super::chip_insertion_index;
    use eframe::egui::{vec2, Pos2, Rect};

    #[test]
    fn insertion_index_follows_rows_and_midpoints() {
        let rects: Vec<(String, Rect)> = vec![
            (
                "A".into(),
                Rect::from_min_size(Pos2::new(0.0, 0.0), vec2(40.0, 20.0)),
            ),
            (
                "B".into(),
                Rect::from_min_size(Pos2::new(50.0, 0.0), vec2(40.0, 20.0)),
            ),
            (
                "C".into(),
                Rect::from_min_size(Pos2::new(0.0, 30.0), vec2(40.0, 20.0)),
            ),
        ];
        // Right half of B → after B.
        assert_eq!(chip_insertion_index(&rects, Pos2::new(80.0, 10.0), "X"), 2);
        // Left half of B → before B.
        assert_eq!(chip_insertion_index(&rects, Pos2::new(55.0, 10.0), "X"), 1);
        // Between the rows → end of the first row.
        assert_eq!(chip_insertion_index(&rects, Pos2::new(10.0, 25.0), "X"), 2);
        // Above everything → front.
        assert_eq!(chip_insertion_index(&rects, Pos2::new(10.0, -5.0), "X"), 0);
        // Below everything → back.
        assert_eq!(chip_insertion_index(&rects, Pos2::new(10.0, 90.0), "X"), 3);
        // The dragged chip itself is skipped: among [A, C] the spot after
        // A is index 1.
        assert_eq!(chip_insertion_index(&rects, Pos2::new(80.0, 10.0), "B"), 1);
    }
}

#[cfg(test)]
mod override_tests {
    use super::*;

    fn clip(path: &str, group: &str) -> Clip {
        Clip {
            path: PathBuf::from(path),
            group: group.to_owned(),
            size: 0,
            mtime: 0,
        }
    }

    #[test]
    fn case_only_override_merges_into_the_existing_group() {
        let groups = vec![
            ("chrome".to_owned(), vec![clip("a.mp4", "chrome")]),
            ("Other".to_owned(), vec![clip("b.mp4", "Other")]),
        ];
        let overrides = BTreeMap::from([(PathBuf::from("b.mp4"), "Chrome".to_owned())]);
        let merged = apply_game_overrides(groups, &overrides);
        let chrome = merged
            .iter()
            .filter(|(name, _)| name.eq_ignore_ascii_case("chrome"))
            .collect::<Vec<_>>();
        assert_eq!(chrome.len(), 1);
        assert_eq!(chrome[0].0, "chrome");
        assert_eq!(chrome[0].1.len(), 2);
    }

    #[test]
    fn a_new_override_uses_the_canonical_app_name() {
        let groups = vec![("Desktop".to_owned(), vec![clip("a.mp4", "Desktop")])];
        let overrides = BTreeMap::from([(PathBuf::from("a.mp4"), "discord".to_owned())]);
        let merged = apply_game_overrides(groups, &overrides);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].0, "Discord");
    }

    #[test]
    fn category_order_matches_case_insensitively() {
        let mut groups = vec![
            ("Chrome".to_owned(), Vec::new()),
            ("Discord".to_owned(), Vec::new()),
        ];
        apply_category_order(&mut groups, &["discord".to_owned(), "chrome".to_owned()]);
        assert_eq!(groups[0].0, "Discord");
        assert_eq!(groups[1].0, "Chrome");
    }
}
