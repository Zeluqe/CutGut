use eframe::egui::{
    self, pos2, vec2, Color32, CornerRadius, FontFamily, FontId, Frame, Rect, RichText, Stroke,
    TextStyle, Ui, Visuals,
};
use std::{
    hash::{Hash, Hasher},
    io,
    path::{Path, PathBuf},
    time::Instant,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Accent {
    #[default]
    Blue,
    Orange,
    Green,
    Purple,
    Red,
    Neutral,
    Custom(u16),
}

impl Accent {
    pub const ALL: [Self; 6] = [
        Self::Blue,
        Self::Orange,
        Self::Green,
        Self::Purple,
        Self::Red,
        Self::Neutral,
    ];

    pub fn code(self) -> &'static str {
        match self {
            Self::Blue => "accent_blue",
            Self::Orange => "accent_orange",
            Self::Green => "accent_green",
            Self::Purple => "accent_purple",
            Self::Red => "accent_red",
            Self::Neutral => "accent_neutral",
            Self::Custom(_) => "accent_custom",
        }
    }

    pub fn from_code(code: &str) -> Self {
        if let Some(hue) = code.strip_prefix("accent_custom:") {
            return hue
                .parse::<u16>()
                .ok()
                .filter(|&hue| hue < 360)
                .map_or(Self::default(), Self::Custom);
        }
        Self::ALL
            .into_iter()
            .find(|accent| accent.code() == code)
            .unwrap_or_default()
    }

    pub fn swatch(self) -> Color32 {
        if self == Self::Neutral {
            Color32::from_rgb(214, 218, 225)
        } else {
            self.colors().0
        }
    }

    /// Filled control, foreground on dark surfaces, foreground on light surfaces.
    fn colors(self) -> (Color32, Color32, Color32) {
        let rgb = Color32::from_rgb;
        match self {
            Self::Blue => (rgb(55, 92, 189), rgb(140, 172, 255), rgb(50, 86, 173)),
            Self::Orange => (rgb(145, 78, 44), rgb(221, 161, 119), rgb(133, 68, 38)),
            Self::Green => (rgb(48, 106, 85), rgb(133, 193, 166), rgb(39, 97, 77)),
            Self::Purple => (rgb(102, 76, 150), rgb(180, 155, 228), rgb(93, 67, 135)),
            Self::Red => (rgb(151, 65, 78), rgb(224, 144, 154), rgb(141, 58, 71)),
            Self::Neutral => (rgb(88, 95, 106), rgb(209, 214, 224), rgb(75, 82, 95)),
            Self::Custom(hue) => {
                let h = f32::from(hue) / 360.0;
                let color = |s, v| egui::ecolor::HsvaGamma { h, s, v, a: 1.0 }.into();
                (color(0.57, 0.56), color(0.36, 0.96), color(0.63, 0.46))
            }
        }
    }

    fn current(ctx: &egui::Context) -> Self {
        ctx.data(|data| data.get_temp::<Self>(egui::Id::new("preference_accent")))
            .unwrap_or_default()
    }
}

pub struct Reveal {
    previous: egui::TextureHandle,
    origin: egui::Pos2,
    started: Instant,
}

impl Reveal {
    pub fn new(
        ctx: &egui::Context,
        previous: std::sync::Arc<egui::ColorImage>,
        origin: egui::Pos2,
    ) -> Self {
        Self {
            previous: ctx.load_texture("previous_theme", previous, egui::TextureOptions::LINEAR),
            origin,
            started: Instant::now(),
        }
    }

    pub fn paint(&self, ctx: &egui::Context) -> bool {
        let progress = self.started.elapsed().as_secs_f32() / 0.32;
        if progress >= 1.0 {
            return false;
        }
        self.paint_frame(ctx, progress);
        ctx.request_repaint();
        true
    }

    fn paint_frame(&self, ctx: &egui::Context, progress: f32) {
        let rect = ctx.viewport_rect();
        let origin = rect.clamp(self.origin);
        let reach = [
            rect.left_top(),
            rect.right_top(),
            rect.left_bottom(),
            rect.right_bottom(),
        ]
        .into_iter()
        .map(|corner| corner.distance(origin))
        .fold(0.0, f32::max);
        let feather = (reach * 0.16).clamp(60.0, 220.0);
        let eased = progress * (2.0 - progress);
        let radius = egui::lerp(-feather..=(reach + feather), eased);
        let cols = (rect.width() / 26.0).ceil().clamp(1.0, 128.0) as u32;
        let rows = (rect.height() / 26.0).ceil().clamp(1.0, 128.0) as u32;
        let mut mesh = egui::Mesh::with_texture(self.previous.id());
        for y in 0..=rows {
            for x in 0..=cols {
                let uv = pos2(x as f32 / cols as f32, y as f32 / rows as f32);
                let pos = rect.min + vec2(uv.x * rect.width(), uv.y * rect.height());
                let fade =
                    ((pos.distance(origin) - radius + feather) / (2.0 * feather)).clamp(0.0, 1.0);
                let alpha = fade * fade * (3.0 - 2.0 * fade);
                mesh.vertices.push(egui::epaint::Vertex {
                    pos,
                    uv,
                    color: Color32::WHITE.gamma_multiply(alpha),
                });
                if x > 0 && y > 0 {
                    let bottom_right = y * (cols + 1) + x;
                    let top_right = bottom_right - cols - 1;
                    mesh.add_triangle(top_right - 1, top_right, bottom_right);
                    mesh.add_triangle(top_right - 1, bottom_right, bottom_right - 1);
                }
            }
        }
        ctx.layer_painter(egui::LayerId::new(
            egui::Order::Debug,
            egui::Id::new("theme_reveal"),
        ))
        .add(egui::Shape::mesh(mesh));
    }
}

#[derive(Clone, Copy)]
pub struct Palette {
    pub dark: bool,
    pub glass: bool,
    pub canvas: Color32,
    pub panel: Color32,
    pub raised: Color32,
    pub well: Color32,
    pub line: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub accent: Color32,
    pub accent_tint: Color32,
    pub control_accent: Color32,
    pub good: Color32,
    pub danger: Color32,
}

impl Palette {
    pub fn get(ui: &Ui) -> Self {
        Self::with_glass(
            ui.visuals().dark_mode,
            !ui.visuals().window_fill.is_opaque(),
            Accent::current(ui.ctx()),
        )
    }

    pub fn for_context(ctx: &egui::Context, dark: bool) -> Self {
        let glass = ctx.data(|data| data.get_temp::<bool>(egui::Id::new("glass_surfaces")));
        Self::with_glass(dark, glass.unwrap_or_default(), Accent::current(ctx))
    }

    fn with_glass(dark: bool, glass: bool, accent: Accent) -> Self {
        let mut palette = Self::new(dark);
        let (control, dark_foreground, light_foreground) = accent.colors();
        palette.control_accent = control;
        palette.accent = if dark {
            dark_foreground
        } else {
            light_foreground
        };
        if accent != Accent::Blue {
            palette.accent_tint =
                crate::icons::lerp_color(palette.panel, control, if dark { 0.27 } else { 0.12 });
        }
        if glass {
            palette.glass = true;
            palette.canvas = palette.canvas.gamma_multiply(0.27);
            palette.panel = palette.panel.gamma_multiply(0.43);
            palette.raised = palette.raised.gamma_multiply(0.50);
            palette.well = palette.well.gamma_multiply(0.39);
            palette.accent_tint = palette.accent_tint.gamma_multiply(0.65);
            palette.line = Color32::from_white_alpha(if dark { 54 } else { 136 });
        }
        palette
    }

    fn new(dark: bool) -> Self {
        let rgb = Color32::from_rgb;
        if dark {
            Self {
                dark,
                glass: false,
                canvas: rgb(17, 17, 19),
                panel: rgb(20, 20, 22),
                raised: rgb(40, 40, 45),
                well: rgb(25, 25, 28),
                line: rgb(57, 57, 63),
                text: rgb(244, 244, 246),
                muted: rgb(164, 167, 176),
                accent: rgb(140, 172, 255),
                accent_tint: rgb(36, 48, 77),
                control_accent: rgb(55, 92, 189),
                good: rgb(130, 208, 173),
                danger: rgb(255, 149, 145),
            }
        } else {
            Self {
                dark,
                glass: false,
                canvas: rgb(239, 240, 243),
                panel: rgb(251, 251, 252),
                raised: rgb(233, 235, 239),
                well: rgb(245, 246, 248),
                line: rgb(211, 214, 220),
                text: rgb(33, 35, 38),
                muted: rgb(89, 92, 97),
                accent: rgb(50, 86, 173),
                accent_tint: rgb(226, 235, 254),
                control_accent: rgb(55, 92, 189),
                good: rgb(36, 108, 78),
                danger: rgb(159, 49, 46),
            }
        }
    }
}

pub fn load_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::empty();
    fonts.font_data.insert(
        "Geist".into(),
        egui::FontData::from_static(include_bytes!("../assets/Geist.ttf")).into(),
    );
    for family in [FontFamily::Proportional, FontFamily::Monospace] {
        fonts.families.insert(family, vec!["Geist".into()]);
    }
    fonts.font_data.insert(
        "Geist Mono".into(),
        egui::FontData::from_static(include_bytes!("../assets/GeistMono.ttf")).into(),
    );
    fonts.families.insert(
        FontFamily::Name("Geist Mono".into()),
        vec!["Geist Mono".into(), "Geist".into()],
    );
    ctx.set_fonts(fonts);
}

