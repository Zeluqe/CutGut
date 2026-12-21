//! Disk-usage accounting for the gallery: per-category sizes, the
//! storage bar legend data, and the usage popover rows.
//!
//! Extracted from `gallery/mod.rs` as the closing slice of the gallery
//! split. `CategoryUsage` and `category_color` are re-exported from the
//! parent module (`pub use usage::{...}`) so their public paths are
//! unchanged; `all_clips`/`category_stats`/`total_bytes` are
//! `pub(super)` because the grid and the tests call them.

use super::*;

/// One gallery category (game / imported) with the space it occupies.
pub struct CategoryUsage {
    pub name: String,
    pub size: u64,
    pub count: usize,
    pub color: Color32,
    /// Game name for the icon; `None` for synthetic categories.
    pub game: Option<String>,
}

const CATEGORY_COLORS: [Color32; 12] = [
    Color32::from_rgb(96, 205, 255),
    Color32::from_rgb(122, 219, 158),
    Color32::from_rgb(255, 178, 92),
    Color32::from_rgb(232, 140, 200),
    Color32::from_rgb(174, 152, 255),
    Color32::from_rgb(255, 122, 122),
    Color32::from_rgb(140, 212, 232),
    Color32::from_rgb(202, 206, 122),
    Color32::from_rgb(255, 150, 80),
    Color32::from_rgb(132, 192, 122),
    Color32::from_rgb(196, 164, 124),
    Color32::from_rgb(152, 164, 196),
];

/// Stable, theme-independent colour for a category/name.
pub fn category_color(name: &str) -> Color32 {
    let hash = name.bytes().fold(7usize, |hash, byte| {
        hash.wrapping_mul(31).wrapping_add(usize::from(byte))
    });
    CATEGORY_COLORS[hash % CATEGORY_COLORS.len()]
}

pub(super) fn format_bytes(size: u64) -> String {
    let mb = size as f64 / 1_000_000.0;
    if mb >= 1_000.0 {
        format!("{:.2} GB", mb / 1_000.0)
    } else {
        format!("{mb:.1} MB")
    }
}

/// Bytes in one gigabyte the way the app displays sizes (`format_bytes`
/// divides by 1e6 per MB), so the limit and the numbers in the alert
/// always agree with each other.
pub(super) const STORAGE_GB_BYTES: u64 = 1_000_000_000;
/// "Ignore" silences the alert until the folder grows this much past
/// the usage at dismissal time.
pub(super) const STORAGE_SILENCE_STEP_BYTES: u64 = 5 * STORAGE_GB_BYTES;
/// How often the clips folder snapshot is re-taken while a limit is set.
const STORAGE_SNAPSHOT_INTERVAL: Duration = Duration::from_secs(5);
/// Rows shown in each quick-pick list of the storage alert.
pub(super) const STORAGE_LIST_COUNT: usize = 10;

pub(super) fn storage_limit_bytes(limit_gb: u32) -> u64 {
    u64::from(limit_gb).saturating_mul(STORAGE_GB_BYTES)
}

/// The sidecar manifest next to a clip. The recorder writes it with
/// `with_extension("cutgut.json")` (`clip.mp4` -> `clip.cutgut.json`),
/// so mirror that exactly instead of appending to the full file name.
pub fn clip_sidecar_path(path: &Path) -> PathBuf {
    path.with_extension("cutgut.json")
}

/// Space a clip really frees when deleted: the video plus its sidecar
/// manifest, when one is present.
pub(super) fn clip_effective_size(clip: &Clip) -> u64 {
    clip.size.saturating_add(
        std::fs::metadata(clip_sidecar_path(&clip.path))
            .map(|meta| meta.len())
            .unwrap_or(0),
    )
}

/// Permanently deletes a clip and its `.cutgut.json` sidecar. Unlike the
/// gallery's regular delete this never touches the Recycle Bin: the
/// storage-limit flows promise the space back at once. A sidecar that
/// refuses to go is logged, not fatal — the clip itself is already gone.
pub(super) fn delete_clip_files(path: &Path) -> std::io::Result<()> {
    std::fs::remove_file(path)?;
    let sidecar = clip_sidecar_path(path);
    if sidecar.is_file() {
        if let Err(error) = std::fs::remove_file(&sidecar) {
            crate::log::write(
                "gallery",
                format!("sidecar remove failed {}: {error}", sidecar.display()),
            );
        }
    }
    Ok(())
}

