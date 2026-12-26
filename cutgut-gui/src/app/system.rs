//! Operating-system glue for the main window: tray icon and its
//! events, recorder lifecycle, close-to-tray handling, file
//! drag-and-drop, and the auto-update plumbing (check/download/poll)
//! with its dormant popup painting helpers.
//!
//! Extracted from `app/mod.rs` as the system slice, so the OS
//! touchpoints of `app/` collect in one layer.

use super::*;

/// How the window is currently off screen while the app keeps running.
#[cfg(not(windows))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TrayHide {
    /// On screen; nothing has hidden it.
    Shown,
    /// KWin minimized it and dropped it from the taskbar and the switcher.
    /// `retries` more requests follow, because a window that starts hidden
    /// (`--autostart`) may not be mapped yet when the first one lands.
    Compositor { retries: u8, next_at: Instant },
    /// Unmapped by winit (X11), which eframe undoes after the first painted
    /// frame, so invisibility is re-asserted every frame.
    Unmapped,
}

#[cfg(not(windows))]
impl TrayHide {
    fn compositor() -> Self {
        TrayHide::Compositor {
            retries: 6,
            next_at: Instant::now() + Duration::from_millis(250),
        }
    }
}

/// The registry command line the `Run` entry carries: the exe path,
/// quoted, plus `--autostart` so the login launch lands in the tray
/// instead of opening a window on the desktop.
#[cfg(windows)]
pub(super) fn autostart_command(exe: &std::path::Path) -> String {
    format!("\"{}\" --autostart", exe.display())
}

/// Keeps the autostart entry in sync with `enabled`: the HKCU Run value
/// on Windows, the XDG autostart entry on Linux.
pub(super) fn sync_autostart(enabled: bool) {
    match std::env::current_exe() {
        Ok(exe) => sync_autostart_at(enabled, &exe),
        Err(error) => crate::log::write(
            "app",
            format!("autostart: cannot locate the running exe: {error}"),
        ),
    }
}

/// `sync_autostart` for an explicitly known exe path — the update
/// installer writes the entry for the copy it just placed, which may
/// not be the path this process is running from.
pub(crate) fn sync_autostart_at(enabled: bool, exe: &std::path::Path) {
    #[cfg(windows)]
    {
        if enabled {
            set_run_value(exe);
        } else {
            delete_run_value();
        }
        remove_startup_shortcuts();
    }
    #[cfg(not(windows))]
    {
        if let Err(error) = sync_autostart_desktop_entry(enabled, exe) {
            crate::log::write("app", format!("autostart: {error}"));
        }
    }
}

#[cfg(windows)]
const AUTOSTART_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
#[cfg(windows)]
const AUTOSTART_VALUE: &str = "CutGut";

#[cfg(windows)]
fn wide_z(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(windows)]
fn set_run_value(exe: &std::path::Path) {
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE,
        REG_OPTION_NON_VOLATILE, REG_SZ,
    };
    use windows_core::PCWSTR;
    let command = autostart_command(exe);
    let key_wide = wide_z(AUTOSTART_KEY);
    let mut handle: HKEY = HKEY::default();
    let result = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(key_wide.as_ptr()),
            None,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut handle,
            None,
        )
    };
    if result != ERROR_SUCCESS {
        crate::log::write(
            "app",
            format!("autostart: cannot open the Run key: {result:?}"),
        );
        return;
    }
    let name_wide = wide_z(AUTOSTART_VALUE);
    let data_wide = wide_z(&command);
    let data_bytes: &[u8] =
        unsafe { std::slice::from_raw_parts(data_wide.as_ptr().cast::<u8>(), data_wide.len() * 2) };
    let result = unsafe {
        RegSetValueExW(
            handle,
            PCWSTR(name_wide.as_ptr()),
            None,
            REG_SZ,
            Some(data_bytes),
        )
    };
    let _ = unsafe { RegCloseKey(handle) };
    if result == ERROR_SUCCESS {
        crate::log::write("app", format!("autostart: {AUTOSTART_VALUE} = {command}"));
    } else {
        crate::log::write(
            "app",
            format!("autostart: writing the Run value failed: {result:?}"),
        );
    }
}

#[cfg(windows)]
fn delete_run_value() {
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegDeleteValueW, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE,
    };
    use windows_core::PCWSTR;
    let key_wide = wide_z(AUTOSTART_KEY);
    let mut handle: HKEY = HKEY::default();
    let result = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(key_wide.as_ptr()),
            None,
            KEY_SET_VALUE,
            &mut handle,
        )
    };
    if result != ERROR_SUCCESS {
        return; // No Run key at all: nothing to delete.
    }
    let name_wide = wide_z(AUTOSTART_VALUE);
    let result = unsafe { RegDeleteValueW(handle, PCWSTR(name_wide.as_ptr())) };
    let _ = unsafe { RegCloseKey(handle) };
    if result == ERROR_SUCCESS {
        crate::log::write("app", format!("autostart: removed {AUTOSTART_VALUE}"));
    }
}

/// Removes leftover `CutGut*.lnk` / `CutGut*.bat` shortcuts from the
/// user's Startup folder (the pre-registry autostart mechanism).
#[cfg(windows)]
fn remove_startup_shortcuts() {
    let Some(appdata) = std::env::var_os("APPDATA").filter(|value| !value.is_empty()) else {
        return;
    };
    let dir =
        std::path::PathBuf::from(appdata).join(r"Microsoft\Windows\Start Menu\Programs\Startup");
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_lowercase();
        if name.starts_with("cutgut") && (name.ends_with(".lnk") || name.ends_with(".bat")) {
            let _ = std::fs::remove_file(entry.path());
            crate::log::write(
                "app",
                format!("autostart: removed legacy {}", entry.path().display()),
            );
        }
    }
}

