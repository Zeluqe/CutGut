use eframe::egui::{
    self, pos2, vec2, Align, Align2, Color32, CornerRadius, FontFamily, FontId, Layout, Pos2, Rect,
    Response, RichText, Sense, Shape, Stroke, StrokeKind, Ui, Vec2, WidgetInfo, WidgetType,
};

use crate::i18n::{t, Lang};
use crate::icons::{self, Icon};
use crate::player::PlaybackRate;
use crate::theme::{self, Palette};

pub const TOOLBAR_HEIGHT: f32 = 34.0;
pub(crate) const SETTINGS_CONTROL_HEIGHT: f32 = 28.0;
pub(crate) const SETTINGS_CONTROLS_TAG: &str = "settings_controls";
const TOOLBAR_TINT: f32 = 0.065;
/// Solid destructive fill (the move sheet's Cancel): a deep red with white
/// text, the same in both themes.
const DANGER_SOLID: Color32 = Color32::from_rgb(196, 83, 83);
/// Strong red for the export cancellation and recycle confirmations. Kept
/// separate from `DangerSolid` so existing delete dialogs keep their style.
const DANGER_STRONG: Color32 = Color32::from_rgb(210, 32, 32);
const DANGER_STRONG_HOVER: Color32 = Color32::from_rgb(235, 45, 45);
/// Label and glyph of a destructive glass control: the palette danger is a
/// soft rose, which warns without reading as a delete, so the glass uses a
/// saturated red instead (darker in the light theme, where red on white needs
/// the weight).
fn danger_glass_text(palette: Palette) -> Color32 {
    if palette.dark {
        Color32::from_rgb(255, 108, 102)
    } else {
        Color32::from_rgb(178, 30, 28)
    }
}
/// Height of the editor transport strip, shared by its fill and controls row.
const TRANSPORT_BAND_HEIGHT: f32 = 34.0;
/// Padding of the editor's player surface. Both the transport strip and the
/// preview stage bleed by exactly this much, so their fills meet the
/// neighbouring sections' edges pixel for pixel.
pub(crate) const SURFACE_PADDING: f32 = 5.0;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum BtnKind {
    Primary,
    /// Primary action with ordinary label text and explicit right padding.
    PlainPrimary,
    /// The user's accent colour, reserved for a modal's affirmative action.
    Accent,
    Secondary,
    /// Secondary action with ordinary label text and a little extra right padding.
    PlainSecondary,
    Ghost,
    Danger,
    /// Solid danger fill, for destructive actions that carry the same weight
    /// as the affirmative accent button.
    DangerSolid,
    /// Stronger red for export cancellation and recycle confirmations.
    DangerStrong,
    /// Borderless glass button: a faint white wash that brightens on
    /// hover (used by the audio popover header).
    Glass,
    /// Elegant glass action button: subtle vertical gradient, 1px top highlight,
    /// stronger hover contrast, subtle active depression. Used for primary
    /// export actions.
    GlassActionPrimary,
    /// Semi-transparent dark glass action button: same top highlight, clear
    /// hover in accent color. Used for secondary actions (Export & copy, folder).
    GlassActionSecondary,
    /// The dark glass turned red: a destructive action that keeps the glass
    /// face but reads as a delete at a glance, with a saturating red hover.
    GlassActionDanger,
    /// Barely-there neutral glass: lighter than the dark action face and
    /// without its accent hover, so a shortcut between two actions reads as a
    /// utility rather than a third decision.
    GlassActionQuiet,
}

/// One button in a modal's edge-to-edge action bar.
#[derive(Clone, Copy)]
pub struct ModalAction<'a> {
    pub icon: Icon,
    pub label: &'a str,
    pub kind: BtnKind,
    pub enabled: bool,
}

impl<'a> ModalAction<'a> {
    pub fn new(icon: Icon, label: &'a str, kind: BtnKind) -> Self {
        Self {
            icon,
            label,
            kind,
            enabled: true,
        }
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
}

fn action_color(icon: Icon, palette: Palette) -> Color32 {
    match icon {
        Icon::Trash => palette.danger,
        // The mark is a logo, not an action: it reads as text, not as a link.
        Icon::GitHub => palette.text,
        _ => palette.muted,
    }
}

/// Size of the theme preview drawn in the background-theme picker.
// A true 16:9 thumbnail: wallpapers are wide, and a taller sample reads as
// one instead of as a colour chip.
const PREVIEW_WIDTH: f32 = 48.0;
const PREVIEW_HEIGHT: f32 = 27.0;

/// Small two-state switch between the bar and pie chart of the storage section.
pub fn chart_toggle(ui: &mut Ui, pie: &mut bool, lang: Lang) -> Response {
    let palette = Palette::get(ui);
    let (rect, response) = ui.allocate_exact_size(vec2(52.0, 22.0), Sense::click());
    if response.clicked() {
        *pie = !*pie;
    }
    let slide = ui
        .ctx()
        .animate_bool_with_time(response.id.with("pie"), *pie, 0.18);
    let hovered = response.hovered();
    let painter = ui.painter();
    painter.rect_filled(rect, 6, palette.well);
    let knob = Rect::from_center_size(
        pos2(rect.left() + 13.0 + 26.0 * slide, rect.center().y),
        vec2(24.0, 18.0),
    );
    painter.rect_filled(
        knob,
        5,
        icons::lerp_color(palette.raised, palette.accent, 0.16),
    );
    for (index, icon) in [Icon::BarChart, Icon::PieChart].into_iter().enumerate() {
        let active = (index == 1) == *pie;
        let slot = Rect::from_center_size(
            pos2(rect.left() + 13.0 + 26.0 * index as f32, rect.center().y),
            Vec2::splat(13.0),
        );
        let color = if active {
            palette.text
        } else if hovered {
            palette.muted
        } else {
            palette.muted.gamma_multiply(0.7)
        };
        icons::paint(painter, icon, slot, color, 1.35);
    }
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(t(lang, "storage"))
}

/// Hover highlight used by dropdown rows.
pub fn menu_hover(palette: Palette) -> Color32 {
    icons::lerp_color(
        palette.raised,
        palette.accent,
        if palette.dark { 0.14 } else { 0.08 },
    )
}

/// One row of a dropdown: optional icon, label and a check mark when selected.
pub fn menu_row(ui: &mut Ui, icon: Option<Icon>, label: &str, selected: bool) -> Response {
    menu_row_tinted(ui, icon, label, selected, None)
}

/// Same row, but the glyph and the label carry a colour of their own so that
/// destructive or positive actions read at a glance.
pub fn menu_row_tinted(
    ui: &mut Ui,
    icon: Option<Icon>,
    label: &str,
    selected: bool,
    tint: Option<Color32>,
) -> Response {
    menu_row_sized(ui, icon, label, selected, tint, 30.0, 9.0)
}

pub fn menu_row_sized(
    ui: &mut Ui,
    icon: Option<Icon>,
    label: &str,
    selected: bool,
    tint: Option<Color32>,
    height: f32,
    inset: f32,
) -> Response {
    let palette = Palette::get(ui);
    let text_color = tint.unwrap_or(palette.text);
    let galley =
        ui.painter()
            .layout_no_wrap(label.to_owned(), FontId::proportional(13.0), palette.text);
    let icon_room = if icon.is_some() { 22.0 } else { 0.0 };
    let width = ui
        .available_width()
        .max(8.0 + icon_room + galley.size().x + 28.0);
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    // Inner rows are square: only the menu panel itself carries the 7 px
    // outer radius.
    let radius = 0;
    response.widget_info(|| {
        WidgetInfo::selected(
            WidgetType::SelectableLabel,
            response.enabled(),
            selected,
            label,
        )
    });
    let hovered = response.hovered();
    if selected || hovered {
        ui.painter().rect_filled(
            rect,
            radius,
            if hovered {
                menu_hover(palette)
            } else {
                palette.accent_tint
            },
        );
    }
    let mut x = rect.left() + inset;
    if let Some(icon) = icon {
        let icon_rect = Rect::from_center_size(pos2(x + 7.5, rect.center().y), Vec2::splat(15.0));
        let icon_hover = ui
            .ctx()
            .animate_bool(response.id.with("icon_hover"), response.hovered());
        icons::paint_animated(
            ui.painter(),
            icon,
            icon_rect,
            match (selected, tint) {
                (true, _) => palette.accent,
                (false, Some(tint)) => tint,
                (false, None) => palette.muted,
            },
            1.45,
            icon_hover,
        );
        x += icon_room;
    }
    ui.painter().galley(
        pos2(x, rect.center().y - galley.size().y * 0.5),
        galley,
        text_color,
    );
    if selected {
        let center = pos2(rect.right() - 15.0, rect.center().y);
        ui.painter().add(Shape::line(
            vec![
                center + vec2(-4.0, 0.0),
                center + vec2(-1.0, 3.0),
                center + vec2(4.0, -3.0),
            ],
            Stroke::new(1.5_f32, palette.accent),
        ));
    }
    finish(ui, response, rect, radius)
}

/// Row of the background-theme picker: a small preview of the theme, its name and
/// a check mark on the active one.
pub fn theme_row(
    ui: &mut Ui,
    thumb: Option<&egui::TextureHandle>,
    label: &str,
    selected: bool,
) -> Response {
    let palette = Palette::get(ui);
    let galley =
        ui.painter()
            .layout_no_wrap(label.to_owned(), FontId::proportional(13.0), palette.text);
    // Wide enough for the longest theme name, so the popup grows instead of
    // clipping it.
    let width = ui
        .available_width()
        .max(6.0 + PREVIEW_WIDTH + 12.0 + galley.size().x + 26.0);
    let (rect, response) =
        ui.allocate_exact_size(vec2(width, PREVIEW_HEIGHT + 6.0), Sense::click());
    response.widget_info(|| {
        WidgetInfo::selected(
            WidgetType::SelectableLabel,
            response.enabled(),
            selected,
            label,
        )
    });
    let hovered = response.hovered();
    if selected || hovered {
        ui.painter().rect_filled(
            rect,
            3,
            if hovered {
                menu_hover(palette)
            } else {
                palette.accent_tint
            },
        );
    }
    let preview = Rect::from_min_size(
        pos2(rect.left() + 6.0, rect.center().y - PREVIEW_HEIGHT * 0.5),
        vec2(PREVIEW_WIDTH, PREVIEW_HEIGHT),
    );
    match thumb {
        Some(texture) => {
            egui::Image::new((texture.id(), preview.size()))
                .uv(theme::cover_uv(texture.size_vec2(), preview.size()))
                .corner_radius(4)
                .paint_at(ui, preview);
        }
        None => {
            ui.painter()
                .rect_filled(preview, 4, palette.raised.gamma_multiply(0.9));
            icons::paint(
                ui.painter(),
                Icon::Image,
                Rect::from_center_size(preview.center(), Vec2::splat(13.0)),
                palette.muted,
                1.5,
            );
        }
    }
    ui.painter().galley(
        pos2(
            preview.right() + 12.0,
            rect.center().y - galley.size().y * 0.5,
        ),
        galley,
        palette.text,
    );
    if selected {
        let center = pos2(rect.right() - 15.0, rect.center().y);
        ui.painter().add(Shape::line(
            vec![
                center + vec2(-4.0, 0.0),
                center + vec2(-1.0, 3.0),
                center + vec2(4.0, -3.0),
            ],
            Stroke::new(1.5_f32, palette.accent),
        ));
    }
    finish(ui, response, rect, 3)
}

pub fn animate_menu(ui: &mut Ui) {
    let frame = ui.ctx().cumulative_frame_nr();
    let now = ui.input(|input| input.time);
    let id = ui.id().with("menu_enter");
    let start = ui.data_mut(|data| {
        let start = data
            .get_temp::<(u64, f64)>(id)
            .filter(|(last, _)| frame.saturating_sub(*last) <= 1)
            .map_or(now, |(_, start)| start);
        data.insert_temp(id, (frame, start));
        start
    });
    let remaining = (1.0 - (now - start) as f32 / 0.14).clamp(0.0, 1.0);
    if remaining > 0.0 {
        ui.multiply_opacity(1.0 - 0.28 * remaining);
        ui.add_space(4.0 * remaining * remaining);
        ui.ctx().request_repaint();
    }
}

pub fn borderless_controls(ui: &mut Ui) {
    let visuals = &mut ui.style_mut().visuals.widgets;
    for visual in [
        &mut visuals.inactive,
        &mut visuals.hovered,
        &mut visuals.active,
        &mut visuals.open,
    ] {
        visual.bg_stroke = Stroke::NONE;
    }
}

fn opaque(color: Color32) -> Color32 {
    let [r, g, b, _] = color.to_srgba_unmultiplied();
    Color32::from_rgb(r, g, b)
}

pub fn playback_time(ui: &mut Ui, current: String, total: String, color: Color32) {
    let font = FontId::new(11.0, egui::FontFamily::Monospace);
    let widest = ui.fonts_mut(|fonts| {
        ('0'..='9')
            .max_by(|a, b| {
                fonts
                    .glyph_width(&font, *a)
                    .total_cmp(&fonts.glyph_width(&font, *b))
            })
            .unwrap_or('8')
    });
    let sample: String = total
        .chars()
        .map(|c| if c.is_ascii_digit() { widest } else { c })
        .collect();
    let width = ui
        .painter()
        .layout_no_wrap(format!("{sample} / {sample}"), font.clone(), color)
        .size()
        .x;
    let (rect, response) = ui.allocate_exact_size(vec2(width + 3.0, 28.0), Sense::hover());
    let text = format!("{current} / {total}");
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, &text));
    ui.painter()
        .text(rect.left_center(), Align2::LEFT_CENTER, text, font, color);
}

/// The translucent transport capsule shared by the gallery preview and the
/// editor, so both read as the same piece of hardware.
pub fn capsule_fill() -> Color32 {
    Color32::from_rgba_unmultiplied(18, 20, 26, 175)
}

/// One capsule row with the shared margins and spacing.
pub fn transport_capsule<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::new()
        .fill(capsule_fill())
        .stroke(Stroke::NONE)
        .corner_radius(18)
        .inner_margin(egui::Margin::symmetric(6, 2))
        .show(ui, |ui| {
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                add(ui)
            })
            .inner
        })
        .inner
}

/// Full-width variant for the editor transport. The callback receives the
/// capsule's content row so it can pin the trim group to the exact centre and
/// the frame controls to the right edge while the playback group starts left.
pub fn transport_capsule_full<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui, Rect) -> R) -> R {
    // The editor transport is one continuous strip: the fill spans the full
    // width of the sheet (the same width as the export and audio sections) and
    // bleeds past the row by the panel's own padding, so it meets the timeline
    // above and the export section below instead of leaving pale slivers. The
    // controls keep a small side inset.
    let bleed = SURFACE_PADDING;
    let (rect, _) = ui.allocate_exact_size(
        vec2(ui.available_width(), TRANSPORT_BAND_HEIGHT),
        Sense::hover(),
    );
    // Horizontally the strip matches the export and audio sections, which are
    // one surface padding wider than this row on each side.
    let band = Rect::from_min_max(
        pos2(ui.max_rect().left() - bleed, rect.top() - bleed),
        pos2(ui.max_rect().right() + bleed, rect.bottom() + bleed),
    );
    let inset = 6.0;
    // Near-black and mostly opaque, so the controls read as one continuous
    // strip under the timeline.
    ui.painter().with_clip_rect(band).rect_filled(
        band,
        0,
        Color32::from_rgba_unmultiplied(4, 5, 7, 200),
    );
    let controls = rect.shrink2(vec2(inset, 0.0));
    ui.spacing_mut().item_spacing.x = 5.0;
    let mut row = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(controls)
            .layout(Layout::left_to_right(egui::Align::Center)),
    );
    add(&mut row, controls)
}

pub fn capsule_separator(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(1.0, 18.0), Sense::hover());
    ui.painter().line_segment(
        [
            Pos2::new(rect.center().x, rect.top()),
            Pos2::new(rect.center().x, rect.bottom()),
        ],
        Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 18)),
    );
}

fn capsule_wash(ui: &Ui, response: &Response) -> Color32 {
    let hover = ui
        .ctx()
        .animate_bool(response.id.with("capsule_hover"), response.hovered());
    let pressed = response.is_pointer_button_down_on();
    let alpha = (18.0 * hover + if pressed { 14.0 } else { 0.0 }).min(36.0);
    Color32::from_white_alpha(alpha.round() as u8)
}

fn capsule_finish(ui: &Ui, response: Response, rect: Rect) -> Response {
    capsule_finish_shaped(ui, response, rect, CornerRadius::same(9))
}

fn capsule_finish_shaped(
    ui: &Ui,
    response: Response,
    rect: Rect,
    radius: CornerRadius,
) -> Response {
    if response.has_focus() {
        let palette = Palette::get(ui);
        ui.painter().rect_stroke(
            rect,
            radius,
            Stroke::new(1.5_f32, palette.accent),
            StrokeKind::Inside,
        );
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Transparent icon button for a capsule: only a soft wash on hover/press.
pub fn capsule_icon_button(
    ui: &mut Ui,
    icon: Icon,
    label: &str,
    size: f32,
    active: bool,
) -> Response {
    let palette = Palette::get(ui);
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, response.enabled(), label));
    let hover = ui
        .ctx()
        .animate_bool(response.id.with("icon_hover"), response.hovered());
    let rect = if response.is_pointer_button_down_on() {
        rect.shrink(1.0)
    } else {
        rect
    };
    let fill = if active {
        palette.accent_tint
    } else {
        capsule_wash(ui, &response)
    };
    if active || fill.a() > 0 {
        ui.painter().rect_filled(rect, 9, fill);
    }
    icons::paint_animated(
        ui.painter(),
        icon,
        Rect::from_center_size(rect.center(), Vec2::splat(size * 0.6)),
        if active { palette.accent } else { palette.text },
        1.6,
        hover,
    );
    capsule_finish(ui, response, rect).on_hover_text(label)
}

/// Width [`capsule_label_button`] will occupy, so a transport can centre a
/// group before placing it.
pub fn capsule_label_button_width(ui: &Ui, label: &str) -> f32 {
    let galley =
        ui.painter()
            .layout_no_wrap(label.to_owned(), FontId::proportional(12.5), Color32::WHITE);
    10.0 + 15.0 + 5.0 + galley.size().x + 10.0
}

/// Icon plus text: the editor's trim-playback control inside the same
/// capsule. `rest_fill` is the background painted while the button is idle
/// (transparent for a fully flat control, a faint wash for a raised one).
pub fn capsule_label_button(
    ui: &mut Ui,
    icon: Icon,
    label: &str,
    active: bool,
    radius: CornerRadius,
    rest_fill: Color32,
) -> Response {
    let palette = Palette::get(ui);
    let galley =
        ui.painter()
            .layout_no_wrap(label.to_owned(), FontId::proportional(12.5), palette.text);
    let width = capsule_label_button_width(ui, label);
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 34.0), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, response.enabled(), label));
    let fill = if active {
        palette.accent_tint
    } else {
        // Hover adds to the resting wash instead of replacing it, so the
        // raised button visibly brightens under the pointer.
        let wash = capsule_wash(ui, &response);
        if wash.a() > 0 {
            Color32::from_rgba_unmultiplied(
                wash.r(),
                wash.g(),
                wash.b(),
                (wash.a() as u16 + rest_fill.a() as u16).min(255) as u8,
            )
        } else {
            rest_fill
        }
    };
    if active || fill.a() > 0 {
        ui.painter().rect_filled(rect, radius, fill);
    }
    let ink = if active { palette.accent } else { palette.text };
    icons::paint(
        ui.painter(),
        icon,
        Rect::from_center_size(pos2(rect.left() + 17.5, rect.center().y), Vec2::splat(14.0)),
        ink,
        1.5,
    );
    ui.painter().galley(
        pos2(rect.left() + 30.0, rect.center().y - galley.size().y * 0.5),
        galley,
        ink,
    );
    capsule_finish_shaped(ui, response, rect, radius).on_hover_text(label)
}