/// Whether the red alert should be up: over the limit, and not silenced
/// by an earlier "Ignore" (which holds until usage grows another
/// `STORAGE_SILENCE_STEP_BYTES` past the dismissal point).
pub(super) fn storage_alert_visible(used: u64, limit_bytes: u64, silenced_at: Option<u64>) -> bool {
    limit_bytes > 0
        && used > limit_bytes
        && silenced_at.is_none_or(|at| used >= at.saturating_add(STORAGE_SILENCE_STEP_BYTES))
}

/// Oldest-first order for the automatic cleanup and the alert's
/// "oldest" list. Equal mtimes go to the larger clip first (it frees
/// more), then to the path, so the order is stable between scans.
fn storage_oldest_first(clips: &[Clip]) -> Vec<Clip> {
    let mut clips = clips.to_vec();
    clips.sort_by(|a, b| {
        a.mtime
            .cmp(&b.mtime)
            .then_with(|| b.size.cmp(&a.size))
            .then_with(|| a.path.cmp(&b.path))
    });
    clips
}

/// Size-first order for the alert's "largest" list (same tie-breaks).
fn storage_largest_first(clips: &[Clip]) -> Vec<Clip> {
    let mut clips = clips.to_vec();
    clips.sort_by(|a, b| {
        b.size
            .cmp(&a.size)
            .then_with(|| a.mtime.cmp(&b.mtime))
            .then_with(|| a.path.cmp(&b.path))
    });
    clips
}

/// The automatic-cleanup plan: walk the oldest-first candidates
/// (already filtered to unpinned, unprotected clips) and take clips
/// until the remaining usage is at or under the limit.
pub(super) fn auto_delete_plan<'a>(
    oldest_first: impl Iterator<Item = &'a Clip>,
    used: u64,
    limit_bytes: u64,
) -> Vec<PathBuf> {
    let mut plan = Vec::new();
    let mut remaining = used;
    if limit_bytes == 0 {
        return plan;
    }
    for clip in oldest_first {
        if remaining <= limit_bytes {
            break;
        }
        plan.push(clip.path.clone());
        remaining = remaining.saturating_sub(clip_effective_size(clip));
    }
    plan
}

/// Oldest-first clips the auto-delete may trim: favorites and the file open
/// in the editor are protected. `favorites` comes from `Library`, which
/// merges the legacy `gallery.txt` with the shared `clip_meta.json`, so a
/// star saved under either format is honored.
pub(super) fn auto_delete_candidates<'a, I>(
    oldest_first: I,
    favorites: &'a std::collections::BTreeSet<PathBuf>,
    protected_path: Option<&'a Path>,
) -> impl Iterator<Item = &'a Clip> + 'a
where
    I: Iterator<Item = &'a Clip> + 'a,
{
    oldest_first.filter(move |clip| {
        !favorites.contains(&clip.path) && protected_path.is_none_or(|path| path != clip.path)
    })
}

fn usage_row(ui: &mut egui::Ui, label: &str, value: String, color: Color32, palette: &Palette) {
    // Same 10 px inset as the share panel below, so the label sits exactly
    // over "Share of library" and the value over the percentage.
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.add_space(10.0);
        ui.label(RichText::new(label).size(11.5).color(palette.muted));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add_space(10.0);
            ui.label(theme::mono(value).size(11.0).color(color));
        });
    });
}

/// Same colours as the sheet's glass, at one fixed opacity so every layer
/// composites alike.
fn glass(color: Color32) -> Color32 {
    Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 218)
}