/// `$XDG_CONFIG_HOME/autostart/cutgut.desktop` (XDG Autostart spec): on
/// while the option is on, gone while it is off. The entry launches with
/// `--autostart`, so a login starts the app hidden in the tray.
#[cfg(not(windows))]
fn sync_autostart_desktop_entry(
    enabled: bool,
    exe: &std::path::Path,
) -> Result<(), std::io::Error> {
    let directory = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|value| !value.is_empty())
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|value| !value.is_empty())
                .map(|home| std::path::PathBuf::from(home).join(".config"))
        })
        .unwrap_or_else(|| std::path::PathBuf::from("."))
        .join("autostart");
    let entry = directory.join("cutgut.desktop");
    if !enabled {
        return match std::fs::remove_file(&entry) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            other => other,
        };
    }
    std::fs::create_dir_all(&directory)?;
    // Desktop-entry Exec values are shell-quoted: double quotes with
    // backslash escapes keep a path with spaces intact.
    let exec = exe
        .to_string_lossy()
        .replace('\\', "\\\\")
        .replace('"', "\\\"");
    let contents = format!(
        "[Desktop Entry]\nType=Application\nName=CutGut\nExec=\"{exec}\" --autostart\nIcon=cutgut\nTerminal=false\n"
    );
    std::fs::write(entry, contents)
}

/// Ink for the painted ribbon: warm dark brown rather than black, so it stays
/// in the same family as the paper.
#[allow(dead_code)] // dormant update-dialog UI; see module docs
const RIBBON_INK: Color32 = Color32::from_rgb(27, 39, 68);

/// Stable, frame-to-frame wobble. Sin sums instead of `rand` on purpose: the
/// download spinner repaints this dialog constantly, and a random edge would
/// make the ribbon shiver.
#[allow(dead_code)] // dormant update-dialog UI; see module docs
fn hand_wobble(seed: u32, step: f32) -> f32 {
    let phase = seed as f32 * 1.618;
    (step * 1.9 + phase).sin() * 0.62
        + (step * 4.3 + phase * 2.1).sin() * 0.27
        + (step * 8.7 + phase * 0.61).sin() * 0.11
}

/// Integer hash in `0..=1`, the basis of the paper noise. Deterministic, so the
/// texture is generated once and never shimmers.
#[allow(dead_code)] // dormant update-dialog UI; see module docs
fn hash01(x: i32, y: i32, seed: u32) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x27d4_eb2d)
        ^ (y as u32).wrapping_mul(0x85eb_ca6b)
        ^ seed.wrapping_mul(0x9e37_79b9);
    h ^= h >> 15;
    h = h.wrapping_mul(0x85eb_ca6b);
    h ^= h >> 13;
    h = h.wrapping_mul(0xc2b2_ae35);
    h ^= h >> 16;
    h as f32 / u32::MAX as f32
}

/// Smooth value noise on a unit grid.
#[allow(dead_code)] // dormant update-dialog UI; see module docs
fn value_noise(x: f32, y: f32, seed: u32) -> f32 {
    let (xi, yi) = (x.floor(), y.floor());
    let (xf, yf) = (x - xi, y - yi);
    let ease = |t: f32| t * t * (3.0 - 2.0 * t);
    let (u, v) = (ease(xf), ease(yf));
    let (xi, yi) = (xi as i32, yi as i32);
    let top = hash01(xi, yi, seed) * (1.0 - u) + hash01(xi + 1, yi, seed) * u;
    let bottom = hash01(xi, yi + 1, seed) * (1.0 - u) + hash01(xi + 1, yi + 1, seed) * u;
    top * (1.0 - v) + bottom * v
}

/// The paper the ribbon is painted on: warm cream, watercolour mottling, pulp
/// fibres and grain. Built once and multiplied by the per-vertex colours, so
/// the same texels can read as bright band or darker tail.
#[allow(dead_code)] // dormant update-dialog UI; see module docs
pub(super) fn ribbon_paper_texture() -> egui::ColorImage {
    const WIDTH: usize = 512;
    const HEIGHT: usize = 96;
    let mut pixels = Vec::with_capacity(WIDTH * HEIGHT);
    for y in 0..HEIGHT {
        let fy = y as f32 / HEIGHT as f32;
        for x in 0..WIDTH {
            let fx = x as f32 / WIDTH as f32;
            // Thin paint dries unevenly: blobs at three scales, then the
            // long fibres of the pulp and a little sand.
            let blotch = value_noise(fx * 7.0, fy * 5.0, 3) * 0.55
                + value_noise(fx * 17.0, fy * 11.0, 7) * 0.30
                + value_noise(fx * 28.0, fy * 18.0, 11) * 0.15;
            let fibre = value_noise(fx * 3.0, fy * 40.0, 19);
            let grain = hash01(x as i32, y as i32, 31) - 0.5;
            let shade =
                (0.82 + blotch * 0.22 + (fibre - 0.5) * 0.13 + grain * 0.09).clamp(0.55, 1.0);
            pixels.push(Color32::from_gray(
                (255.0 * shade).round().clamp(0.0, 255.0) as u8,
            ));
        }
    }
    egui::ColorImage::new([WIDTH, HEIGHT], pixels)
}