pub fn configure(ctx: &egui::Context, dark: bool, glass: bool, accent: Accent) {
    ctx.data_mut(|data| {
        data.insert_temp(egui::Id::new("glass_surfaces"), glass);
        data.insert_temp(egui::Id::new("preference_accent"), accent);
    });
    let theme = if dark {
        egui::Theme::Dark
    } else {
        egui::Theme::Light
    };
    ctx.set_theme(theme);
    let title_theme = if dark {
        egui::SystemTheme::Dark
    } else {
        egui::SystemTheme::Light
    };
    ctx.send_viewport_cmd(egui::ViewportCommand::SetTheme(title_theme));
    let mut style = (*ctx.style_of(theme)).clone();
    configure_visuals(&mut style, Palette::with_glass(dark, glass, accent), 6);
    style.animation_time = 0.16;
    style.spacing.item_spacing = vec2(5.0, 4.0);
    style.spacing.button_padding = vec2(5.0, 4.0);
    style.spacing.interact_size.y = 28.0;
    style.spacing.window_margin = egui::Margin::same(5);
    style
        .text_styles
        .insert(TextStyle::Body, FontId::proportional(13.5));
    style
        .text_styles
        .insert(TextStyle::Button, FontId::proportional(13.0));
    style
        .text_styles
        .insert(TextStyle::Heading, FontId::proportional(21.0));
    ctx.set_style_of(theme, style);
}

pub fn settings_style(style: &egui::Style, accent: Accent) -> egui::Style {
    let mut style = style.clone();
    let palette = Palette::with_glass(style.visuals.dark_mode, false, accent);
    configure_visuals(&mut style, palette, 4);
    style.visuals.menu_corner_radius = CornerRadius::same(8);
    style.spacing.interact_size.y = 24.0;
    // The settings page is drawn on glass: no control wears a border and every
    // control surface is a translucent wash over whatever sits behind it.
    let wash = |alpha: u8| {
        if palette.dark {
            Color32::from_white_alpha(alpha)
        } else {
            Color32::from_black_alpha(alpha)
        }
    };
    let widgets = &mut style.visuals.widgets;
    for widget in [
        &mut widgets.inactive,
        &mut widgets.hovered,
        &mut widgets.active,
        &mut widgets.open,
    ] {
        widget.bg_stroke = Stroke::NONE;
    }
    widgets.inactive.bg_fill = wash(14);
    widgets.inactive.weak_bg_fill = wash(14);
    widgets.hovered.bg_fill = wash(30);
    widgets.hovered.weak_bg_fill = wash(30);
    widgets.active.bg_fill = wash(36);
    widgets.active.weak_bg_fill = palette.accent.gamma_multiply(0.22);
    widgets.open.bg_fill = wash(36);
    widgets.open.weak_bg_fill = palette.accent.gamma_multiply(0.22);
    style.visuals.text_edit_bg_color = Some(wash(12));
    style
}

fn configure_visuals(style: &mut egui::Style, palette: Palette, control_radius: u8) {
    let dark = palette.dark;

    let mut visuals = if dark {
        Visuals::dark()
    } else {
        Visuals::light()
    };
    visuals.panel_fill = palette.canvas;
    visuals.window_fill = palette.panel;
    visuals.extreme_bg_color = palette.well;
    visuals.text_edit_bg_color = Some(palette.well);
    visuals.faint_bg_color = palette.raised;
    visuals.override_text_color = Some(palette.text);
    visuals.weak_text_color = Some(palette.muted);
    visuals.hyperlink_color = palette.accent;
    visuals.warn_fg_color = palette.accent;
    visuals.error_fg_color = palette.danger;
    visuals.selection.bg_fill = Color32::from_rgba_unmultiplied(
        palette.control_accent.r(),
        palette.control_accent.g(),
        palette.control_accent.b(),
        140,
    );
    // Selected text keeps a readable colour; width 0 removes the 1 px focus
    // outline TextEdit would otherwise draw from this stroke.
    visuals.selection.stroke = Stroke::new(0.0_f32, palette.text);
    visuals.window_corner_radius = CornerRadius::same(8);
    visuals.menu_corner_radius = CornerRadius::same(8);
    visuals.window_stroke = Stroke::NONE;
    visuals.window_shadow = shadow(palette);
    visuals.popup_shadow = shadow(palette);
    if palette.glass {
        // A deeper tint keeps text legible when a menu overlaps other controls.
        visuals.window_fill = Palette::new(dark).panel.gamma_multiply(0.86);
    }
    if dark {
        // Tooltips and popup menus share the preview capsule's dark
        // glass fill, borderless like the capsule and the cards.
        visuals.window_fill = Color32::from_rgba_unmultiplied(18, 20, 26, 175);
    }

    for widget in [
        &mut visuals.widgets.noninteractive,
        &mut visuals.widgets.inactive,
        &mut visuals.widgets.hovered,
        &mut visuals.widgets.active,
        &mut visuals.widgets.open,
    ] {
        widget.bg_fill = palette.raised;
        widget.weak_bg_fill = palette.raised;
        widget.bg_stroke = Stroke::new(1.0_f32, palette.line);
        widget.fg_stroke.color = palette.text;
        widget.corner_radius = CornerRadius::same(control_radius);
        widget.expansion = 0.0;
    }
    visuals.widgets.hovered.bg_stroke.color = palette.muted;
    visuals.widgets.active.bg_stroke.color = palette.accent;
    visuals.widgets.open.bg_stroke.color = palette.accent;
    visuals.widgets.active.weak_bg_fill = palette.accent_tint;
    visuals.widgets.open.weak_bg_fill = palette.accent_tint;
    style.visuals = visuals;
}

pub fn surface(ui: &Ui) -> Frame {
    let palette = Palette::get(ui);
    Frame::new()
        .fill(palette.well)
        .stroke(Stroke::new(1.0_f32, palette.line))
        .corner_radius(6)
        .inner_margin(5)
}

/// The window fill with full alpha.
///
/// Glass themes scale the fill with `gamma_multiply`, which also scales alpha, so
/// the blurred wallpaper would show through a panel that must stay solid.
pub fn opaque_window_fill(style: &egui::Style) -> Color32 {
    let fill = style.visuals.window_fill;
    Color32::from_rgb(fill.r(), fill.g(), fill.b())
}

pub fn dialog(style: &egui::Style) -> Frame {
    Frame::window(style).inner_margin(5).corner_radius(8)
}

/// The one sheet used by every modal: body, header, recessed fields and flat
/// controls. Dark values are the product palette; light values are derived
/// from the active theme so the light appearance keeps its contrast.
pub mod modal {
    use super::Palette;
    use eframe::egui::Color32;

    pub const RADIUS: u8 = 7;
    pub const HEADER_HEIGHT: f32 = 40.0;
    pub const FOOTER_HEIGHT: f32 = 40.0;
    pub const PAD: i8 = 14;

    fn rgb(r: u8, g: u8, b: u8) -> Color32 {
        Color32::from_rgb(r, g, b)
    }

    fn rgba(r: u8, g: u8, b: u8, a: u8) -> Color32 {
        Color32::from_rgba_unmultiplied(r, g, b, a)
    }

    pub fn body(palette: Palette) -> Color32 {
        if palette.dark {
            rgba(30, 30, 36, 216)
        } else {
            rgba(251, 251, 252, 236)
        }
    }

    pub fn header(palette: Palette) -> Color32 {
        if palette.dark {
            rgba(44, 44, 52, 222)
        } else {
            rgba(233, 235, 239, 240)
        }
    }

    pub fn field(palette: Palette) -> Color32 {
        if palette.dark {
            rgb(16, 16, 20)
        } else {
            rgb(245, 246, 248)
        }
    }

    pub fn field_hover(palette: Palette) -> Color32 {
        if palette.dark {
            rgb(22, 22, 28)
        } else {
            rgb(238, 240, 244)
        }
    }

    pub fn control(palette: Palette) -> Color32 {
        if palette.dark {
            rgb(52, 52, 62)
        } else {
            rgb(225, 227, 232)
        }
    }

    pub fn control_hover(palette: Palette) -> Color32 {
        if palette.dark {
            rgb(68, 68, 80)
        } else {
            rgb(213, 216, 222)
        }
    }

    pub fn section(palette: Palette) -> Color32 {
        if palette.dark {
            rgb(190, 194, 204)
        } else {
            palette.muted
        }
    }
}

/// Shared glass for menus and popups: dark enough that their labels stay
/// crisp over a bright wallpaper, yet translucent enough to read as a pane.
pub fn glass_menu(palette: Palette) -> Color32 {
    if palette.dark {
        // Deeper than the old wash: menus sit over a busy gallery, so the
        // pane needs enough body to keep light labels crisp without turning
        // into an opaque slab.
        Color32::from_rgba_unmultiplied(12, 12, 16, 232)
    } else {
        Color32::from_rgba_unmultiplied(248, 248, 251, 238)
    }
}

/// The painted glass surface: translucent fill, a light falloff from the top,
/// an accent sheen, a darker foot and a one-pixel rim that follows only the top
/// corners. There is deliberately no full outline.
pub fn glass_menu_surface(rect: Rect, radius: u8, palette: Palette) -> egui::Shape {
    glass_menu_surface_with_fill(rect, radius, palette, glass_menu(palette))
}