/// One figure in the summary: a small caption over a larger value. The
/// CLIPS square centres its pair; the wide TOTAL SIZE card keeps them left.
fn stat_card(
    ui: &mut egui::Ui,
    caption: &str,
    value: &str,
    width: f32,
    fill: Color32,
    center: bool,
) {
    let palette = Palette::get(ui);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 48.0), Sense::hover());
    let painter = ui.painter().with_clip_rect(rect);
    painter.rect_filled(rect, CornerRadius::same(7), fill);
    let (caption_pos, caption_align) = if center {
        (
            Pos2::new(rect.center().x, rect.top() + 10.0),
            Align2::CENTER_TOP,
        )
    } else {
        (
            Pos2::new(rect.left() + 10.0, rect.top() + 10.0),
            Align2::LEFT_TOP,
        )
    };
    painter.text(
        caption_pos,
        caption_align,
        caption.to_uppercase(),
        FontId::proportional(8.5),
        palette.muted,
    );
    let (value_pos, value_align) = if center {
        (
            Pos2::new(rect.center().x, rect.bottom() - 9.0),
            Align2::CENTER_BOTTOM,
        )
    } else {
        (
            Pos2::new(rect.left() + 10.0, rect.bottom() - 9.0),
            Align2::LEFT_BOTTOM,
        )
    };
    painter.text(
        value_pos,
        value_align,
        value,
        FontId::proportional(12.5),
        palette.text,
    );
}

/// Share-of-library strip: caption and percentage over a thin metered bar.
fn share_panel(
    ui: &mut egui::Ui,
    share: f64,
    lang: Lang,
    fill: Color32,
    track: Color32,
    meter: Color32,
) {
    let palette = Palette::get(ui);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 40.0), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(7), fill);
    let text_y = rect.top() + 12.0;
    painter.text(
        Pos2::new(rect.left() + 10.0, text_y),
        Align2::LEFT_CENTER,
        t(lang, "share"),
        FontId::proportional(11.5),
        palette.muted,
    );
    painter.text(
        Pos2::new(rect.right() - 10.0, text_y),
        Align2::RIGHT_CENTER,
        format!("{share:.1}%"),
        FontId::proportional(11.0),
        palette.text,
    );
    let bar = Rect::from_min_max(
        Pos2::new(rect.left() + 10.0, rect.bottom() - 13.0),
        Pos2::new(rect.right() - 10.0, rect.bottom() - 9.0),
    );
    painter.rect_filled(bar, CornerRadius::same(2), track);
    let filled = bar.width() * (share as f32 / 100.0).clamp(0.0, 1.0);
    if filled > 0.0 {
        painter.rect_filled(
            Rect::from_min_size(
                bar.min,
                Vec2::new(filled.max(3.0).min(bar.width()), bar.height()),
            ),
            CornerRadius::same(2),
            meter,
        );
    }
}