/// Width [`capsule_trim_point`] will occupy.
pub fn capsule_trim_point_width(ui: &Ui, label: &str, time: &str) -> f32 {
    let time_width = ui
        .painter()
        .layout_no_wrap(time.to_owned(), FontId::monospace(11.0), Color32::WHITE)
        .size()
        .x;
    let label_width = ui
        .painter()
        .layout_no_wrap(label.to_owned(), FontId::proportional(9.5), Color32::WHITE)
        .size()
        .x;
    8.0 + 14.0 + 4.0 + label_width + 5.0 + time_width + 8.0
}

/// IN/OUT marker in the capsule language: a coloured glyph and time, tinted
/// with the marker's own green/red so the two ends read at a glance.
pub fn capsule_trim_point(
    ui: &mut Ui,
    icon: Icon,
    label: &str,
    time: &str,
    hint: &str,
    radius: CornerRadius,
) -> Response {
    let palette = Palette::get(ui);
    let color = if matches!(icon, Icon::MarkIn) {
        palette.good
    } else {
        palette.danger
    };
    let time_font = FontId::monospace(11.0);
    let label_font = FontId::proportional(9.5);
    let label_width = ui
        .painter()
        .layout_no_wrap(label.to_owned(), label_font.clone(), color)
        .size()
        .x;
    let width = capsule_trim_point_width(ui, label, time);
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 34.0), Sense::click());
    response.widget_info(|| {
        WidgetInfo::labeled(
            WidgetType::Button,
            response.enabled(),
            format!("{hint} · {time}"),
        )
    });
    ui.painter().rect_filled(
        rect,
        radius,
        Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 34),
    );
    let fill = capsule_wash(ui, &response);
    if fill.a() > 0 {
        ui.painter().rect_filled(rect, radius, fill);
    }
    icons::paint(
        ui.painter(),
        icon,
        Rect::from_center_size(pos2(rect.left() + 15.0, rect.center().y), Vec2::splat(14.0)),
        color,
        1.5,
    );
    let x = rect.left() + 26.0;
    ui.painter().text(
        pos2(x, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        label_font,
        color,
    );
    ui.painter().text(
        pos2(x + label_width + 5.0, rect.center().y),
        Align2::LEFT_CENTER,
        time,
        time_font,
        palette.text,
    );
    capsule_finish_shaped(ui, response, rect, radius).on_hover_text(hint)
}

/// Playback-rate selector in capsule form, shared by both transports.
pub fn capsule_speed(ui: &mut Ui, rate: &mut PlaybackRate, lang: Lang) -> bool {
    let palette = Palette::get(ui);
    let previous = *rate;
    let text_font = FontId::proportional(13.0);
    let text_width = ui
        .painter()
        .layout_no_wrap(rate.label().to_string(), text_font.clone(), palette.text)
        .size()
        .x;
    let width = 8.0 + text_width + 8.0 + 8.0 + 8.0;
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 28.0), Sense::click());
    let label = t(lang, "playback_speed");
    response.widget_info(|| WidgetInfo::labeled(WidgetType::ComboBox, response.enabled(), label));
    let fill = capsule_wash(ui, &response);
    if fill.a() > 0 {
        ui.painter().rect_filled(rect, 9, fill);
    }
    ui.painter().text(
        Pos2::new(rect.left() + 8.0, rect.center().y),
        Align2::LEFT_CENTER,
        rate.label(),
        text_font,
        palette.text,
    );
    let arrow = Pos2::new(rect.left() + 8.0 + text_width + 8.0 + 4.0, rect.center().y);
    ui.painter().add(egui::Shape::convex_polygon(
        vec![
            arrow + Vec2::new(-4.0, -2.0),
            arrow + Vec2::new(4.0, -2.0),
            arrow + Vec2::new(0.0, 3.0),
        ],
        palette.text,
        Stroke::NONE,
    ));
    let row_width = PlaybackRate::OPTIONS
        .iter()
        .map(|rate| {
            ui.painter()
                .layout_no_wrap(
                    rate.label().to_string(),
                    FontId::proportional(13.0),
                    palette.text,
                )
                .size()
                .x
        })
        .fold(0.0_f32, f32::max)
        + 26.0;
    let popup = egui::Popup::menu(&response).width(row_width + 8.0).gap(3.0);
    glass_menu_padded(popup, 4, |ui| {
        ui.set_width(row_width);
        animate_menu(ui);
        for option in PlaybackRate::OPTIONS {
            if choice_sized(ui, option.label(), *rate == option, row_width).clicked() {
                *rate = option;
                ui.close();
            }
        }
    });
    capsule_finish(ui, response, rect).on_hover_text(label);
    *rate != previous
}

/// Mute button, slider and percentage in the capsule's own transparent
/// language. Returns `true` when the volume changed.
pub fn capsule_volume(
    ui: &mut Ui,
    volume: &mut Volume,
    lang: Lang,
    slider_width: f32,
    show_percent: bool,
) -> bool {
    let palette = Palette::get(ui);
    let before = volume.percent();
    let mut percent = before;
    ui.horizontal_centered(|ui| {
        ui.spacing_mut().item_spacing.x = 5.0;
        let muted = percent == 0.0;
        let label = t(lang, if muted { "unmute" } else { "mute" });
        let (rect, response) = ui.allocate_exact_size(Vec2::new(24.0, 28.0), Sense::click());
        if response.clicked() {
            volume.toggle_mute();
            percent = volume.percent();
        }
        response.widget_info(|| {
            WidgetInfo::selected(WidgetType::Checkbox, response.enabled(), muted, label)
        });
        let progress = ui
            .ctx()
            .animate_bool(response.id.with("mute"), percent == 0.0);
        let fill = capsule_wash(ui, &response);
        if fill.a() > 0 {
            ui.painter().rect_filled(rect, 8, fill);
        }
        let speaker = Rect::from_center_size(rect.center(), Vec2::splat(19.0));
        icons::speaker(
            ui.painter(),
            speaker,
            palette.text,
            1.5,
            progress,
            icons::speaker_waves(percent),
        );
        capsule_finish(ui, response, rect).on_hover_text(label);

        let volume_label = t(lang, "volume");
        let slider = thin_slider(
            ui,
            &mut percent,
            0.0,
            100.0,
            slider_width,
            palette.control_accent,
        );
        slider
            .widget_info(|| WidgetInfo::slider(slider.enabled(), f64::from(percent), volume_label));
        // The wheel over the slider nudges the volume: 5% a step, 1% with
        // Shift for the exact level.
        if slider.hovered() {
            let (scroll, shift) =
                ui.input(|input| (input.raw_scroll_delta.y, input.modifiers.shift));
            if scroll != 0.0 {
                let step = if shift { 1.0 } else { 5.0 };
                percent = (percent + scroll.signum() * step).clamp(0.0, 100.0);
            }
        }
        if slider.dragged() {
            drag_value_bubble(ui, slider.rect, percent / 100.0, &format!("{percent:.0}%"));
        }
        slider.on_hover_text(volume_label);
        if show_percent {
            ui.add_sized(
                [32.0, 22.0],
                egui::Label::new(
                    theme::mono(format!("{:>3.0}%", percent))
                        .size(11.0)
                        .color(palette.muted),
                ),
            );
        }
    });
    volume.set_percent(percent);
    volume.percent() != before
}

#[derive(Default)]
pub struct PreviewPress {
    held: bool,
    dragged: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum PreviewAction {
    None,
    Click,
    Drag,
    Hold(PlaybackRate),
    Release,
}

impl PreviewPress {
    pub fn update(
        &mut self,
        response: &Response,
        image: Option<Rect>,
        enabled: bool,
    ) -> PreviewAction {
        const HOLD_DELAY: f64 = 0.22;
        let (press, origin, position, age, down) = response.ctx.input(|input| {
            let pointer = &input.pointer;
            (
                pointer.primary_pressed(),
                pointer.press_origin(),
                pointer.interact_pos(),
                input.time - pointer.press_start_time().unwrap_or(input.time),
                pointer.primary_down() && input.focused,
            )
        });
        if press {
            *self = Self::default();
        }
        if !down || !enabled {
            let previous = std::mem::take(self);
            return if previous.held {
                PreviewAction::Release
            } else if enabled && !previous.dragged && response.clicked() {
                PreviewAction::Click
            } else {
                PreviewAction::None
            };
        }
        if self.held || self.dragged || !response.is_pointer_button_down_on() {
            return PreviewAction::None;
        }
        let (Some(origin), Some(position)) = (origin, position) else {
            return PreviewAction::None;
        };
        if origin.distance(position) > 7.0 && response.dragged_by(egui::PointerButton::Primary) {
            self.dragged = true;
            return PreviewAction::Drag;
        }
        if let Some(image) = image.filter(|image| image.contains(origin)) {
            if age >= HOLD_DELAY {
                self.held = true;
                let rate = if origin.x < image.center().x {
                    PlaybackRate::Half
                } else {
                    PlaybackRate::Double
                };
                return PreviewAction::Hold(rate);
            }
            response
                .ctx
                .request_repaint_after(std::time::Duration::from_secs_f64(HOLD_DELAY - age));
        }
        PreviewAction::None
    }

    pub fn cancel(&mut self) -> bool {
        std::mem::take(self).held
    }
}

pub fn language_picker(ui: &mut Ui, lang: &mut Lang) -> bool {
    let palette = Palette::get(ui);
    let in_settings = settings_controls(ui);
    let height = if in_settings {
        SETTINGS_CONTROL_HEIGHT
    } else {
        TOOLBAR_HEIGHT
    };
    let (rect, response) = ui.allocate_exact_size(vec2(78.0, height), Sense::click());
    response.widget_info(|| {
        let mut info = WidgetInfo::labeled(
            WidgetType::ComboBox,
            response.enabled(),
            t(*lang, "language"),
        );
        info.current_text_value = Some(lang.native_name().into());
        info
    });
    let popup = egui::Popup::menu(&response).width(146.0);
    let open = popup.is_open();
    let painter = ui.painter();
    if in_settings {
        settings_dropdown_frame(ui, rect, &response, open);
    } else {
        let fill = icons::lerp_color(
            palette.panel,
            palette.raised,
            if open { 1.0 } else { hover(ui, &response) },
        );
        painter.rect(
            rect,
            4,
            fill,
            Stroke::new(1.0_f32, palette.line),
            StrokeKind::Inside,
        );
    }
    flag(painter, pos2(rect.left() + 17.0, rect.center().y), *lang);
    painter.text(
        pos2(rect.left() + 34.0, rect.center().y),
        Align2::LEFT_CENTER,
        lang.code().to_ascii_uppercase(),
        FontId::proportional(12.0),
        palette.text,
    );
    let chevron = pos2(rect.right() - 12.0, rect.center().y);
    let direction = if open { -1.0 } else { 1.0 };
    painter.add(Shape::line(
        vec![
            chevron + vec2(-3.0, -1.5 * direction),
            chevron + vec2(0.0, 1.5 * direction),
            chevron + vec2(3.0, -1.5 * direction),
        ],
        Stroke::new(1.35_f32, palette.muted),
    ));
    let selected = glass_menu(popup, |ui| {
        ui.set_min_width(136.0);
        let mut picked = None;
        for option in Lang::ALL {
            let (row, response) =
                ui.allocate_exact_size(vec2(ui.available_width(), 23.0), Sense::click());
            let current = option == *lang;
            response.widget_info(|| {
                WidgetInfo::selected(
                    WidgetType::SelectableLabel,
                    response.enabled(),
                    current,
                    option.native_name(),
                )
            });
            let painter = ui.painter();
            if current || response.hovered() {
                painter.rect_filled(
                    row,
                    3,
                    if response.hovered() {
                        menu_hover(palette)
                    } else {
                        palette.accent_tint
                    },
                );
            }
            flag(painter, pos2(row.left() + 17.0, row.center().y), option);
            painter.text(
                pos2(row.left() + 34.0, row.center().y),
                Align2::LEFT_CENTER,
                option.native_name(),
                FontId::proportional(13.0),
                palette.text,
            );
            if current {
                let center = pos2(row.right() - 13.0, row.center().y);
                painter.add(Shape::line(
                    vec![
                        center + vec2(-4.0, 0.0),
                        center + vec2(-1.0, 3.0),
                        center + vec2(4.0, -3.0),
                    ],
                    Stroke::new(1.5_f32, palette.accent),
                ));
            }
            if finish(ui, response, row, 3).clicked() {
                picked = Some(option);
            }
        }
        picked
    })
    .and_then(|result| result.inner);
    finish(ui, response, rect, 4).on_hover_text(t(*lang, "language"));
    if let Some(option) = selected.filter(|option| option != lang) {
        *lang = option;
        true
    } else {
        false
    }
}

fn flag(painter: &egui::Painter, center: egui::Pos2, lang: Lang) {
    let rect = Rect::from_center_size(center, vec2(22.0, 14.0));
    match lang {
        Lang::Pl => {
            painter.rect_filled(rect, 2, Color32::from_rgb(250, 250, 250));
            let bottom = Rect::from_min_max(pos2(rect.left(), center.y), rect.max);
            painter.rect_filled(
                bottom,
                CornerRadius {
                    sw: 2,
                    se: 2,
                    ..CornerRadius::ZERO
                },
                Color32::from_rgb(220, 20, 60),
            );
        }
        Lang::En => {
            painter.rect_filled(rect, 2, Color32::from_rgb(1, 33, 105));
            let clipped = painter.with_clip_rect(rect);
            let diagonals = [
                [rect.left_top(), rect.right_bottom()],
                [rect.right_top(), rect.left_bottom()],
            ];
            for diagonal in diagonals {
                clipped.line_segment(diagonal, Stroke::new(3.1_f32, Color32::WHITE));
            }
            let red = Color32::from_rgb(200, 16, 46);
            for (index, diagonal) in diagonals.into_iter().enumerate() {
                let shift = if index == 0 { 0.6 } else { -0.6 };
                for (start, end, offset) in
                    [(diagonal[0], center, shift), (center, diagonal[1], -shift)]
                {
                    clipped.line_segment(
                        [start + vec2(0.0, offset), end + vec2(0.0, offset)],
                        Stroke::new(1.0_f32, red),
                    );
                }
            }
            for (width, color) in [(4.8_f32, Color32::WHITE), (2.8, red)] {
                clipped.hline(rect.x_range(), center.y, Stroke::new(width, color));
                clipped.vline(center.x, rect.y_range(), Stroke::new(width, color));
            }
        }
    }
    painter.rect_stroke(
        rect,
        2,
        Stroke::new(1.0_f32, Color32::from_black_alpha(60)),
        StrokeKind::Inside,
    );
}

pub fn icon_button(
    ui: &mut Ui,
    icon: Icon,
    label: &str,
    kind: BtnKind,
    min_width: f32,
) -> Response {
    icon_button_sized(ui, icon, label, kind, min_width, 0.0)
}

/// Same button with an explicit height, so a primary action and the ghost next
/// to it can share one row height. A height of 0 keeps the context default.
pub fn icon_button_sized(
    ui: &mut Ui,
    icon: Icon,
    label: &str,
    kind: BtnKind,
    min_width: f32,
    height: f32,
) -> Response {
    let palette = Palette::get(ui);
    let in_settings = settings_controls(ui);
    let font = FontId::proportional(13.0);
    let uses_gradient = matches!(
        kind,
        BtnKind::Primary | BtnKind::Accent | BtnKind::Secondary
    );
    let text_width = if uses_gradient {
        gradient_text_width(ui.painter(), label, font.clone(), GRADIENT_TRACKING)
    } else {
        ui.painter()
            .layout_no_wrap(label.to_owned(), font.clone(), palette.text)
            .size()
            .x
    };
    // Inside the settings dialog the icon sits close to its label: 12px on
    // the left, a 16px glyph, a 5px gap and 15px on the right.
    let roomy = in_settings || height > 0.0;
    let extra_right = if matches!(kind, BtnKind::PlainSecondary | BtnKind::PlainPrimary) {
        5.0
    } else {
        0.0
    };
    let base_width = if roomy { 48.0 } else { 45.0 };
    let width = text_width + base_width + extra_right;
    let size = vec2(
        width.max(min_width),
        if height > 0.0 {
            height
        } else if in_settings {
            SETTINGS_CONTROL_HEIGHT
        } else {
            TOOLBAR_HEIGHT
        },
    );
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, response.enabled(), label));
    let t = hover(ui, &response);
    // Flat controls everywhere: no bevel and no hairline. The settings page
    // keeps its glass wash; modals and the rest of the app use the shared
    // sheet palette.
    let (fill, text, hover_fill) = match kind {
        BtnKind::Primary | BtnKind::PlainPrimary if response.enabled() => (
            palette.control_accent,
            Color32::WHITE,
            icons::lerp_color(palette.control_accent, Color32::WHITE, 0.08),
        ),
        BtnKind::Primary | BtnKind::PlainPrimary => (palette.raised, palette.muted, palette.raised),
        BtnKind::Accent => (
            palette.control_accent,
            Color32::WHITE,
            icons::lerp_color(palette.control_accent, Color32::WHITE, 0.12),
        ),
        BtnKind::Danger => (
            icons::lerp_color(theme::modal::control(palette), palette.danger, 0.18),
            palette.danger,
            icons::lerp_color(theme::modal::control_hover(palette), palette.danger, 0.22),
        ),
        BtnKind::DangerSolid => (
            DANGER_SOLID,
            Color32::WHITE,
            icons::lerp_color(DANGER_SOLID, Color32::WHITE, 0.10),
        ),
        BtnKind::DangerStrong => (DANGER_STRONG, Color32::WHITE, DANGER_STRONG_HOVER),
        BtnKind::Ghost => (
            Color32::TRANSPARENT,
            palette.muted,
            Color32::from_white_alpha(10),
        ),
        BtnKind::Glass => (
            Color32::from_white_alpha(20),
            palette.text,
            Color32::from_white_alpha(30),
        ),
        // The two glass actions are painted by `glass_action` below, which
        // owns the wash, the top rim and the pressed inset. Here we only name
        // the label colour: white on the accent wash, soft light on the dark
        // glass.
        BtnKind::GlassActionPrimary => (Color32::TRANSPARENT, Color32::WHITE, Color32::TRANSPARENT),
        BtnKind::GlassActionSecondary => (
            Color32::TRANSPARENT,
            if palette.dark {
                Color32::from_white_alpha(208)
            } else {
                palette.text
            },
            Color32::TRANSPARENT,
        ),
        BtnKind::GlassActionDanger => (
            Color32::TRANSPARENT,
            danger_glass_text(palette),
            Color32::TRANSPARENT,
        ),
        _ => (
            theme::modal::control(palette),
            palette.text,
            theme::modal::control_hover(palette),
        ),
    };
    let hover_strength = if response.is_pointer_button_down_on() {
        1.0
    } else {
        t
    };
    // In the settings dialog every control is glass: a translucent wash and
    // no border at all - except the primary, which is painted solid.
    let fill = if in_settings && kind != BtnKind::Ghost && kind != BtnKind::Glass {
        let lit = if response.is_pointer_button_down_on() {
            1.0
        } else {
            t
        };
        if matches!(kind, BtnKind::Primary | BtnKind::PlainPrimary) {
            icons::lerp_color(palette.control_accent, Color32::WHITE, 0.07 * lit)
        } else {
            settings_glass(palette, lit)
        }
    } else if glass_action(kind) {
        // Handled by `glass_action` below, which needs the pressed state
        // before it can pick the rect it paints into.
        fill
    } else {
        icons::lerp_color(fill, hover_fill, hover_strength * 0.85)
    };
    let painter = ui.painter();
    let radius = ui.visuals().widgets.inactive.corner_radius;
    // A pressed action sinks by one pixel: the inset shows the surface under
    // it on the top edge, which is the cheapest honest "pushed" cue.
    let rect = if glass_action(kind) && response.is_pointer_button_down_on() {
        rect.shrink(1.0)
    } else {
        rect
    };
    if glass_action(kind) {
        glass_action_paint(ui, rect, kind, palette, t, response.enabled());
    } else {
        painter.rect_filled(rect, radius, fill);
    }
    let (icon_rect, text_x) = if roomy {
        (
            Rect::from_center_size(pos2(rect.left() + 20.0, rect.center().y), Vec2::splat(16.0)),
            rect.left() + 33.0,
        )
    } else {
        let start = rect.center().x - (text_width + 24.0 + extra_right) * 0.5;
        (
            Rect::from_center_size(pos2(start + 8.0, rect.center().y), Vec2::splat(16.0)),
            start + 24.0,
        )
    };
    let icon_color = if kind != BtnKind::Ghost || !response.enabled() {
        if matches!(kind, BtnKind::Secondary | BtnKind::PlainSecondary) {
            icons::lerp_color(action_color(icon, palette), palette.text, 0.55)
        } else {
            text
        }
    } else {
        action_color(icon, palette)
    };
    icons::paint_animated(painter, icon, icon_rect, icon_color, 1.6, t);
    match kind {
        // Action labels read as lit signage: not flat white, but an accent
        // that warms to white down the cap height, a touch bolder and with
        // a little tracking.
        BtnKind::Primary | BtnKind::Accent | BtnKind::Secondary => gradient_text(
            painter,
            pos2(text_x, rect.center().y),
            Align2::LEFT_CENTER,
            label,
            font,
            (palette.accent, Color32::WHITE),
            GRADIENT_TRACKING,
        ),
        _ => {
            painter.text(
                pos2(text_x, rect.center().y),
                Align2::LEFT_CENTER,
                label,
                font,
                text,
            );
        }
    };
    finish_shaped(ui, response, rect, radius)
}

