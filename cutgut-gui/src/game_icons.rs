use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};

use eframe::egui::{self, pos2, Align2, Color32, FontId, Rect, Stroke, TextureHandle, Vec2};

use crate::{settings, steam_icons, theme};

const ART: &[(&str, &[u8])] = &[
    ("Aimlabs", include_bytes!("../assets/games/aimlabs.png")),
    ("Among Us", include_bytes!("../assets/games/among-us.png")),
    ("ASKA", include_bytes!("../assets/games/aska.png")),
    (
        "Counter-Strike 2",
        include_bytes!("../assets/games/counter-strike-2.png"),
    ),
    (
        "How to Fish",
        include_bytes!("../assets/games/how-to-fish.png"),
    ),
    ("Minecraft", include_bytes!("../assets/games/minecraft.png")),
    (
        "Overwatch 2",
        include_bytes!("../assets/games/overwatch-2.png"),
    ),
    ("Paladins", include_bytes!("../assets/games/paladins.png")),
    (
        "RV There Yet?",
        include_bytes!("../assets/games/rv-there-yet.png"),
    ),
    (
        "Shift At Midnight",
        include_bytes!("../assets/games/shift-at-midnight.png"),
    ),
    ("Valorant", include_bytes!("../assets/games/valorant.png")),
];

pub fn game_name(folder: &str) -> &str {
    let folder_key = folder.trim().to_ascii_lowercase();
    // Recorders name the same game differently — Medal writes
    // "Counter-Strike 2", Vice "Counter-Strike-2" — and without folding the
    // separators one game shows up as two categories.
    let spaced: String = folder_key
        .split(['-', '_', ' '])
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    match spaced.as_str() {
        "minecraft" | "base profile" => "Minecraft",
        _ if folder_key.starts_with("java-runtime-") => "Minecraft",
        "aim lab" | "aimlabs" => "Aimlabs",
        "among us" => "Among Us",
        "aska" | "aska.exe" => "ASKA",
        "counter strike 2" | "cs2" => "Counter-Strike 2",
        "how to fish" => "How to Fish",
        "valorant" => "Valorant",
        "overwatch" | "overwatch 2" => "Overwatch 2",
        "paladins" => "Paladins",
        "rv there yet" | "rv there yet?" => "RV There Yet?",
        "shift at midnight" => "Shift At Midnight",
        "desktop" => "Desktop",
        // Apps the recorder commonly captures: one spelling everywhere, so
        // `chrome`, `Chrome` and `chrome.exe` never become three categories.
        "chrome" | "google chrome" | "chrome.exe" => "Chrome",
        "discord" | "discord.exe" => "Discord",
        "spotify" | "spotify.exe" => "Spotify",
        _ => folder,
    }
}

pub struct GameIcons {
    textures: HashMap<String, GameArt>,
    /// Icons chosen by the user for custom games/categories.
    custom_textures: HashMap<String, GameArt>,
    steam_textures: HashMap<String, GameArt>,
    /// Native exe icons extracted by the recorder and cached as PNGs
    /// (`crate::app_icons`), keyed by file stem (the slug itself).
    app_textures: HashMap<String, GameArt>,
    /// `app_icons::generation()` at the last cache scan: the directory
    /// is only reread when the worker actually wrote something new.
    app_generation: u64,
    pending: HashSet<String>,
    requests: Sender<String>,
    results: Receiver<(String, Option<egui::ColorImage>)>,
}

struct GameArt {
    texture: TextureHandle,
    color: Color32,
}

impl GameArt {
    fn new(ctx: &egui::Context, name: &str, image: egui::ColorImage) -> Self {
        Self {
            color: dominant_color(&image.pixels),
            texture: ctx.load_texture(name, image, egui::TextureOptions::LINEAR),
        }
    }
}