/// Right-click menu with the disk usage of one category. Game categories
/// carry their real icon in the header; the sheet matches the clip menu's
/// borderless fill, corner and tight rows.
pub(super) fn usage_menu(
    response: &egui::Response,
    title: &str,
    game: Option<&str>,
    game_icons: &GameIcons,
    usage: impl FnOnce() -> ((usize, u64, u64), u64),
    lang: Lang,
) {
    let palette = Palette::for_context(&response.ctx, response.ctx.style().visuals.dark_mode);
    // Deep glass, one step darker than the gallery chrome, so the usage sheet
    // separates from the thumbnails behind it without a border.
    let base = icons::lerp_color(
        palette.panel,
        Color32::BLACK,
        if palette.dark { 0.34 } else { 0.0 },
    );
    let fill = glass(base);
    let card = glass(icons::lerp_color(base, palette.text, 0.10));
    let inset = glass(icons::lerp_color(base, Color32::BLACK, 0.35));
    let track = glass(icons::lerp_color(base, palette.text, 0.16));
    // The game's own colour (its icon tint, else the category hue) marks the
    // filled share and stands in for a missing icon.
    let accent = game
        .and_then(|game| game_icons.color(game))
        .unwrap_or_else(|| category_color(title));
    let popup = egui::Popup::context_menu(response);
    widgets::glass_menu_padded_with_fill(popup, 6, fill, |ui| {
        let (stats, all_bytes) = usage();
        let palette = Palette::get(ui);
        let share = if all_bytes > 0 {
            stats.1 as f64 / all_bytes as f64 * 100.0
        } else {
            0.0
        };
        let clips_caption = t(lang, "clips_count").to_uppercase();
        let size_caption = t(lang, "total_size").to_uppercase();
        let clips_value = stats.0.to_string();
        let size_value = format_bytes(stats.1);
        let largest_label = t(lang, "largest_clip");
        let largest_value = format_bytes(stats.2);
        let share_label = t(lang, "share");
        let percent = format!("{share:.1}%");
        // Every part asks for exactly the room its text needs: the cards are
        // packed instead of stretched, and all rows share the width of the
        // widest one, so the popup is as narrow as the content allows.
        let measure = ui.painter().clone();
        let text_w = |text: &str, font: FontId| {
            measure
                .layout_no_wrap(text.to_owned(), font, Color32::WHITE)
                .size()
                .x
        };
        let clips_width = (text_w(&clips_caption, FontId::proportional(8.5)) + 20.0).max(52.0);
        let size_width = (text_w(&size_caption, FontId::proportional(8.5))
            .max(text_w(&size_value, FontId::proportional(12.5)))
            + 20.0)
            .max(64.0);
        // Both cards are the same size: the CLIPS square only grows as far
        // as the wider of the pair needs.
        let card_width = clips_width.max(size_width);
        let cards_width = card_width * 2.0 + 7.0;
        let largest_width = 20.0
            + text_w(largest_label, FontId::proportional(11.5))
            + 16.0
            + text_w(&largest_value, FontId::monospace(11.0));
        let share_width = 20.0
            + text_w(share_label, FontId::proportional(11.5))
            + 16.0
            + text_w(&percent, FontId::proportional(11.0));
        let content = cards_width.max(largest_width).max(share_width);
        ui.set_width(content);
        ui.spacing_mut().item_spacing.y = 5.0;
        widgets::animate_menu(ui);
        // A touch more air above the header than below it.
        let (rect, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 21.0), Sense::hover());
        let center = Pos2::new(rect.center().x, rect.center().y + 1.5);
        let painter = ui.painter();
        // Icon and name travel together as one centred group; the name
        // elides when it cannot fit next to the icon.
        let mut galley =
            painter.layout_no_wrap(title.to_owned(), FontId::proportional(12.5), palette.text);
        let available = rect.width() - 24.0;
        if galley.size().x > available {
            let chars = title.chars().count();
            let mut limit =
                ((chars as f32 * available / galley.size().x) as usize).clamp(4, chars.max(4));
            loop {
                galley = painter.layout_no_wrap(
                    truncate_middle(title, limit),
                    FontId::proportional(12.5),
                    palette.text,
                );
                if galley.size().x <= available || limit <= 4 {
                    break;
                }
                limit -= 1;
            }
        }
        let group = 18.0 + 6.0 + galley.size().x;
        let icon = Rect::from_min_size(
            Pos2::new(center.x - group / 2.0, center.y - 9.0),
            Vec2::splat(18.0),
        );
        if let Some(game) = game {
            game_icons.paint(painter, game, icon);
        } else {
            painter.rect_filled(icon.shrink(5.0), 2, accent);
        }
        painter.galley(
            Pos2::new(icon.right() + 6.0, center.y - galley.size().y / 2.0),
            galley,
            palette.text,
        );
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 7.0;
            stat_card(ui, &clips_caption, &clips_value, card_width, card, true);
            stat_card(ui, &size_caption, &size_value, card_width, card, false);
        });
        usage_row(ui, largest_label, largest_value, palette.text, &palette);
        share_panel(ui, share, lang, inset, track, accent);
    });
}

impl Gallery {
    pub(super) fn all_clips(&self) -> impl Iterator<Item = &Clip> {
        self.groups
            .iter()
            .flat_map(|(_, clips)| clips)
            .chain(&self.imported)
    }

    /// Every clip on disk for the storage clean-up sheet, with the name of
    /// the group it is shown under.
    pub(crate) fn clips_for_cleanup(&self, lang: Lang) -> Vec<(Clip, String)> {
        self.all_clips()
            .map(|clip| {
                let group = match clip.group.as_str() {
                    "" => t(lang, "imported").to_owned(),
                    OUTPUT_GROUP => t(lang, "cutgut_output").to_owned(),
                    game => game.to_owned(),
                };
                (clip.clone(), group)
            })
            .collect()
    }