fn glass_action(kind: BtnKind) -> bool {
    matches!(
        kind,
        BtnKind::GlassActionPrimary
            | BtnKind::GlassActionSecondary
            | BtnKind::GlassActionDanger
            | BtnKind::GlassActionQuiet
    )
}

/// The shared glass action paint: a vertical wash, one hairline rim along the
/// top edge only, and an accent veil on hover. No outline anywhere, so the
/// button reads as a pane of coloured glass instead of a framed control.
fn glass_action_paint(
    ui: &Ui,
    rect: Rect,
    kind: BtnKind,
    palette: Palette,
    lit: f32,
    enabled: bool,
) {
    let radius = ui.visuals().widgets.inactive.corner_radius;
    glass_action_paint_shaped(ui, rect, kind, palette, lit, enabled, radius);
}

/// Same wash and top rim, but with the caller's corners: a tab resting on the
/// picture edge squares off its bottom while the top stays rounded.
fn glass_action_paint_shaped(
    ui: &Ui,
    rect: Rect,
    kind: BtnKind,
    palette: Palette,
    lit: f32,
    enabled: bool,
    radius: CornerRadius,
) {
    let painter = ui.painter();
    let lit = if enabled { lit } else { 0.0 };
    let (top, bottom) = glass_action_wash(kind, palette, lit);
    painter.add(theme::vertical_wash(rect, radius, top, bottom));
    painter.add(top_rim(
        rect,
        radius.nw as f32,
        glass_action_rim(kind, palette, lit),
    ));
}

/// The two ends of the glass wash, split out from the painting so the
/// direction of the light and the hover response can be asserted in a test.
fn glass_action_wash(kind: BtnKind, palette: Palette, lit: f32) -> (Color32, Color32) {
    match kind {
        // Accent glass: the top is the accent lifted toward white, the bottom
        // is the accent pushed down, so the face reads lit from above.
        BtnKind::GlassActionPrimary => {
            let base = if palette.dark {
                palette.control_accent
            } else {
                icons::lerp_color(palette.control_accent, palette.text, 0.12)
            };
            (
                icons::lerp_color(base, Color32::WHITE, 0.13 + 0.07 * lit),
                icons::lerp_color(base, Color32::BLACK, 0.18 - 0.07 * lit),
            )
        }
        // Red glass: the same translucent ink as the secondary action, dyed
        // toward a saturated red that deepens under the pointer, so deleting
        // reads as destructive without turning into a solid red slab.
        BtnKind::GlassActionDanger => {
            let (base, hover) = if palette.dark {
                (
                    Color32::from_rgba_unmultiplied(74, 30, 32, 214),
                    Color32::from_rgba_unmultiplied(142, 42, 44, 232),
                )
            } else {
                (
                    Color32::from_rgba_unmultiplied(255, 243, 242, 236),
                    Color32::from_rgba_unmultiplied(255, 216, 214, 246),
                )
            };
            let face = icons::lerp_color(base, hover, lit);
            let lift = if palette.dark {
                Color32::WHITE
            } else {
                Color32::BLACK
            };
            (
                icons::lerp_color(face, lift, 0.08 + 0.05 * lit),
                icons::lerp_color(face, lift, 0.0),
            )
        }
        // Quiet glass: the same ink without any accent, only a little
        // lighter, so it separates from the actions around it instead of
        // competing with them.
        BtnKind::GlassActionQuiet => {
            let (base, hover) = if palette.dark {
                (Color32::from_white_alpha(14), Color32::from_white_alpha(30))
            } else {
                (Color32::from_black_alpha(9), Color32::from_black_alpha(20))
            };
            let face = icons::lerp_color(base, hover, lit);
            (face, face)
        }
        // Dark glass: a translucent ink wash that keeps whatever the sheet
        // paints underneath visible, lifting under the pointer. The hover is
        // a cooler tint of the same glass, never the raw accent, so the
        // button cannot read as a flat, framed control.
        _ => {
            let (base, hover) = if palette.dark {
                (
                    Color32::from_rgba_unmultiplied(38, 41, 48, 214),
                    Color32::from_rgba_unmultiplied(56, 64, 82, 224),
                )
            } else {
                (
                    Color32::from_rgba_unmultiplied(247, 248, 251, 236),
                    Color32::from_rgba_unmultiplied(228, 236, 252, 242),
                )
            };
            let face = icons::lerp_color(base, hover, lit);
            let lift = if palette.dark {
                Color32::WHITE
            } else {
                Color32::BLACK
            };
            (
                icons::lerp_color(face, lift, 0.15 - 0.03 * lit),
                icons::lerp_color(face, lift, 0.0),
            )
        }
    }
}

/// The one-pixel light line that sits on the top edge only: the glass has no
/// other edge, which is what keeps the buttons free of a full outline.
fn glass_action_rim(kind: BtnKind, palette: Palette, lit: f32) -> Color32 {
    if kind == BtnKind::GlassActionDanger {
        return if palette.dark {
            Color32::from_rgba_unmultiplied(255, 138, 132, 90 + (50.0 * lit) as u8)
        } else {
            Color32::from_rgba_unmultiplied(196, 70, 64, 130)
        };
    }
    if palette.dark {
        Color32::from_white_alpha(45 + (15.0 * lit) as u8)
    } else {
        Color32::from_white_alpha(150)
    }
}

/// A one-pixel light line hugging the top edge and the upper half of both
/// corners of `rect`.
fn top_rim(rect: Rect, radius: f32, color: Color32) -> Shape {
    let rect = rect.shrink(0.5);
    let radius = radius
        .max(0.0)
        .min(rect.width() * 0.5)
        .min(rect.height() * 0.5);
    let steps = 6;
    let left = pos2(rect.left() + radius, rect.top() + radius);
    let right = pos2(rect.right() - radius, rect.top() + radius);
    let mut points = Vec::with_capacity(steps * 2 + 2);
    for step in 0..=steps {
        let angle = std::f32::consts::PI + std::f32::consts::FRAC_PI_2 * step as f32 / steps as f32;
        points.push(left + vec2(angle.cos(), angle.sin()) * radius);
    }
    for step in 0..=steps {
        let angle =
            std::f32::consts::PI * 1.5 + std::f32::consts::FRAC_PI_2 * step as f32 / steps as f32;
        points.push(right + vec2(angle.cos(), angle.sin()) * radius);
    }
    Shape::line(points, Stroke::new(1.0_f32, color))
}

const GRADIENT_TRACKING: f32 = 1.5;
const GRADIENT_BOLD_OFFSET: f32 = 0.4;
// Galley advance width does not include glyph overhang or antialiasing.
const GRADIENT_TEXT_SAFETY: f32 = 1.0;

fn gradient_layout_job(text: &str, font: FontId, tracking: f32) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    job.append(
        text,
        0.0,
        egui::TextFormat {
            font_id: font,
            color: Color32::PLACEHOLDER,
            extra_letter_spacing: tracking,
            ..Default::default()
        },
    );
    job
}

fn gradient_text_width(painter: &egui::Painter, text: &str, font: FontId, tracking: f32) -> f32 {
    painter
        .layout_job(gradient_layout_job(text, font, tracking))
        .size()
        .x
        + GRADIENT_BOLD_OFFSET
        + GRADIENT_TEXT_SAFETY
}

/// Paints text with a vertical gradient, a hair of faux bold and extra
/// tracking. egui has no gradient text, so the galley is painted band by band
/// under a matching clip; the double pass fakes the weight the single Geist
/// face cannot provide.
pub fn gradient_text(
    painter: &egui::Painter,
    pos: Pos2,
    align: Align2,
    text: &str,
    font: FontId,
    fade: (Color32, Color32),
    tracking: f32,
) {
    let (from, to) = fade;
    let galley = painter.layout_job(gradient_layout_job(text, font, tracking));
    let rect = align.anchor_size(pos, galley.size());
    let height = galley.size().y.max(1.0);
    let bands = (height.round() as usize).clamp(2, 16);
    for band in 0..bands {
        let t0 = band as f32 / bands as f32;
        let t1 = (band + 1) as f32 / bands as f32;
        let strip = Rect::from_min_max(
            pos2(rect.left() - 1.0, rect.top() + height * t0),
            pos2(rect.right() + 1.0, rect.top() + height * t1),
        );
        let clip = painter.clip_rect().intersect(strip);
        if clip.width() <= 0.0 || clip.height() <= 0.0 {
            continue;
        }
        let color = icons::lerp_color(from, to, (t0 + t1) * 0.5);
        let band_painter = painter.with_clip_rect(clip);
        band_painter.galley(rect.min, galley.clone(), color);
        band_painter.galley(
            rect.min + vec2(GRADIENT_BOLD_OFFSET, 0.0),
            galley.clone(),
            color,
        );
    }
}

/// A label-only button, used inside the folder bar where three icons would
/// shout louder than the path they belong to.
/// The shared modal sheet: one body tone, one 7 px radius and no border.
pub fn modal_frame(palette: Palette) -> egui::Frame {
    egui::Frame::new()
        .fill(theme::modal::body(palette))
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(theme::modal::RADIUS))
        .inner_margin(egui::Margin::ZERO)
        .shadow(egui::Shadow::default())
}

/// One dimming strength for every modal, so a dialog never reads as a
/// lighter layer than its neighbour.
pub fn modal_backdrop(palette: Palette) -> Color32 {
    Color32::from_black_alpha(if palette.dark { 150 } else { 92 })
}

/// A modal with the shared sheet frame and backdrop.
pub fn modal(id: impl std::hash::Hash, palette: Palette) -> egui::Modal {
    egui::Modal::new(egui::Id::new(id))
        .frame(modal_frame(palette))
        .backdrop_color(modal_backdrop(palette))
}

/// Header data waiting for the sheet's final width. The body can widen the
/// modal after the header is placed, so painting is deferred to the footer.
#[derive(Clone)]
struct PendingHeader {
    shape: egui::layers::ShapeIdx,
    rect: Rect,
    icon: Icon,
    title: String,
    trailing: Option<String>,
    /// Draw the trailing text as a count pill instead of plain right-aligned
    /// text.
    pill: bool,
}

/// Full-width header strip. Top corners follow the sheet, bottom corners are
/// square so the strip meets the body without a seam or a hairline.
pub fn modal_header(ui: &mut Ui, icon: Icon, title: &str, trailing: Option<&str>) {
    modal_header_sized(ui, icon, title, trailing, theme::modal::HEADER_HEIGHT);
}

/// Header whose trailing text sits in a rounded count pill rather than as
/// plain right-aligned text.
pub fn modal_header_pill(ui: &mut Ui, icon: Icon, title: &str, trailing: &str) {
    modal_header_impl(
        ui,
        icon,
        title,
        Some(trailing),
        theme::modal::HEADER_HEIGHT,
        true,
    );
}

/// Header strip with an explicit height, for sheets that need a taller band
/// than the shared modal chrome.
pub fn modal_header_sized(
    ui: &mut Ui,
    icon: Icon,
    title: &str,
    trailing: Option<&str>,
    height: f32,
) {
    modal_header_impl(ui, icon, title, trailing, height, false);
}

fn modal_header_impl(
    ui: &mut Ui,
    icon: Icon,
    title: &str,
    trailing: Option<&str>,
    height: f32,
    pill: bool,
) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let shape = ui.painter().add(egui::Shape::Noop);
    let id = ui.id().with("modal_header");
    ui.data_mut(|data| {
        data.insert_temp(
            id,
            Some(PendingHeader {
                shape,
                rect,
                icon,
                title: title.to_owned(),
                trailing: trailing.map(str::to_owned),
                pill,
            }),
        );
    });
}

fn flush_modal_header(ui: &mut Ui) {
    let id = ui.id().with("modal_header");
    let Some(Some(pending)) = ui.data_mut(|data| data.remove_temp::<Option<PendingHeader>>(id))
    else {
        return;
    };
    let palette = Palette::get(ui);
    let width = ui
        .min_rect()
        .width()
        .max(ui.available_width())
        .max(pending.rect.width());
    let rect = Rect::from_min_size(pending.rect.min, vec2(width, pending.rect.height()));
    let painter = ui.painter();
    painter.set(
        pending.shape,
        egui::Shape::rect_filled(
            rect,
            CornerRadius {
                nw: theme::modal::RADIUS,
                ne: theme::modal::RADIUS,
                sw: 0,
                se: 0,
            },
            theme::modal::header(palette),
        ),
    );
    let icon_rect =
        Rect::from_center_size(pos2(rect.left() + 22.0, rect.center().y), Vec2::splat(16.0));
    icons::paint(painter, pending.icon, icon_rect, palette.accent, 1.5);
    painter.text(
        pos2(rect.left() + 38.0, rect.center().y),
        Align2::LEFT_CENTER,
        pending.title,
        FontId::proportional(13.5),
        palette.text,
    );
    if let Some(trailing) = pending.trailing {
        if pending.pill {
            let galley =
                painter.layout_no_wrap(trailing, FontId::proportional(11.0), palette.muted);
            let size = vec2(galley.size().x + 16.0, 21.0);
            let pill = Rect::from_center_size(
                pos2(
                    rect.right() - theme::modal::PAD as f32 - size.x * 0.5,
                    rect.center().y,
                ),
                size,
            );
            painter.rect_filled(
                pill,
                CornerRadius::same((size.y * 0.5) as u8),
                icons::lerp_color(theme::modal::header(palette), palette.accent, 0.10),
            );
            painter.galley(pill.center() - galley.size() * 0.5, galley, palette.muted);
        } else {
            painter.text(
                pos2(rect.right() - theme::modal::PAD as f32, rect.center().y),
                Align2::RIGHT_CENTER,
                trailing,
                FontId::proportional(11.5),
                palette.muted,
            );
        }
    }
}

/// Padded body under the header. Spacing defaults to 8 px in both axes; a
/// sheet that needs flush rows overrides it inside the closure.
pub fn modal_body<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::new()
        .inner_margin(egui::Margin {
            left: theme::modal::PAD,
            right: theme::modal::PAD,
            top: 12,
            bottom: 14,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
            add(ui)
        })
        .inner
}

pub fn modal_section(ui: &mut Ui, label: &str) {
    let palette = Palette::get(ui);
    ui.label(
        RichText::new(label)
            .size(12.5)
            .color(theme::modal::section(palette)),
    );
}

/// A field label that reads as a subheading rather than a quiet caption.
/// It lines up with the text inside a modal field (9 px inset), reserves only
/// the painted glyph height, and leaves exactly one pixel before the field.
pub fn modal_field_label(ui: &mut Ui, label: &str, color: Color32, size: f32) {
    let font = FontId::new(size, FontFamily::Name("Geist Mono".into()));
    let galley = ui.painter().layout_no_wrap(label.to_owned(), font, color);
    let bounds = galley.mesh_bounds;
    let (rect, _) =
        ui.allocate_exact_size(vec2(ui.available_width(), bounds.height()), Sense::hover());
    ui.painter().galley(
        rect.min + vec2(9.0, 0.0) - bounds.min.to_vec2(),
        galley,
        color,
    );
    // The surrounding layout adds its item spacing before the next widget, so
    // cancel it and add the one pixel the label is supposed to leave.
    ui.add_space(1.0 - ui.spacing().item_spacing.y);
}

/// Recessed, borderless single-line field. Hover and focus share one slightly
/// lighter fill; the focus state is remembered for one frame so the fill can be
/// painted before the text widget is placed.
pub fn modal_text_field(ui: &mut Ui, text: &mut String, hint: &str) -> Response {
    let width = ui.available_width();
    modal_text_field_sized(ui, text, hint, width)
}

pub fn modal_text_field_sized(ui: &mut Ui, text: &mut String, hint: &str, width: f32) -> Response {
    modal_text_field_sized_height(ui, text, hint, width, 30.0)
}

/// Same recessed field, with an explicit height so it can line up exactly
/// with a neighbouring button instead of guessing from the text row.
pub fn modal_text_field_sized_height(
    ui: &mut Ui,
    text: &mut String,
    hint: &str,
    width: f32,
    height: f32,
) -> Response {
    modal_text_field_styled(ui, text, hint, width, height, CornerRadius::ZERO, None)
}

/// Recessed field with per-corner rounding and an optional leading icon. The
/// icon sits 17 px from the left edge and pushes the text inset to 36 px, the
/// same geometry as the destination sheet's new-folder row.
pub fn modal_text_field_styled(
    ui: &mut Ui,
    text: &mut String,
    hint: &str,
    width: f32,
    height: f32,
    radius: CornerRadius,
    leading: Option<(Icon, Color32)>,
) -> Response {
    let palette = Palette::get(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let focus_id = ui.make_persistent_id(("modal_field", hint));
    let focused = ui.data(|data| data.get_temp::<bool>(focus_id).unwrap_or(false));
    let hovered = ui.rect_contains_pointer(rect);
    let fill = if hovered || focused {
        theme::modal::field_hover(palette)
    } else {
        theme::modal::field(palette)
    };
    ui.painter().rect_filled(rect, radius, fill);
    if let Some((icon, color)) = leading {
        let icon_rect =
            Rect::from_center_size(pos2(rect.left() + 17.0, rect.center().y), Vec2::splat(13.0));
        icons::paint(ui.painter(), icon, icon_rect, color, 1.45);
    }
    let mut visuals = ui.visuals().clone();
    visuals.extreme_bg_color = Color32::TRANSPARENT;
    visuals.text_edit_bg_color = Some(Color32::TRANSPARENT);
    visuals.override_text_color = Some(palette.text);
    visuals.selection.bg_fill = Color32::from_rgba_unmultiplied(55, 92, 189, 140);
    visuals.selection.stroke = Stroke::new(0.0_f32, palette.text);
    for widget in [
        &mut visuals.widgets.inactive,
        &mut visuals.widgets.hovered,
        &mut visuals.widgets.active,
        &mut visuals.widgets.open,
    ] {
        widget.bg_fill = Color32::TRANSPARENT;
        widget.bg_stroke = Stroke::NONE;
        widget.corner_radius = CornerRadius::ZERO;
    }
    let inset = if leading.is_some() { 36.0 } else { 9.0 };
    let text_rect = Rect::from_min_max(
        pos2(rect.left() + inset, rect.top()),
        pos2(rect.right() - 9.0, rect.bottom()),
    );
    let response = ui
        .scope(|ui| {
            *ui.visuals_mut() = visuals;
            let margin = (((height - 18.0) * 0.5).max(4.0)) as i8;
            ui.put(
                text_rect,
                egui::TextEdit::singleline(text)
                    .frame(false)
                    .margin(egui::Margin::symmetric(0, margin))
                    .desired_width(f32::INFINITY)
                    .hint_text(hint),
            )
        })
        .inner;
    let focused_now = response.has_focus();
    if focused_now != focused {
        ui.data_mut(|data| data.insert_temp(focus_id, focused_now));
        ui.ctx().request_repaint();
    }
    if focused_now {
        let underline = egui::Rect::from_min_max(
            egui::pos2(rect.left(), rect.bottom() - 2.0),
            rect.right_bottom(),
        );
        ui.painter().rect_filled(
            underline,
            CornerRadius {
                nw: 0,
                ne: 0,
                sw: radius.sw,
                se: radius.se,
            },
            palette.accent,
        );
    }
    response
}

/// Flat, borderless button for controls inside the modal body.
pub fn modal_flat_button(ui: &mut Ui, icon: Icon, label: &str, size: Vec2, kind: BtnKind) -> bool {
    modal_flat_button_enabled(ui, icon, label, size, kind, true)
}

pub fn modal_flat_button_enabled(
    ui: &mut Ui,
    icon: Icon,
    label: &str,
    size: Vec2,
    kind: BtnKind,
    enabled: bool,
) -> bool {
    modal_flat_button_radius(ui, icon, label, size, kind, CornerRadius::ZERO, enabled)
}

/// Flat button with caller-chosen corner rounding, for controls that cap one
/// end of a joined row.
pub fn modal_flat_button_radius(
    ui: &mut Ui,
    icon: Icon,
    label: &str,
    size: Vec2,
    kind: BtnKind,
    radius: CornerRadius,
    enabled: bool,
) -> bool {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, enabled, label));
    modal_button_impl(ui, rect, response, icon, label, kind, radius, enabled)
}