/// A rounded rectangle whose outline wanders like it was cut by hand.
#[allow(dead_code)] // dormant update-dialog UI; see module docs
pub(super) fn ribbon_path(rect: Rect, radius: f32, amplitude: f32, seed: u32) -> Vec<egui::Pos2> {
    let radius = radius.min(rect.width() * 0.5).min(rect.height() * 0.5);
    let corners = [
        (
            egui::pos2(rect.left() + radius, rect.top() + radius),
            std::f32::consts::PI,
        ),
        (
            egui::pos2(rect.right() - radius, rect.top() + radius),
            1.5 * std::f32::consts::PI,
        ),
        (
            egui::pos2(rect.right() - radius, rect.bottom() - radius),
            0.0,
        ),
        (
            egui::pos2(rect.left() + radius, rect.bottom() - radius),
            0.5 * std::f32::consts::PI,
        ),
    ];
    const ARC_STEPS: usize = 3;
    let arc_point = |corner: egui::Pos2, start: f32, step: usize| {
        let angle = start + step as f32 / ARC_STEPS as f32 * std::f32::consts::FRAC_PI_2;
        corner + egui::vec2(angle.cos(), angle.sin()) * radius
    };
    // Corner arcs plus straight runs sampled densely enough that the wobble
    // bends the edge instead of turning it into a handful of straight steps.
    let mut path = Vec::new();
    for corner in 0..corners.len() {
        let (center, start) = corners[corner];
        for step in 0..=ARC_STEPS {
            path.push(arc_point(center, start, step));
        }
        let from = *path.last().expect("the arc just pushed a point");
        let (next_center, next_start) = corners[(corner + 1) % corners.len()];
        let to = arc_point(next_center, next_start, 0);
        let steps = ((from.distance(to) / 10.0).ceil() as usize).max(2);
        for step in 1..steps {
            path.push(from + (to - from) * (step as f32 / steps as f32));
        }
    }
    for (index, point) in path.iter_mut().enumerate() {
        let step = index as f32;
        // The amplitude drifts along the edge too, so the cut is uneven
        // instead of evenly noisy.
        let drift = 0.55 + 0.75 * (step * 0.63 + seed as f32).sin().abs();
        *point += egui::vec2(
            hand_wobble(seed, step) * amplitude * drift,
            hand_wobble(seed.wrapping_add(0x9e37_79b9), step * 1.31) * amplitude * drift,
        );
    }
    path
}

/// Fills a convex shape with the paper texture: bright in the middle, pooled
/// darker along the painted edges.
#[allow(dead_code)] // dormant update-dialog UI; see module docs
fn paint_paper_fill(
    painter: &egui::Painter,
    points: &[egui::Pos2],
    paper: &TextureHandle,
    light: Color32,
    edge: Color32,
) {
    if points.len() < 3 {
        return;
    }
    let bounds = Rect::from_points(points);
    let texels = paper.size_vec2();
    let uv = |point: egui::Pos2| {
        egui::pos2(
            (point.x - bounds.left()) / texels.x,
            (point.y - bounds.top()) / texels.y,
        )
    };
    let shade = |point: egui::Pos2| {
        let along = ((point.y - bounds.top()) / bounds.height().max(1.0)).clamp(0.0, 1.0);
        let across = ((point.x - bounds.center().x) / (bounds.width() * 0.5).max(1.0))
            .abs()
            .clamp(0.0, 1.0);
        // Light pools in the middle of the paper and the ends dry darker.
        let lift = (1.0 - (2.0 * along - 1.0).abs()) * (1.0 - across * 0.30);
        icons::lerp_color(edge, light, 0.34 + lift * 0.66)
    };
    let center = points
        .iter()
        .map(|point| point.to_vec2())
        .fold(Vec2::ZERO, |sum, point| sum + point)
        / points.len() as f32;
    let center = center.to_pos2();

    let mut mesh = egui::Mesh::with_texture(paper.id());
    mesh.vertices.push(egui::epaint::Vertex {
        pos: center,
        uv: uv(center),
        color: shade(center),
    });
    for &point in points {
        mesh.vertices.push(egui::epaint::Vertex {
            pos: point,
            uv: uv(point),
            color: shade(point),
        });
    }
    let count = points.len() as u32;
    for index in 0..count {
        mesh.add_triangle(0, 1 + index, 1 + (index + 1) % count);
    }
    painter.add(egui::Shape::mesh(mesh));
}

#[allow(dead_code)] // dormant update-dialog UI; see module docs
fn paint_paper_shape(
    painter: &egui::Painter,
    points: &[egui::Pos2],
    paper: &TextureHandle,
    light: Color32,
    edge: Color32,
    ink: Stroke,
) {
    paint_paper_fill(painter, points, paper, light, edge);
    if ink.width > 0.0 {
        painter.add(egui::Shape::closed_line(points.to_vec(), ink));
    }
}