    /// Disk usage per category (game / imported), heaviest first.
    pub fn usage(&self, lang: Lang) -> Vec<CategoryUsage> {
        let mut usage: Vec<CategoryUsage> = self
            .groups
            .iter()
            .map(|(name, clips)| CategoryUsage {
                name: if name == OUTPUT_GROUP {
                    t(lang, "cutgut_output").to_owned()
                } else {
                    name.clone()
                },
                size: clips.iter().map(|clip| clip.size).sum(),
                count: clips.len(),
                color: self
                    .game_icons
                    .color(name)
                    .unwrap_or_else(|| category_color(name)),
                game: Some(name.clone()),
            })
            .collect();
        if !self.imported.is_empty() {
            let label = t(lang, "imported").to_owned();
            usage.push(CategoryUsage {
                name: label.clone(),
                size: self.imported.iter().map(|clip| clip.size).sum(),
                count: self.imported.len(),
                color: category_color(&label),
                game: None,
            });
        }
        usage.sort_by_key(|a| std::cmp::Reverse(a.size));
        usage
    }

    /// Total number of clips, their weight and the heaviest single clip.
    pub(super) fn category_stats(&self, filter: &Filter) -> (usize, u64, u64) {
        let clips: Vec<&Clip> = match filter {
            Filter::All => self.all_clips().collect(),
            Filter::Favorites => self
                .all_clips()
                .filter(|clip| self.library.favorites.contains(&clip.path))
                .collect(),
            Filter::Output => self
                .all_clips()
                .filter(|clip| self.output_paths.contains(&clip.path))
                .collect(),
            Filter::Imported => self.imported.iter().collect(),
            Filter::Group(name) => self
                .groups
                .iter()
                .find(|(group, _)| group == name)
                .map(|(_, clips)| clips.iter().collect())
                .unwrap_or_default(),
        };
        let total = clips.iter().map(|clip| clip.size).sum();
        let largest = clips.iter().map(|clip| clip.size).max().unwrap_or(0);
        (clips.len(), total, largest)
    }

    /// How many clips a watched folder holds and how much space they take,
    /// for the folder list in the settings dialog.
    pub fn folder_stats(&self, dir: &str) -> (usize, u64) {
        let needle = dir.trim_end_matches(['/', '\\']).to_lowercase();
        if needle.is_empty() {
            return (0, 0);
        }
        let mut count = 0;
        let mut size = 0;
        for clip in self.all_clips() {
            let path = clip.path.to_string_lossy().to_lowercase();
            if path.starts_with(&needle) {
                count += 1;
                size += clip.size;
            }
        }
        (count, size)
    }

    pub(super) fn total_bytes(&self) -> u64 {
        self.all_clips().map(|clip| clip.size).sum()
    }

    /// Pushes the storage-limit settings from the app. Called every
    /// frame; only an actual change resets the snapshot/silence, so a
    /// slider drag in Settings applies live without a restart.
    pub(crate) fn set_clip_storage_limit(
        &mut self,
        limit_gb: u32,
        action: ClipStorageLimitAction,
        enabled: bool,
        clips_dir: &str,
    ) {
        if self.storage_limit_gb == limit_gb
            && self.storage_limit_action == action
            && self.storage_limit_enabled == enabled
            && self.storage_clips_dir == clips_dir
        {
            return;
        }
        self.storage_limit_gb = limit_gb;
        self.storage_limit_action = action;
        self.storage_limit_enabled = enabled;
        self.storage_clips_dir = clips_dir.to_owned();
        // The limit code reads favorites from the same library as the grid.
        // Keep the clips folder among the roots that resolve `clip_meta.json`
        // keys, so a favorite saved relative to it is never missed (and thus
        // never auto-deleted).
        let mut roots: Vec<PathBuf> = self.dirs.iter().map(PathBuf::from).collect();
        if self.show_output && !self.output_dir.as_os_str().is_empty() {
            roots.push(self.output_dir.clone());
        }
        if !clips_dir.trim().is_empty() {
            roots.push(PathBuf::from(clips_dir));
        }
        self.library.set_roots(roots);
        self.storage_snapshot.clear();
        self.storage_snapshot_used = 0;
        self.storage_snapshot_at = None;
        self.storage_snapshot_dirty = true;
        self.storage_alert_pending = false;
        self.storage_notify_pending = false;
        self.storage_silenced_at = None;
        self.storage_selected.clear();
    }