/// Edge-to-edge action bar: equal-width flat buttons, no gaps, top corners
/// square and only the outer bottom corners rounded to 7 px.
pub fn modal_actions(ui: &mut Ui, actions: &[ModalAction<'_>]) -> Option<usize> {
    modal_actions_sized(ui, actions, theme::modal::FOOTER_HEIGHT)
}

/// Action bar with an explicit height, for sheets whose footer is taller than
/// the shared modal chrome.
pub fn modal_actions_sized(ui: &mut Ui, actions: &[ModalAction<'_>], height: f32) -> Option<usize> {
    if actions.is_empty() {
        return None;
    }
    flush_modal_header(ui);
    let width = ui.min_rect().width().max(ui.available_width());
    let (bar, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let each = bar.width() / actions.len() as f32;
    let mut clicked = None;
    for (index, action) in actions.iter().enumerate() {
        let rect = Rect::from_min_max(
            pos2(bar.left() + index as f32 * each, bar.top()),
            pos2(bar.left() + (index + 1) as f32 * each, bar.bottom()),
        );
        let radius = CornerRadius {
            nw: 0,
            ne: 0,
            sw: if index == 0 { theme::modal::RADIUS } else { 0 },
            se: if index == actions.len() - 1 {
                theme::modal::RADIUS
            } else {
                0
            },
        };
        let response = ui.interact(
            rect,
            ui.make_persistent_id(("modal_action", index, action.label)),
            Sense::click(),
        );
        response
            .widget_info(|| WidgetInfo::labeled(WidgetType::Button, action.enabled, action.label));
        if modal_button_impl(
            ui,
            rect,
            response,
            action.icon,
            action.label,
            action.kind,
            radius,
            action.enabled,
        ) {
            clicked = Some(index);
        }
    }
    clicked
}

#[allow(clippy::too_many_arguments)]
fn modal_button_impl(
    ui: &mut Ui,
    rect: Rect,
    response: Response,
    icon: Icon,
    label: &str,
    kind: BtnKind,
    radius: CornerRadius,
    enabled: bool,
) -> bool {
    let palette = Palette::get(ui);
    let hover = if enabled {
        ui.ctx()
            .animate_bool_responsive(response.id.with("hover"), response.hovered())
    } else {
        0.0
    };
    let (base, hover_fill, color) = match kind {
        BtnKind::Primary | BtnKind::PlainPrimary => (
            palette.control_accent,
            icons::lerp_color(palette.control_accent, Color32::WHITE, 0.08),
            Color32::WHITE,
        ),
        BtnKind::Accent => (
            palette.control_accent,
            icons::lerp_color(palette.control_accent, Color32::WHITE, 0.12),
            Color32::WHITE,
        ),
        BtnKind::Danger => (
            icons::lerp_color(theme::modal::control(palette), palette.danger, 0.08),
            icons::lerp_color(theme::modal::control_hover(palette), palette.danger, 0.12),
            palette.danger,
        ),
        BtnKind::DangerSolid => (
            DANGER_SOLID,
            icons::lerp_color(DANGER_SOLID, Color32::WHITE, 0.10),
            Color32::WHITE,
        ),
        BtnKind::DangerStrong => (DANGER_STRONG, DANGER_STRONG_HOVER, Color32::WHITE),
        BtnKind::Ghost => (
            Color32::TRANSPARENT,
            Color32::from_white_alpha(10),
            palette.muted,
        ),
        _ => (
            theme::modal::control(palette),
            theme::modal::control_hover(palette),
            palette.text,
        ),
    };
    let fill = if enabled {
        icons::lerp_color(base, hover_fill, hover)
    } else {
        icons::lerp_color(base, palette.well, 0.55)
    };
    ui.painter().rect_filled(rect, radius, fill);
    ui.painter().add(theme::glass_gloss(rect, radius, palette));
    let color = if enabled {
        color
    } else {
        icons::lerp_color(color, palette.muted, 0.8)
    };
    paint_centered_button(ui, rect, icon, label, color, 1.5, 13.0);
    let clicked = enabled && response.clicked();
    if enabled {
        response.on_hover_cursor(egui::CursorIcon::PointingHand);
    }
    clicked
}

fn paint_centered_button(
    ui: &Ui,
    rect: Rect,
    icon: Icon,
    label: &str,
    color: Color32,
    icon_width: f32,
    font_size: f32,
) {
    let galley =
        ui.painter()
            .layout_no_wrap(label.to_owned(), FontId::proportional(font_size), color);
    let icon_size = 15.0;
    let gap = if label.is_empty() { 0.0 } else { 6.0 };
    let total = icon_size + gap + galley.size().x;
    let left = rect.center().x - total * 0.5;
    let icon_rect = Rect::from_center_size(
        pos2(left + icon_size * 0.5, rect.center().y),
        Vec2::splat(icon_size),
    );
    icons::paint(ui.painter(), icon, icon_rect, color, icon_width);
    ui.painter().galley(
        pos2(
            left + icon_size + gap,
            rect.center().y - galley.size().y * 0.5,
        ),
        galley,
        color,
    );
}

pub fn bar_text_button(ui: &mut Ui, label: &str, height: f32) -> Response {
    let palette = Palette::get(ui);
    let font = FontId::proportional(12.0);
    let text_width = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font.clone(), palette.text)
        .size()
        .x;
    let (rect, response) = ui.allocate_exact_size(vec2(text_width + 18.0, height), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, response.enabled(), label));
    let lit = if response.is_pointer_button_down_on() {
        1.0
    } else {
        hover(ui, &response)
    };
    if lit > 0.0 {
        ui.painter()
            .rect_filled(rect, 6, theme::glass_edge(palette, (lit * 26.0) as u8));
    }
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        font,
        palette.text,
    );
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

const BAR_ACTION_PAD: f32 = 14.0;
const BAR_ACTION_ICON: f32 = 18.0;
const BAR_ACTION_GAP: f32 = 8.0;

/// Width of the icon-only variant of bar_action.
pub const BAR_ICON_ACTION_WIDTH: f32 = BAR_ACTION_PAD * 2.0 + BAR_ACTION_ICON;

/// Width bar_action will take, so the top bar can reserve the space before the
/// button is laid out.
pub fn bar_action_width(ui: &Ui, label: &str) -> f32 {
    BAR_ACTION_PAD * 2.0
        + BAR_ACTION_ICON
        + if label.is_empty() {
            0.0
        } else {
            BAR_ACTION_GAP
                + ui.painter()
                    .layout_no_wrap(label.to_owned(), FontId::proportional(13.0), Color32::WHITE)
                    .size()
                    .x
        }
}

/// An action in the title bar with a visible label.
pub fn bar_action(ui: &mut Ui, icon: Icon, label: &str, height: f32) -> Response {
    bar_action_impl(ui, icon, label, "", height)
}

/// An action in the title bar that is only an icon, with a tooltip.
pub fn bar_icon_action(ui: &mut Ui, icon: Icon, tip: &str, height: f32) -> Response {
    bar_action_impl(ui, icon, "", tip, height)
}

/// The title bar version of a button: the full height of the bar, square
/// corners, no border and no gap around it, so it sits flush with the window
/// controls the way the buttons of a native title bar do.
fn bar_action_impl(ui: &mut Ui, icon: Icon, label: &str, tip: &str, height: f32) -> Response {
    let width = bar_action_width(ui, label);
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    let name = if label.is_empty() { tip } else { label };
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, response.enabled(), name));
    let palette = Palette::get(ui);
    let lit = if response.is_pointer_button_down_on() {
        1.0
    } else {
        hover(ui, &response)
    };
    if lit > 0.0 {
        let fill = if palette.dark {
            Color32::from_white_alpha((lit * 26.0) as u8)
        } else {
            Color32::from_black_alpha((lit * 24.0) as u8)
        };
        ui.painter().rect_filled(rect, CornerRadius::ZERO, fill);
    }
    let color = icons::lerp_color(action_color(icon, palette), palette.text, 0.45 + 0.25 * lit);
    let painter = ui.painter();
    if label.is_empty() {
        let icon_rect = Rect::from_center_size(rect.center(), Vec2::splat(BAR_ACTION_ICON));
        icons::paint_animated(painter, icon, icon_rect, color, 1.6, lit);
        return response.on_hover_text(tip);
    }
    let left = rect.left() + BAR_ACTION_PAD;
    let icon_rect = Rect::from_center_size(
        pos2(left + BAR_ACTION_ICON * 0.5, rect.center().y),
        Vec2::splat(BAR_ACTION_ICON),
    );
    icons::paint_animated(painter, icon, icon_rect, color, 1.6, lit);
    painter.text(
        pos2(left + BAR_ACTION_ICON + BAR_ACTION_GAP, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(13.0),
        palette.text,
    );
    response
}

/// Width of one window control (`minimise`, `maximise`, `close`), matching the
/// native Windows title bar.
pub const WINDOW_CONTROL_WIDTH: f32 = 46.0;

/// Height of the "update available" pill.
pub const UPDATE_PILL_HEIGHT: f32 = 26.0;

/// Emerald accent of the update pill: the border, the icon and the halo.
const UPDATE_GLOW: Color32 = Color32::from_rgb(0x10, 0xB9, 0x81);
/// Deep emerald surface behind the label.
const UPDATE_PILL_FILL: Color32 = Color32::from_rgb(0x16, 0x30, 0x2B);
/// Near-white label; the emerald stays on the edge and the icon.
const UPDATE_PILL_INK: Color32 = Color32::from_rgb(0xE9, 0xFB, 0xF4);
const UPDATE_PILL_TEXT: f32 = 12.5;
const UPDATE_PILL_LEFT: f32 = 11.0;
const UPDATE_PILL_RIGHT: f32 = 13.0;
const UPDATE_PILL_ICON: f32 = 12.0;
const UPDATE_PILL_ICON_GAP: f32 = 7.0;
/// The close control wears the native Windows red while it is hovered.
const CLOSE_RED: (u8, u8, u8) = (0xE8, 0x11, 0x23);

/// Minimise, maximise and close for the frameless window. They tile the top
/// right corner edge to edge: square corners, no padding and the full height of
/// the bar, so the close button reaches the window corner like a native title
/// bar instead of floating inside it.
pub fn window_controls(ui: &mut Ui, ctx: &egui::Context, lang: Lang, height: f32) {
    let palette = Palette::get(ui);
    let maximized = ctx.input(|input| input.viewport().maximized.unwrap_or(false));
    // Take the whole strip first, then tile the buttons inside it with the item
    // spacing switched off, so the three of them cover it exactly.
    let (strip, _) =
        ui.allocate_exact_size(vec2(WINDOW_CONTROL_WIDTH * 3.0, height), Sense::hover());
    let mut row = ui.new_child(
        egui::UiBuilder::new()
            // A stable salt keeps each button's id (and so its hover animation)
            // put when the rest of the bar changes, e.g. when the update pill
            // appears.
            .id_salt("window_controls")
            .max_rect(strip)
            .layout(Layout::left_to_right(Align::Center)),
    );
    row.spacing_mut().item_spacing.x = 0.0;
    if window_button(
        &mut row,
        palette,
        WindowGlyph::Minimize,
        t(lang, "minimize"),
        height,
    ) {
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
    }
    let (glyph, label) = if maximized {
        (WindowGlyph::Restore, t(lang, "restore"))
    } else {
        (WindowGlyph::Maximize, t(lang, "maximize"))
    };
    if window_button(&mut row, palette, glyph, label, height) {
        ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
    }
    if window_button(
        &mut row,
        palette,
        WindowGlyph::Close,
        t(lang, "close"),
        height,
    ) {
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WindowGlyph {
    Minimize,
    Maximize,
    Restore,
    Close,
}

fn window_button(
    ui: &mut Ui,
    palette: Palette,
    glyph: WindowGlyph,
    label: &str,
    height: f32,
) -> bool {
    let (rect, response) =
        ui.allocate_exact_size(vec2(WINDOW_CONTROL_WIDTH, height), Sense::click());
    let response = response.on_hover_text(label);
    let hover = ui.ctx().animate_bool(response.id, response.hovered());
    let lit = if response.is_pointer_button_down_on() {
        1.0
    } else {
        hover
    };
    let close = glyph == WindowGlyph::Close;
    if lit > 0.0 {
        // A flat wash over the whole button, square and unrounded, the way a
        // native title bar reacts to the pointer.
        let fill = if close {
            let (r, g, b) = CLOSE_RED;
            Color32::from_rgba_unmultiplied(r, g, b, (lit * 255.0) as u8)
        } else if palette.dark {
            Color32::from_white_alpha((lit * 30.0) as u8)
        } else {
            Color32::from_black_alpha((lit * 26.0) as u8)
        };
        ui.painter().rect_filled(rect, CornerRadius::ZERO, fill);
    }
    let target = if close { Color32::WHITE } else { palette.text };
    let stroke = Stroke::new(1.2_f32, icons::lerp_color(palette.muted, target, lit));
    let c = rect.center();
    let painter = ui.painter();
    match glyph {
        WindowGlyph::Minimize => {
            painter.line_segment([pos2(c.x - 5.0, c.y), pos2(c.x + 5.0, c.y)], stroke);
        }
        WindowGlyph::Maximize => {
            let square = Rect::from_center_size(c, vec2(10.0, 10.0));
            painter.rect_stroke(square, 0, stroke, StrokeKind::Inside);
        }
        WindowGlyph::Restore => {
            let back = Rect::from_min_max(pos2(c.x - 3.0, c.y - 6.0), pos2(c.x + 6.0, c.y + 3.0));
            let front = Rect::from_min_max(pos2(c.x - 6.0, c.y - 3.0), pos2(c.x + 3.0, c.y + 6.0));
            painter.rect_stroke(back, 0, stroke, StrokeKind::Inside);
            painter.rect_stroke(front, 0, stroke, StrokeKind::Inside);
        }
        WindowGlyph::Close => {
            painter.line_segment(
                [pos2(c.x - 5.0, c.y - 5.0), pos2(c.x + 5.0, c.y + 5.0)],
                stroke,
            );
            painter.line_segment(
                [pos2(c.x - 5.0, c.y + 5.0), pos2(c.x + 5.0, c.y - 5.0)],
                stroke,
            );
        }
    }
    response.clicked()
}

/// Width the update pill needs for `label`, so the top bar can centre it in the
/// space between the view tabs and the right-hand controls.
pub fn update_pill_width(ui: &Ui, label: &str) -> f32 {
    let text = ui
        .painter()
        .layout_no_wrap(
            label.to_owned(),
            FontId::proportional(UPDATE_PILL_TEXT),
            UPDATE_PILL_INK,
        )
        .size()
        .x;
    UPDATE_PILL_LEFT + UPDATE_PILL_ICON + UPDATE_PILL_ICON_GAP + text + UPDATE_PILL_RIGHT
}

/// A quiet "a newer build exists" pill: a dark emerald surface, one emerald
/// hairline and a small arrow. It reads as part of the app rather than as a
/// rainbow banner dropped into the title bar.
pub fn update_pill(ui: &mut Ui, label: &str) -> Response {
    let width = update_pill_width(ui, label);
    let (rect, response) = ui.allocate_exact_size(vec2(width, UPDATE_PILL_HEIGHT), Sense::click());
    if ui.is_rect_visible(rect) {
        let pressed = response.is_pointer_button_down_on();
        let lit = if pressed { 1.0 } else { hover(ui, &response) };
        let radius = CornerRadius::same((UPDATE_PILL_HEIGHT * 0.5) as u8);
        let painter = ui.painter();
        // One pixel of halo outside the border: enough to lift the pill off the
        // bar, not enough to glow like an advert.
        painter.rect_stroke(
            rect.expand(1.0),
            CornerRadius::same(radius.nw + 1),
            Stroke::new(1.0_f32, UPDATE_GLOW.gamma_multiply(0.10 + 0.10 * lit)),
            StrokeKind::Inside,
        );
        let fill = if pressed {
            icons::lerp_color(UPDATE_PILL_FILL, Color32::BLACK, 0.12)
        } else {
            icons::lerp_color(UPDATE_PILL_FILL, UPDATE_GLOW, 0.05 + 0.09 * lit)
        };
        painter.rect_filled(rect, radius, fill);
        painter.rect_stroke(
            rect,
            radius,
            Stroke::new(1.0_f32, UPDATE_GLOW.gamma_multiply(0.55 + 0.35 * lit)),
            StrokeKind::Inside,
        );
        let icon = pos2(
            rect.left() + UPDATE_PILL_LEFT + UPDATE_PILL_ICON * 0.5,
            rect.center().y,
        );
        paint_update_arrow(
            painter,
            icon,
            5.0,
            icons::lerp_color(UPDATE_GLOW, Color32::WHITE, 0.2 * lit),
        );
        painter.text(
            pos2(
                rect.left() + UPDATE_PILL_LEFT + UPDATE_PILL_ICON + UPDATE_PILL_ICON_GAP,
                rect.center().y,
            ),
            Align2::LEFT_CENTER,
            label,
            FontId::proportional(UPDATE_PILL_TEXT),
            UPDATE_PILL_INK,
        );
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A small upward arrow for the update pill, drawn with lines so it does not
/// depend on a glyph existing in the bundled font.
fn paint_update_arrow(painter: &egui::Painter, center: egui::Pos2, radius: f32, color: Color32) {
    let stroke = Stroke::new(1.4_f32, color);
    let top = center.y - radius;
    painter.line_segment(
        [pos2(center.x, center.y + radius), pos2(center.x, top)],
        stroke,
    );
    let wing = radius * 0.62;
    painter.line_segment(
        [pos2(center.x - wing, top + wing), pos2(center.x, top)],
        stroke,
    );
    painter.line_segment(
        [pos2(center.x + wing, top + wing), pos2(center.x, top)],
        stroke,
    );
}

pub fn icon_square(ui: &mut Ui, icon: Icon, label: &str, size: f32) -> Response {
    icon_tile(ui, icon, label, size, size)
}

/// Icon-only tile with independent width and height, e.g. the folder shortcut
/// that sits between two export buttons and reads wider than it is tall.
pub fn icon_tile(ui: &mut Ui, icon: Icon, label: &str, width: f32, height: f32) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    square_at(ui, rect, response, icon, label)
}

/// The same tile wearing the dark glass of a secondary action, so an icon-only
/// button can sit in a row of labelled ones without breaking the set.
pub fn glass_icon_tile(ui: &mut Ui, icon: Icon, label: &str, width: f32, height: f32) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, response.enabled(), label));
    let palette = Palette::get(ui);
    let t = hover(ui, &response);
    let radius = ui.visuals().widgets.inactive.corner_radius;
    let rect = if response.is_pointer_button_down_on() {
        rect.shrink(1.0)
    } else {
        rect
    };
    glass_action_paint(
        ui,
        rect,
        BtnKind::GlassActionQuiet,
        palette,
        t,
        response.enabled(),
    );
    let color = icons::lerp_color(action_color(icon, palette), palette.text, t * 0.2);
    // The glass tiles carry a 3 px left inset so their glyphs sit on the same
    // line as the icons of the two labelled buttons next to them.
    let icon_rect = Rect::from_center_size(rect.center() - vec2(1.5, 0.0), Vec2::splat(18.0));
    icons::paint_animated(ui.painter(), icon, icon_rect, color, 1.6, t);
    let response = finish_shaped(ui, response, rect, radius);
    if label.is_empty() {
        response
    } else {
        response.on_hover_text(label)
    }
}