/// Same layers as [`glass_menu_surface`], over a caller-supplied base fill.
/// Used by sheets that need a deeper tint than an ordinary menu.
pub fn glass_menu_surface_with_fill(
    rect: Rect,
    radius: u8,
    palette: Palette,
    fill: Color32,
) -> egui::Shape {
    let mut shapes = Vec::with_capacity(6);
    shapes.push(egui::Shape::rect_filled(
        rect,
        CornerRadius::same(radius),
        fill,
    ));
    let light = Color32::from_white_alpha(if palette.dark { 16 } else { 40 });
    let light_reach = (rect.height() * 0.62).clamp(22.0, 120.0).min(rect.height());
    shapes.push(rounded_vertical_gradient(
        Rect::from_min_size(rect.min, vec2(rect.width(), light_reach)),
        CornerRadius::same(radius),
        light,
        Color32::TRANSPARENT,
        true,
        false,
    ));
    shapes.push(glass_sheen(rect, radius, palette));
    let shade = Color32::from_black_alpha(if palette.dark { 22 } else { 11 });
    let shade_reach = (rect.height() * 0.48).clamp(16.0, 92.0).min(rect.height());
    shapes.push(rounded_vertical_gradient(
        Rect::from_min_max(
            pos2(rect.left(), rect.bottom() - shade_reach),
            rect.right_bottom(),
        ),
        CornerRadius::same(radius),
        Color32::TRANSPARENT,
        shade,
        false,
        true,
    ));
    shapes.push(glass_top_rim(rect, f32::from(radius), palette));
    egui::Shape::Vec(shapes)
}

/// Complete glass including its shadow, over a caller-supplied base fill.
pub fn glass_menu_shape(
    rect: Rect,
    radius: u8,
    palette: Palette,
    fill: Color32,
    shadow: egui::epaint::Shadow,
) -> egui::Shape {
    let surface = glass_menu_surface_with_fill(rect, radius, palette, fill);
    if shadow == egui::epaint::Shadow::NONE {
        return surface;
    }
    let mut layers = match surface {
        egui::Shape::Vec(layers) => layers,
        other => vec![other],
    };
    layers.insert(
        0,
        egui::Shape::Rect(shadow.as_shape(rect, CornerRadius::same(radius))),
    );
    egui::Shape::Vec(layers)
}

fn color_lerp(from: Color32, to: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let mix = |a: u8, b: u8| {
        (a as f32 + (b as f32 - a as f32) * t)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    Color32::from_rgba_premultiplied(
        mix(from.r(), to.r()),
        mix(from.g(), to.g()),
        mix(from.b(), to.b()),
        mix(from.a(), to.a()),
    )
}

/// A vertical wash that follows the rounded corners it touches.
///
/// A plain rectangle mesh is what made the microphone dropdown show square
/// light in its rounded corners: the gradient ignored the pane's outline.
/// Rows are inset by the corner circle's own x at that height, so the wash
/// ends exactly on the rounded edge without clipping the widget behind it.
fn rounded_vertical_gradient(
    rect: Rect,
    radius: CornerRadius,
    top: Color32,
    bottom: Color32,
    round_top: bool,
    round_bottom: bool,
) -> egui::Shape {
    if rect.width() <= 0.0 || rect.height() <= 0.0 {
        return egui::Shape::Noop;
    }
    let clamp = |value: u8| {
        (f32::from(value))
            .min(rect.width() * 0.5)
            .min(rect.height() * 0.5)
    };
    let (nw, ne, sw, se) = (
        if round_top { clamp(radius.nw) } else { 0.0 },
        if round_top { clamp(radius.ne) } else { 0.0 },
        if round_bottom { clamp(radius.sw) } else { 0.0 },
        if round_bottom { clamp(radius.se) } else { 0.0 },
    );
    let inset = |corner: f32, distance: f32| {
        if corner <= 0.0 || distance >= corner {
            0.0
        } else {
            corner
                - (corner * corner - (corner - distance).powi(2))
                    .max(0.0)
                    .sqrt()
        }
    };
    let steps = (rect.height().ceil() as usize).clamp(2, 128);
    let mut mesh = egui::Mesh::default();
    for step in 0..=steps {
        let t = step as f32 / steps as f32;
        let y = rect.top() + rect.height() * t;
        let from_top = y - rect.top();
        let from_bottom = rect.bottom() - y;
        let left = rect.left() + inset(nw, from_top).max(inset(sw, from_bottom));
        let right = rect.right() - inset(ne, from_top).max(inset(se, from_bottom));
        let color = color_lerp(top, bottom, t);
        mesh.colored_vertex(pos2(left.max(rect.left()), y), color);
        mesh.colored_vertex(pos2(right.min(rect.right()), y), color);
    }
    for step in 0..steps {
        let base = (step * 2) as u32;
        mesh.add_triangle(base, base + 1, base + 3);
        mesh.add_triangle(base, base + 3, base + 2);
    }
    egui::Shape::mesh(mesh)
}

/// The same vertical wash the menus use, exposed for the glass action
/// buttons: a button and a popup should fade at the same rate.
pub(crate) fn vertical_wash(
    rect: Rect,
    radius: CornerRadius,
    top: Color32,
    bottom: Color32,
) -> egui::Shape {
    rounded_vertical_gradient(
        rect,
        radius,
        top,
        bottom,
        radius.nw > 0 || radius.ne > 0,
        radius.sw > 0 || radius.se > 0,
    )
}

/// A one-pixel highlight along the top edge and the upper half of both corners.
fn glass_top_rim(rect: Rect, radius: f32, palette: Palette) -> egui::Shape {
    let rect = rect.shrink(0.5);
    let radius = (radius - 0.5)
        .max(0.0)
        .min(rect.width() * 0.5)
        .min(rect.height() * 0.5);
    let steps = 6;
    let mut points = Vec::with_capacity(steps * 2 + 2);
    let left = pos2(rect.left() + radius, rect.top() + radius);
    for step in 0..=steps {
        let angle = std::f32::consts::PI + std::f32::consts::FRAC_PI_2 * step as f32 / steps as f32;
        points.push(left + vec2(angle.cos(), angle.sin()) * radius);
    }
    let right = pos2(rect.right() - radius, rect.top() + radius);
    for step in 0..=steps {
        let angle =
            std::f32::consts::PI * 1.5 + std::f32::consts::FRAC_PI_2 * step as f32 / steps as f32;
        points.push(right + vec2(angle.cos(), angle.sin()) * radius);
    }
    let highlight = if palette.dark {
        Color32::from_white_alpha(52)
    } else {
        Color32::from_white_alpha(190)
    };
    egui::Shape::line(points, Stroke::new(1.0_f32, highlight))
}

/// Settings glass: the dialog is a translucent sheet over the blurred gallery,
/// each layer is only a wash over the one below it.
pub fn glass_panel(palette: Palette) -> Color32 {
    // Nearly opaque: the gallery behind the sheet should read as a colour wash,
    // not as legible text sitting right next to the dialog's own labels.
    if palette.dark {
        Color32::from_rgba_unmultiplied(18, 21, 28, 226)
    } else {
        Color32::from_rgba_unmultiplied(252, 252, 254, 233)
    }
}

/// The navigation column stays darker than the content, so the split reads
/// without a hard border.
pub fn glass_sidebar(palette: Palette) -> Color32 {
    if palette.dark {
        Color32::from_rgba_unmultiplied(8, 10, 14, 238)
    } else {
        Color32::from_rgba_unmultiplied(236, 238, 244, 242)
    }
}

pub fn glass_card(palette: Palette) -> Color32 {
    if palette.dark {
        Color32::from_rgba_unmultiplied(23, 27, 36, 176)
    } else {
        // Without an outline the light card needs its own tone: a touch of
        // cool grey against the near-white pane.
        Color32::from_rgba_unmultiplied(243, 245, 250, 236)
    }
}

/// A recessed track: the segmented control needs a groove darker than the
/// pane it sits on, so the selection reads as a raised chip.
pub fn glass_track(palette: Palette) -> Color32 {
    if palette.dark {
        Color32::from_black_alpha(70)
    } else {
        Color32::from_black_alpha(16)
    }
}

/// Fades scrolled content into the bottom of a pane, so a clipped card reads as
/// "more below" instead of a cut.
pub fn paint_scroll_fade(painter: &egui::Painter, rect: Rect, palette: Palette) {
    let solid = if palette.dark {
        Color32::from_rgba_unmultiplied(12, 14, 19, 236)
    } else {
        Color32::from_rgba_unmultiplied(246, 247, 250, 238)
    };
    let clear = Color32::TRANSPARENT;
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(rect.left_top(), clear);
    mesh.colored_vertex(rect.right_top(), clear);
    mesh.colored_vertex(rect.right_bottom(), solid);
    mesh.colored_vertex(rect.left_bottom(), solid);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(egui::Shape::mesh(mesh));
}

/// Hairline of a glass surface. The top rim uses a stronger alpha, the bottom
/// one almost none, which is what makes a flat rectangle read as a pane.
pub fn glass_edge(palette: Palette, alpha: u8) -> Color32 {
    if palette.dark {
        Color32::from_white_alpha(alpha)
    } else {
        Color32::from_black_alpha(alpha)
    }
}

/// A single faint wash of the accent across the top edge of the sheet.
///
/// Glass catches light from above; it does not grow coloured blobs in its
/// middle. One linear falloff is enough to make the pane read as a material.
pub fn glass_sheen(rect: Rect, radius: u8, palette: Palette) -> egui::Shape {
    let tint = palette
        .accent
        .gamma_multiply(if palette.dark { 0.045 } else { 0.015 });
    let reach = (rect.height() * 0.30).clamp(96.0, 210.0);
    let strip = Rect::from_min_size(rect.min, vec2(rect.width(), reach));
    rounded_vertical_gradient(
        strip,
        CornerRadius::same(radius),
        tint,
        Color32::TRANSPARENT,
        true,
        false,
    )
}

/// Top light for a small glass control (modal buttons, chips): a white wash
/// that follows the control's own corner radii and fades out before the middle.
/// It is intentionally weaker than the menu's light so labels keep contrast.
pub fn glass_gloss(rect: Rect, radius: CornerRadius, palette: Palette) -> egui::Shape {
    let light = Color32::from_white_alpha(if palette.dark { 15 } else { 42 });
    let reach = (rect.height() * 0.55).clamp(6.0, rect.height());
    let strip = Rect::from_min_size(rect.min, vec2(rect.width(), reach));
    rounded_vertical_gradient(strip, radius, light, Color32::TRANSPARENT, true, false)
}

/// Grain for the sheet: a 128 px monochrome tile, repeated without stretching.
///
/// Kept around 2% so it reads as a surface under the pointer, never as noise on
/// top of the text; it is painted under the content, not over it.
pub fn glass_grain(ctx: &egui::Context, rect: Rect, palette: Palette) -> egui::Shape {
    const TILE: f32 = 128.0;
    let id = egui::Id::new("settings_glass_grain");
    let texture = ctx
        .data(|data| data.get_temp::<egui::TextureHandle>(id))
        .unwrap_or_else(|| {
            let mut seed = 0x2545_f491_u32;
            let mut pixels = Vec::with_capacity(128 * 128);
            for _ in 0..128 * 128 {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let value = (seed >> 24) as u8;
                pixels.push(Color32::from_rgba_premultiplied(value, value, value, value));
            }
            let handle = ctx.load_texture(
                "settings_glass_grain",
                egui::ColorImage::new([128, 128], pixels),
                egui::TextureOptions::NEAREST_REPEAT,
            );
            ctx.data_mut(|data| data.insert_temp(id, handle.clone()));
            handle
        });
    let tint = if palette.dark {
        Color32::from_white_alpha(5)
    } else {
        Color32::from_black_alpha(3)
    };
    let uv_max = vec2(rect.width() / TILE, rect.height() / TILE);
    let mut mesh = egui::Mesh::with_texture(texture.id());
    for (pos, uv) in [
        (rect.left_top(), pos2(0.0, 0.0)),
        (rect.right_top(), pos2(uv_max.x, 0.0)),
        (rect.right_bottom(), pos2(uv_max.x, uv_max.y)),
        (rect.left_bottom(), pos2(0.0, uv_max.y)),
    ] {
        mesh.vertices.push(egui::epaint::Vertex {
            pos,
            uv,
            color: tint,
        });
    }
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    egui::Shape::mesh(mesh)
}

fn shadow(palette: Palette) -> egui::epaint::Shadow {
    egui::epaint::Shadow {
        offset: [0, 12],
        blur: 34,
        spread: 2,
        color: Color32::from_black_alpha(if palette.dark { 125 } else { 48 }),
    }
}

pub fn mono(text: impl Into<String>) -> RichText {
    RichText::new(text).family(FontFamily::Monospace)
}

pub fn background(ui: &Ui) {
    let rect = ui.ctx().content_rect();
    let palette = Palette::get(ui);
    let painter = ui.ctx().layer_painter(ui.layer_id());
    crate::icons::radial_glow(
        &painter,
        pos2(rect.right() - rect.width() * 0.24, rect.top() + 40.0),
        rect.width().min(950.0) * 0.50,
        Color32::from_rgba_unmultiplied(204, 147, 65, if palette.dark { 17 } else { 26 }),
    );
}

pub struct BackgroundPreset {
    pub id: &'static str,
    pub name: &'static str,
}

/// The built-in background themes: the custom-media pseudo-preset
/// plus the five dark themes that ship on disk (see
/// `background_loops`). The empty settings id is the flat `Default`
/// look — no entry needed.
pub const BACKGROUND_PRESETS: &[BackgroundPreset] = &[
    BackgroundPreset {
        id: "custom-media",
        name: "Custom media",
    },
    BackgroundPreset {
        id: "orchid-dusk",
        name: "Orchid Dusk",
    },
    BackgroundPreset {
        id: "ember-dusk",
        name: "Ember Dusk",
    },
    BackgroundPreset {
        id: "aurora-blobs",
        name: "Aurora Blobs",
    },
    BackgroundPreset {
        id: "light-leak",
        name: "Light Leak",
    },
    BackgroundPreset {
        id: "halo-veil",
        name: "Halo Veil",
    },
];

pub fn background_preset(id: &str) -> Option<&'static BackgroundPreset> {
    BACKGROUND_PRESETS.iter().find(|preset| preset.id == id)
}