    /// A new clip landed (or clips were deleted elsewhere): retake the
    /// storage snapshot on the next poll instead of at the interval.
    pub(crate) fn invalidate_storage_snapshot(&mut self) {
        self.storage_snapshot_dirty = true;
    }

    /// Bytes the clips folder occupied at the last snapshot (0 until the
    /// first poll with a limit set has scanned it).
    pub(crate) fn clip_storage_used_bytes(&self) -> u64 {
        self.storage_snapshot_used
    }

    /// Drains the one-shot tray-notification request raised when the
    /// folder crossed the limit: `(usage, limit_gb)`.
    pub(crate) fn take_storage_alert_notification(&mut self) -> Option<(u64, u32)> {
        if self.storage_notify_pending {
            self.storage_notify_pending = false;
            Some((self.storage_snapshot_used, self.storage_limit_gb))
        } else {
            None
        }
    }

    /// Re-takes the clips-folder snapshot straight from disk. This is
    /// deliberately independent of the gallery scan: the limit must
    /// hold while the window sits in the tray (where the gallery view
    /// may never have been opened) and right after the recorder drops
    /// a clip. `media::scan_gallery` is a metadata walk only, so the
    /// throttled cost is small next to a directory listing.
    fn refresh_storage_snapshot(&mut self) {
        self.storage_snapshot = if self.storage_clips_dir.trim().is_empty() {
            Vec::new()
        } else {
            media::scan_gallery(Path::new(&self.storage_clips_dir))
                .into_iter()
                .flat_map(|(_, clips)| clips)
                .collect()
        };
        self.storage_snapshot_used = self.storage_snapshot.iter().map(clip_effective_size).sum();
        self.storage_snapshot_at = Some(Instant::now());
        self.storage_snapshot_dirty = false;
        let alive: HashSet<PathBuf> = self
            .storage_snapshot
            .iter()
            .map(|clip| clip.path.clone())
            .collect();
        self.storage_selected.retain(|path| alive.contains(path));
    }

    /// The alert's quick-pick lists, straight from the snapshot.
    pub(super) fn storage_largest_clips(&self) -> Vec<Clip> {
        storage_largest_first(&self.storage_snapshot)
            .into_iter()
            .take(STORAGE_LIST_COUNT)
            .collect()
    }

    pub(super) fn storage_oldest_clips(&self) -> Vec<Clip> {
        storage_oldest_first(&self.storage_snapshot)
            .into_iter()
            .take(STORAGE_LIST_COUNT)
            .collect()
    }

    /// Permanently deletes the given clips (with sidecars), cleans
    /// their library entries/marks, and refreshes the gallery. Returns
    /// the deleted and failed paths. An open preview of a doomed clip
    /// is closed first: Windows refuses to unlink a file the decoder
    /// still holds open.
    pub(super) fn delete_storage_clips(
        &mut self,
        paths: &[PathBuf],
        lang: Lang,
    ) -> (Vec<PathBuf>, Vec<PathBuf>) {
        if paths.is_empty() {
            return (Vec::new(), Vec::new());
        }
        if self
            .selected
            .as_ref()
            .is_some_and(|clip| paths.contains(&clip.path))
        {
            self.close_modal();
        } else {
            self.stop_preview();
        }
        let mut deleted = Vec::new();
        let mut failed = Vec::new();
        for path in paths {
            match delete_clip_files(path) {
                Ok(()) => deleted.push(path.clone()),
                Err(error) => {
                    crate::log::write(
                        "gallery",
                        format!("storage delete failed {}: {error}", path.display()),
                    );
                    failed.push(path.clone());
                }
            }
        }
        if !deleted.is_empty() {
            let mut library = self.library.clone();
            for path in &deleted {
                library.replace_path(path, None);
            }
            if !self.store_library(library.clone(), lang) {
                self.library = library;
            }
            self.marked.retain(|marked| !deleted.contains(marked));
            if self
                .highlight
                .as_ref()
                .is_some_and(|path| deleted.contains(path))
            {
                self.highlight = None;
                self.highlight_y = None;
                self.highlight_scroll = false;
            }
            self.storage_selected.retain(|path| !deleted.contains(path));
            self.storage_snapshot
                .retain(|clip| !deleted.contains(&clip.path));
            self.storage_snapshot_used =
                self.storage_snapshot.iter().map(clip_effective_size).sum();
            // The next poll retakes the snapshot from disk (truth), and
            // the gallery rescans so the cards follow at once.
            self.storage_snapshot_dirty = true;
            self.reload();
        }
        (deleted, failed)
    }