/// The label colour of a glass action, shared by the labelled button, the
/// square and the favourite so a red delete and a white export stay in step.
fn glass_action_color(kind: BtnKind, palette: Palette) -> Color32 {
    match kind {
        BtnKind::GlassActionPrimary => Color32::WHITE,
        BtnKind::GlassActionDanger => danger_glass_text(palette),
        _ => {
            if palette.dark {
                Color32::from_white_alpha(215)
            } else {
                palette.text
            }
        }
    }
}

/// A labelled glass action at its natural width: the editor's export glass
/// with a fixed padding on both sides, so a long label such as
/// "Edit in CutGut" can never run into the right edge of its button.
pub fn glass_action_button(ui: &mut Ui, icon: Icon, label: &str, kind: BtnKind) -> Response {
    let palette = Palette::get(ui);
    let font = FontId::proportional(13.0);
    let text_width = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font.clone(), palette.text)
        .size()
        .x;
    const PAD: f32 = 15.0;
    const ICON: f32 = 16.0;
    const GAP: f32 = 7.0;
    let (rect, response) = ui.allocate_exact_size(
        vec2(text_width + PAD * 2.0 + ICON + GAP, TOOLBAR_HEIGHT),
        Sense::click(),
    );
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, response.enabled(), label));
    let t = hover(ui, &response);
    let radius = ui.visuals().widgets.inactive.corner_radius;
    let rect = if response.is_pointer_button_down_on() {
        rect.shrink(1.0)
    } else {
        rect
    };
    glass_action_paint(ui, rect, kind, palette, t, response.enabled());
    let color = glass_action_color(kind, palette);
    let painter = ui.painter();
    let icon_rect = Rect::from_center_size(
        pos2(rect.left() + PAD + ICON * 0.5, rect.center().y),
        Vec2::splat(ICON),
    );
    icons::paint_animated(painter, icon, icon_rect, color, 1.6, t);
    painter.text(
        pos2(rect.left() + PAD + ICON + GAP, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        font,
        color,
    );
    finish_shaped(ui, response, rect, radius)
}

/// Square glass button for a single glyph, the compact sibling of
/// `glass_action_button`.
/// Square glass button whose label waits for the pointer to rest on it: the
/// action bar reads as icons, but every glyph still names itself.
pub fn glass_action_square_hinted(
    ui: &mut Ui,
    icon: Icon,
    label: &str,
    kind: BtnKind,
    size: f32,
) -> Response {
    glass_action_square_inner(ui, icon, label, kind, size, true)
}

fn glass_action_square_inner(
    ui: &mut Ui,
    icon: Icon,
    label: &str,
    kind: BtnKind,
    size: f32,
    hinted: bool,
) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, response.enabled(), label));
    let palette = Palette::get(ui);
    let t = hover(ui, &response);
    let radius = ui.visuals().widgets.inactive.corner_radius;
    let rect = if response.is_pointer_button_down_on() {
        rect.shrink(1.0)
    } else {
        rect
    };
    glass_action_paint(ui, rect, kind, palette, t, response.enabled());
    icons::paint_animated(
        ui.painter(),
        icon,
        Rect::from_center_size(rect.center(), Vec2::splat(16.0)),
        glass_action_color(kind, palette),
        1.6,
        t,
    );
    let response = finish_shaped(ui, response, rect, radius);
    if hinted {
        delayed_hint(ui, &response, label);
        response
    } else {
        response.on_hover_text(label)
    }
}

/// A glass tab: the secondary action wash with only the top edge lit and the
/// corners of the caller's choosing, so it reads as pulled out of the surface
/// it rests on.
pub fn glass_tab(ui: &Ui, rect: Rect, radius: CornerRadius) {
    let palette = Palette::get(ui);
    let (top, bottom) = glass_action_wash(BtnKind::GlassActionSecondary, palette, 0.0);
    let painter = ui.painter();
    painter.add(theme::vertical_wash(rect, radius, top, bottom));
    painter.add(top_rim(
        rect,
        radius.nw as f32,
        glass_action_rim(BtnKind::GlassActionSecondary, palette, 0.0),
    ));
}

/// A glass tab that is itself a button: the wash and the top rim take the
/// caller's corners, so a row of them can rest on the picture edge as
/// separate panes instead of sharing one strip.
pub fn glass_tab_button(
    ui: &mut Ui,
    icon: Icon,
    label: &str,
    kind: BtnKind,
    size: Vec2,
    radius: CornerRadius,
) -> Response {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, response.enabled(), label));
    let palette = Palette::get(ui);
    let t = hover(ui, &response);
    glass_action_paint_shaped(ui, rect, kind, palette, t, true, radius);
    icons::paint_animated(
        ui.painter(),
        icon,
        Rect::from_center_size(rect.center(), Vec2::splat(16.0)),
        glass_action_color(kind, palette),
        1.6,
        t,
    );
    finish_shaped(ui, response, rect, radius).on_hover_text(label)
}

/// The favourite heart in a tab of its own, cornered like its neighbours.
pub fn glass_tab_favorite(
    ui: &mut Ui,
    active: bool,
    lang: Lang,
    size: Vec2,
    radius: CornerRadius,
) -> Response {
    let palette = Palette::get(ui);
    let label = t(
        lang,
        if active {
            "remove_favorite"
        } else {
            "add_favorite"
        },
    );
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| {
        WidgetInfo::selected(WidgetType::Checkbox, response.enabled(), active, label)
    });
    let t = hover(ui, &response);
    glass_action_paint_shaped(
        ui,
        rect,
        BtnKind::GlassActionSecondary,
        palette,
        t,
        true,
        radius,
    );
    let progress = ui.ctx().animate_bool(response.id.with("heart"), active);
    let pop = (std::f32::consts::PI * progress).sin() * 2.5;
    icons::heart(
        ui.painter(),
        Rect::from_center_size(rect.center(), Vec2::splat(17.0 + pop + t)),
        icons::lerp_color(
            if palette.dark {
                Color32::from_white_alpha(215)
            } else {
                palette.muted
            },
            palette.accent,
            progress,
        ),
        progress,
    );
    finish_shaped(ui, response, rect, radius).on_hover_text(label)
}

/// Seconds of continuous hover before a hint appears.
const HINT_DELAY: f64 = 0.3;
/// Fade-in once that delay has passed.
const HINT_FADE: f64 = 0.12;

/// A small bubble with a tail pointing down at `response`, shown only after
/// the pointer rests on it for a moment: icon-only controls get their label
/// this way without a permanent caption. Nothing is painted while the pointer
/// is away, so an idle window stays idle.
pub fn delayed_hint(ui: &Ui, response: &Response, text: &str) {
    let since_id = response.id.with("hint_since");
    if !response.hovered() || !response.enabled() {
        ui.data_mut(|data| data.remove::<f64>(since_id));
        return;
    }
    let now = ui.input(|input| input.time);
    let since = ui.data_mut(|data| *data.get_temp_mut_or_insert_with(since_id, || now));
    let elapsed = now - since;
    if elapsed < HINT_DELAY + HINT_FADE {
        // Keep frames coming while the delay runs, or the bubble would wait
        // for the next unrelated repaint.
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(16));
    }
    let fade = (((elapsed - HINT_DELAY) / HINT_FADE).clamp(0.0, 1.0) as f32).powi(2);
    if fade <= 0.0 {
        return;
    }
    let palette = Palette::get(ui);
    let galley =
        ui.painter()
            .layout_no_wrap(text.to_owned(), FontId::proportional(11.5), palette.text);
    let size = galley.size() + vec2(18.0, 9.0);
    const TAIL: f32 = 5.0;
    const GAP: f32 = 6.0;
    let screen = ui.ctx().content_rect();
    let mut center = pos2(
        response.rect.center().x,
        response.rect.top() - GAP - TAIL - size.y * 0.5,
    );
    center.x = center.x.clamp(
        screen.left() + size.x * 0.5 + 4.0,
        (screen.right() - size.x * 0.5 - 4.0).max(screen.left() + size.x * 0.5 + 4.0),
    );
    center.y = center.y.max(screen.top() + size.y * 0.5 + TAIL + 4.0);
    let bubble = Rect::from_center_size(center, size);
    let layer = egui::LayerId::new(egui::Order::Tooltip, response.id.with("hint"));
    let painter = ui.ctx().layer_painter(layer);
    let face = if palette.dark {
        Color32::from_rgba_unmultiplied(22, 24, 30, 242)
    } else {
        Color32::from_rgba_unmultiplied(250, 250, 252, 246)
    };
    let fill = face.gamma_multiply(fade);
    painter.rect_filled(bubble, 6, fill);
    let tail_x = response
        .rect
        .center()
        .x
        .clamp(bubble.left() + 8.0, bubble.right() - 8.0);
    painter.add(Shape::convex_polygon(
        vec![
            pos2(tail_x - TAIL, bubble.bottom() - 0.5),
            pos2(tail_x + TAIL, bubble.bottom() - 0.5),
            pos2(tail_x, bubble.bottom() + TAIL),
        ],
        fill,
        Stroke::NONE,
    ));
    painter.galley(
        bubble.center() - galley.size() * 0.5,
        galley,
        palette.text.gamma_multiply(fade),
    );
}

fn toolbar_surface(palette: Palette, accent: Color32, tint: f32, hover: f32) -> (Color32, Color32) {
    // Icon buttons sit on a raised surface: on the flat panel colour they were
    // almost invisible until hovered.
    let base = icons::lerp_color(palette.panel, palette.raised, 0.75);
    (
        icons::lerp_color(base, accent, tint + hover * 0.12),
        icons::lerp_color(palette.line, accent, tint + hover * 0.22),
    )
}

/// Fill of a control on the glass settings page: a translucent wash with no
/// border, so the control reads as a pane of glass over the dialog instead of
/// a raised button with an outline.
fn settings_glass(palette: Palette, lit: f32) -> Color32 {
    let (base, hover) = if palette.dark {
        (Color32::from_white_alpha(9), Color32::from_white_alpha(26))
    } else {
        (Color32::from_black_alpha(7), Color32::from_black_alpha(19))
    };
    icons::lerp_color(base, hover, lit)
}

fn square_at(ui: &mut Ui, rect: Rect, response: Response, icon: Icon, label: &str) -> Response {
    let palette = Palette::get(ui);
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, response.enabled(), label));
    let t = hover(ui, &response);
    let in_settings = settings_controls(ui);
    let accent = if in_settings && matches!(icon, Icon::Refresh) {
        palette.accent
    } else {
        action_color(icon, palette)
    };
    let color = icons::lerp_color(accent, palette.text, t * 0.12);
    let painter = ui.painter();
    let (background, _) = toolbar_surface(palette, accent, TOOLBAR_TINT, t);
    let background = if palette.glass && matches!(icon, Icon::Play | Icon::Pause) {
        icons::lerp_color(opaque(palette.panel), accent, 0.14 + t * 0.08).gamma_multiply(0.9)
    } else {
        background
    };
    let rect = if response.is_pointer_button_down_on() {
        rect.shrink(1.0)
    } else {
        rect
    };
    let radius = ui.visuals().widgets.inactive.corner_radius.nw;
    if in_settings {
        // Glass: a translucent wash with no border at all.
        painter.rect_filled(rect, radius, settings_glass(palette, t));
    } else {
        painter.rect_filled(rect, radius, background);
    }
    let icon_size = if matches!(icon, Icon::Camera) {
        23.0
    } else {
        18.0
    };
    let icon_rect = Rect::from_center_size(rect.center(), Vec2::splat(icon_size));
    icons::paint_animated(painter, icon, icon_rect, color, 1.6, t);
    let response = finish(ui, response, rect, radius);
    // An empty label means "no tooltip" — attaching one anyway draws
    // an empty bubble over the button.
    if label.is_empty() {
        response
    } else {
        response.on_hover_text(label)
    }
}

fn settings_controls(ui: &Ui) -> bool {
    ui.stack()
        .iter()
        .any(|layer| layer.tags().contains(SETTINGS_CONTROLS_TAG))
}

pub(crate) fn glass_menu<R>(
    popup: egui::Popup<'_>,
    contents: impl FnOnce(&mut Ui) -> R,
) -> Option<egui::InnerResponse<R>> {
    glass_menu_padded(popup, 5, |ui| {
        ui.spacing_mut().item_spacing.y = 1.0;
        contents(ui)
    })
}

pub(crate) fn glass_menu_padded<R>(
    popup: egui::Popup<'_>,
    margin: i8,
    contents: impl FnOnce(&mut Ui) -> R,
) -> Option<egui::InnerResponse<R>> {
    glass_popup(popup, margin, None, contents)
}

pub(crate) fn glass_menu_padded_with_fill<R>(
    popup: egui::Popup<'_>,
    margin: i8,
    fill: Color32,
    contents: impl FnOnce(&mut Ui) -> R,
) -> Option<egui::InnerResponse<R>> {
    glass_popup(popup, margin, Some(fill), contents)
}

fn glass_popup<R>(
    popup: egui::Popup<'_>,
    margin: i8,
    fill: Option<Color32>,
    contents: impl FnOnce(&mut Ui) -> R,
) -> Option<egui::InnerResponse<R>> {
    popup.frame(egui::Frame::NONE).show(|ui| {
        // The popup Area normally fades in. Paint the whole panel at full
        // opacity so the glass fill is the only translucent layer.
        ui.set_opacity(1.0);
        let palette = Palette::get(ui);
        let fill = fill.unwrap_or_else(|| theme::glass_menu(palette));
        let painter = ui.painter().clone();
        // Reserve a slot below every menu widget; the glass is filled in once
        // the inner frame has measured its final rectangle.
        let glass = painter.add(egui::Shape::Noop);
        let framed = egui::Frame::NONE
            .inner_margin(egui::Margin::same(margin))
            .show(ui, |ui| {
                ui.visuals_mut().window_fill = fill;
                contents(ui)
            });
        let shadow = egui::epaint::Shadow {
            offset: [0, 5],
            blur: 14,
            spread: 0,
            color: Color32::from_black_alpha(if palette.dark { 90 } else { 40 }),
        };
        painter.set(
            glass,
            theme::glass_menu_shape(framed.response.rect, 7, palette, fill, shadow),
        );
        framed.inner
    })
}

pub(crate) fn settings_combo(
    ui: &mut Ui,
    id: &str,
    current: &str,
    width: f32,
    menu: impl FnOnce(&mut Ui),
) {
    ui.push_id(id, |ui| {
        let palette = Palette::get(ui);
        let (rect, response) =
            ui.allocate_exact_size(vec2(width, SETTINGS_CONTROL_HEIGHT), Sense::click());
        response.widget_info(|| {
            let mut info = WidgetInfo::labeled(WidgetType::ComboBox, response.enabled(), current);
            info.current_text_value = Some(current.into());
            info
        });
        let popup = egui::Popup::menu(&response).width(width);
        let open = popup.is_open();
        let painter = ui.painter();
        settings_dropdown_frame(ui, rect, &response, open);
        let text_rect = rect
            .with_min_x(rect.left() + 7.0)
            .with_max_x(rect.right() - 21.0);
        painter.with_clip_rect(text_rect).text(
            text_rect.left_center(),
            Align2::LEFT_CENTER,
            current,
            FontId::proportional(13.0),
            palette.text,
        );
        let center = pos2(rect.right() - 12.0, rect.center().y);
        let direction = if open { -1.0 } else { 1.0 };
        painter.add(Shape::line(
            vec![
                center + vec2(-4.0, -2.0 * direction),
                center + vec2(0.0, 2.0 * direction),
                center + vec2(4.0, -2.0 * direction),
            ],
            Stroke::new(1.4_f32, palette.muted),
        ));
        glass_menu(popup, |ui| {
            ui.set_min_width(width - 10.0);
            egui::ScrollArea::vertical()
                .max_height(340.0)
                .show(ui, menu);
        });
        finish(ui, response, rect, 2);
    });
}

/// Borderless dropdown for the chrome outside the settings dialog
/// (the editor's export fields): a glass button — accent tint while
/// open, a brighter wash on hover — with vertically centred text
/// and chevron, and a popup exactly as wide as the button and with
/// no grey outline.
pub fn combo(
    ui: &mut Ui,
    id: &str,
    current: &str,
    width: f32,
    height: f32,
    menu: impl FnOnce(&mut Ui),
) -> Response {
    ui.push_id(id, |ui| {
        let palette = Palette::get(ui);
        let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
        response.widget_info(|| {
            let mut info = WidgetInfo::labeled(WidgetType::ComboBox, response.enabled(), current);
            info.current_text_value = Some(current.into());
            info
        });
        let popup = egui::Popup::menu(&response).width(width).gap(3.0);
        let open = popup.is_open();
        let painter = ui.painter();
        let radius: u8 = 7;
        let fill = if open {
            palette.accent.gamma_multiply(0.20)
        } else {
            settings_glass(palette, f32::from(response.hovered()))
        };
        painter.rect_filled(rect, radius, fill);
        let text_rect = rect
            .with_min_x(rect.left() + 10.0)
            .with_max_x(rect.right() - 24.0);
        painter.with_clip_rect(text_rect).text(
            pos2(text_rect.left(), rect.center().y),
            Align2::LEFT_CENTER,
            current,
            FontId::proportional(13.0),
            palette.text,
        );
        let center = pos2(rect.right() - 13.0, rect.center().y);
        let direction = if open { -1.0 } else { 1.0 };
        painter.add(Shape::line(
            vec![
                center + vec2(-4.0, -2.0 * direction),
                center + vec2(0.0, 2.0 * direction),
                center + vec2(4.0, -2.0 * direction),
            ],
            Stroke::new(1.4_f32, palette.muted),
        ));
        glass_menu_padded(popup, 4, |ui| {
            // Keep the button-width default, but let a menu with descriptive
            // rows grow when its contents need more room (the codec picker).
            ui.set_min_width((width - 8.0).max(1.0));
            animate_menu(ui);
            menu(ui);
        });
        finish(ui, response, rect, radius)
    })
    .inner
}

fn settings_dropdown_frame(ui: &Ui, rect: Rect, response: &Response, open: bool) {
    let palette = Palette::get(ui);
    // Glass, no border: an open dropdown is marked by its accent tint, a
    // closed one only by the hover wash.
    let fill = if open {
        palette.accent.gamma_multiply(0.20)
    } else {
        settings_glass(palette, f32::from(response.hovered()))
    };
    // Square corners, like the rest of the CutGut chrome.
    ui.painter().rect_filled(rect, 2, fill);
}

/// Space between the icon and the label of a title-bar tab.
const TAB_ICON_GAP: f32 = 5.0;
/// Height of the accent indicator under the active tab.
const TAB_INDICATOR: f32 = 2.0;