impl GameIcons {
    pub fn new(ctx: &egui::Context) -> Self {
        let textures = ART
            .iter()
            .filter_map(|&(name, png)| {
                let image = image::load_from_memory_with_format(png, image::ImageFormat::Png)
                    .ok()?
                    .to_rgba8();
                let size = [image.width() as usize, image.height() as usize];
                let pixels = egui::ColorImage::from_rgba_unmultiplied(size, image.as_raw());
                Some((name.to_owned(), GameArt::new(ctx, name, pixels)))
            })
            .collect();
        let (requests, queued) = mpsc::channel::<String>();
        let (completed, results) = mpsc::channel();
        let mut app_textures = HashMap::new();
        let app_generation = crate::app_icons::generation();
        scan_app_icons(ctx, &mut app_textures);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let cache = settings::config_dir().join("steam-icons");
            for name in queued {
                let icon = steam_icons::load(&name, &cache);
                if completed.send((name, icon)).is_err() {
                    break;
                }
                ctx.request_repaint();
            }
        });
        Self {
            textures,
            custom_textures: HashMap::new(),
            steam_textures: HashMap::new(),
            app_textures,
            app_generation,
            pending: HashSet::new(),
            requests,
            results,
        }
    }

    /// Every game name the icon system already knows about: embedded art,
    /// user-chosen icons and Steam icons loaded this session.
    pub fn known_games(&self) -> Vec<String> {
        let mut names: Vec<String> = self.textures.keys().cloned().collect();
        names.extend(self.custom_textures.keys().cloned());
        names.extend(self.steam_textures.keys().cloned());
        names.sort_by_key(|name| name.to_lowercase());
        names.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
        names
    }

    pub fn request_steam<'a>(&mut self, names: impl IntoIterator<Item = &'a str>) {
        for name in names {
            if name == "Desktop" {
                continue;
            }
            // Built-in art beats the exe icon, so only names without a
            // logo ask Windows for the original app icon (the request
            // is queued once per name and never blocks).
            let has_logo = self.textures.contains_key(name)
                || self.textures.contains_key(game_name(name))
                || self.custom_textures.contains_key(name);
            if !has_logo {
                crate::app_icons::request(name);
            }
            if !self.custom_textures.contains_key(name)
                && !self.steam_textures.contains_key(name)
                && self.pending.insert(name.to_owned())
                && self.requests.send(name.to_owned()).is_err()
            {
                self.pending.remove(name);
            }
        }
    }

    pub fn poll(&mut self, ctx: &egui::Context) {
        while let Ok((name, icon)) = self.results.try_recv() {
            self.pending.remove(&name);
            if let Some(icon) = icon {
                let art = GameArt::new(ctx, &name, icon);
                self.steam_textures.insert(name, art);
            }
        }
        // The recorder and the shortcut worker keep extracting icons
        // in the background; pick new cache files up when one was
        // written without rereading the directory every frame.
        let generation = crate::app_icons::generation();
        if generation != self.app_generation {
            self.app_generation = generation;
            scan_app_icons(ctx, &mut self.app_textures);
        }
    }

    /// Loads the icons the user picked for custom games. A missing or
    /// unreadable file is ignored, so the Steam search or the initial fallback
    /// still has a chance to draw something.
    pub fn load_custom(&mut self, ctx: &egui::Context, icons: &BTreeMap<String, PathBuf>) {
        self.custom_textures.clear();
        for (name, path) in icons {
            if let Some(art) = custom_art(ctx, name, path) {
                self.custom_textures.insert(name.clone(), art);
            }
        }
    }

    /// Replaces (or clears) the custom icon of one game without reloading the rest.
    pub fn set_custom(&mut self, ctx: &egui::Context, name: &str, path: Option<&Path>) {
        // One icon per game, regardless of the spelling it was saved under.
        self.custom_textures
            .retain(|known, _| !known.eq_ignore_ascii_case(name));
        if let Some(art) = path.and_then(|path| custom_art(ctx, name, path)) {
            self.custom_textures.insert(name.to_owned(), art);
        }
    }

    fn custom_art(&self, name: &str) -> Option<&GameArt> {
        self.custom_textures.get(name).or_else(|| {
            self.custom_textures
                .iter()
                .find(|(known, _)| known.eq_ignore_ascii_case(name))
                .map(|(_, art)| art)
        })
    }

    fn art(&self, name: &str) -> Option<&GameArt> {
        self.custom_art(name)
            .or_else(|| self.game_art(name))
            .or_else(|| self.app_textures.get(&crate::app_icons::slug(name)))
    }

    /// Embedded game icons first, then the Steam cache, matched by
    /// exact name, canonical game name (`overwatch` becomes
    /// `Overwatch 2`), or a slug-prefix hit (the same pair in slug
    /// form). The icon extracted from the `.exe` is only the fallback,
    /// so `Overwatch.exe` wears the Overwatch logo, not Battle.net's.
    fn game_art(&self, name: &str) -> Option<&GameArt> {
        let canonical = game_name(name);
        self.textures
            .get(name)
            .or_else(|| self.textures.get(canonical))
            .or_else(|| self.steam_textures.get(name))
            .or_else(|| self.steam_textures.get(canonical))
            .or_else(|| by_slug_prefix(&self.textures, name))
            .or_else(|| by_slug_prefix(&self.steam_textures, name))
    }

    pub fn color(&self, name: &str) -> Option<Color32> {
        if name == "Desktop" {
            return Some(fallback_color(name));
        }
        self.art(name).map(|art| art.color)
    }

    /// Dominant colour for anything shown under this name: the art's own
    /// when there is art, else the fallback tile colour `paint` would use.
    pub fn tile_color(&self, name: &str) -> Color32 {
        self.color(name).unwrap_or_else(|| fallback_color(name))
    }

    pub fn paint(&self, painter: &egui::Painter, name: &str, rect: Rect) {
        if let Some(art) = self.art(name) {
            theme::rounded_image(
                painter,
                rect,
                egui::CornerRadius::same(4),
                art.texture.id(),
                Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
            );
        } else {
            fallback(painter, name, rect);
        }
    }

    /// Paints the best available app icon and reports whether it did:
    /// embedded game art / Steam first, the native exe icon (when the
    /// recorder has cached one) as the fallback, so callers can fall
    /// back to their glyph instead of the letter tile `paint` draws.
    pub fn paint_app_if_present(&self, painter: &egui::Painter, name: &str, rect: Rect) -> bool {
        match self
            .game_art(name)
            .or_else(|| self.app_textures.get(&crate::app_icons::slug(name)))
        {
            Some(art) => {
                theme::rounded_image(
                    painter,
                    rect,
                    egui::CornerRadius::same(4),
                    art.texture.id(),
                    Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                );
                true
            }
            None => false,
        }
    }
}