    /// The storage-limit heartbeat, called by the app every frame (it
    /// throttles itself): refreshes the snapshot, then either trims
    /// the folder (`AutoDeleteOldest`, favorited/pinned clips and the
    /// clip open in the editor are never touched) or raises the alert
    /// flag for `WarnOverlay` (plus a one-shot tray notification).
    /// Works while hidden in the tray: recorder clip-ready wakes the
    /// app, this poll runs, and only the painting is deferred until
    /// the window is open again.
    pub(crate) fn poll_storage_limit(
        &mut self,
        ctx: &egui::Context,
        lang: Lang,
        protected_path: Option<&Path>,
    ) {
        if !self.storage_limit_enabled || self.storage_limit_gb == 0 {
            // Switched off (or no budget): no alert, no cleanup, and
            // a raised alert flag drops at once.
            self.storage_alert_pending = false;
            self.storage_notify_pending = false;
            self.storage_silenced_at = None;
            return;
        }
        // Keep an idle window waking at snapshot cadence so crossing
        // the limit is noticed (and notified) without a new clip wake.
        ctx.request_repaint_after(STORAGE_SNAPSHOT_INTERVAL);
        let stale = self
            .storage_snapshot_at
            .is_none_or(|at| at.elapsed() >= STORAGE_SNAPSHOT_INTERVAL);
        if self.storage_snapshot_dirty || stale {
            self.refresh_storage_snapshot();
        }
        let limit_bytes = storage_limit_bytes(self.storage_limit_gb);
        let used = self.storage_snapshot_used;
        match self.storage_limit_action {
            ClipStorageLimitAction::AutoDeleteOldest => {
                self.storage_alert_pending = false;
                self.storage_notify_pending = false;
                self.storage_silenced_at = None;
                if used > limit_bytes {
                    let plan = {
                        let oldest = storage_oldest_first(&self.storage_snapshot);
                        // Pinned (favorited) clips are sacred, and so is the
                        // file open in the editor.
                        let candidates = auto_delete_candidates(
                            oldest.iter(),
                            &self.library.favorites,
                            protected_path,
                        );
                        auto_delete_plan(candidates, used, limit_bytes)
                    };
                    if !plan.is_empty() {
                        let (deleted, _failed) = self.delete_storage_clips(&plan, lang);
                        if !deleted.is_empty() {
                            let freed = used.saturating_sub(self.storage_snapshot_used);
                            self.notice = Some(
                                t(lang, "storage_limit_auto_deleted")
                                    .replace("{count}", &deleted.len().to_string())
                                    .replace(
                                        "{clips}",
                                        t(
                                            lang,
                                            if deleted.len() == 1 {
                                                "clip_one"
                                            } else {
                                                "clips_short"
                                            },
                                        ),
                                    )
                                    .replace("{size}", &format_bytes(freed)),
                            );
                        }
                    } else if used > limit_bytes {
                        // Edge case: only favorites/protected clips remain, so
                        // nothing can be trimmed without breaking the rule.
                        self.notice = Some(t(lang, "storage_limit_favorites_block").to_owned());
                    }
                }
            }
            ClipStorageLimitAction::WarnOverlay => {
                if used <= limit_bytes {
                    // Back under the limit: the next crossing alerts
                    // again from scratch.
                    self.storage_silenced_at = None;
                }
                let visible = storage_alert_visible(used, limit_bytes, self.storage_silenced_at);
                if visible && !self.storage_alert_pending {
                    self.storage_notify_pending = true;
                }
                self.storage_alert_pending = visible;
            }
        }
    }

    pub fn poll_usage(&mut self, ctx: &egui::Context) {
        if !self.scanned && self.scan.is_none() {
            self.reload();
        }
        self.poll_scan();
        self.game_icons.poll(ctx);
    }
}