fn preset_poster_pixels(preset: &BackgroundPreset) -> Option<egui::ColorImage> {
    let bytes = preset.jpeg_bytes()?;
    let image = image::load_from_memory_with_format(&bytes, image::ImageFormat::Jpeg).ok()?;
    let image = image.into_rgba8();
    Some(egui::ColorImage::from_rgba_unmultiplied(
        [image.width() as usize, image.height() as usize],
        image.as_raw(),
    ))
}

#[derive(Clone, Copy)]
enum ImageEffect {
    Plain,
}

impl BackgroundPreset {
    /// Full-size preset poster JPEG read from disk
    /// (`assets/backgrounds/<id>.jpg` beside the exe — see
    /// `background_loops::backgrounds_dir`). `None` when the asset
    /// folder is not shipped next to the exe: callers fall back to a
    /// flat canvas. The custom-media pseudo-preset has no poster.
    pub fn jpeg_bytes(&self) -> Option<Vec<u8>> {
        if self.id == "custom-media" {
            return None;
        }
        std::fs::read(crate::background_loops::backgrounds_dir().join(format!("{}.jpg", self.id)))
            .ok()
    }

    /// Tiny 16:9 preview of the theme, drawn in front of its name in
    /// the picker (`thumbs/<id>.jpg` on disk, like `jpeg_bytes`).
    pub fn thumbnail(&self) -> Option<Vec<u8>> {
        if self.id == "custom-media" {
            return None;
        }
        std::fs::read(
            crate::background_loops::backgrounds_dir()
                .join("thumbs")
                .join(format!("{}.jpg", self.id)),
        )
        .ok()
    }

    fn image_effect(&self) -> Option<ImageEffect> {
        match self.id {
            "custom-media" => Some(ImageEffect::Plain),
            _ => None,
        }
    }

    pub fn supports_custom_image(&self) -> bool {
        self.image_effect().is_some()
    }

    fn custom_image_path(&self) -> PathBuf {
        crate::settings::config_dir()
            .join("backgrounds")
            .join(format!("{}.jpg", self.id))
    }

    pub fn has_custom_image(&self) -> bool {
        self.supports_custom_image()
            && (self.active_recent().is_some() || self.custom_image_path().is_file())
    }

    pub fn label(&self, lang: crate::i18n::Lang) -> &'static str {
        if self.id == "custom-media" && lang == crate::i18n::Lang::Pl {
            "Własne tło"
        } else {
            self.name
        }
    }

    fn active_reference(&self) -> PathBuf {
        self.custom_image_path().with_extension("active")
    }

    fn active_recent(&self) -> Option<PathBuf> {
        let name = std::fs::read_to_string(self.active_reference()).ok()?;
        let name = Path::new(&name);
        if name.file_name()? != name.as_os_str() || name.extension()? != "jpg" {
            return None;
        }
        let path = self.history_dir().join(name);
        path.is_file().then_some(path)
    }

    fn history_dir(&self) -> PathBuf {
        crate::settings::config_dir()
            .join("backgrounds")
            .join(self.id)
    }

    pub fn recent_images(&self) -> io::Result<Vec<(String, PathBuf)>> {
        self.keep_legacy_image()?;
        Ok(self.list_recent())
    }

    fn list_recent(&self) -> Vec<(String, PathBuf)> {
        let mut images: Vec<_> = std::fs::read_dir(self.history_dir())
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .filter_map(|entry| {
                let path = entry.path();
                let name = path.file_stem()?.to_str()?.split_once("--")?.1.to_owned();
                if path.extension()? != "jpg" || !entry.file_type().ok()?.is_file() {
                    return None;
                }
                Some((entry.metadata().ok()?.modified().ok()?, name, path))
            })
            .collect();
        images.sort_unstable_by(|a, b| b.cmp(a));
        images
            .into_iter()
            .map(|(_, name, path)| (name, path))
            .collect()
    }

    fn save_recent(&self, name: &str, bytes: &[u8], motion: Option<&Path>) -> io::Result<PathBuf> {
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        bytes.hash(&mut hash);
        if let Some(source) = motion {
            let metadata = std::fs::metadata(source)?;
            source.hash(&mut hash);
            metadata.len().hash(&mut hash);
            metadata.modified().ok().hash(&mut hash);
        }
        let name: String = name.chars().take(80).collect();
        let path = self
            .history_dir()
            .join(format!("{:016x}--{name}.jpg", hash.finish()));
        if let Some(source) = motion {
            let folder = self.history_dir();
            let target = path.with_extension("motion");
            if !target.is_file() {
                std::fs::create_dir_all(&folder)?;
                let mut file = tempfile::NamedTempFile::new_in(folder)?;
                io::copy(&mut std::fs::File::open(source)?, &mut file)?;
                file.persist(target)?;
            }
        }
        write_background(&path, bytes)?;
        Ok(path)
    }

    fn keep_legacy_image(&self) -> io::Result<()> {
        if self.custom_image_path().is_file() && self.list_recent().is_empty() {
            self.save_recent(
                "Custom image",
                &std::fs::read(self.custom_image_path())?,
                None,
            )?;
        }
        Ok(())
    }
}