/// Finds art whose key slug equals `name`'s slug or extends it
/// (`overwatch` -> key `overwatch-2`): exe stems rarely carry the
/// sequel suffix the game art is filed under.
fn by_slug_prefix<'a>(map: &'a HashMap<String, GameArt>, name: &str) -> Option<&'a GameArt> {
    let slug = crate::app_icons::slug(name);
    if slug.len() < 4 {
        return None;
    }
    map.iter().find_map(|(key, art)| {
        let key_slug = crate::app_icons::slug(key);
        (key_slug == slug || key_slug.starts_with(&format!("{slug}-"))).then_some(art)
    })
}

/// Loads every cached native app icon not already in `into`, keyed by
/// file stem. Missing cache directory is fine (nothing extracted yet).
fn scan_app_icons(ctx: &egui::Context, into: &mut HashMap<String, GameArt>) {
    let Ok(entries) = std::fs::read_dir(crate::app_icons::cache_dir()) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path
            .extension()
            .is_none_or(|ext| !ext.eq_ignore_ascii_case("png"))
        {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
            continue;
        };
        if into.contains_key(stem) {
            continue;
        }
        if let Some(art) = custom_art(ctx, &format!("native:{stem}"), &path) {
            into.insert(stem.to_owned(), art);
        }
    }
}

fn custom_art(ctx: &egui::Context, name: &str, path: &Path) -> Option<GameArt> {
    let image = crate::image_loader::load_image_bounded(
        path,
        crate::image_loader::ICON_MAX_SIDE,
        crate::image_loader::ICON_MAX_ALLOC,
    )
    .ok()?
    .to_rgba8();
    let size = [image.width() as usize, image.height() as usize];
    let pixels = egui::ColorImage::from_rgba_unmultiplied(size, image.as_raw());
    Some(GameArt::new(ctx, name, pixels))
}