/// The painted ribbon over the top edge of the update dialog: paper band with
/// folded tails and hand-inked edges. Painted after the modal so it can overlap
/// the frame instead of being clipped by it.
#[allow(dead_code)] // dormant update-dialog UI; see module docs
fn paint_update_ribbon(
    painter: &egui::Painter,
    center: egui::Pos2,
    label: &str,
    paper: &TextureHandle,
) {
    let text = label.to_uppercase();
    let font = FontId::proportional(17.0);
    let galley = painter.layout_no_wrap(text, font, RIBBON_INK);
    let text_size = galley.size();
    let band = Rect::from_center_size(center, egui::vec2((text_size.x + 82.0).max(248.0), 39.0));

    let ink_edge = Stroke::new(2.1_f32, Color32::from_rgba_unmultiplied(24, 35, 60, 240));
    let ink_fold = Stroke::new(1.3_f32, Color32::from_rgba_unmultiplied(33, 48, 80, 205));
    let ink_thin = Stroke::new(1.35_f32, Color32::from_rgba_unmultiplied(44, 62, 96, 185));
    let ink_crease = Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(50, 72, 115, 60));
    let tail = 30.0;

    // The banner floats slightly above the dialog edge.
    painter.add(
        egui::epaint::RectShape::filled(
            band.expand2(egui::vec2(tail * 0.85, 0.0))
                .translate(egui::vec2(0.0, 6.0)),
            CornerRadius::same(6),
            Color32::from_black_alpha(95),
        )
        .with_blur_width(14.0),
    );

    let band_light = Color32::from_rgb(142, 169, 232);
    let band_edge = Color32::from_rgb(87, 115, 186);
    let wash_light = Color32::from_rgb(216, 229, 255);
    let wash_edge = Color32::from_rgb(169, 194, 246);
    let tail_light = Color32::from_rgb(138, 165, 231);
    let tail_edge = Color32::from_rgb(76, 101, 169);
    let fold_light = Color32::from_rgb(89, 113, 179);
    let fold_edge = Color32::from_rgb(56, 75, 125);

    let mirror = |point: egui::Pos2| egui::pos2(2.0 * center.x - point.x, point.y);
    for flip in [false, true] {
        let place = |point: egui::Pos2| if flip { mirror(point) } else { point };

        // The underside of each end, folded behind the tail.
        let fold: Vec<_> = [
            egui::pos2(band.left() - tail * 0.98, band.bottom() - 6.0),
            egui::pos2(band.left() - tail * 1.06, band.bottom() + 5.0),
            egui::pos2(band.left() - tail * 0.22, band.bottom() + 8.0),
            egui::pos2(band.left() - tail * 0.22, band.bottom() - 6.0),
        ]
        .iter()
        .map(|&point| place(point))
        .collect();
        paint_paper_shape(painter, &fold, paper, fold_light, fold_edge, ink_fold);

        // The visible end: a swallow-tail flag. The notch makes the shape
        // concave, so it is filled as two convex halves and outlined as one.
        let outline: Vec<_> = [
            egui::pos2(band.left() + 10.0, band.top() - 0.5),
            egui::pos2(band.left() - tail * 0.30, band.top() - 2.5),
            egui::pos2(band.left() - tail, band.top() + 7.0),
            egui::pos2(band.left() - tail * 0.62, center.y),
            egui::pos2(band.left() - tail, band.bottom() - 4.0),
            egui::pos2(band.left() - tail * 0.30, band.bottom() + 2.0),
            egui::pos2(band.left() + 10.0, band.bottom() + 0.5),
        ]
        .iter()
        .map(|&point| place(point))
        .collect();
        let seam = place(egui::pos2(band.left() + 10.0, center.y));
        let upper = [outline[0], outline[1], outline[2], outline[3], seam];
        let lower = [seam, outline[3], outline[4], outline[5], outline[6]];
        paint_paper_fill(painter, &upper, paper, tail_light, tail_edge);
        paint_paper_fill(painter, &lower, paper, tail_light, tail_edge);
        painter.add(egui::Shape::closed_line(outline, ink_edge));
    }

    // Two layers of paint: the darker rim of the band, then a lighter cream
    // wash inside it, the way the brush left the middle thinner.
    let band_path = ribbon_path(band, 8.0, 1.5, 5);
    paint_paper_shape(painter, &band_path, paper, band_light, band_edge, ink_edge);
    let wash = Rect::from_min_max(
        band.min + egui::vec2(5.0, 4.5),
        band.max - egui::vec2(5.0, 4.5),
    );
    paint_paper_fill(
        painter,
        &ribbon_path(wash, 6.0, 1.3, 9),
        paper,
        wash_light,
        wash_edge,
    );

    // Second, thinner outline inside the band: the hand-inked border.
    let inner = Rect::from_min_max(
        band.min + egui::vec2(11.0, 7.0),
        band.max - egui::vec2(11.0, 7.0),
    );
    painter.add(egui::Shape::closed_line(
        ribbon_path(inner, 5.0, 0.9, 11),
        ink_thin,
    ));

    // Where the band was glued over the tails.
    for x in [band.left() + 2.0, band.right() - 2.0] {
        painter.line_segment(
            [
                egui::pos2(x, band.top() + 6.0),
                egui::pos2(x, band.bottom() - 6.0),
            ],
            ink_crease,
        );
    }

    // Three passes: half-pixel offsets thicken Manrope into a marker weight.
    let origin = band.center() - text_size * 0.5;
    painter.galley(origin, galley.clone(), RIBBON_INK);
    painter.galley(origin + egui::vec2(0.75, 0.0), galley.clone(), RIBBON_INK);
    painter.galley(origin + egui::vec2(0.35, 0.6), galley, RIBBON_INK);
}

/// "0.3.0 (2026-11-22)" — the same shape as `current_label`, so both rows
/// read as one comparison instead of two different formats.
#[allow(dead_code)] // dormant update-dialog UI; see module docs
pub(super) fn version_line(version: &str, date: &str) -> String {
    if date.trim().is_empty() {
        version.to_owned()
    } else {
        format!("{version} ({date})")
    }
}