/// Width a title-bar tab takes for `label`, so both tabs of the bar can share
/// the widest one and line their icons and labels up.
pub fn tab_width(ui: &Ui, label: &str, icon: Option<Icon>) -> f32 {
    let text = ui
        .painter()
        .layout_no_wrap(label.to_owned(), FontId::proportional(13.0), Color32::WHITE)
        .size()
        .x;
    BAR_ACTION_PAD * 2.0
        + if icon.is_some() {
            BAR_ACTION_ICON + TAB_ICON_GAP
        } else {
            0.0
        }
        + text
}

/// A view switch in the title bar (Editor / Gallery): the full height of the
/// bar, square corners and no border, so it sits flush with the rest of the
/// title bar like a native menu item instead of a floating chip.
pub fn tab(
    ui: &mut Ui,
    label: &str,
    selected: bool,
    icon: Option<Icon>,
    height: f32,
    min_width: f32,
) -> Response {
    let palette = Palette::get(ui);
    let font = FontId::proportional(13.0);
    let width = tab_width(ui, label, icon).max(min_width);
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    response.widget_info(|| {
        WidgetInfo::selected(
            WidgetType::SelectableLabel,
            response.enabled(),
            selected,
            label,
        )
    });
    let t = hover(ui, &response);
    let ink = if selected {
        // A strong tint plus an accent indicator: the active tab has to read
        // at a glance, not just be a slightly lighter rectangle.
        let fill = if palette.dark {
            palette.accent.gamma_multiply(0.38)
        } else {
            palette.accent.gamma_multiply(0.20)
        };
        ui.painter().rect_filled(
            Rect::from_min_max(rect.min, pos2(rect.right(), rect.bottom() - TAB_INDICATOR)),
            CornerRadius::ZERO,
            fill,
        );
        ui.painter().rect_filled(
            Rect::from_min_max(pos2(rect.left(), rect.bottom() - TAB_INDICATOR), rect.max),
            CornerRadius::ZERO,
            palette.accent,
        );
        if palette.dark {
            icons::lerp_color(palette.accent, Color32::WHITE, 0.45)
        } else {
            palette.accent
        }
    } else {
        if t > 0.0 {
            // A quieter wash than the bar buttons: it must never compete with
            // the active tab.
            let wash = if palette.dark {
                Color32::from_white_alpha((t * 18.0) as u8)
            } else {
                Color32::from_black_alpha((t * 18.0) as u8)
            };
            let body = Rect::from_min_max(rect.min, pos2(rect.right(), rect.bottom() - 1.0));
            ui.painter().rect_filled(body, CornerRadius::ZERO, wash);
        }
        icons::lerp_color(palette.muted, palette.text, t)
    };
    let offset = if icon.is_some() {
        BAR_ACTION_ICON + TAB_ICON_GAP
    } else {
        0.0
    };
    if let Some(icon) = icon {
        let icon_rect = Rect::from_center_size(
            pos2(
                rect.left() + BAR_ACTION_PAD + BAR_ACTION_ICON * 0.5,
                rect.center().y,
            ),
            Vec2::splat(BAR_ACTION_ICON),
        );
        icons::paint_animated(ui.painter(), icon, icon_rect, ink, 1.6, t);
    }
    ui.painter().text(
        pos2(rect.left() + BAR_ACTION_PAD + offset, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        font,
        ink,
    );
    finish(ui, response, rect, 0)
}

/// Optional icon painter callback for tab-like widgets.
type PaintFn<'a> = &'a dyn Fn(&egui::Painter, Rect);

/// A compact tag pill: no counter, no icon, just the label on the same
/// rounded chip background as the gallery filter tabs. Used by the tag
/// filter row and the tag editor.
pub fn tag_pill(ui: &mut Ui, label: &str, selected: bool) -> Response {
    let palette = Palette::get(ui);
    let color = if selected {
        palette.accent
    } else {
        palette.text
    };
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), FontId::proportional(12.0), color);
    let (rect, response) =
        ui.allocate_exact_size(vec2(17.0 + galley.size().x, 24.0), Sense::click());
    response.widget_info(|| {
        WidgetInfo::selected(
            WidgetType::SelectableLabel,
            response.enabled(),
            selected,
            label,
        )
    });
    let hover = hover(ui, &response);
    let selected_amount =
        ui.ctx()
            .animate_bool_with_time(response.id.with("selected"), selected, 0.15);
    let bg = icons::lerp_color(
        icons::lerp_color(palette.canvas, palette.raised, hover),
        palette.accent_tint,
        selected_amount,
    );
    let painter = ui.painter();
    painter.rect_filled(rect, theme::modal::RADIUS, bg);
    painter.galley(rect.center() - galley.size() * 0.5, galley, color);
    finish(ui, response, rect, theme::modal::RADIUS)
}

/// A tag pill with one optional remove zone on its right. The label area
/// toggles the tag; the `×` zone removes it and turns red under the pointer,
/// so the two actions never read as two separate buttons.
pub fn tag_pill_editable(
    ui: &mut Ui,
    label: &str,
    selected: bool,
    removable: bool,
) -> (Response, bool) {
    let palette = Palette::get(ui);
    let color = if selected {
        palette.accent
    } else {
        palette.text
    };
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), FontId::proportional(12.0), color);
    let remove_width = if removable { 22.0 } else { 0.0 };
    let (rect, response) = ui.allocate_exact_size(
        vec2(18.0 + galley.size().x + remove_width, 24.0),
        Sense::click(),
    );
    response.widget_info(|| {
        WidgetInfo::selected(
            WidgetType::SelectableLabel,
            response.enabled(),
            selected,
            label,
        )
    });
    let remove_rect = Rect::from_min_max(pos2(rect.right() - remove_width, rect.top()), rect.max);
    let remove_response = removable.then(|| {
        ui.interact(remove_rect, response.id.with("remove"), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
    });
    let pill_hover = hover(ui, &response);
    let selected_amount =
        ui.ctx()
            .animate_bool_with_time(response.id.with("selected"), selected, 0.15);
    let bg = icons::lerp_color(
        icons::lerp_color(palette.canvas, palette.raised, pill_hover),
        palette.accent_tint,
        selected_amount,
    );
    let painter = ui.painter();
    painter.rect_filled(rect, theme::modal::RADIUS, bg);
    painter.galley(
        pos2(rect.left() + 9.0, rect.center().y - galley.size().y * 0.5),
        galley,
        color,
    );
    let mut removed = false;
    if let Some(remove_response) = &remove_response {
        removed = remove_response.clicked();
        let remove_hover = hover(ui, remove_response);
        let paint = if removed { 1.0 } else { remove_hover };
        if paint > 0.0 {
            painter.rect_filled(
                remove_rect,
                CornerRadius {
                    nw: 0,
                    sw: 0,
                    ne: theme::modal::RADIUS,
                    se: theme::modal::RADIUS,
                },
                Color32::from_rgba_unmultiplied(
                    palette.danger.r(),
                    palette.danger.g(),
                    palette.danger.b(),
                    (58.0 * paint) as u8,
                ),
            );
        }
        let ink = icons::lerp_color(palette.muted, palette.danger, paint);
        icons::paint(
            painter,
            Icon::Close,
            Rect::from_center_size(remove_rect.center(), Vec2::splat(10.0)),
            ink,
            1.5,
        );
    }
    (finish(ui, response, rect, theme::modal::RADIUS), removed)
}

pub fn filter_tab(
    ui: &mut Ui,
    label: &str,
    count: usize,
    digits: usize,
    selected: bool,
    paint_icon: Option<PaintFn<'_>>,
) -> Response {
    filter_tab_impl(
        ui,
        label,
        count,
        digits,
        selected,
        paint_icon,
        Sense::click(),
        false,
    )
}

/// Like `filter_tab`, but the chip can be dragged (used to reorder the
/// gallery category row). While `hidden` is set the slot stays empty and
/// the caller paints the chip following the pointer instead.
pub fn filter_tab_drag(
    ui: &mut Ui,
    label: &str,
    count: usize,
    digits: usize,
    selected: bool,
    paint_icon: Option<PaintFn<'_>>,
    hidden: bool,
) -> Response {
    filter_tab_impl(
        ui,
        label,
        count,
        digits,
        selected,
        paint_icon,
        Sense::click_and_drag(),
        hidden,
    )
}

/// Paints a filter chip at an explicit rect without allocating layout
/// space — the ghost that follows the pointer while a chip is dragged.
pub fn paint_filter_tab(
    ui: &Ui,
    rect: Rect,
    label: &str,
    count: usize,
    digits: usize,
    selected: bool,
    paint_icon: Option<PaintFn<'_>>,
) {
    let palette = Palette::get(ui);
    let color = if selected {
        palette.accent
    } else {
        palette.text
    };
    let painter = ui.painter();
    let (label_galley, counter_galley, counter_width, icon_width) =
        filter_tab_galleys(painter, label, count, digits, color, paint_icon.is_some());
    paint_filter_tab_body(
        painter,
        palette,
        rect,
        label_galley,
        counter_galley,
        counter_width,
        icon_width,
        if selected { 1.0 } else { 0.0 },
        0.55,
        color,
        paint_icon,
    );
}

#[allow(clippy::too_many_arguments)]
fn filter_tab_impl(
    ui: &mut Ui,
    label: &str,
    count: usize,
    digits: usize,
    selected: bool,
    paint_icon: Option<PaintFn<'_>>,
    sense: Sense,
    hidden: bool,
) -> Response {
    let palette = Palette::get(ui);
    let color = if selected {
        palette.accent
    } else {
        palette.text
    };
    let painter = ui.painter();
    let (label, counter, counter_width, icon_width) =
        filter_tab_galleys(painter, label, count, digits, color, paint_icon.is_some());
    let (rect, response) = ui.allocate_exact_size(
        vec2(
            8.0 + icon_width + label.size().x + 5.0 + counter_width,
            29.0,
        ),
        sense,
    );
    response.widget_info(|| {
        WidgetInfo::selected(
            WidgetType::SelectableLabel,
            response.enabled(),
            selected,
            format!("{} ({count})", label.text()),
        )
    });
    let hover = hover(ui, &response);
    let selected_amount =
        ui.ctx()
            .animate_bool_with_time(response.id.with("selected"), selected, 0.15);
    let painter = ui.painter();
    if hidden {
        // The chip is being dragged: leave a quiet slot behind so the row
        // keeps its shape, and let the caller paint the ghost.
        painter.rect_filled(
            rect,
            6,
            icons::lerp_color(
                icons::lerp_color(palette.canvas, Color32::BLACK, 0.18),
                palette.raised,
                0.5,
            ),
        );
    } else {
        paint_filter_tab_body(
            painter,
            palette,
            rect,
            label.clone(),
            counter.clone(),
            counter_width,
            icon_width,
            selected_amount,
            hover,
            color,
            paint_icon,
        );
    }
    finish(ui, response, rect, 6)
}

fn filter_tab_galleys(
    painter: &egui::Painter,
    label: &str,
    count: usize,
    digits: usize,
    color: Color32,
    has_icon: bool,
) -> (
    std::sync::Arc<egui::Galley>,
    std::sync::Arc<egui::Galley>,
    f32,
    f32,
) {
    let font = FontId::proportional(12.0);
    let counter_font = FontId::monospace(10.5);
    let label_galley = painter.layout_no_wrap(label.to_owned(), font, color);
    let counter_galley = painter.layout_no_wrap(count.to_string(), counter_font.clone(), color);
    let counter_width = painter
        .layout_no_wrap("0".repeat(digits), counter_font, color)
        .size()
        .x
        + 8.0;
    let icon_width = if has_icon { 22.0 } else { 0.0 };
    (label_galley, counter_galley, counter_width, icon_width)
}

#[allow(clippy::too_many_arguments)]
fn paint_filter_tab_body(
    painter: &egui::Painter,
    palette: Palette,
    rect: Rect,
    label: std::sync::Arc<egui::Galley>,
    counter: std::sync::Arc<egui::Galley>,
    counter_width: f32,
    icon_width: f32,
    selected_amount: f32,
    hover: f32,
    color: Color32,
    paint_icon: Option<PaintFn<'_>>,
) {
    // Chips sit a step below the canvas so the row reads as a control strip,
    // and hover lifts them with a fuller fill instead of a barely-there wash.
    let base = icons::lerp_color(
        palette.canvas,
        Color32::BLACK,
        if palette.dark { 0.24 } else { 0.035 },
    );
    // Game chips are glass at rest: 75% transparent, then an opaque hover so
    // the pointer always has a clear answer.
    let [r, g, b, _] = base.to_srgba_unmultiplied();
    let base = Color32::from_rgba_unmultiplied(r, g, b, 64);
    let lit = icons::lerp_color(palette.raised, palette.text, 0.08);
    let bg = icons::lerp_color(
        icons::lerp_color(base, lit, hover),
        palette.accent_tint,
        selected_amount,
    );
    painter.rect_filled(rect, 6, bg);
    let left = rect.left() + 4.0;
    if let Some(paint_icon) = paint_icon {
        paint_icon(
            painter,
            Rect::from_center_size(pos2(left + 9.0, rect.center().y), Vec2::splat(18.0)),
        );
    }
    painter.galley(
        pos2(left + icon_width, rect.center().y - label.size().y * 0.5),
        label,
        color,
    );
    let count_rect = Rect::from_center_size(
        pos2(rect.right() - 4.0 - counter_width * 0.5, rect.center().y),
        vec2(counter_width, 17.0),
    );
    painter.rect_filled(count_rect, 5, icons::lerp_color(bg, color, 0.10));
    painter.galley(count_rect.center() - counter.size() * 0.5, counter, color);
}

pub fn icon_toggle(ui: &mut Ui, value: &mut bool, icon: Icon, label: &str, size: f32) -> Response {
    let (rect, mut response) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    if response.clicked() {
        *value = !*value;
        response.mark_changed();
    }
    response.widget_info(|| {
        WidgetInfo::selected(WidgetType::Checkbox, response.enabled(), *value, label)
    });
    let palette = Palette::get(ui);
    let enabled = ui.ctx().animate_bool(response.id.with("checked"), *value);
    let hover = hover(ui, &response);
    let fill = icons::lerp_color(
        icons::lerp_color(palette.panel, palette.raised, hover),
        palette.accent_tint,
        enabled,
    );
    let line = icons::lerp_color(palette.line, palette.accent, enabled);
    let color = icons::lerp_color(palette.muted, palette.accent, enabled);
    ui.painter().rect_filled(rect, 6, fill);
    ui.painter()
        .rect_stroke(rect, 8, Stroke::new(1.0_f32, line), StrokeKind::Inside);
    icons::paint(
        ui.painter(),
        icon,
        Rect::from_center_size(rect.center(), Vec2::splat(16.0)),
        color,
        1.55,
    );
    finish(ui, response, rect, 6).on_hover_text(label)
}

pub fn choice(ui: &mut Ui, label: &str, selected: bool) -> Response {
    choice_sized(ui, label, selected, 0.0)
}

/// Like [`choice`], but with a positive `min_width` the row is exactly
/// that wide (never narrower than the label plus its padding and check
/// mark) instead of filling the available width. For short, fixed
/// vocabularies - the playback rates - where a full-width row leaves a
/// large empty gap between the label and the check mark.
pub fn choice_sized(ui: &mut Ui, label: &str, selected: bool, min_width: f32) -> Response {
    let palette = Palette::get(ui);
    let font = FontId::proportional(13.0);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font, palette.text);
    let width = if min_width > 0.0 {
        min_width.max(galley.size().x + 26.0)
    } else {
        ui.available_width().max(galley.size().x + 42.0)
    };
    let (rect, response) = ui.allocate_exact_size(vec2(width, 29.0), Sense::click());
    response.widget_info(|| {
        WidgetInfo::selected(
            WidgetType::SelectableLabel,
            response.enabled(),
            selected,
            label,
        )
    });
    if selected || response.hovered() || response.has_focus() {
        ui.painter().rect_filled(
            rect,
            6,
            if selected {
                palette.accent_tint
            } else {
                palette.raised
            },
        );
    }
    let position = pos2(rect.left() + 9.0, rect.center().y - galley.size().y * 0.5);
    ui.painter().galley(position, galley, palette.text);
    let progress = ui.ctx().animate_bool(response.id.with("check"), selected);
    let x = rect.right() - 17.0;
    let y = rect.center().y;
    let start = pos2(x - 5.0, y);
    let middle = pos2(x - 1.5, y + 3.5);
    let end = pos2(x + 5.5, y - 3.5);
    if progress > 0.0 {
        let stroke = Stroke::new(1.6_f32, palette.accent);
        ui.painter().line_segment(
            [start, start.lerp(middle, (progress * 3.0).min(1.0))],
            stroke,
        );
        if progress > 0.33 {
            ui.painter()
                .line_segment([middle, middle.lerp(end, (progress - 0.33) / 0.67)], stroke);
        }
    }
    finish(ui, response, rect, 6)
}

/// The coloured square checkbox shared by the gallery audio popover
/// and the editor's audio card: 18×18, radius 5, filled with the
/// track's dominant colour and a white tick while checked, a quiet
/// raised square (full strength on hover) while not.
pub fn paint_colored_check(
    painter: &egui::Painter,
    rect: Rect,
    checked: bool,
    fill: Color32,
    hovered: bool,
    palette: &Palette,
) {
    painter.rect_filled(
        rect,
        CornerRadius::same(5),
        if checked {
            fill
        } else {
            palette
                .raised
                .gamma_multiply(if hovered { 1.0 } else { 0.85 })
        },
    );
    if checked {
        let center = rect.center();
        painter.add(Shape::line(
            vec![
                pos2(center.x - 4.2, center.y + 0.4),
                pos2(center.x - 1.2, center.y + 3.2),
                pos2(center.x + 4.4, center.y - 3.4),
            ],
            Stroke::new(2.0_f32, Color32::WHITE),
        ));
    }
}

/// A one-row segmented switch: equal segments on a quiet raised
/// track, the selected one filled with the accent. Returns the
/// clicked segment index (when the click landed inside) and the
/// widget response (for tooltips such as the mode description).
pub fn segmented(
    ui: &mut Ui,
    options: &[&str],
    selected: Option<usize>,
) -> (Option<usize>, egui::Response) {
    segmented_sized(ui, options, selected, 26.0)
}

/// [`segmented`] at an explicit height, for rows that line up with a taller
/// custom field beside them.
pub fn segmented_sized(
    ui: &mut Ui,
    options: &[&str],
    selected: Option<usize>,
    height: f32,
) -> (Option<usize>, egui::Response) {
    let palette = Palette::get(ui);
    let width = ui.available_width();
    if options.is_empty() {
        let (_rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        return (None, response);
    }
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    response.widget_info(|| {
        let current = selected.unwrap_or(0).min(options.len() - 1);
        let mut info =
            WidgetInfo::labeled(WidgetType::ComboBox, response.enabled(), options[current]);
        info.current_text_value = Some(options[current].to_owned());
        info
    });
    let painter = ui.painter();
    painter.rect_filled(rect, 7, palette.raised.gamma_multiply(0.55));
    let seg_w = width / options.len() as f32;
    for (index, label) in options.iter().enumerate() {
        let seg = Rect::from_min_size(
            pos2(rect.left() + index as f32 * seg_w, rect.top()),
            vec2(seg_w, height),
        );
        let is_selected = selected == Some(index);
        if is_selected {
            painter.rect_filled(seg.expand(-2.0), 5, palette.control_accent);
        }
        let color = if is_selected {
            Color32::WHITE
        } else if ui.rect_contains_pointer(seg) {
            palette.text
        } else {
            palette.muted
        };
        painter.text(
            seg.center(),
            Align2::CENTER_CENTER,
            *label,
            FontId::proportional(12.5),
            color,
        );
    }
    let clicked = (response.clicked() && response.enabled())
        .then(|| response.interact_pointer_pos())
        .flatten()
        .map(|pos| {
            (((pos.x - rect.left()) / seg_w.max(1.0)).floor() as i32)
                .clamp(0, options.len() as i32 - 1) as usize
        });
    let response = finish(ui, response, rect, 7);
    (clicked, response)
}

/// Settings row: the label sits on the left and the switch is pushed to the right
/// edge, so every control in the dialog ends on the same vertical line.
pub fn switch_row(ui: &mut Ui, value: &mut bool, label: &str) -> Response {
    switch_row_impl(ui, value, label, None)
}

/// A switch row whose label carries a pinned `(i)` explainer. The hint lives
/// behind the icon instead of under the row, so the page stays scannable.
pub fn switch_row_info(ui: &mut Ui, value: &mut bool, label: &str, tip: &str) -> Response {
    switch_row_impl(ui, value, label, Some(tip))
}

/// A switch row with an explainer pinned beside the label: the hint lives
/// behind the `(i)` icon and opens on hover instead of taking a line.
pub fn switch_row_hint(ui: &mut Ui, value: &mut bool, label: &str, hint: &str) -> Response {
    switch_row_impl(ui, value, label, Some(hint))
}

fn switch_row_impl(ui: &mut Ui, value: &mut bool, label: &str, tip: Option<&str>) -> Response {
    switch_row_frame(ui, label, |ui| {
        ui.horizontal(|ui| {
            ui.label(label);
            if let Some(tip) = tip {
                info_button(ui, &Palette::get(ui), Palette::get(ui).accent, 20.0, tip);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                switch_impl(ui, value, label)
            })
            .inner
        })
        .inner
    })
}

