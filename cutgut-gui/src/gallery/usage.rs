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

fn usage_row(ui: &mut egui::Ui, label: &str, value: String, color: Color32) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).size(11.5));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(theme::mono(value).size(11.0).color(color));
        });
    });
}

/// Right-click menu with the disk usage of one category (and of the clicked clip).
pub(super) fn usage_menu(
    response: &egui::Response,
    title: &str,
    usage: impl FnOnce() -> ((usize, u64, u64), u64),
    lang: Lang,
) {
    egui::Popup::context_menu(response).width(212.0).show(|ui| {
        let (stats, all_bytes) = usage();
        let palette = Palette::get(ui);
        ui.set_width(202.0);
        ui.spacing_mut().item_spacing.y = 3.0;
        widgets::animate_menu(ui);
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(9.0), Sense::hover());
            ui.painter().rect_filled(rect, 2, category_color(title));
            ui.add_space(2.0);
            ui.label(RichText::new(title).size(12.0).strong());
        });
        ui.separator();
        usage_row(
            ui,
            t(lang, "clips_count"),
            stats.0.to_string(),
            palette.muted,
        );
        usage_row(
            ui,
            t(lang, "total_size"),
            format_bytes(stats.1),
            palette.text,
        );
        usage_row(
            ui,
            t(lang, "largest_clip"),
            format_bytes(stats.2),
            palette.text,
        );
        let share = if all_bytes > 0 {
            stats.1 as f64 / all_bytes as f64 * 100.0
        } else {
            0.0
        };
        usage_row(
            ui,
            t(lang, "share"),
            format!("{share:.1} %"),
            palette.accent,
        );
    });
}

impl Gallery {
    pub(super) fn all_clips(&self) -> impl Iterator<Item = &Clip> {
        self.groups
            .iter()
            .flat_map(|(_, clips)| clips)
            .chain(&self.imported)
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

    pub fn poll_usage(&mut self, ctx: &egui::Context) {
        if !self.scanned && self.scan.is_none() {
            self.reload();
        }
        self.poll_scan();
        self.game_icons.poll(ctx);
    }
}