fn write_background(path: &Path, bytes: &[u8]) -> io::Result<()> {
    use io::Write;
    let folder = path.parent().expect("custom background directory");
    std::fs::create_dir_all(folder)?;
    let mut file = tempfile::NamedTempFile::new_in(folder)?;
    file.write_all(bytes)?;
    file.persist(path)?;
    Ok(())
}

fn process_custom_image(
    preset: &'static BackgroundPreset,
    source: &Path,
    effect: ImageEffect,
) -> Result<PathBuf, String> {
    let motion = source
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("gif"))
        || cutgut::media::is_video_file(&source.to_string_lossy());
    let bytes = if motion {
        crate::background_motion::poster(source).map_err(|error| error.to_string())?
    } else {
        let image = crate::image_loader::load_image_bounded_oriented(
            source,
            crate::image_loader::LARGE_MAX_SIDE,
            crate::image_loader::LARGE_MAX_ALLOC,
        )
        .map_err(|error| error.to_string())?;
        let image = render_custom_image(&image.into_rgb8(), effect);
        let mut bytes = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 95)
            .encode_image(&image)
            .map_err(|error| error.to_string())?;
        bytes
    };
    let name = source.file_name().unwrap_or_default().to_string_lossy();
    preset
        .keep_legacy_image()
        .map_err(|error| error.to_string())?;
    preset
        .save_recent(&name, &bytes, motion.then_some(source))
        .map_err(|error| error.to_string())
}

fn render_custom_image(source: &image::RgbImage, effect: ImageEffect) -> image::RgbImage {
    let uv = cover_uv(
        vec2(source.width() as f32, source.height() as f32),
        vec2(1920.0, 1080.0),
    );
    image::RgbImage::from_fn(1920, 1080, |x, y| {
        let (x, y) = (x as f32 / 1919.0, y as f32 / 1079.0);
        let (u, v, light) = effect.sample(x, y);
        let u = egui::lerp(uv.left()..=uv.right(), u.clamp(0.0, 1.0)).clamp(0.0, 1.0);
        let v = egui::lerp(uv.top()..=uv.bottom(), v.clamp(0.0, 1.0)).clamp(0.0, 1.0);
        let pixel = image::imageops::sample_bilinear(source, u, v).unwrap_or(image::Rgb([0; 3]));
        image::Rgb(
            pixel
                .0
                .map(|channel| (f32::from(channel) * light).round().clamp(0.0, 255.0) as u8),
        )
    })
}

impl ImageEffect {
    fn sample(self, x: f32, y: f32) -> (f32, f32, f32) {
        match self {
            ImageEffect::Plain => (x, y, 1.0),
        }
    }
}

struct PendingBackground {
    id: &'static str,
    /// Kept for the blur cache and as a fallback if decoding fails.
    poster: Option<egui::ColorImage>,
    motion: Option<crate::background_motion::MotionBackground>,
    motion_file: Option<(PathBuf, ImageEffect)>,
    built_in_loop: bool,
}

impl PendingBackground {
    fn start(ctx: &egui::Context, preset: &'static BackgroundPreset) -> Self {
        let motion_file = crate::background_loops::preset_loop_path(preset.id)
            .map(|path| (path, ImageEffect::Plain));
        let motion = motion_file
            .as_ref()
            .map(|(path, _)| crate::background_motion::MotionBackground::start_built_in(ctx, path));
        let built_in_loop = motion_file.is_some();
        Self {
            id: preset.id,
            poster: preset_poster_pixels(preset),
            motion,
            motion_file,
            built_in_loop,
        }
    }
}