/// The shared chrome of a switch row: the hover wash behind it, sized to the
/// row the content actually took.
fn switch_row_frame(ui: &mut Ui, label: &str, add: impl FnOnce(&mut Ui) -> Response) -> Response {
    // The row lights up as one surface on hover: a quiet separator instead of
    // a rule under every line.
    let palette = Palette::get(ui);
    let bg = ui.painter().add(egui::Shape::Noop);
    let start = ui.cursor().top();
    let area = ui.available_rect_before_wrap();
    let inner = add(ui);
    let bottom = ui.cursor().top() - ui.spacing().item_spacing.y;
    let rect = Rect::from_min_max(
        pos2(area.left() - 6.0, start - 3.0),
        pos2(area.right() + 6.0, bottom + 3.0),
    );
    let id = ui.id().with(("switch_row", label));
    let lit = ui.ctx().animate_bool(id, ui.rect_contains_pointer(rect));
    if lit > 0.01 {
        ui.painter().set(
            bg,
            egui::Shape::rect_filled(
                rect,
                7,
                if palette.dark {
                    Color32::from_white_alpha((8.0 * lit) as u8)
                } else {
                    Color32::from_black_alpha((7.0 * lit) as u8)
                },
            ),
        );
    }
    inner
}

/// Circled `i` with a pinned explainer: clicking the icon opens the hint,
/// clicking it again (or anywhere outside) closes it. Unlike a hover tooltip it
/// survives the pointer leaving the icon, so a long paragraph can be read.
pub fn info_button(
    ui: &mut Ui,
    palette: &Palette,
    hover: Color32,
    height: f32,
    text: &str,
) -> Response {
    let pin_key = egui::Id::new("pinned_info_tooltip");
    let (rect, response) = ui.allocate_exact_size(vec2(22.0, height), Sense::click());
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, "Info"));

    let pinned = ui
        .ctx()
        .data(|data| data.get_temp::<Option<egui::Id>>(pin_key))
        .flatten();
    if response.clicked() {
        let next = if pinned == Some(response.id) {
            None
        } else {
            Some(response.id)
        };
        ui.ctx().data_mut(|data| data.insert_temp(pin_key, next));
    }
    let is_pinned = ui
        .ctx()
        .data(|data| data.get_temp::<Option<egui::Id>>(pin_key))
        .flatten()
        == Some(response.id);
    let ink = if response.hovered() || is_pinned {
        hover
    } else {
        palette.muted
    };
    ui.painter()
        .circle_stroke(rect.center(), 6.25, egui::Stroke::new(1.2_f32, ink));
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        "i",
        egui::FontId::proportional(11.0),
        ink,
    );

    if is_pinned {
        let tip_rect = pinned_info_tooltip(ui, &response, palette, text);
        let clicked = ui.input(|input| input.pointer.any_click());
        let outside = clicked
            && ui
                .input(|input| input.pointer.interact_pos())
                .is_some_and(|pos| !response.rect.contains(pos) && !tip_rect.contains(pos));
        if outside || ui.input(|input| input.key_pressed(egui::Key::Escape)) {
            ui.ctx()
                .data_mut(|data| data.remove_temp::<Option<egui::Id>>(pin_key));
        }
    }
    response
}

fn pinned_info_tooltip(ui: &Ui, response: &Response, palette: &Palette, text: &str) -> Rect {
    const MAX_WIDTH: f32 = 292.0;
    const PAD_X: f32 = 12.0;
    const PAD_TOP: f32 = 10.0;
    const PAD_BOTTOM: f32 = 9.0;
    const ARROW_H: f32 = 5.0;
    // Keep explicit paragraph breaks and left alignment for bullet lists.
    let mut job = egui::text::LayoutJob::simple(
        text.to_owned(),
        egui::FontId::proportional(12.0),
        palette.text,
        MAX_WIDTH - PAD_X * 2.0,
    );
    job.break_on_newline = true;
    job.halign = Align::LEFT;
    let galley = ui.painter().layout_job(job);
    let text_size = galley.size();
    let width = (text_size.x + PAD_X * 2.0).clamp(140.0, MAX_WIDTH);
    let mut tooltip = egui::Tooltip::for_widget(response);
    tooltip.popup = tooltip
        .popup
        .align(egui::RectAlign::TOP)
        .align_alternatives(&[])
        .gap(8.0)
        .width(width)
        .frame(egui::Frame::NONE);
    tooltip
        .show(|ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            let (rect, _) = ui.allocate_exact_size(
                vec2(width, PAD_TOP + text_size.y + PAD_BOTTOM + ARROW_H),
                Sense::hover(),
            );
            let bubble = Rect::from_min_max(rect.min, pos2(rect.right(), rect.bottom() - ARROW_H));
            ui.painter()
                .add(theme::glass_menu_surface(bubble, 7, *palette));
            ui.painter().galley(
                pos2(rect.left() + PAD_X, rect.top() + PAD_TOP),
                galley,
                palette.text,
            );
            let cx = rect.center().x;
            let base = bubble.bottom() - 1.0;
            ui.painter().add(egui::Shape::convex_polygon(
                vec![
                    pos2(cx - 4.0, base),
                    pos2(cx + 4.0, base),
                    pos2(cx, rect.bottom()),
                ],
                theme::glass_menu(*palette),
                egui::Stroke::NONE,
            ));
            rect
        })
        .map(|shown| shown.inner)
        .unwrap_or(Rect::NOTHING)
}

fn switch_impl(ui: &mut Ui, value: &mut bool, label: &str) -> Response {
    let palette = Palette::get(ui);
    let height = if settings_controls(ui) { 24.0 } else { 28.0 };
    let (rect, mut response) = ui.allocate_exact_size(vec2(40.0, height), Sense::click());
    if response.clicked() {
        *value = !*value;
        response.mark_changed();
    }
    response.widget_info(|| {
        WidgetInfo::selected(WidgetType::Checkbox, response.enabled(), *value, label)
    });
    let progress = ui
        .ctx()
        .animate_bool_with_time(response.id.with("switch"), *value, 0.16);
    // 36×20 track with a clean accent fill when on (no outline); the
    // 15 px knob slides between the ends with a soft shadow under it.
    let track = Rect::from_center_size(rect.center(), vec2(36.0, 20.0));
    let painter = ui.painter();
    let fill = icons::lerp_color(palette.raised, palette.control_accent, progress);
    painter.rect_filled(track, 10, fill);
    let center = pos2(track.left() + 9.5 + 17.0 * progress, track.center().y);
    painter.circle_filled(center + vec2(0.0, 1.5), 7.5, Color32::from_black_alpha(55));
    painter.circle_filled(
        center,
        7.5,
        icons::lerp_color(palette.muted, Color32::WHITE, progress),
    );
    finish(ui, response, rect, 6)
}

pub fn theme_switch(ui: &mut Ui, dark: bool, lang: Lang) -> Option<egui::Pos2> {
    let palette = Palette::get(ui);
    let in_settings = settings_controls(ui);
    let font = FontId::proportional(12.0);
    let options = [
        (true, "theme_dark_label", Icon::Moon),
        (false, "theme_light_label", Icon::Sun),
    ];
    let labels: Vec<String> = options
        .iter()
        .map(|(_, key, _)| t(lang, key).to_owned())
        .collect();
    let label_width = labels
        .iter()
        .map(|label| {
            ui.painter()
                .layout_no_wrap(label.clone(), font.clone(), palette.text)
                .size()
                .x
        })
        .fold(0.0, f32::max);
    const ICON: f32 = 12.0;
    const GAP: f32 = 5.0;
    // Every option is as wide as the longest label in the current language
    // plus its icon and padding, so the Polish "Ciemny" is never clipped.
    let pad = if in_settings { 8.0 } else { 10.0 };
    let option = vec2(
        label_width + ICON + GAP + pad * 2.0,
        if in_settings {
            24.0
        } else {
            TOOLBAR_HEIGHT - 4.0
        },
    );
    let margin = 2.0;
    let spacing = 2.0;
    let size = vec2(
        option.x * 2.0 + spacing + margin * 2.0,
        option.y + margin * 2.0,
    );
    ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
        let frame = if in_settings {
            egui::Frame::new()
                .fill(settings_glass(palette, 0.0))
                .corner_radius(7)
                .inner_margin(margin)
        } else {
            egui::Frame::new()
                .fill(palette.well)
                .corner_radius(7)
                .inner_margin(margin)
                .stroke(Stroke::new(1.0_f32, palette.line))
        };
        frame
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.x = spacing;
                let (row, _) = ui
                    .allocate_exact_size(vec2(option.x * 2.0 + spacing, option.y), Sense::hover());
                let slot = |index: usize| {
                    Rect::from_min_size(
                        pos2(row.left() + index as f32 * (option.x + spacing), row.top()),
                        option,
                    )
                };
                // The active background slides to the chosen side instead of
                // jumping, so the switch reads as one moving piece of glass.
                let slide = ui.ctx().animate_value_with_time(
                    ui.id().with("theme_slide"),
                    if dark { 0.0 } else { 1.0 },
                    0.18,
                );
                let (first, second) = (slot(0), slot(1));
                let pill = Rect::from_min_max(
                    pos2(egui::lerp(first.left()..=second.left(), slide), first.top()),
                    pos2(
                        egui::lerp(first.right()..=second.right(), slide),
                        first.bottom(),
                    ),
                );
                ui.painter().rect_filled(pill, 5, palette.control_accent);
                let mut change = None;
                for (index, (is_dark, _, icon)) in options.iter().copied().enumerate() {
                    let label = &labels[index];
                    let rect = slot(index);
                    let response =
                        ui.interact(rect, ui.id().with(("theme_option", index)), Sense::click());
                    let selected = is_dark == dark;
                    response.widget_info(|| {
                        WidgetInfo::selected(
                            WidgetType::SelectableLabel,
                            true,
                            selected,
                            label.as_str(),
                        )
                    });
                    let lit = hover(ui, &response);
                    let color = if selected {
                        Color32::WHITE
                    } else {
                        icons::lerp_color(palette.muted, palette.text, lit)
                    };
                    let icon_rect = Rect::from_center_size(
                        pos2(rect.left() + pad + ICON * 0.5, rect.center().y),
                        Vec2::splat(ICON),
                    );
                    icons::paint(ui.painter(), icon, icon_rect, color, 1.5);
                    ui.painter().text(
                        pos2(icon_rect.right() + GAP, rect.center().y),
                        Align2::LEFT_CENTER,
                        label,
                        font.clone(),
                        color,
                    );
                    if response.clicked() && !selected {
                        change = Some(rect.center());
                    }
                }
                change
            })
            .inner
    })
    .inner
}

pub fn favorite(
    ui: &mut Ui,
    rect: Rect,
    response: Response,
    active: bool,
    lang: Lang,
    on_image: bool,
) -> Response {
    let palette = Palette::get(ui);
    let label = t(
        lang,
        if active {
            "remove_favorite"
        } else {
            "add_favorite"
        },
    );
    response.widget_info(|| {
        WidgetInfo::selected(WidgetType::Checkbox, response.enabled(), active, label)
    });
    let progress = ui.ctx().animate_bool(response.id.with("heart"), active);
    let t = hover(ui, &response);
    let pop = (std::f32::consts::PI * progress).sin() * 3.0;
    let painter = ui.painter();
    let surface = if on_image {
        Color32::from_rgba_unmultiplied(20, 23, 26, 218)
    } else {
        palette.raised
    };
    painter.rect_filled(rect, 6, surface);
    let inactive = if on_image {
        Color32::from_gray(234)
    } else {
        palette.muted
    };
    let accent = palette.accent;
    let heart = Rect::from_center_size(rect.center(), Vec2::splat(18.0 + pop + t));
    icons::heart(
        painter,
        heart,
        icons::lerp_color(inactive, accent, progress),
        progress,
    );
    finish(ui, response, rect, 6).on_hover_text(label)
}

/// Chrome around the search text: margins, the icon and a little caret room.
const SEARCH_CHROME: f32 = 8.0 + 8.0 + 16.0 + 6.0 + 14.0;

/// Width the search field needs to keep `value` fully visible, clamped to the
/// given bounds.
pub fn search_width(ui: &Ui, value: &str, min: f32, max: f32) -> f32 {
    let font = egui::TextStyle::Body.resolve(ui.style());
    let text = ui
        .painter()
        .layout_no_wrap(value.to_owned(), font, Color32::WHITE)
        .size()
        .x;
    (text + SEARCH_CHROME).clamp(min, max)
}

pub fn search(
    ui: &mut Ui,
    value: &mut String,
    hint: &str,
    min_width: f32,
    max_width: f32,
) -> Response {
    let palette = Palette::get(ui);
    let icon_size = Vec2::splat(16.0);
    let gap = 6.0;
    // The field grows leftwards as the query gets longer, so the whole text stays
    // visible until it would start pushing the rest of the toolbar.
    let width = search_width(ui, value, min_width, max_width);
    let padding = egui::Margin::symmetric(8, 0);
    let mut frame = egui::Frame::new()
        .stroke(Stroke::new(1.0_f32, Color32::TRANSPARENT))
        .corner_radius(6)
        .inner_margin(padding)
        .begin(ui);
    frame.content_ui.set_width(width - padding.sum().x - 2.0);
    let response = frame
        .content_ui
        .with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = gap;
            let id = ui.make_persistent_id("gallery_search_edit");
            let has_focus = ui.memory(|memory| memory.has_focus(id));
            // The icon stays put so the field never changes shape while typing.
            let (icon, _) = ui.allocate_exact_size(icon_size, Sense::hover());
            let color = if has_focus {
                palette.accent
            } else {
                palette.muted
            };
            icons::paint(ui.painter(), Icon::Search, icon, color, 1.45);
            let available = ui.available_width();
            let request_focus = !has_focus
                && !ui.ctx().wants_keyboard_input()
                && !egui::Popup::is_any_open(ui.ctx())
                && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Slash));
            let response = ui.add_sized(
                vec2(available, TOOLBAR_HEIGHT - 2.0),
                egui::TextEdit::singleline(value)
                    .id(id)
                    .hint_text(RichText::new(hint).color(palette.muted))
                    .desired_width(available)
                    .margin(egui::Margin::ZERO)
                    .vertical_align(egui::Align::Center)
                    .frame(false),
            );
            if request_focus {
                response.request_focus();
            }
            response
        })
        .inner;
    let focus = response.has_focus();
    let hovered = ui.rect_contains_pointer(frame.frame.widget_rect(frame.content_ui.min_rect()));
    let amount =
        ui.ctx()
            .animate_bool_with_time(response.id.with("search_border"), focus || hovered, 0.14);
    // No border on the search field: hover/focus reads as a soft fill only.
    let (fill, _) = toolbar_surface(palette, palette.accent, TOOLBAR_TINT, amount);
    frame.frame.fill = fill;
    frame.frame.stroke = Stroke::NONE;
    frame.end(ui);
    response
}

pub fn upload_zone(ui: &mut Ui, label: &str, hint: &str, max_width: f32, height: f32) -> Response {
    let palette = Palette::get(ui);
    let (rect, _response) = ui.allocate_exact_size(
        vec2(ui.available_width().min(max_width), height),
        Sense::hover(),
    );
    let button_rect = Rect::from_center_size(rect.center() + vec2(0.0, 5.0), vec2(180.0, 42.0));
    let response = ui.interact(
        button_rect,
        ui.id().with("upload_zone_button"),
        Sense::click(),
    );
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, response.enabled(), label));
    let t = hover(ui, &response);
    let painter = ui.painter();
    painter.rect_filled(
        rect,
        12,
        icons::lerp_color(palette.panel, palette.accent_tint, 0.12 + t * 0.5),
    );
    let border = rect.shrink(5.0);
    let stroke = Stroke::new(1.0_f32, icons::lerp_color(palette.muted, palette.accent, t));
    let corners = [
        border.left_top(),
        border.right_top(),
        border.right_bottom(),
        border.left_bottom(),
        border.left_top(),
    ];
    for edge in corners.windows(2) {
        painter.extend(Shape::dashed_line(edge, stroke, 4.0, 5.0));
    }
    let icon_center = rect.center() - vec2(0.0, 35.0 + t * 3.0);
    let icon_rect = Rect::from_center_size(icon_center, Vec2::splat(38.0));
    painter.rect_filled(icon_rect, 6, palette.accent_tint);
    icons::paint(
        painter,
        Icon::Upload,
        icon_rect.shrink(8.0),
        palette.accent,
        1.7,
    );
    painter.text(
        rect.center() + vec2(0.0, 5.0),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(19.0),
        palette.text,
    );
    painter.text(
        rect.center() + vec2(0.0, 30.0),
        Align2::CENTER_CENTER,
        hint,
        FontId::proportional(13.0),
        palette.muted,
    );
    finish(ui, response, rect, 6)
}

/// Shortens the longest word-like token of `text` (usually a file
/// path) in the middle with an ellipsis, so a toast carrying
/// `C:\very\long\path\file.png` stays one readable line instead of
/// ballooning: label prefixes and the file name survive, the middle
/// directories give way.
pub fn elide_middle(text: &str, max_chars: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= max_chars || max_chars < 8 {
        return text.to_owned();
    }
    // The longest whitespace-separated token (the path, usually).
    let mut best = (0usize, 0usize);
    let mut start = 0usize;
    for (i, ch) in chars.iter().enumerate() {
        if *ch == ' ' || i + 1 == chars.len() {
            let end = if *ch == ' ' { i } else { i + 1 };
            if end - start > best.1 {
                best = (start, end - start);
            }
            start = i + 1;
        }
    }
    let (tok_start, tok_len) = best;
    let others = chars.len() - tok_len;
    if tok_len <= 8 || others + 8 > max_chars {
        // No single token dominates: elide the whole string centrally.
        let keep = (max_chars - 1) / 2;
        let head: String = chars[..keep].iter().collect();
        let tail: String = chars[chars.len() - (max_chars - 1 - keep)..]
            .iter()
            .collect();
        return format!("{head}…{tail}");
    }
    let budget = max_chars - others - 1;
    let head_len = budget / 2 + budget % 2;
    let tail_len = budget - head_len;
    let head: String = chars[tok_start..tok_start + head_len].iter().collect();
    let tail: String = chars[tok_start + tok_len - tail_len..tok_start + tok_len]
        .iter()
        .collect();
    let pre: String = chars[..tok_start].iter().collect();
    let post: String = chars[tok_start + tok_len..].iter().collect();
    format!("{pre}{head}…{tail}{post}")
}