/// "Don't show again" keeps this one version quiet for automatic checks; asking
/// from Settings always shows what was found.
#[allow(dead_code)] // dormant update-dialog UI; see module docs
pub(super) fn update_is_silenced(manual: bool, skip_version: &str, release_version: &str) -> bool {
    !manual && !skip_version.is_empty() && skip_version == release_version
}

/// How much the installed app grows or shrinks, e.g. "+2.1 MB".
#[allow(dead_code)] // dormant update-dialog UI; see module docs
pub(super) fn size_delta(new: u64, installed: u64) -> String {
    let megabytes = (new as f64 - installed as f64) / 1_000_000.0;
    let sign = if megabytes >= 0.0 { "+" } else { "-" };
    format!("{sign}{:.1} MB", megabytes.abs())
}

/// Draws a white-on-alpha texture in one colour. The GitHub mark ships as a
/// mask so the same asset works on the dark and the light dialog.
#[allow(dead_code)] // dormant update-dialog UI; see module docs
fn paint_tinted_icon(painter: &egui::Painter, rect: Rect, texture: &TextureHandle, tint: Color32) {
    let mut mesh = egui::Mesh::with_texture(texture.id());
    for (pos, uv) in [
        (rect.left_top(), egui::pos2(0.0, 0.0)),
        (rect.right_top(), egui::pos2(1.0, 0.0)),
        (rect.right_bottom(), egui::pos2(1.0, 1.0)),
        (rect.left_bottom(), egui::pos2(0.0, 1.0)),
    ] {
        mesh.vertices.push(egui::epaint::Vertex {
            pos,
            uv,
            color: tint,
        });
    }
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(egui::Shape::mesh(mesh));
}

impl CutGutApp {
    pub(super) fn start_update_check(&mut self, manual: bool) {
        if self.update_rx.is_some() {
            return;
        }
        self.update_manual = manual;
        self.update_status = crate::update::Status::Checking;
        self.update_download_error = None;
        self.update_rx = Some(crate::update::check(
            self.ctx.clone(),
            self.settings.update_channel.includes_prereleases(),
        ));
    }

    pub(super) fn poll_update(&mut self) {
        let Some(result) = self.update_rx.as_ref().map(Receiver::try_recv) else {
            return;
        };
        match result {
            Ok(status) => {
                self.update_rx = None;
                self.update_manual = false;
                self.update_status = status;
            }
            Err(mpsc::TryRecvError::Empty) => {}
            Err(mpsc::TryRecvError::Disconnected) => {
                self.update_rx = None;
                self.update_status =
                    crate::update::Status::Failed("The update check stopped.".to_owned());
            }
        }
    }

    pub(super) fn update_window(&mut self, _ctx: &egui::Context) {
        // Update popup disabled for now; the top bar shows an "Update CutGut" button instead.
        // The download started from Settings keeps running in the background.
        self.update_prompt = None;
        self.update_install_error = None;
        self.poll_update_download();
    }

    /// Moves a finished download forward: both an installer and a portable
    /// build replace this copy and restart it. If that is not possible the
    /// downloaded file is revealed in its folder instead.
    fn poll_update_download(&mut self) {
        let Some(job) = self.update_download.as_ref() else {
            return;
        };
        match job.rx.try_recv() {
            Ok(Ok(path)) => {
                self.update_download = None;
                if crate::update::is_installer(&path) {
                    match crate::update::run_installer(&path) {
                        Ok(()) => std::process::exit(0),
                        Err(error) => self.update_download_error = Some(error),
                    }
                } else if crate::update::is_build(&path) {
                    // A portable build replaces this file and spawns the
                    // new copy with `--wait-for-pid <our pid>`; exiting
                    // releases the single-instance mutex so that waiting
                    // copy takes over and the user lands back in CutGut.
                    match crate::update::install_in_place(&path) {
                        Ok(()) => {
                            crate::update::remove_downloaded(&path);
                            std::process::exit(0);
                        }
                        Err(error) => {
                            crate::update::show_in_folder(&path);
                            self.update_downloaded = Some(path);
                            self.update_download_error = Some(error);
                        }
                    }
                } else {
                    crate::update::show_in_folder(&path);
                    self.update_downloaded = Some(path);
                }
            }
            Ok(Err(error)) => {
                self.update_download = None;
                self.update_download_error = Some(error);
            }
            Err(mpsc::TryRecvError::Empty) => {
                self.ctx
                    .request_repaint_after(std::time::Duration::from_millis(120));
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                self.update_download = None;
                self.update_download_error = Some("The download stopped.".to_owned());
            }
        }
    }

    pub(super) fn poll_history(&mut self) {
        let Some(result) = self.history_rx.as_ref().map(Receiver::try_recv) else {
            return;
        };
        match result {
            Ok(releases) => {
                self.history_rx = None;
                self.history = releases;
                self.history_loaded = true;
            }
            Err(mpsc::TryRecvError::Empty) => {}
            Err(mpsc::TryRecvError::Disconnected) => {
                self.history_rx = None;
                self.history_loaded = true;
            }
        }
    }