#[derive(Default)]
pub struct Background {
    texture: Option<(&'static str, egui::TextureHandle)>,
    /// The next preset is decoded here while `texture` keeps showing the old
    /// preset. Nothing in the displayed state is dropped until a frame arrives.
    pending: Option<PendingBackground>,
    recent_previews: Option<(&'static str, Vec<RecentBackground>)>,
    motion: Option<crate::background_motion::MotionBackground>,
    motion_file: Option<(PathBuf, ImageEffect)>,
    built_in_loop: bool,
    next_motion_texture: Option<egui::TextureHandle>,
    motion_started: bool,
    custom_job: Option<(
        &'static str,
        std::sync::mpsc::Receiver<Result<PathBuf, String>>,
    )>,
    custom_error: Option<String>,
    /// Full-resolution pixels of the still background, kept so a blur change
    /// re-blurs them instead of re-decoding the preset.
    source: Option<(&'static str, egui::ColorImage)>,
    /// Blurred copy of `source`, with the preset and radius it was made for.
    blur_texture: Option<(&'static str, u8, egui::TextureHandle)>,
    /// Blur running on a worker: radius and the channel its pixels arrive on.
    blur_job: Option<(u8, std::sync::mpsc::Receiver<egui::ColorImage>)>,
    /// Radius the slider last asked for and when it did, so the worker starts
    /// only after the drag settles.
    blur_wanted: u8,
    blur_since: Option<std::time::Instant>,
    /// Radius the running animated loop was blurred with.
    motion_blur: u8,
}

pub struct RecentBackground {
    pub name: String,
    pub path: PathBuf,
    pub texture: egui::TextureHandle,
}

impl Background {
    pub fn new(_gl: Option<std::sync::Arc<eframe::glow::Context>>) -> Self {
        Self::default()
    }

    pub fn recent_previews(
        &mut self,
        preset: &BackgroundPreset,
        ctx: &egui::Context,
    ) -> io::Result<&[RecentBackground]> {
        if self
            .recent_previews
            .as_ref()
            .is_none_or(|(id, _)| *id != preset.id)
        {
            let previews = preset
                .recent_images()?
                .into_iter()
                .filter_map(|(name, path)| {
                    let image = crate::image_loader::load_image_bounded(
                        &path,
                        crate::image_loader::LARGE_MAX_SIDE,
                        crate::image_loader::LARGE_MAX_ALLOC,
                    )
                    .ok()?
                    .thumbnail(80, 60)
                    .into_rgba8();
                    let image = egui::ColorImage::from_rgba_unmultiplied(
                        [image.width() as usize, image.height() as usize],
                        image.as_raw(),
                    );
                    let texture = ctx.load_texture(&name, image, egui::TextureOptions::LINEAR);
                    Some(RecentBackground {
                        name,
                        path,
                        texture,
                    })
                })
                .take(4)
                .collect();
            self.recent_previews = Some((preset.id, previews));
        }
        Ok(&self
            .recent_previews
            .as_ref()
            .expect("previews were loaded")
            .1)
    }

    pub fn set_custom_image(
        &mut self,
        ctx: &egui::Context,
        preset: &'static BackgroundPreset,
        source: &Path,
    ) -> io::Result<()> {
        let effect = preset.image_effect().ok_or(io::ErrorKind::InvalidInput)?;
        // Decoding, effect rendering and JPEG re-encoding a large photo can
        // take hundreds of milliseconds; run them on a worker (like the
        // gallery thumbnails) so picking a background never freezes the UI.
        // `paint` polls the job and applies the result on the UI thread.
        let (tx, rx) = std::sync::mpsc::channel();
        let source = source.to_path_buf();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(process_custom_image(preset, &source, effect));
            ctx.request_repaint();
        });
        self.custom_job = Some((preset.id, rx));
        Ok(())
    }

    pub fn take_custom_error(&mut self) -> Option<String> {
        self.custom_error.take()
    }

    fn poll_custom_job(&mut self, ctx: &egui::Context) {
        let Some((id, rx)) = self.custom_job.take() else {
            return;
        };
        match rx.try_recv() {
            Ok(Ok(entry)) => {
                if let Some(preset) = background_preset(id) {
                    if let Err(error) = self.use_recent_image(preset, &entry) {
                        self.custom_error = Some(error.to_string());
                    }
                }
            }
            Ok(Err(error)) => self.custom_error = Some(error),
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                self.custom_job = Some((id, rx));
                ctx.request_repaint_after(std::time::Duration::from_millis(50));
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {}
        }
    }

    pub fn use_recent_image(&mut self, preset: &BackgroundPreset, path: &Path) -> io::Result<()> {
        if !preset.supports_custom_image() || path.parent() != Some(preset.history_dir().as_path())
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or(io::ErrorKind::InvalidInput)?;
        std::fs::File::options()
            .write(true)
            .open(path)?
            .set_modified(std::time::SystemTime::now())?;
        write_background(&preset.active_reference(), name.as_bytes())?;
        self.invalidate();
        Ok(())
    }

    pub fn reset_custom_image(&mut self, preset: &BackgroundPreset) -> io::Result<()> {
        preset.keep_legacy_image()?;
        for path in [preset.custom_image_path(), preset.active_reference()] {
            if let Err(error) = std::fs::remove_file(path) {
                if error.kind() != io::ErrorKind::NotFound {
                    return Err(error);
                }
            }
        }
        self.invalidate();
        Ok(())
    }

    fn invalidate(&mut self) {
        self.pending = None;
        self.texture = None;
        self.stop_motion();
        self.motion_file = None;
        self.built_in_loop = false;
        self.recent_previews = None;
        self.source = None;
        self.blur_texture = None;
        self.blur_job = None;
        self.blur_wanted = u8::MAX;
        self.blur_since = None;
    }

    fn stop_motion(&mut self) {
        self.motion = None;
        self.next_motion_texture = None;
        self.motion_started = false;
    }

    /// Polls the next preset without disturbing the currently displayed one.
    /// Returns true while the old preset should keep being painted.
    fn poll_pending(&mut self, ctx: &egui::Context, dark: bool, blur: u8) -> bool {
        let Some(mut pending) = self.pending.take() else {
            return false;
        };
        let frame = pending.motion.as_mut().and_then(|motion| motion.poll(ctx));
        if let Some(frame) = frame {
            let frame = if blur > 0 {
                blur_image(&frame, blur as usize, 2)
            } else {
                frame
            };
            let texture = ctx.load_texture(pending.id, frame, egui::TextureOptions::LINEAR);
            self.activate_pending(pending, texture, true, blur);
            return false;
        }
        let finished = pending
            .motion
            .as_ref()
            .is_none_or(|motion| motion.is_finished());
        if finished {
            let pixels = pending
                .poster
                .clone()
                .unwrap_or_else(|| egui::ColorImage::filled([1, 1], Palette::new(dark).canvas));
            let texture = ctx.load_texture(pending.id, pixels, egui::TextureOptions::LINEAR);
            self.activate_pending(pending, texture, false, blur);
            return false;
        }
        self.pending = Some(pending);
        true
    }

    fn activate_pending(
        &mut self,
        pending: PendingBackground,
        texture: egui::TextureHandle,
        has_frame: bool,
        blur: u8,
    ) {
        let PendingBackground {
            id,
            poster,
            motion,
            motion_file,
            built_in_loop,
        } = pending;
        // The new texture already exists. Only now may the old texture and
        // decoder be released; until this point the old preset stayed visible.
        self.stop_motion();
        self.texture = Some((id, texture));
        self.source = poster.map(|pixels| (id, pixels));
        self.blur_texture = None;
        self.blur_job = None;
        self.blur_wanted = u8::MAX;
        self.blur_since = None;
        if has_frame {
            self.motion = motion;
            self.motion_file = motion_file;
            self.built_in_loop = built_in_loop;
            self.motion_started = self.motion.is_some();
            self.motion_blur = blur;
        } else {
            self.motion_file = None;
            self.built_in_loop = false;
        }
    }

    fn paint_canvas(&self, ctx: &egui::Context, dark: bool) {
        let area = ctx.content_rect();
        if area.is_positive() {
            ctx.layer_painter(egui::LayerId::background()).rect_filled(
                area,
                0,
                Palette::new(dark).canvas,
            );
        }
    }

    fn paint_layers(
        &self,
        ctx: &egui::Context,
        dark: bool,
        opacity: f32,
        blur: u8,
        mix: f32,
        motion_running: bool,
    ) {
        let Some((preset_id, texture)) = &self.texture else {
            return;
        };
        let area = ctx.content_rect();
        if area.is_positive() {
            let painter = ctx.layer_painter(egui::LayerId::background());
            let canvas = Palette::new(dark).canvas;
            painter.rect_filled(area, 0, canvas);
            let opacity = opacity.clamp(0.0, 1.0);
            let mix = mix.clamp(0.0, 1.0);
            // Crossfade opaque frames first: `prev` stays fully opaque and
            // only `cur` is blended over it. Making both layers transparent
            // would produce an alpha dip in the middle of every crossfade.
            // Once the blurred copy is ready it stands in for the still image.
            // Both layers cover-crop their own texture instead of stretching it.
            let prev = match &self.blur_texture {
                Some((blur_id, _, blurred))
                    if blur > 0 && !motion_running && blur_id == preset_id =>
                {
                    blurred
                }
                _ => texture,
            };
            painter.image(
                prev.id(),
                area,
                cover_uv(prev.size_vec2(), area.size()),
                Color32::WHITE,
            );
            if let Some(cur) = &self.next_motion_texture {
                painter.image(
                    cur.id(),
                    area,
                    cover_uv(cur.size_vec2(), area.size()),
                    Color32::from_white_alpha((255.0 * mix).round() as u8),
                );
            }
            let veil: f32 = if dark { 0.52 } else { 0.62 };
            painter.rect_filled(
                area,
                0,
                Color32::from_rgba_unmultiplied(
                    canvas.r(),
                    canvas.g(),
                    canvas.b(),
                    (255.0 * veil).round() as u8,
                ),
            );
            if opacity < 1.0 {
                // Fade the completed image and veil as one layer. Applying the
                // slider opacity to each crossfade layer separately changes
                // the brightness again as `mix` moves through 0.5.
                painter.rect_filled(
                    area,
                    0,
                    Color32::from_rgba_unmultiplied(
                        canvas.r(),
                        canvas.g(),
                        canvas.b(),
                        (255.0 * (1.0 - opacity)).round() as u8,
                    ),
                );
            }
        }
    }

    pub fn paint(
        &mut self,
        ctx: &egui::Context,
        selected: &str,
        dark: bool,
        opacity: u8,
        blur: u8,
    ) {
        self.poll_custom_job(ctx);
        let preset = background_preset(selected);
        // The slider fades the whole layer, image and veil together, so a low
        // value reads as a faint background instead of a dark one.
        let fade = (opacity.min(100) as f32 / 100.0).clamp(0.0, 1.0);
        let opacity =
            ctx.animate_bool_with_time(egui::Id::new("background_preset"), preset.is_some(), 0.24)
                * fade;
        if opacity <= 0.0 {
            self.pending = None;
            self.texture = None;
            self.stop_motion();
            self.motion_file = None;
            self.built_in_loop = false;
            return;
        }
        if let Some(preset) = preset {
            let displayed = self.texture.as_ref().map(|(id, _)| *id);
            let has_builtin_loop = crate::background_loops::preset_loop_path(preset.id).is_some();
            if displayed != Some(preset.id) && has_builtin_loop {
                if self.pending.as_ref().map(|pending| pending.id) != Some(preset.id) {
                    self.pending = Some(PendingBackground::start(ctx, preset));
                }
                if self.poll_pending(ctx, dark, blur) {
                    if self.texture.is_some() {
                        self.paint_layers(ctx, dark, opacity, blur, 0.0, true);
                    } else {
                        // The first preset may be selected while the flat default
                        // is still visible. Keep a canvas behind the transparent
                        // glass instead of flashing an empty window.
                        self.paint_canvas(ctx, dark);
                    }
                    return;
                }
            } else if self.pending.is_some() {
                // Selecting the displayed preset again simply resumes its old
                // decoder; selecting Default or a still preset cancels loading.
                self.pending = None;
            }
        } else {
            self.pending = None;
        }
        if let Some(preset) = preset {
            if self.texture.as_ref().is_none_or(|(id, _)| *id != preset.id) {
                self.stop_motion();
                // A blur belongs to the image it was made from.
                self.blur_texture = None;
                self.blur_job = None;
                self.blur_wanted = u8::MAX;
                self.blur_since = None;
                self.built_in_loop = false;
                let active = preset.active_recent();
                self.motion_file = active.as_ref().and_then(|entry| {
                    let motion = entry.with_extension("motion");
                    preset
                        .image_effect()
                        .filter(|_| motion.is_file())
                        .map(|effect| (motion, effect))
                });
                let custom = preset
                    .supports_custom_image()
                    .then(|| {
                        crate::image_loader::load_image_bounded(
                            &active.unwrap_or_else(|| preset.custom_image_path()),
                            crate::image_loader::LARGE_MAX_SIDE,
                            crate::image_loader::LARGE_MAX_ALLOC,
                        )
                        .ok()
                    })
                    .flatten();
                if custom.is_none() && self.motion_file.is_none() {
                    if let Some(path) = crate::background_loops::preset_loop_path(preset.id) {
                        self.motion_file = Some((path, ImageEffect::Plain));
                        self.built_in_loop = true;
                    }
                }
                let loaded = custom.or_else(|| {
                    preset.jpeg_bytes().and_then(|bytes| {
                        image::load_from_memory_with_format(&bytes, image::ImageFormat::Jpeg).ok()
                    })
                });
                let pixels = match loaded {
                    Some(image) => {
                        let image = image.into_rgba8();
                        let pixels = egui::ColorImage::from_rgba_unmultiplied(
                            [image.width() as usize, image.height() as usize],
                            image.as_raw(),
                        );
                        self.source = Some((preset.id, pixels.clone()));
                        pixels
                    }
                    None => {
                        // No still frame (an animated-only preset): the blur
                        // follows the motion frames instead.
                        self.source = None;
                        egui::ColorImage::filled([1, 1], Palette::new(dark).canvas)
                    }
                };
                self.texture = Some((
                    preset.id,
                    ctx.load_texture(preset.id, pixels, egui::TextureOptions::LINEAR),
                ));
            }
        } else {
            self.stop_motion();
            self.motion_file = None;
            self.built_in_loop = false;
        }
        let mut mix = 0.0;
        let mut frame_changed = false;
        // Nothing is watching while the window is minimized or in the background,
        // yet the animated background would keep decoding frames and repainting
        // at full speed. Stopping the loop lets the app go idle instead.
        let inactive =
            ctx.input(|input| input.viewport().minimized.unwrap_or(false) || !input.focused);
        // A blurred frame is a different size than a sharp one: restart the
        // loop so every texture in it is rebuilt at the new size.
        if self.motion.is_some() && self.motion_blur != blur {
            self.stop_motion();
        }
        self.motion_blur = blur;
        if inactive {
            self.stop_motion();
        } else if let Some((path, _)) = &self.motion_file {
            let interpolate = self.built_in_loop;
            let motion = self.motion.get_or_insert_with(|| {
                if interpolate {
                    crate::background_motion::MotionBackground::start_built_in(ctx, path)
                } else {
                    crate::background_motion::MotionBackground::start(ctx, path)
                }
            });
            if let Some(frame) = motion.poll(ctx) {
                // A still frame is blurred once on a worker; the animated loop
                // has to redo it per frame, so it blurs a half-size copy: the
                // blur is what hides the lost detail, and the cost drops with
                // the square of the downscale.
                let frame = if blur > 0 {
                    blur_image(&frame, blur as usize, 2)
                } else {
                    frame
                };
                if let Some((_, texture)) = &mut self.texture {
                    if interpolate && self.motion_started {
                        // A swap starts a new crossfade; never carry the old
                        // frame's alpha into the newly uploaded texture.
                        frame_changed = true;
                        if let Some(next) = &mut self.next_motion_texture {
                            std::mem::swap(texture, next);
                            next.set(frame, egui::TextureOptions::LINEAR);
                        } else {
                            self.next_motion_texture = Some(ctx.load_texture(
                                "Next background frame",
                                frame,
                                egui::TextureOptions::LINEAR,
                            ));
                        }
                    } else {
                        texture.set(frame, egui::TextureOptions::LINEAR);
                        self.motion_started = true;
                    }
                }
            }
            if self.next_motion_texture.is_some() {
                mix = motion.interpolate(ctx, frame_changed);
            }
        }
        let motion_running = self.motion.is_some();
        if !motion_running {
            self.sync_blur(ctx, preset.map(|preset| preset.id), blur);
        }
        self.paint_layers(ctx, dark, opacity, blur, mix, motion_running);
    }

    /// Keeps the blurred copy of the still background in step with the slider:
    /// the worker starts only once the value has rested for a moment, and its
    /// result is cached, so the image is never blurred again while the radius
    /// stays the same.
    fn sync_blur(&mut self, ctx: &egui::Context, id: Option<&'static str>, blur: u8) {
        if let Some((radius, rx)) = self.blur_job.take() {
            match rx.try_recv() {
                Ok(pixels) => {
                    let texture =
                        ctx.load_texture("Background blur", pixels, egui::TextureOptions::LINEAR);
                    let id = self.texture.as_ref().map_or("", |(id, _)| *id);
                    self.blur_texture = Some((id, radius, texture));
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    self.blur_job = Some((radius, rx));
                    ctx.request_repaint_after(std::time::Duration::from_millis(20));
                    return;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {}
            }
        }
        let Some(id) = id else {
            return;
        };
        let blur = blur.min(32);
        if blur == 0 {
            self.blur_texture = None;
            self.blur_since = None;
            return;
        }
        if self
            .blur_texture
            .as_ref()
            .is_some_and(|(blur_id, radius, _)| *blur_id == id && *radius == blur)
        {
            return;
        }
        if self
            .source
            .as_ref()
            .is_none_or(|(source_id, _)| *source_id != id)
        {
            return;
        }
        // Restart the wait whenever the value moves: a drag blurs nothing
        // until it stops.
        if self.blur_wanted != blur {
            self.blur_wanted = blur;
            self.blur_since = Some(std::time::Instant::now());
        }
        const DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(150);
        let Some(since) = self.blur_since else {
            return;
        };
        if since.elapsed() < DEBOUNCE {
            ctx.request_repaint_after(std::time::Duration::from_millis(20));
            return;
        }
        self.blur_since = None;
        let Some((_, source)) = &self.source else {
            return;
        };
        let source = source.clone();
        let ctx = ctx.clone();
        // Blur at a smaller size: the lost detail is what the blur is for, and
        // the cost drops with the square of the downscale.
        let scale = (blur as usize / 4).clamp(1, 8);
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(blur_image(&source, blur as usize, scale));
            ctx.request_repaint();
        });
        self.blur_job = Some((blur, rx));
    }
}

/// Separable sliding-window box blur over one axis, edges clamped so the
/// border keeps the colour of the image instead of fading to black.
fn box_blur(
    source: &[Color32],
    width: usize,
    height: usize,
    radius: usize,
    horizontal: bool,
) -> Vec<Color32> {
    let mut out = vec![Color32::TRANSPARENT; source.len()];
    let (lines, len) = if horizontal {
        (height, width)
    } else {
        (width, height)
    };
    let at = |line: usize, i: usize| {
        if horizontal {
            line * width + i
        } else {
            i * width + line
        }
    };
    let count = (radius * 2 + 1) as u32;
    let last = len.saturating_sub(1);
    for line in 0..lines {
        let mut sum = [0u32; 4];
        for offset in 0..=radius {
            let pixel = source[at(line, offset.min(last))].to_array();
            // Positions left of the edge all clamp to the first pixel.
            let weight = if offset == 0 { radius + 1 } else { 1 };
            for channel in 0..4 {
                sum[channel] += pixel[channel] as u32 * weight as u32;
            }
        }
        for i in 0..len {
            out[at(line, i)] = Color32::from_rgba_premultiplied(
                (sum[0] / count) as u8,
                (sum[1] / count) as u8,
                (sum[2] / count) as u8,
                (sum[3] / count) as u8,
            );
            let leaving = source[at(line, i.saturating_sub(radius))].to_array();
            let entering = source[at(line, (i + radius + 1).min(last))].to_array();
            for channel in 0..4 {
                sum[channel] += entering[channel] as u32;
                sum[channel] -= leaving[channel] as u32;
            }
        }
    }
    out
}

/// Box-blurs an RGBA image, averaging `scale` x `scale` blocks first (the blur
/// hides the lost detail) and returning the smaller image. Two box passes per
/// axis approximate a Gaussian, so the result has no boxy edges.
fn blur_image(image: &egui::ColorImage, radius: usize, scale: usize) -> egui::ColorImage {
    let scale = scale.max(1);
    let width = (image.width() / scale).max(1);
    let height = (image.height() / scale).max(1);
    let mut pixels = Vec::with_capacity(width * height);
    let blocks = (scale * scale) as u32;
    for y in 0..height {
        for x in 0..width {
            let mut sum = [0u32; 4];
            for block_y in 0..scale {
                for block_x in 0..scale {
                    let source_x = (x * scale + block_x).min(image.width() - 1);
                    let source_y = (y * scale + block_y).min(image.height() - 1);
                    let pixel = image.pixels[source_y * image.width() + source_x].to_array();
                    for channel in 0..4 {
                        sum[channel] += pixel[channel] as u32;
                    }
                }
            }
            pixels.push(Color32::from_rgba_premultiplied(
                (sum[0] / blocks) as u8,
                (sum[1] / blocks) as u8,
                (sum[2] / blocks) as u8,
                (sum[3] / blocks) as u8,
            ));
        }
    }
    let radius = (radius / scale).max(1);
    for _ in 0..2 {
        pixels = box_blur(&pixels, width, height, radius, true);
        pixels = box_blur(&pixels, width, height, radius, false);
    }
    egui::ColorImage::new([width, height], pixels)
}

pub fn rounded_image(
    painter: &egui::Painter,
    rect: Rect,
    radius: CornerRadius,
    id: egui::TextureId,
    uv: Rect,
) {
    rounded_image_tinted(painter, rect, radius, id, uv, Color32::WHITE);
}

/// Same as [`rounded_image`] but the texture is multiplied by `tint` (fade-in).
pub fn rounded_image_tinted(
    painter: &egui::Painter,
    rect: Rect,
    radius: CornerRadius,
    id: egui::TextureId,
    uv: Rect,
    tint: Color32,
) {
    painter.add(egui::epaint::RectShape::filled(rect, radius, tint).with_texture(id, uv));
}

pub fn cover_uv(image: egui::Vec2, area: egui::Vec2) -> Rect {
    let ratio = (area.x / area.y) / (image.x / image.y);
    Rect::from_center_size(pos2(0.5, 0.5), vec2(ratio.min(1.0), (1.0 / ratio).min(1.0)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn menu_glass_has_depth_without_a_full_outline() {
        let palette = Palette::new(true);
        let rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(220.0, 96.0));
        let egui::Shape::Vec(layers) = glass_menu_surface(rect, 7, palette) else {
            panic!("the glass surface should be a layer list");
        };
        let base = layers
            .iter()
            .find_map(|shape| match shape {
                egui::Shape::Rect(rect) => Some(rect),
                _ => None,
            })
            .expect("glass has a base fill");
        assert_eq!(base.fill, glass_menu(palette));
        assert_eq!(base.stroke, Stroke::NONE);
        assert!(
            layers
                .iter()
                .filter(|shape| matches!(shape, egui::Shape::Mesh(_)))
                .count()
                >= 3
        );
        let rim = layers
            .iter()
            .find_map(|shape| match shape {
                egui::Shape::Path(path) => Some(path),
                _ => None,
            })
            .expect("glass has a top rim");
        assert_eq!(rim.stroke.width, 1.0);
        assert!(!rim.closed);
        assert!(rim.points.iter().all(|point| point.y <= rect.center().y));
        assert!(layers.iter().all(|shape| !matches!(
            shape,
            egui::Shape::Rect(rect) if rect.stroke != Stroke::NONE
        )));
    }

    #[test]
    fn rounded_gradient_rows_stay_inside_the_corners() {
        let rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(100.0, 60.0));
        let shape = rounded_vertical_gradient(
            rect,
            CornerRadius::same(7),
            Color32::WHITE,
            Color32::BLACK,
            true,
            true,
        );
        let egui::Shape::Mesh(mesh) = shape else {
            panic!("the gradient should be a mesh");
        };
        // The first and last rows are pulled in by the corner radius, while a
        // row in the middle spans the full width.
        let top = &mesh.vertices[..2];
        assert!((top[0].pos.x - 7.0).abs() < 0.01);
        assert!((top[1].pos.x - 93.0).abs() < 0.01);
        let bottom = &mesh.vertices[mesh.vertices.len() - 2..];
        assert!((bottom[0].pos.x - 7.0).abs() < 0.01);
        assert!((bottom[1].pos.x - 93.0).abs() < 0.01);
        let middle = (mesh.vertices.len() / 4) * 2;
        assert!((mesh.vertices[middle].pos.x - 0.0).abs() < 0.01);
        assert!((mesh.vertices[middle + 1].pos.x - 100.0).abs() < 0.01);
    }

    #[test]
    fn cover_uv_preserves_texture_aspect_ratio() {
        let landscape = cover_uv(vec2(1920.0, 1080.0), vec2(1000.0, 1000.0));
        assert!((landscape.width() - 0.5625).abs() < 0.0001);
        assert!((landscape.height() - 1.0).abs() < 0.0001);

        let portrait = cover_uv(vec2(1080.0, 1920.0), vec2(1000.0, 1000.0));
        assert!((portrait.width() - 1.0).abs() < 0.0001);
        assert!((portrait.height() - 0.5625).abs() < 0.0001);
    }

    #[test]
    fn custom_background_renders_the_photo_cover_cropped() {
        let source = image::RgbImage::from_pixel(10, 10, image::Rgb([120, 70, 30]));
        let rendered = render_custom_image(&source, ImageEffect::Plain);
        assert_eq!(rendered.dimensions(), (1920, 1080));
        // A uniform photo stays uniform under the Plain effect.
        assert_eq!(rendered.get_pixel(0, 0), &image::Rgb([120, 70, 30]));
        assert_eq!(rendered.get_pixel(1919, 1079), &image::Rgb([120, 70, 30]));
    }

    #[test]
    fn background_presets_are_custom_media_plus_the_five_dark_themes() {
        let ids: Vec<&str> = BACKGROUND_PRESETS.iter().map(|preset| preset.id).collect();
        assert_eq!(
            ids,
            vec![
                "custom-media",
                "orchid-dusk",
                "ember-dusk",
                "aurora-blobs",
                "light-leak",
                "halo-veil",
            ]
        );
        // Removed theme ids (including ones an older settings.ini may
        // still name) resolve to nothing — the caller falls back to
        // the flat Default look.
        assert!(background_preset("crimson-dither").is_none());
        assert!(background_preset("paper-swirl-default").is_none());
        assert!(background_preset("").is_none());
    }

    #[test]
    fn every_background_preset_decodes() {
        for preset in BACKGROUND_PRESETS
            .iter()
            .filter(|preset| preset.id != "custom-media")
        {
            let bytes = preset
                .jpeg_bytes()
                .unwrap_or_else(|| panic!("{}: poster missing on disk", preset.id));
            let image = image::load_from_memory_with_format(&bytes, image::ImageFormat::Jpeg)
                .unwrap_or_else(|error| panic!("{}: {error}", preset.id));
            assert_eq!(
                (image.width(), image.height()),
                (1920, 1080),
                "{}",
                preset.id
            );
        }
    }

    #[test]
    fn motion_crossfade_is_opaque_before_global_opacity() {
        let ctx = egui::Context::default();
        let previous = ctx.load_texture(
            "previous background frame",
            egui::ColorImage::filled([2, 2], Color32::RED),
            egui::TextureOptions::LINEAR,
        );
        let current = ctx.load_texture(
            "current background frame",
            egui::ColorImage::filled([2, 2], Color32::BLUE),
            egui::TextureOptions::LINEAR,
        );
        let background = Background {
            texture: Some(("orchid-dusk", previous.clone())),
            next_motion_texture: Some(current.clone()),
            ..Default::default()
        };
        let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(200.0, 100.0));
        let output = ctx.run(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ctx| background.paint_layers(ctx, true, 0.5, 0, 0.5, true),
        );
        let previous_index = output
            .shapes
            .iter()
            .position(|shape| {
                matches!(&shape.shape, egui::Shape::Mesh(mesh) if mesh.texture_id == previous.id())
            })
            .expect("previous frame is painted");
        let current_index = output
            .shapes
            .iter()
            .position(|shape| {
                matches!(&shape.shape, egui::Shape::Mesh(mesh) if mesh.texture_id == current.id())
            })
            .expect("current frame is painted");
        assert!(previous_index < current_index);
        let previous_mesh = match &output.shapes[previous_index].shape {
            egui::Shape::Mesh(mesh) => mesh,
            _ => unreachable!(),
        };
        let current_mesh = match &output.shapes[current_index].shape {
            egui::Shape::Mesh(mesh) => mesh,
            _ => unreachable!(),
        };
        assert_eq!(previous_mesh.vertices[0].color, Color32::WHITE);
        assert_eq!(
            current_mesh.vertices[0].color,
            Color32::from_white_alpha(128)
        );

        let canvas = Palette::new(true).canvas;
        let global_fade = Color32::from_rgba_unmultiplied(canvas.r(), canvas.g(), canvas.b(), 128);
        let fade_index = output
            .shapes
            .iter()
            .position(
                |shape| matches!(&shape.shape, egui::Shape::Rect(rect) if rect.fill == global_fade),
            )
            .expect("global opacity is applied after the crossfade");
        assert!(current_index < fade_index);
    }