/// Paints the one shared thin-slider look: a 4 px track in `groove`,
/// the filled part up to `fraction` in `fill_color`, and a round white
/// knob (12 px, growing to 14 px at `knob_t` 1) with a subtle shadow.
/// While `marker` is set (the slider is being dragged) the knob becomes
/// a slim 2 px line with a soft ring in that colour, so the exact
/// position stays readable under the pointer. Used by `track_slider`
/// (and through it the volume controls) and by the seek bars, so every
/// slider in the app reads the same.
pub fn thin_track(
    painter: &egui::Painter,
    track: Rect,
    fraction: f32,
    fill_color: Color32,
    groove: Color32,
    knob_t: f32,
    marker: Option<Color32>,
) {
    let fraction = fraction.clamp(0.0, 1.0);
    painter.rect_filled(track, 2, groove);
    let knob_x = egui::lerp(track.left()..=track.right(), fraction);
    if fraction > 0.0 {
        painter.rect_filled(
            Rect::from_min_max(track.left_top(), pos2(knob_x, track.bottom())),
            2,
            fill_color,
        );
    }
    let center = pos2(knob_x, track.center().y);
    if let Some(color) = marker {
        drag_marker(painter, center, color);
        return;
    }
    let radius = 6.0 + knob_t;
    painter.circle_filled(
        center + vec2(0.0, 1.5),
        radius,
        Color32::from_black_alpha(70),
    );
    painter.circle_filled(center, radius, Color32::WHITE);
}

/// The precise drag handle: a 2 px line across the track with a soft
/// semi-transparent ring around it. A fraction of the knob's footprint,
/// it never covers the position it marks.
fn drag_marker(painter: &egui::Painter, center: Pos2, color: Color32) {
    painter.circle_stroke(
        center,
        5.0,
        Stroke::new(1.0_f32, color.gamma_multiply(0.35)),
    );
    painter.rect_filled(Rect::from_center_size(center, vec2(2.0, 14.0)), 1, color);
}

/// How much slower a value moves while Shift is held during a drag.
const FINE_DRAG: f32 = 0.25;

/// Maps a held drag on a slider track to a value: the pointer position
/// while it moves freely, or a fourth of that speed while Shift is held.
/// The fine mapping is anchored where Shift went down, so the value never
/// jumps when the modifier is pressed or released mid-drag.
pub fn dragged_value(ui: &Ui, response: &Response, track: Rect, min: f32, max: f32) -> Option<f32> {
    let pos = response.interact_pointer_pos()?;
    let span = track.width().max(1.0);
    let absolute = min + ((pos.x - track.left()) / span).clamp(0.0, 1.0) * (max - min);
    let shift = ui.input(|input| input.modifiers.shift);
    let id = response.id.with("fine_drag");
    if !shift || response.drag_started() {
        ui.data_mut(|data| data.remove::<(f32, f32)>(id));
    }
    if !shift {
        return Some(absolute);
    }
    let (anchor_x, anchor_value) =
        ui.data_mut(|data| *data.get_temp_mut_or_insert_with(id, || (pos.x, absolute)));
    let fine = anchor_value + (pos.x - anchor_x) / span * (max - min) * FINE_DRAG;
    Some(fine.clamp(min.min(max), min.max(max)))
}

/// The value bubble floating above a slider handle while it is dragged:
/// a small pill in the same face colour as the delayed hints, with a
/// tail pointing down at the handle. Nothing is painted when not dragging.
pub fn drag_value_bubble(ui: &Ui, slider: Rect, fraction: f32, text: &str) {
    let palette = Palette::get(ui);
    // A tooltip layer is not clipped by the slider's own ui: the bubble
    // has to reach above the transport bar, even inside a capsule.
    let painter = ui.ctx().layer_painter(egui::LayerId::new(
        egui::Order::Tooltip,
        egui::Id::new("drag_value_bubble"),
    ));
    let galley = painter.layout_no_wrap(text.to_owned(), FontId::monospace(11.0), palette.text);
    let size = galley.size() + vec2(14.0, 7.0);
    const TAIL: f32 = 4.0;
    const GAP: f32 = 4.0;
    let fraction = fraction.clamp(0.0, 1.0);
    let handle_x = egui::lerp(slider.left()..=slider.right(), fraction);
    let mut center = pos2(handle_x, slider.top() - GAP - TAIL - size.y * 0.5);
    center.x = center.x.clamp(
        slider.left() + size.x * 0.5,
        (slider.right() - size.x * 0.5).max(slider.left() + size.x * 0.5),
    );
    let bubble = Rect::from_center_size(center, size);
    let face = if palette.dark {
        Color32::from_rgba_unmultiplied(22, 24, 30, 242)
    } else {
        Color32::from_rgba_unmultiplied(250, 250, 252, 246)
    };
    painter.rect_filled(bubble, 6, face);
    let tail_x = handle_x.clamp(bubble.left() + 8.0, bubble.right() - 8.0);
    painter.add(Shape::convex_polygon(
        vec![
            pos2(tail_x - TAIL, bubble.bottom() - 0.5),
            pos2(tail_x + TAIL, bubble.bottom() - 0.5),
            pos2(tail_x, bubble.bottom() + TAIL),
        ],
        face,
        Stroke::NONE,
    ));
    painter.galley(bubble.center() - galley.size() * 0.5, galley, palette.text);
}

/// The shared thin slider as a widget (see `thin_track`): click or
/// drag anywhere on the track; `fill_color` paints the active part.
pub fn thin_slider(
    ui: &mut Ui,
    value: &mut f32,
    min: f32,
    max: f32,
    width: f32,
    fill_color: Color32,
) -> Response {
    track_slider(ui, value, min, max, width, fill_color, false)
}

/// A slim custom slider for the audio-track popover: a 4 px track, the
/// filled part and a round knob (12 px, growing to 14 px on hover/drag)
/// in `fill_color`, with a subtle shadow under the knob. With `muted`
/// set, every slider shape is a fully opaque shade of grey instead —
/// alpha is reserved for text and icons, so the knob never shows the
/// track through it at the seam.
pub fn track_slider(
    ui: &mut Ui,
    value: &mut f32,
    min: f32,
    max: f32,
    width: f32,
    fill_color: Color32,
    muted: bool,
) -> Response {
    let palette = Palette::get(ui);
    let (rect, mut response) = ui.allocate_exact_size(vec2(width, 24.0), Sense::click_and_drag());
    if response.enabled() && response.is_pointer_button_down_on() {
        if let Some(dragged) = dragged_value(ui, &response, rect, min, max) {
            *value = dragged;
            response.mark_changed();
        }
    }
    let fraction = ((*value - min) / (max - min).max(f32::EPSILON)).clamp(0.0, 1.0);
    let center_y = rect.center().y;
    let track = Rect::from_center_size(pos2(rect.center().x, center_y), vec2(width, 4.0));
    let hover = ui.ctx().animate_bool(
        response.id.with("track_knob"),
        response.hovered() || response.dragged(),
    );
    let dragging = response.dragged().then_some(palette.text);
    let painter = ui.painter();
    if muted {
        let (track_color, filled, knob_color) = if palette.dark {
            (
                Color32::from_gray(72),
                Color32::from_gray(105),
                Color32::from_gray(140),
            )
        } else {
            (
                Color32::from_gray(185),
                Color32::from_gray(160),
                Color32::from_gray(135),
            )
        };
        painter.rect_filled(track, 2, track_color);
        let knob_x = egui::lerp(track.left()..=track.right(), fraction);
        if fraction > 0.0 {
            painter.rect_filled(
                Rect::from_min_max(track.left_top(), pos2(knob_x, track.bottom())),
                2,
                filled,
            );
        }
        if dragging.is_some() {
            drag_marker(painter, pos2(knob_x, center_y), knob_color);
        } else {
            painter.circle_filled(pos2(knob_x, center_y), 6.0 + hover, knob_color);
        }
    } else {
        let groove = if palette.dark {
            Color32::from_gray(96)
        } else {
            Color32::from_gray(175)
        };
        thin_track(
            painter, track, fraction, fill_color, groove, hover, dragging,
        );
    }
    if response.has_focus() {
        painter.rect_stroke(
            rect,
            4,
            Stroke::new(1.0_f32, palette.control_accent),
            StrokeKind::Inside,
        );
    }
    response
}

pub struct Volume {
    percent: f32,
    last_audible: f32,
}

impl Default for Volume {
    fn default() -> Self {
        Self {
            percent: 100.0,
            last_audible: 100.0,
        }
    }
}

impl Volume {
    pub fn percent(&self) -> f32 {
        self.percent
    }

    /// Restores a persisted volume without touching the player.
    pub fn set_percent(&mut self, percent: f32) {
        self.percent = percent.clamp(0.0, 100.0);
        if self.percent > 0.0 {
            self.last_audible = self.percent;
        }
    }

    /// Toggles between silence and the last audible volume.
    pub fn toggle_mute(&mut self) {
        self.percent = if self.percent == 0.0 {
            self.last_audible
        } else {
            0.0
        };
    }
}

fn hover(ui: &Ui, response: &Response) -> f32 {
    ui.ctx()
        .animate_bool(response.id.with("hover"), response.hovered())
}

fn finish(ui: &Ui, response: Response, rect: Rect, radius: u8) -> Response {
    finish_shaped(ui, response, rect, CornerRadius::same(radius))
}

fn finish_shaped(ui: &Ui, response: Response, rect: Rect, radius: CornerRadius) -> Response {
    if response.has_focus() {
        let palette = Palette::get(ui);
        ui.painter().rect_stroke(
            rect,
            radius,
            Stroke::new(1.5_f32, palette.accent),
            StrokeKind::Outside,
        );
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_distinguishes_side_holds_from_clicks_and_drags() {
        use egui::{Event, Modifiers, PointerButton, RawInput};
        let ctx = egui::Context::default();
        let mut gesture = PreviewPress::default();
        let mut frame = |time, events| {
            let mut action = PreviewAction::None;
            let _ = ctx.run(
                RawInput {
                    time: Some(time),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let (rect, response) =
                            ui.allocate_exact_size(vec2(200.0, 100.0), Sense::click_and_drag());
                        action = gesture.update(&response, Some(rect), true);
                    });
                },
            );
            action
        };
        let button = |pos, pressed| Event::PointerButton {
            pos,
            pressed,
            button: PointerButton::Primary,
            modifiers: Modifiers::NONE,
        };
        let left = pos2(35.0, 50.0);
        let right = pos2(165.0, 50.0);
        frame(0.0, vec![Event::PointerMoved(left)]);
        frame(0.1, vec![button(left, true)]);
        assert_eq!(frame(0.35, vec![]), PreviewAction::Hold(PlaybackRate::Half));
        assert_eq!(
            frame(0.4, vec![button(left, false)]),
            PreviewAction::Release
        );
        frame(0.5, vec![Event::PointerMoved(right), button(right, true)]);
        assert_eq!(
            frame(0.75, vec![]),
            PreviewAction::Hold(PlaybackRate::Double)
        );
        assert_eq!(
            frame(0.8, vec![button(right, false)]),
            PreviewAction::Release
        );
        frame(0.9, vec![button(right, true)]);
        assert_eq!(frame(1.0, vec![button(right, false)]), PreviewAction::Click);
        frame(1.1, vec![button(right, true)]);
        assert_eq!(
            frame(1.15, vec![Event::PointerMoved(left)]),
            PreviewAction::Drag
        );
        assert_eq!(frame(1.4, vec![button(left, false)]), PreviewAction::None);
    }

    #[test]
    fn language_picker_opens_and_applies_the_selected_language() {
        let ctx = egui::Context::default();
        let mut language = Lang::Pl;
        let mut frame = |events| {
            ctx.run(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        language_picker(ui, &mut language);
                    });
                },
            )
        };
        let click = |pos, pressed| {
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        };
        let _ = frame(vec![]);
        let _ = frame(click(pos2(35.0, 20.0), true));
        let _ = frame(click(pos2(35.0, 20.0), false));
        let dropdown = frame(vec![]);
        let english = dropdown
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                Shape::Text(text) if text.galley.text() == "English" => {
                    Some(text.pos + vec2(18.0, 5.0))
                }
                _ => None,
            })
            .expect("language list should be open");
        let _ = frame(click(english, true));
        let _ = frame(click(english, false));
        assert_eq!(language, Lang::En);
    }

    #[test]
    fn settings_menu_is_glass_and_applies_its_selection() {
        let ctx = egui::Context::default();
        theme::configure(&ctx, true, true, theme::Accent::Blue);
        let mut selected = false;
        let mut frame = |events| {
            ctx.run(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        settings_combo(ui, "test", "Ask", 172.0, |ui| {
                            if menu_row_sized(ui, None, "Keep original", false, None, 24.0, 7.0)
                                .clicked()
                            {
                                selected = true;
                            }
                        });
                    });
                },
            )
        };
        let click = |pos, pressed| {
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    pressed,
                    button: egui::PointerButton::Primary,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        };
        let _ = frame(vec![]);
        let _ = frame(click(pos2(35.0, 20.0), true));
        let _ = frame(click(pos2(35.0, 20.0), false));
        let rendered = frame(vec![]);
        let glass = theme::glass_menu(theme::Palette::for_context(&ctx, true));
        assert!(rendered.shapes.iter().any(|shape| match &shape.shape {
            Shape::Rect(rect) => rect.fill == glass,
            Shape::Vec(shapes) => shapes
                .iter()
                .any(|shape| matches!(shape, Shape::Rect(rect) if rect.fill == glass)),
            _ => false,
        }));
        let option = rendered
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                Shape::Text(text) if text.galley.text() == "Keep original" => {
                    Some(text.pos + vec2(18.0, 5.0))
                }
                _ => None,
            })
            .expect("settings menu should be open");
        let _ = frame(click(option, true));
        let _ = frame(click(option, false));
        assert!(selected);
    }

    #[test]
    fn favorite_badge_does_not_move_neighbor_when_count_gains_digits() {
        let ctx = egui::Context::default();
        let mut positions = Vec::new();
        for count in [1, 9, 10, 99, 100] {
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        filter_tab(ui, "Ulubione", count, 3, false, None);
                        positions.push(filter_tab(ui, "Minecraft", 42, 2, false, None).rect.left());
                    });
                });
            });
        }
        assert!(positions.windows(2).all(|pair| pair[0] == pair[1]));
    }

    #[test]
    fn glass_actions_are_lit_from_the_top_and_carry_no_full_border() {
        let palette = Palette::for_context(&egui::Context::default(), true);
        // Primary: the accent is lighter at the top than at the bottom, and
        // hovering only lifts the face further.
        let (top, bottom) = glass_action_wash(BtnKind::GlassActionPrimary, palette, 0.0);
        assert!(top.r() > bottom.r(), "{top:?} vs {bottom:?}");
        assert!(top.g() > bottom.g(), "{top:?} vs {bottom:?}");
        assert!(top.b() > bottom.b(), "{top:?} vs {bottom:?}");
        let (lit_top, _) = glass_action_wash(BtnKind::GlassActionPrimary, palette, 1.0);
        assert!(lit_top.b() > top.b(), "hover should lift the accent");
        // Secondary: dark glass, lighter on top, and translucent so the sheet
        // underneath still shows through.
        let (top, bottom) = glass_action_wash(BtnKind::GlassActionSecondary, palette, 0.0);
        assert!(top.r() > bottom.r(), "{top:?} vs {bottom:?}");
        assert!(top.b() > bottom.b(), "{top:?} vs {bottom:?}");
        assert!(bottom.a() < 255);
        let (lit_top, _) = glass_action_wash(BtnKind::GlassActionSecondary, palette, 1.0);
        assert!(lit_top.b() > top.b(), "hover should lift the glass");
        // The rim is a top-edge light only: every point of it sits on the top
        // half of the button, so nothing traces the sides or the bottom.
        let rect = Rect::from_min_size(pos2(10.0, 20.0), vec2(160.0, 34.0));
        let rim = top_rim(
            rect,
            0.0,
            glass_action_rim(BtnKind::GlassActionSecondary, palette, 0.0),
        );
        let points = match rim {
            Shape::Path(path) => path.points,
            other => panic!("rim should be a path, got {other:?}"),
        };
        assert!(points.len() > 2);
        assert!(points.iter().all(|point| point.y <= rect.center().y));
        assert!(points
            .iter()
            .any(|point| (point.y - rect.top()).abs() <= 1.0));
        // The danger face keeps the same top-edge rim but tints it red, and
        // its label is red too, so a delete never reads as a neutral action.
        let danger = glass_action_rim(BtnKind::GlassActionDanger, palette, 0.0);
        assert!(danger.r() > danger.b(), "{danger:?}");
        let danger_text = glass_action_color(BtnKind::GlassActionDanger, palette);
        assert!(danger_text.r() > danger_text.b(), "{danger_text:?}");
        // The quiet face is the most transparent of the glass actions, so a
        // tile between two labelled buttons stays in the background.
        let (quiet, _) = glass_action_wash(BtnKind::GlassActionQuiet, palette, 0.0);
        assert!(quiet.a() < 60, "{quiet:?}");
    }

    #[test]
    fn gradient_button_width_includes_tracked_label_and_second_pass() {
        let ctx = egui::Context::default();
        let label = "Download & restart";
        let mut button_width = 0.0;
        let mut painted_width = 0.0;
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0))),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let response =
                        icon_button_sized(ui, Icon::Upload, label, BtnKind::Primary, 0.0, 30.0);
                    button_width = response.rect.width();
                    let font = FontId::proportional(13.0);
                    painted_width = ui
                        .painter()
                        .layout_job(gradient_layout_job(label, font, GRADIENT_TRACKING))
                        .size()
                        .x
                        + GRADIENT_BOLD_OFFSET;
                });
            },
        );
        assert!(
            button_width >= 33.0 + painted_width + 8.0,
            "button width {button_width} is too small for painted label {painted_width}"
        );
    }

    #[test]
    fn shift_slows_a_drag_from_where_it_was_pressed() {
        use egui::{Event, Modifiers, PointerButton, RawInput};
        let ctx = egui::Context::default();
        let mut time = 0.0;
        let frame = |time: &mut f64, x: f32, shift: bool, pressed: Option<bool>| {
            *time += 0.1;
            let modifiers = Modifiers {
                shift,
                ..Modifiers::NONE
            };
            let mut events = vec![Event::PointerMoved(pos2(x, 12.0))];
            if let Some(pressed) = pressed {
                events.push(Event::PointerButton {
                    pos: pos2(x, 12.0),
                    pressed,
                    button: PointerButton::Primary,
                    modifiers,
                });
            }
            let mut value = None;
            let _ = ctx.run(
                RawInput {
                    time: Some(*time),
                    modifiers,
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let (rect, response) =
                            ui.allocate_exact_size(vec2(200.0, 24.0), Sense::click_and_drag());
                        if response.is_pointer_button_down_on() {
                            value = dragged_value(ui, &response, rect, 0.0, 100.0);
                        }
                    });
                },
            );
            value
        };
        // The widget has to exist for one frame before it can be pressed.
        let _ = frame(&mut time, 0.0, false, None);
        let _ = frame(&mut time, 100.0, false, Some(true));
        let at_120 = frame(&mut time, 120.0, false, None).expect("dragged");
        // Shift is pressed mid-drag: the value does not jump...
        let at_140 = frame(&mut time, 140.0, true, None).expect("dragged");
        assert_eq!(at_140, at_120 + 10.0);
        // ...and the next 40 px only cover a quarter of the track: 5
        // instead of the 20 the free drag would cover.
        let fine = frame(&mut time, 180.0, true, None).expect("dragged");
        assert_eq!(fine, at_140 + 5.0);
        // Releasing Shift resumes the absolute mapping.
        let free = frame(&mut time, 180.0, false, None).expect("dragged");
        assert_eq!(free, at_120 + 30.0);
        let _ = frame(&mut time, 180.0, false, Some(false));
    }
}