    /// Drains recorder events: finished clips join the gallery at once, and
    /// warnings/errors surface as toasts. Also honors a pending restart once
    /// the previous recorder process has fully exited.
    pub(super) fn poll_recorder(&mut self) {
        let ctx = self.ctx.clone();
        let events = self.recorder.poll(&ctx);
        for event in events {
            match event {
                RecorderEvent::Ready { encoder } => {
                    self.show_toast_kind(
                        ToastKind::Success,
                        format!("{} ({encoder})", t(self.lang, "recorder_ready")),
                    );
                }
                RecorderEvent::ClipReady { .. } => {
                    self.gallery.reload();
                    // A fresh clip also moves the storage-limit needle:
                    // retake the folder snapshot (and, in auto-delete
                    // mode, trim) on the next storage poll.
                    self.gallery.invalidate_storage_snapshot();
                    self.show_toast_kind(
                        ToastKind::Success,
                        t(self.lang, "recorder_clip_saved").to_string(),
                    );
                }
                RecorderEvent::Hotkey { trigger } => {
                    self.recorder_bound_hotkey = Some(trigger);
                }
                RecorderEvent::Warning(message) => {
                    self.show_toast(message);
                }
                RecorderEvent::Error(message) => {
                    self.show_toast_kind(ToastKind::Error, message);
                }
                RecorderEvent::Buffering { .. } | RecorderEvent::Exited => {}
            }
        }
        if self.recorder_restart_pending
            && self.settings.recorder.enabled
            && matches!(self.recorder.state(), RecorderState::Disabled)
        {
            self.recorder_restart_pending = false;
            if let Err(error) = self.recorder.start(&self.settings, &ctx) {
                self.show_toast_kind(ToastKind::Error, error);
            }
        }
    }

    /// Pushes the storage-limit settings into the gallery, lets it poll the
    /// clips folder, and surfaces the one-shot notification raised when the
    /// limit is crossed.
    pub(super) fn poll_clip_storage_limit(&mut self, ctx: &egui::Context) {
        let (limit_gb, action, enabled, clips_dir) = (
            self.settings.recorder.clip_storage_limit_gb,
            self.settings.recorder.clip_storage_limit_action,
            self.settings.recorder.clip_storage_limit_active(),
            self.settings.recorder.clips_dir.clone(),
        );
        self.gallery
            .set_clip_storage_limit(limit_gb, action, enabled, &clips_dir);
        let protected = self.video.as_ref().map(|video| PathBuf::from(&video.path));
        self.gallery
            .poll_storage_limit(ctx, self.lang, protected.as_deref());
        if let Some((used, limit_gb)) = self.gallery.take_storage_alert_notification() {
            let gb = |bytes: u64| format!("{:.2} GB", bytes as f64 / 1_000_000_000.0);
            let title = t(self.lang, "storage_limit_title").to_owned();
            let body = t(self.lang, "storage_limit_tray_body")
                .replace("{used}", &gb(used))
                .replace("{limit}", &limit_gb.to_string());
            match &mut self.tray {
                Some(tray) => tray.notify(&title, &body),
                // No tray icon: the in-window alert is already on its way.
                None => crate::log::write(
                    "app",
                    format!("storage limit exceeded ({body}); no tray icon to notify"),
                ),
            }
        }
    }

    fn tray_labels(&self) -> [String; 4] {
        [
            t(self.lang, "tray_open").to_string(),
            t(self.lang, "tray_save_clip").to_string(),
            if self.settings.recorder.enabled {
                t(self.lang, "tray_disable").to_string()
            } else {
                t(self.lang, "tray_enable").to_string()
            },
            t(self.lang, "tray_exit").to_string(),
        ]
    }

    /// Keeps the tray icon in sync with the recorder state. The icon itself
    /// lives for as long as the app does, so the window can always be hidden
    /// into it and reopened from it.
    pub(super) fn sync_tray(&mut self) {
        // Windows: the notification-area icon lives while the recorder runs,
        // and also while the main window is hidden to the tray (even if
        // clips were then turned off from the tray menu, so the user can
        // re-enable or exit). Linux keeps the icon for the whole session.
        #[cfg(windows)]
        if !(self.recorder.is_active() || self.window_hidden_to_tray) {
            if let Some(mut tray) = self.tray.take() {
                tray.hide();
            }
            return;
        }
        if self.tray.is_none() && !self.tray_failed {
            match TrayIcon::new(self.tray_tx.clone(), self.ctx.clone()) {
                Ok(mut tray) => {
                    let labels = self.tray_labels();
                    tray.set_labels(labels.clone());
                    tray.show("CutGut");
                    self.tray_menu_labels = Some(labels);
                    self.tray = Some(tray);
                }
                Err(error) => {
                    crate::log::write("app", format!("tray icon creation failed: {error}"));
                    self.tray_failed = true;
                    // A window hidden for the tray has nothing to come back
                    // to without an icon; show it instead of leaving the app
                    // running unseen.
                    if self.window_hidden_to_tray {
                        self.show_from_tray();
                    }
                }
            }
        }
        if self.tray.is_some() {
            let labels = self.tray_labels();
            if self.tray_menu_labels.as_ref() != Some(&labels) {
                if let Some(tray) = &self.tray {
                    tray.set_labels(labels.clone());
                }
                self.tray_menu_labels = Some(labels);
            }
            let buffered = match self.recorder.state() {
                RecorderState::Running { buffered_s, .. } => *buffered_s,
                _ => 0,
            };
            let tip = if !self.recorder.is_active() {
                if self.lang == Lang::Pl {
                    "CutGut — klipy wyłączone (kliknij, aby otworzyć)".to_string()
                } else {
                    "CutGut — clips off (click to open)".to_string()
                }
            } else if self.lang == Lang::Pl {
                if buffered > 0 {
                    format!("CutGut — nagrywanie aktywne · bufor {buffered} s")
                } else {
                    "CutGut — nagrywanie aktywne".to_string()
                }
            } else if buffered > 0 {
                format!("CutGut — recording active · buffer {buffered} s")
            } else {
                "CutGut — recording active".to_string()
            };
            if let Some(tray) = &mut self.tray {
                tray.set_tip(&tip);
            }
            // No periodic repaint while hidden: tray window-proc messages and
            // recorder events already wake egui when something changes.
        }
    }