fn dominant_color(pixels: &[Color32]) -> Color32 {
    let mut hues = [[0.0_f32; 4]; 12];
    let mut neutral = [0.0_f32; 4];
    for pixel in pixels {
        let [r, g, b, a] = pixel.to_srgba_unmultiplied().map(f32::from);
        if a < 64.0 {
            continue;
        }
        let max = r.max(g).max(b);
        let chroma = max - r.min(g).min(b);
        let (bucket, weight) = if chroma >= 24.0 && max >= 40.0 {
            let hue = if max == r {
                (g - b) / chroma
            } else if max == g {
                2.0 + (b - r) / chroma
            } else {
                4.0 + (r - g) / chroma
            };
            let index = (2.0 * hue).round().rem_euclid(12.0) as usize;
            (&mut hues[index], a * chroma / 255.0)
        } else {
            (&mut neutral, a)
        };
        bucket[0] += r * weight;
        bucket[1] += g * weight;
        bucket[2] += b * weight;
        bucket[3] += weight;
    }
    let [r, g, b, weight] = hues
        .into_iter()
        .filter(|bucket| bucket[3] > 0.0)
        .max_by(|a, b| a[3].total_cmp(&b[3]))
        .unwrap_or(neutral);
    if weight == 0.0 {
        return Color32::GRAY;
    }
    Color32::from_rgb(
        (r / weight).round() as u8,
        (g / weight).round() as u8,
        (b / weight).round() as u8,
    )
}

fn fallback_color(name: &str) -> Color32 {
    let palette = [
        Color32::from_rgb(54, 70, 95),
        Color32::from_rgb(75, 61, 100),
        Color32::from_rgb(45, 89, 80),
        Color32::from_rgb(100, 63, 53),
    ];
    let index = name.bytes().fold(0usize, |hash, byte| {
        hash.wrapping_mul(31).wrapping_add(usize::from(byte))
    }) % palette.len();
    palette[index]
}

fn fallback(painter: &egui::Painter, name: &str, rect: Rect) {
    painter.rect_filled(rect, 4, fallback_color(name));

    if name == "Desktop" {
        let p = |x, y| {
            pos2(
                rect.left() + x * rect.width(),
                rect.top() + y * rect.height(),
            )
        };
        let stroke = Stroke::new(1.35_f32, Color32::WHITE);
        painter.rect_stroke(
            Rect::from_min_max(p(0.19, 0.23), p(0.81, 0.64)),
            2,
            stroke,
            egui::StrokeKind::Inside,
        );
        painter.line_segment([p(0.39, 0.76), p(0.61, 0.76)], stroke);
    } else if let Some(initial) = name.chars().next() {
        painter.text(
            rect.center() + Vec2::new(0.0, -0.5),
            Align2::CENTER_CENTER,
            initial.to_uppercase().to_string(),
            FontId::proportional(rect.height() * 0.58),
            Color32::WHITE,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognized_games_have_embedded_art() {
        let icons = GameIcons::new(&egui::Context::default());
        assert_eq!(icons.textures.len(), ART.len());
        for folder in [
            "Aim Lab",
            "Among Us",
            "Aska.exe",
            "Base Profile",
            "Counter-strike 2",
            "How to Fish",
            "java-runtime-epsilon",
            "Minecraft",
            "Overwatch 2",
            "Paladins",
            "RV There Yet",
            "Shift At Midnight",
            "Valorant",
        ] {
            let art = &icons.textures[game_name(folder)];
            assert_eq!(art.texture.size(), [64, 64]);
        }
    }

    #[test]
    fn one_game_spelled_two_ways_is_one_category() {
        assert_eq!(game_name("Counter-Strike 2"), "Counter-Strike 2");
        assert_eq!(game_name("Counter-Strike-2"), "Counter-Strike 2");
        assert_eq!(game_name("CS2"), "Counter-Strike 2");
        assert_eq!(game_name("Counter-Strike"), "Counter-Strike");
        assert_eq!(game_name("Some-Game"), "Some-Game");
    }

    #[test]
    fn known_apps_use_one_canonical_spelling() {
        assert_eq!(game_name("chrome"), "Chrome");
        assert_eq!(game_name("Chrome.exe"), "Chrome");
        assert_eq!(game_name("google chrome"), "Chrome");
        assert_eq!(game_name("discord"), "Discord");
        assert_eq!(game_name("Spotify.exe"), "Spotify");
    }

    #[test]
    fn hue_prefers_the_visible_accent_over_transparency_and_gray() {
        let mut pixels = vec![Color32::TRANSPARENT; 25];
        pixels.extend([Color32::from_gray(30); 20]);
        let accent = Color32::from_rgb(255, 65, 80);
        pixels.extend([accent; 5]);
        assert_eq!(dominant_color(&pixels), accent);
    }
}