    #[test]
    fn pending_preset_keeps_the_displayed_texture_until_activation() {
        let ctx = egui::Context::default();
        let old = ctx.load_texture(
            "old background",
            egui::ColorImage::filled([2, 2], Color32::RED),
            egui::TextureOptions::LINEAR,
        );
        let old_id = old.id();
        let mut background = Background {
            texture: Some(("orchid-dusk", old)),
            pending: Some(PendingBackground {
                id: "ember-dusk",
                poster: Some(egui::ColorImage::filled([2, 2], Color32::BLUE)),
                motion: None,
                motion_file: None,
                built_in_loop: false,
            }),
            ..Default::default()
        };

        // Loading the next preset must not release the texture being painted.
        assert!(ctx.tex_manager().read().meta(old_id).is_some());
        assert_eq!(background.texture.as_ref().unwrap().0, "orchid-dusk");

        let new = ctx.load_texture(
            "new background",
            egui::ColorImage::filled([1, 1], Color32::GREEN),
            egui::TextureOptions::LINEAR,
        );
        let new_id = new.id();
        let pending = background.pending.take().unwrap();
        background.activate_pending(pending, new, false, 0);

        let (id, texture) = background.texture.as_ref().unwrap();
        assert_eq!(*id, "ember-dusk");
        assert_eq!(texture.id(), new_id);
        assert!(ctx.tex_manager().read().meta(old_id).is_none());
    }

    #[test]
    fn theme_reveal_clears_the_old_frame_first_near_the_switch() {
        let ctx = egui::Context::default();
        let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(1200.0, 800.0));
        let reveal = Reveal::new(
            &ctx,
            Arc::new(egui::ColorImage::filled([2, 2], Color32::WHITE)),
            screen.right_top(),
        );
        let frame = ctx.run(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ctx| reveal.paint_frame(ctx, 0.33),
        );
        let mesh = frame
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Mesh(mesh) if mesh.texture_id == reveal.previous.id() => Some(mesh),
                _ => None,
            })
            .unwrap();
        let closest = mesh
            .vertices
            .iter()
            .find(|vertex| vertex.pos == screen.right_top())
            .unwrap();
        let farthest = mesh
            .vertices
            .iter()
            .find(|vertex| vertex.pos == screen.left_bottom())
            .unwrap();
        assert_eq!(closest.color.a(), 0);
        assert_eq!(farthest.color.a(), 255);
    }
}