    pub(super) fn poll_tray_events(&mut self) {
        while let Ok(event) = self.tray_rx.try_recv() {
            crate::log::write("app", format!("tray event: {event:?}"));
            match event {
                TrayEvent::Open => self.show_from_tray(),
                TrayEvent::SaveClip => self.recorder.clip_now(),
                TrayEvent::ToggleRecorder => {
                    self.set_recorder_enabled(!self.settings.recorder.enabled)
                }
                TrayEvent::ExitApp => {
                    // Real quit: keep the persisted clips preference, stop
                    // the recorder process, and let the close go through.
                    self.exit_requested = true;
                    self.settings.save();
                    self.settings_dirty = false;
                    self.settings_changed_at = None;
                    self.recorder.stop(&self.ctx);
                    self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    // The close lands next frame; while the window is hidden
                    // no frame runs on its own, so paint-wake it a few times
                    // until the frame that honors the close has run.
                    std::thread::spawn(|| {
                        for _ in 0..4 {
                            std::thread::sleep(Duration::from_millis(120));
                            crate::tray::wake_main_window();
                        }
                    });
                }
            }
        }
    }

    /// The session is ending (shutdown, logout): quit for real, recorder
    /// included, instead of answering the compositor with hide-to-tray — a
    /// window left behind is what the desktop then offers to force.
    pub(super) fn poll_shutdown(&mut self, ctx: &egui::Context) {
        if !crate::shutdown::requested() || self.exit_requested {
            return;
        }
        crate::log::write("app", "session is ending: quitting with the system");
        self.exit_requested = true;
        self.settings.save();
        self.settings_dirty = false;
        self.settings_changed_at = None;
        self.recorder.stop(ctx);
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    /// A second launch asked this instance to come forward (see
    /// `instance_guard`): the same thing the tray's Open does. Windows
    /// gets the same request through the single-instance listener, which
    /// feeds the tray channel instead.
    #[cfg(not(windows))]
    pub(super) fn poll_instance_request(&mut self) {
        if crate::instance_guard::take_show_request() {
            self.show_from_tray();
        }
    }

    /// Closing the window hides it to the tray instead of quitting, so the
    /// app (and clip recording) keeps running in the background. The tray
    /// menu reopens it, toggles clips and exits for real.
    pub(super) fn handle_close_request(&mut self, ctx: &egui::Context) {
        if !ctx.input(|input| input.viewport().close_requested()) {
            return;
        }
        if self.exit_requested {
            self.recorder.stop(ctx);
            return;
        }
        // Windows only hides while clips are enabled: the icon exists for
        // the recorder run, so a close with clips off is a real quit.
        #[cfg(windows)]
        let can_hide = self.settings.recorder.enabled && self.tray.is_some();
        #[cfg(not(windows))]
        let can_hide = self.tray.is_some();
        if can_hide {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            // Already hidden: a close that queued while the window was
            // minimized must not undo the tray's Open on the same frame.
            if !self.window_hidden_to_tray {
                self.hide_to_tray(ctx);
            }
        }
    }

    /// Hides the window into the tray, the same way closing it does: the
    /// app and the recorder keep running, the tray menu brings it back.
    pub(super) fn hide_to_tray(&mut self, ctx: &egui::Context) {
        if self.tray.is_none() {
            return;
        }
        // Nothing may keep playing while hidden: stop the editor
        // clip and the gallery preview (positions are kept).
        self.pause_playback();
        self.gallery.stop_preview();
        #[cfg(not(windows))]
        if crate::kwin::wayland_session() {
            match crate::kwin::hide() {
                crate::kwin::Outcome::Applied => self.tray_hide = TrayHide::compositor(),
                crate::kwin::Outcome::Unavailable => {
                    // Minimizing would take the window off screen with no way
                    // back from the tray, so it stays where it is.
                    crate::log::write(
                        "app",
                        "hide to tray unavailable: this Wayland session has no KWin scripting",
                    );
                    self.window_hidden_to_tray = false;
                    self.show_toast(t(self.lang, "hide_to_tray_unsupported").to_string());
                    return;
                }
            }
        } else {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            self.tray_hide = TrayHide::Unmapped;
        }
        // Windows has no compositor to ask: the tray icon is the way back
        // in, so unmapping the window is all it takes.
        #[cfg(windows)]
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        self.window_hidden_to_tray = true;
        crate::log::write("app", "window hidden to tray (clips keep recording)");
        ctx.request_repaint_after(Duration::from_millis(50));
    }

    /// Brings the window back from the tray (or from a plain minimize: the
    /// tray's Open always raises it, whatever put it away).
    pub(super) fn show_from_tray(&mut self) {
        self.window_hidden_to_tray = false;
        #[cfg(not(windows))]
        {
            self.tray_hide = TrayHide::Shown;
        }
        self.ctx
            .send_viewport_cmd(egui::ViewportCommand::Visible(true));
        self.ctx
            .send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        self.ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        #[cfg(not(windows))]
        if crate::kwin::wayland_session() {
            crate::kwin::show();
        }
        crate::log::write("app", "window shown from tray");
    }

    /// Keeps a hidden window hidden: re-asserts the X11 unmap eframe undoes,
    /// repeats the compositor request until the window is mapped, and notices
    /// when the user brings a hidden window back by another route.
    #[cfg(not(windows))]
    pub(super) fn poll_tray_hide(&mut self, ctx: &egui::Context) {
        if !self.window_hidden_to_tray || self.tray.is_none() {
            return;
        }
        match self.tray_hide {
            TrayHide::Shown => self.hide_to_tray(ctx),
            TrayHide::Unmapped => {
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
                if ctx.input(|input| input.time) < 1.0 {
                    ctx.request_repaint_after(Duration::from_millis(50));
                }
            }
            TrayHide::Compositor { retries, next_at } => {
                if retries == 0 {
                    if ctx.input(|input| input.viewport().focused == Some(true)) {
                        self.show_from_tray();
                    }
                    return;
                }
                let now = Instant::now();
                if now < next_at {
                    ctx.request_repaint_after(next_at - now);
                    return;
                }
                self.tray_hide = match crate::kwin::hide() {
                    crate::kwin::Outcome::Applied => TrayHide::Compositor {
                        retries: retries - 1,
                        next_at: now + Duration::from_millis(250),
                    },
                    crate::kwin::Outcome::Unavailable => TrayHide::Compositor {
                        retries: 0,
                        next_at,
                    },
                };
            }
        }
    }

    /// eframe force-shows the window after the first painted frame
    /// (`post_rendering`), whatever the builder asked for, so a tray-hidden
    /// window (close-to-tray, `--autostart`) re-asserts its invisibility
    /// every frame until it is opened from the tray. During the first second
    /// of uptime also keep frames coming: the event loop would otherwise go
    /// to sleep right after the forced show, before a later frame could hide
    /// the window.
    #[cfg(windows)]
    pub(super) fn poll_tray_hide(&mut self, ctx: &egui::Context) {
        if self.window_hidden_to_tray {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            if ctx.input(|input| input.time) < 1.0 {
                ctx.request_repaint_after(Duration::from_millis(50));
            }
        }
    }

    /// Pausing on minimize (Settings → Playback, on by default): the
    /// transition into the minimized state pauses the editor clip and
    /// the gallery preview in place, so playback resumes from the same
    /// spot after the window is restored instead of a clip (and its
    /// audio) running unseen in the background.
    pub(super) fn handle_minimize_pause(&mut self, ctx: &egui::Context) {
        let minimized = ctx.input(|input| input.viewport().minimized.unwrap_or(false));
        let was_minimized = std::mem::replace(&mut self.window_minimized, minimized);
        if !was_minimized && minimized && self.settings.pause_on_minimize {
            self.pause_playback();
            self.gallery.stop_preview();
            crate::log::write("app", "playback paused (window minimized)");
        }
    }

    /// Makes sure the clips folder is one of the gallery folders, so clips
    /// show up grouped by game without extra setup.
    pub(super) fn ensure_clips_dir_in_gallery(&mut self, save: bool) {
        let dir = self.settings.recorder.clips_dir.clone();
        if dir.trim().is_empty() {
            return;
        }
        let known = self
            .settings
            .gallery_dirs
            .iter()
            .any(|existing| Path::new(existing) == Path::new(&dir));
        if !known {
            self.settings.gallery_dirs.push(dir);
            self.gallery.set_dirs(self.settings.gallery_dirs.clone());
            if save {
                self.queue_settings_save();
            }
        }
    }

    /// Master clips switch (Settings → Clips). Enabling spawns the recorder
    /// process with the persisted snapshot; disabling gracefully shuts it
    /// down and reaps it — no capture, audio session or pipe survives.
    pub(super) fn set_recorder_enabled(&mut self, enabled: bool) {
        self.settings.recorder.enabled = enabled;
        self.queue_settings_save();
        let ctx = self.ctx.clone();
        if enabled {
            self.recorder_restart_pending = false;
            self.ensure_clips_dir_in_gallery(true);
            match self.recorder.start(&self.settings, &ctx) {
                Ok(()) => self.show_toast(t(self.lang, "recorder_starting").to_string()),
                Err(error) => self.show_toast_kind(ToastKind::Error, error),
            }
        } else {
            self.recorder_restart_pending = false;
            self.recorder.stop(&ctx);
            self.show_toast(t(self.lang, "recorder_off").to_string());
        }
    }

    /// Restarts the recorder with the current settings snapshot (used when a
    /// setting the running process cannot change live is edited). The new
    /// process starts only after the old one has exited, via
    /// `poll_recorder`.
    pub(super) fn restart_recorder(&mut self) {
        if !self.settings.recorder.enabled {
            return;
        }
        let ctx = self.ctx.clone();
        if self.recorder.is_active() || matches!(self.recorder.state(), RecorderState::Stopping) {
            self.recorder_restart_pending = true;
            self.recorder.stop(&ctx);
            self.show_toast(t(self.lang, "recorder_restarting").to_string());
        } else if let Err(error) = self.recorder.start(&self.settings, &ctx) {
            self.show_toast_kind(ToastKind::Error, error);
        } else {
            self.show_toast(t(self.lang, "recorder_restarting").to_string());
        }
    }

    pub(super) fn handle_dropped_files(&mut self, ctx: &egui::Context) {
        let dropped = ctx.input(|input| input.raw.dropped_files.clone());
        let paths: Vec<_> = dropped.into_iter().filter_map(|file| file.path).collect();
        if paths.is_empty() {
            return;
        }
        if self.show_settings {
            return;
        }
        if self.show_gallery {
            self.gallery.import(paths, self.lang);
        } else {
            self.load_video(&paths[0].to_string_lossy());
            if paths.len() > 1 {
                self.gallery.import(paths[1..].to_vec(), self.lang);
            }
        }
    }
}
