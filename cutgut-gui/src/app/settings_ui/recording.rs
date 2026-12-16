//! Recording sections of the settings window: keyboard shortcuts
//! (keybind groups, rows and the edit sheet button) and the audio
//! capture app pickers (per-app include/exclude lists) with their
//! info popup.
//!
//! Extracted from `settings_ui/mod.rs`; the dispatcher stays there
//! and reaches `keybind_settings`/`edit_keybinds_button` via
//! `pub(super)`, while the clips page in `general.rs` reaches the
//! app pickers the same way. Shared widgets stay in the parent.

use super::*;
use crate::settings::ClipStorageLimitAction;

impl CutGutApp {
    /// Centered explainer for an audio list editor (always-capture /
    /// never-capture), opened by its circled-i button. Same modal
    /// treatment as the encoder explainer.
    pub(super) fn audio_list_info_window(&mut self, ui: &mut egui::Ui, lang: Lang) {
        let Some((title_key, hint_key)) = self.audio_list_info else {
            return;
        };
        let palette = Palette::get(ui);
        let frame = egui::Frame::new()
            .fill(theme::opaque_window_fill(ui.style()))
            .stroke(Stroke::new(1.0_f32, palette.line))
            .corner_radius(egui::CornerRadius::same(10))
            .shadow(egui::Shadow::default())
            .inner_margin(18.0);
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::new("recorder_audio_list_info"))
            .frame(frame)
            .show(ui.ctx(), |ui| {
                ui.set_width(380.0);
                ui.label(
                    RichText::new(t(lang, title_key))
                        .strong()
                        .size(16.0)
                        .color(palette.text),
                );
                ui.add_space(8.0);
                ui.label(
                    RichText::new(t(lang, hint_key))
                        .size(13.0)
                        .color(palette.muted),
                );
                ui.add_space(4.0);
                ui.separator();
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    close = ui.button(t(lang, "close")).clicked();
                });
            });
        if close || modal.should_close() {
            self.audio_list_info = None;
        }
    }
}

/// Clips-folder storage limit and the reaction mode for passing it:
/// the on/off switch (the budget is remembered while off), the
/// budget slider and the warn/delete-oldest combo greyed out while
/// the limit is off, plus a live usage readout from the gallery
/// snapshot. Returns true when any value changed; none of it needs
/// a recorder restart (enforcement is GUI-side), so the caller only
/// saves settings.
pub(super) fn clip_storage_limit_settings(
    ui: &mut egui::Ui,
    lang: Lang,
    palette: &Palette,
    limit_gb: &mut u32,
    action: &mut ClipStorageLimitAction,
    enabled: &mut bool,
    used_bytes: u64,
) -> bool {
    let mut changed = false;
    if widgets::switch_row(ui, enabled, t(lang, "clip_storage_limit")).changed() {
        changed = true;
        // Switching back on with an empty (legacy `0`) budget would
        // still be no limit at all: restore the default budget.
        if *enabled && *limit_gb == 0 {
            *limit_gb = 50;
        }
    }
    // Budget and reaction mode only matter with the limit on; grey
    // them out rather than hiding them, so the choices stay visible.
    ui.add_enabled_ui(*enabled, |ui| {
        settings_row(ui, t(lang, "clip_storage_limit_budget"), |ui| {
            let shown = (*limit_gb).min(200);
            let (label_rect, _) = ui.allocate_exact_size(
                egui::vec2(92.0, widgets::SETTINGS_CONTROL_HEIGHT),
                egui::Sense::hover(),
            );
            let text = if *limit_gb == 0 {
                t(lang, "clip_storage_limit_off").to_string()
            } else {
                format!("{limit_gb} GB")
            };
            ui.painter().text(
                label_rect.right_center(),
                egui::Align2::RIGHT_CENTER,
                text,
                egui::FontId::proportional(12.5),
                palette.text,
            );
            let mut value = shown.max(1) as f32;
            let slider =
                widgets::thin_slider(ui, &mut value, 1.0, 200.0, 132.0, palette.control_accent);
            let value = value.round() as u32;
            if slider.changed() && value != *limit_gb {
                *limit_gb = value;
                changed = true;
            }
        });
        settings_row(ui, t(lang, "clip_storage_limit_action"), |ui| {
            let current = t(lang, action.label());
            widgets::settings_combo(ui, "clip_storage_limit_action", current, 198.0, |ui| {
                for (mode, label) in ClipStorageLimitAction::OPTIONS {
                    let selected = *action == mode;
                    if widgets::menu_row_sized(ui, None, t(lang, label), selected, None, 22.0, 7.0)
                        .clicked()
                        && !selected
                    {
                        *action = mode;
                        changed = true;
                    }
                }
            });
        });
    });
    if *enabled && *limit_gb > 0 {
        let hint_key = match *action {
            ClipStorageLimitAction::WarnOverlay => "clip_storage_limit_action_warn_hint",
            ClipStorageLimitAction::AutoDeleteOldest => "clip_storage_limit_action_auto_hint",
        };
        ui.label(
            RichText::new(t(lang, hint_key))
                .size(11.0)
                .color(palette.muted),
        );
        let limit_bytes = u64::from(*limit_gb).saturating_mul(1_000_000_000);
        let usage = t(lang, "clip_storage_limit_usage")
            .replace(
                "{used}",
                &format!("{:.2} GB", used_bytes as f64 / 1_000_000_000.0),
            )
            .replace("{limit}", &limit_gb.to_string());
        ui.label(
            RichText::new(usage)
                .size(11.0)
                .color(if used_bytes > limit_bytes {
                    palette.danger
                } else {
                    palette.muted
                }),
        );
    } else {
        let usage = t(lang, "clip_storage_limit_usage_unlimited").replace(
            "{used}",
            &format!("{:.2}", used_bytes as f64 / 1_000_000_000.0),
        );
        ui.label(RichText::new(usage).size(11.0).color(palette.muted));
    }
    changed
}

/// Include/exclude app list editor for the Clips audio section:
/// removable chips for the current list plus an "add" picker over the
/// applications holding a live audio session. Returns true on any
/// change (the caller then flags settings changed + recorder restart).
#[allow(clippy::too_many_arguments)]
pub(super) fn app_list_editor(
    ui: &mut egui::Ui,
    lang: Lang,
    palette: &Palette,
    heading_key: &'static str,
    hint_key: &'static str,
    list: &mut Vec<String>,
    other: &[String],
    input: &mut String,
    picker_open: &mut bool,
    stretch_height: f32,
    measured_height: &mut f32,
    accent: egui::Color32,
    info_open: &mut Option<(&'static str, &'static str)>,
    scroll_into_view: bool,
) -> bool {
    let mut changed = false;
    // Heading row: section-colored tick + title, with a circled-i
    // explainer (the hint lives in the modal now, not under the title).
    let heading_rect = ui
        .horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let (tick, _) = ui.allocate_exact_size(egui::vec2(10.0, 18.0), egui::Sense::hover());
            ui.painter().rect_filled(
                egui::Rect::from_center_size(tick.center(), egui::vec2(10.0, 10.0)),
                3,
                accent,
            );
            // The section color lives only in the tick dot; the title
            // itself stays in the plain text color.
            let response = ui.label(
                RichText::new(t(lang, heading_key))
                    .size(13.0)
                    .strong()
                    .color(palette.text),
            );
            if circled_info_button(ui, palette, palette.accent, 22.0) {
                *info_open = Some((heading_key, hint_key));
            }
            response.rect
        })
        .inner;
    ui.add_space(8.0);
    // Tag-input box (Discord style): the chips and the text entry for
    // the next app share one neutral well — the same dark surface as
    // the dropdowns, no section tint. Typing a name and pressing
    // Enter adds it; the + toggles the sounding-apps picker below.
    let mut remove: Option<usize> = None;
    egui::Frame::new()
        .fill(palette.well)
        .corner_radius(6)
        .inner_margin(egui::Margin::symmetric(8, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let wrapped = ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                for (idx, stem) in list.iter().enumerate() {
                    let mut clicked = false;
                    egui::Frame::new()
                        .fill(palette.raised)
                        .stroke(Stroke::new(1.0_f32, palette.line))
                        .corner_radius(4)
                        .inner_margin(egui::Margin::symmetric(8, 3))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(stem).size(12.5).color(palette.text));
                                // Bare × (no button chrome): muted at
                                // rest, plain text color and slightly
                                // larger on hover.
                                let (xrect, xresp) = ui.allocate_exact_size(
                                    egui::vec2(18.0, 18.0),
                                    egui::Sense::click(),
                                );
                                let xresp = xresp.on_hover_cursor(egui::CursorIcon::PointingHand);
                                let hovered = xresp.hovered();
                                let icon_size = if hovered { 14.5 } else { 12.0 };
                                let ink = if hovered { palette.text } else { palette.muted };
                                icons::paint(
                                    ui.painter(),
                                    Icon::Close,
                                    egui::Rect::from_center_size(
                                        xrect.center(),
                                        egui::vec2(icon_size, icon_size),
                                    ),
                                    ink,
                                    1.8,
                                );
                                if xresp.clicked() {
                                    clicked = true;
                                }
                            });
                        });
                    if clicked {
                        remove = Some(idx);
                    }
                    // Max two chips per row: after every 2nd chip the
                    // row breaks, so further apps flow downward
                    // instead of stretching the box sideways. The text
                    // entry then follows the last chip on its row when
                    // there is room, or wraps under a full row.
                    if (idx + 1) % 2 == 0 {
                        ui.end_row();
                    }
                }
                // Inline text entry for the next app name. Sized to
                // whatever is left on the current row (minus the +
                // toggle) so the placeholder flows beside the chips
                // instead of dropping under them and leaving a hole;
                // only when the row is nearly full does it wrap.
                let remaining = ui.available_size_before_wrap().x;
                // Reserve for the edit's own 8 px margin, the 6 px
                // spacing and the 22 px toggle (plus a little slack)
                // so the toggle stays on the same row too.
                let edit_w = if remaining >= 92.0 {
                    (remaining - 40.0).clamp(52.0, 130.0)
                } else {
                    110.0
                };
                let edit = ui.add(
                    egui::TextEdit::singleline(input)
                        .hint_text(t(lang, "recorder_audio_add_placeholder"))
                        .desired_width(edit_w)
                        .font(egui::FontId::proportional(12.5))
                        .frame(false),
                );
                if edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    let mut normalized = input.trim().to_ascii_lowercase();
                    if let Some(stem) = normalized.strip_suffix(".exe") {
                        normalized = stem.to_string();
                    }
                    if !normalized.is_empty()
                        && !list.iter().any(|s| s.eq_ignore_ascii_case(&normalized))
                        && !other.iter().any(|s| s.eq_ignore_ascii_case(&normalized))
                    {
                        list.push(normalized);
                        changed = true;
                    }
                    input.clear();
                }
                if widgets::icon_square(
                    ui,
                    Icon::Plus,
                    t(lang, "recorder_audio_show_sounding"),
                    22.0,
                )
                .clicked()
                {
                    *picker_open = !*picker_open;
                }
            });
            // Report the natural height and stretch to the row target
            // (the taller box of the previous frame) so both editors
            // end at the same bottom edge. 12.0 = vertical margins.
            let natural_h = wrapped.response.rect.height();
            *measured_height = natural_h + 12.0;
            if stretch_height > 0.0 {
                let extra = (stretch_height - 12.0) - natural_h;
                if extra > 0.0 {
                    ui.add_space(extra);
                }
            }
        });
    if let Some(idx) = remove {
        list.remove(idx);
        changed = true;
    }
    ui.add_space(8.0);
    if scroll_into_view {
        ui.scroll_to_rect(heading_rect, Some(Align::Min));
    }
    changed
}

/// Shared "sounding now" picker for the audio app lists, rendered once
/// across the full width in a two-column grid. Every row offers both destinations
/// side by side — a green + for Always capture and a red ban sign for Never
/// capture — so it is never ambiguous where a click will file the app.
/// Returns true when a row added an app to either list.
#[allow(clippy::too_many_arguments)] // picker over live UI state; see params
pub(super) fn sounding_apps_picker(
    ui: &mut egui::Ui,
    lang: Lang,
    palette: &Palette,
    game_icons: &crate::game_icons::GameIcons,
    cache: &mut Vec<crate::recorder_engine::AudioSessionApp>,
    include_list: &mut Vec<String>,
    exclude_list: &mut Vec<String>,
    needle: &str,
) -> bool {
    let mut changed = false;
    if cache.is_empty() {
        ui.label(
            RichText::new(t(lang, "recorder_audio_none_sounding"))
                .size(11.5)
                .color(palette.muted),
        );
        return changed;
    }
    // Header row with a manual re-measurement: the snapshot otherwise
    // refreshes only when the picker (re)opens.
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(t(lang, "recorder_audio_sounding"))
                .size(11.5)
                .color(palette.muted),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if widgets::icon_square(ui, Icon::Refresh, t(lang, "recorder_audio_refresh"), 24.0)
                .clicked()
            {
                *cache = crate::recorder_engine::list_audio_session_apps();
            }
        });
    });
    ui.add_space(6.0);
    // Apps already on either list are not offered again — they live in
    // the tag boxes on top. While text is typed in a tag box, the
    // picker narrows to apps whose name/stem contains it.
    let needle = needle.trim().to_ascii_lowercase();
    let visible: Vec<&crate::recorder_engine::AudioSessionApp> = cache
        .iter()
        .filter(|app| {
            !include_list
                .iter()
                .any(|stem| stem.eq_ignore_ascii_case(&app.stem))
                && !exclude_list
                    .iter()
                    .any(|stem| stem.eq_ignore_ascii_case(&app.stem))
                && (needle.is_empty()
                    || app.stem.to_ascii_lowercase().contains(&needle)
                    || app.label.to_ascii_lowercase().contains(&needle))
        })
        .collect();
    if visible.is_empty() {
        let empty_key = if needle.is_empty() {
            "recorder_audio_all_listed"
        } else {
            "recorder_audio_no_match"
        };
        ui.label(
            RichText::new(t(lang, empty_key))
                .size(11.5)
                .color(palette.muted),
        );
        return changed;
    }
    // Two-column grid flowing left-to-right, then down: one app row
    // (name, level, both destination buttons) per cell.
    let cell_w = (ui.available_width() - 8.0) / 2.0;
    for (row, pair) in visible.chunks(2).enumerate() {
        if row > 0 {
            ui.add_space(4.0);
        }
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            for (col, app) in pair.iter().enumerate() {
                let app = *app;
                if col > 0 {
                    ui.add_space(8.0);
                }
                let db = 20.0 * app.peak.max(1e-6).log10();
                ui.allocate_ui(egui::vec2(cell_w, 0.0), |ui| {
                    ui.vertical(|ui| {
                        egui::Frame::new()
                            .fill(palette.raised)
                            .corner_radius(6)
                            .inner_margin(egui::Margin::symmetric(10, 6))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    // The app's native exe icon (cached by the
                                    // recorder's session scan), else a quiet glyph.
                                    let (icon_rect, _) = ui.allocate_exact_size(
                                        egui::vec2(20.0, 20.0),
                                        egui::Sense::hover(),
                                    );
                                    if !game_icons.paint_app_if_present(
                                        ui.painter(),
                                        &app.label,
                                        icon_rect,
                                    ) {
                                        icons::paint(
                                            ui.painter(),
                                            Icon::Audio,
                                            icon_rect,
                                            palette.muted,
                                            1.6,
                                        );
                                    }
                                    ui.add_space(6.0);
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&app.label)
                                                .size(12.5)
                                                .color(palette.text),
                                        )
                                        .truncate(),
                                    );
                                    ui.add_space(6.0);
                                    ui.label(
                                        theme::mono(format!("{db:.0} dB"))
                                            .size(11.5)
                                            .color(palette.muted),
                                    );
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        ui.spacing_mut().item_spacing.x = 6.0;
                                        // Deep tinted fills with a bright glyph on top.
                                        // The Never action uses a ban sign, not × — ×
                                        // already means "remove this tag" everywhere
                                        // else, and read as "dismiss this row" here.
                                        let never_bg = icons::lerp_color(
                                            palette.danger,
                                            egui::Color32::BLACK,
                                            0.55,
                                        );
                                        let never_fg = icons::lerp_color(
                                            palette.danger,
                                            egui::Color32::WHITE,
                                            0.2,
                                        );
                                        let always_bg = icons::lerp_color(
                                            palette.good,
                                            egui::Color32::BLACK,
                                            0.55,
                                        );
                                        let always_fg = icons::lerp_color(
                                            palette.good,
                                            egui::Color32::WHITE,
                                            0.2,
                                        );
                                        // Right-to-left: the ban button is added first
                                        // so it lands at the far right, green + to its left.
                                        let never_resp = ui
                                            .add(
                                                egui::Button::new("")
                                                    .fill(never_bg)
                                                    .stroke(egui::Stroke::NONE)
                                                    .min_size(egui::vec2(26.0, 24.0)),
                                            )
                                            .on_hover_text(t(lang, "recorder_audio_add_to_never"));
                                        // Ban glyph painted by hand (circle + slash):
                                        // the UI font has no ⊘ codepoint.
                                        let center = never_resp.rect.center();
                                        let stroke = egui::Stroke::new(1.8_f32, never_fg);
                                        ui.painter().circle_stroke(center, 6.0, stroke);
                                        ui.painter().line_segment(
                                            [
                                                center + egui::vec2(-4.2, 4.2),
                                                center + egui::vec2(4.2, -4.2),
                                            ],
                                            stroke,
                                        );
                                        if never_resp.clicked() {
                                            exclude_list.push(app.stem.clone());
                                            changed = true;
                                        }
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new("+").size(14.0).color(always_fg),
                                                )
                                                .fill(always_bg)
                                                .stroke(egui::Stroke::NONE)
                                                .min_size(egui::vec2(26.0, 24.0)),
                                            )
                                            .on_hover_text(t(lang, "recorder_audio_add_to_always"))
                                            .clicked()
                                        {
                                            include_list.push(app.stem.clone());
                                            changed = true;
                                        }
                                    });
                                });
                            });
                    });
                });
            }
        });
    }
    changed
}

pub(super) struct KeybindRowDef {
    pub(super) label: &'static str,
    /// The editable shortcuts of this row, left to right.
    pub(super) actions: &'static [kb::Action],
    /// Fixed alternatives, spelled out in the row's tooltip.
    hint: &'static str,
}

pub(super) struct KeybindGroup {
    pub(super) title: &'static str,
    pub(super) rows: &'static [KeybindRowDef],
}

pub(super) const KEYBIND_GROUPS: [KeybindGroup; 3] = [
    KeybindGroup {
        title: "preview",
        rows: &[
            KeybindRowDef {
                label: "kb_play",
                actions: &[kb::Action::PlayPause],
                hint: "",
            },
            KeybindRowDef {
                label: "kb_fullscreen",
                actions: &[kb::Action::Fullscreen],
                hint: "",
            },
        ],
    },
    KeybindGroup {
        title: "editor",
        rows: &[
            KeybindRowDef {
                label: "kb_open",
                actions: &[kb::Action::OpenVideo],
                hint: "",
            },
            KeybindRowDef {
                label: "kb_trim",
                actions: &[kb::Action::TrimIn, kb::Action::TrimOut],
                hint: "",
            },
            KeybindRowDef {
                label: "kb_step",
                actions: &[kb::Action::StepBack, kb::Action::StepForward],
                hint: "kb_hint_step",
            },
            KeybindRowDef {
                label: "kb_frame_step",
                actions: &[kb::Action::FrameBack, kb::Action::FrameForward],
                hint: "kb_hint_frame",
            },
            KeybindRowDef {
                label: "kb_jump",
                actions: &[kb::Action::JumpStart, kb::Action::JumpEnd],
                hint: "",
            },
            KeybindRowDef {
                label: "kb_zoom",
                actions: &[
                    kb::Action::ZoomIn,
                    kb::Action::ZoomOut,
                    kb::Action::ZoomReset,
                ],
                hint: "kb_hint_zoom",
            },
            KeybindRowDef {
                label: "kb_snapshot",
                actions: &[kb::Action::Snapshot],
                hint: "",
            },
        ],
    },
    KeybindGroup {
        title: "gallery",
        rows: &[
            KeybindRowDef {
                label: "kb_gallery",
                actions: &[kb::Action::GalleryBack],
                hint: "kb_hint_gallery_back",
            },
            KeybindRowDef {
                label: "kb_import",
                actions: &[kb::Action::GalleryImport],
                hint: "",
            },
            KeybindRowDef {
                label: "kb_gallery_navigation",
                actions: &[kb::Action::GalleryPrev, kb::Action::GalleryNext],
                hint: "",
            },
            KeybindRowDef {
                label: "kb_select_all",
                actions: &[kb::Action::GallerySelectAll],
                hint: "",
            },
        ],
    },
];

/// A keybind row matches when its action or any of its key caps does, so
/// typing `space` finds Play/pause.
fn keybind_hit(lang: Lang, query: &str, row: &KeybindRowDef, keybinds: &kb::Keybinds) -> bool {
    if matches_query(query, t(lang, row.label)) {
        return true;
    }
    if query.is_empty() {
        return false;
    }
    // Compare space-free: labels read `ctrl + o`, but the search box
    // may hold `ctrl+o` (or the spaced form) — both should hit.
    let keys_query = query.replace(' ', "");
    row.actions.iter().any(|action| {
        keybinds
            .get(*action)
            .label()
            .to_lowercase()
            .replace(' ', "")
            .contains(&keys_query)
    })
}

/// Read-only shortcut list: the keys themselves are edited on the keyboard
/// sheet, which the button at the bottom opens.
pub(super) fn keybind_settings(
    ui: &mut egui::Ui,
    lang: Lang,
    query: &str,
    keybinds: &kb::Keybinds,
    flash: Option<(&'static str, f64)>,
) {
    let palette = Palette::get(ui);
    let mut shown = 0;
    // Only the first group card takes the search pulse: it sits exactly where
    // the list starts.
    let mut lit = flash;
    for group in &KEYBIND_GROUPS {
        let rows: Vec<&KeybindRowDef> = group
            .rows
            .iter()
            .filter(|row| keybind_hit(lang, query, row, keybinds))
            .collect();
        if rows.is_empty() {
            continue;
        }
        if shown > 0 {
            ui.add_space(CARD_GAP);
        }
        shown += 1;
        let card = settings_card(palette);
        let pulse = lit.take();
        glass_card_key(ui, card, "keybinds", pulse, |ui| {
            ui.set_min_width(ui.available_width());
            // Roomy rows: the hover wash is what separates them.
            ui.spacing_mut().item_spacing.y = 10.0;
            section_heading(ui, t(lang, group.title));
            for row in rows {
                keybind_row(ui, lang, row, keybinds, palette);
            }
        });
    }
    if shown == 0 {
        ui.label(
            RichText::new(t(lang, "search_no_pages"))
                .size(12.0)
                .color(palette.muted),
        );
    }
}

/// The way into the keyboard sheet, under the list.
pub(super) fn edit_keybinds_button(ui: &mut egui::Ui, lang: Lang, palette: Palette) -> bool {
    let label = t(lang, "edit_keybinds");
    // Same width as the cards above: the scroll bar keeps its own gutter.
    let width = ui.available_width() - SCROLL_GUTTER;
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 46.0), Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    let lit = ui
        .ctx()
        .animate_bool(response.id.with("hover"), response.hovered());
    let painter = ui.painter();
    painter.rect_filled(
        rect,
        10,
        if palette.dark {
            egui::Color32::from_white_alpha((14.0 + 9.0 * lit) as u8)
        } else {
            egui::Color32::from_black_alpha((10.0 + 6.0 * lit) as u8)
        },
    );
    // No outline: the wash alone marks the button.
    painter.rect_filled(
        egui::Rect::from_min_max(rect.min, egui::pos2(rect.max.x, rect.min.y + 1.0)),
        0.5,
        egui::Color32::from_white_alpha(if palette.dark { 22 } else { 120 }),
    );
    let icon_rect = egui::Rect::from_center_size(
        egui::pos2(rect.left() + 24.0, rect.center().y),
        Vec2::splat(16.0),
    );
    icons::paint(painter, Icon::Keyboard, icon_rect, palette.accent, 1.4);
    painter.text(
        egui::pos2(rect.left() + 40.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(13.0),
        palette.text,
    );
    let chevron = egui::Rect::from_center_size(
        egui::pos2(rect.right() - 18.0, rect.center().y),
        Vec2::splat(13.0),
    );
    icons::paint(painter, Icon::Next, chevron, palette.muted, 1.2);
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(t(lang, "keyboard_hint"))
        .clicked()
}

/// The small glyph naming what a shortcut does, painted left of
/// the row's label.
fn keybind_action_icon(action: kb::Action) -> Icon {
    match action {
        kb::Action::PlayPause => Icon::Play,
        kb::Action::Fullscreen => Icon::Fullscreen,
        kb::Action::OpenVideo => Icon::Folder,
        kb::Action::TrimIn => Icon::MarkIn,
        kb::Action::TrimOut => Icon::MarkOut,
        kb::Action::StepBack | kb::Action::FrameBack | kb::Action::JumpStart => Icon::Previous,
        kb::Action::StepForward | kb::Action::FrameForward | kb::Action::JumpEnd => Icon::Next,
        kb::Action::ZoomIn => Icon::Plus,
        kb::Action::ZoomOut => Icon::Search,
        kb::Action::ZoomReset => Icon::Refresh,
        kb::Action::Snapshot => Icon::Camera,
        kb::Action::GalleryBack => Icon::Previous,
        kb::Action::GalleryImport => Icon::Upload,
        kb::Action::GalleryPrev => Icon::Previous,
        kb::Action::GalleryNext => Icon::Next,
        kb::Action::GallerySelectAll => Icon::Check,
    }
}

/// One row of the overview: the actions on the left, their keys on the right.
fn keybind_row(
    ui: &mut egui::Ui,
    lang: Lang,
    def: &KeybindRowDef,
    keybinds: &kb::Keybinds,
    palette: Palette,
) {
    let font = FontId::new(11.0, egui::FontFamily::Name("Geist Mono".into()));
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 30.0), Sense::hover());
    let painter = ui.painter();
    // No rule between the rows: the row lights up under the pointer instead.
    let lit = ui
        .ctx()
        .animate_bool(response.id.with("hover"), ui.rect_contains_pointer(rect));
    if lit > 0.01 {
        painter.rect_filled(
            rect.expand2(Vec2::new(3.0, 1.0)),
            7,
            if palette.dark {
                egui::Color32::from_white_alpha((8.0 * lit) as u8)
            } else {
                egui::Color32::from_black_alpha((7.0 * lit) as u8)
            },
        );
    }
    // A small glyph for the action itself, left of its name.
    let action_icon = def
        .actions
        .first()
        .map_or(Icon::Keyboard, |action| keybind_action_icon(*action));
    let icon_rect = egui::Rect::from_center_size(
        egui::pos2(rect.left() + 10.0, rect.center().y),
        Vec2::splat(16.0),
    );
    icons::paint(painter, action_icon, icon_rect, palette.muted, 1.5);
    painter.text(
        egui::pos2(rect.left() + 26.0, rect.center().y),
        Align2::LEFT_CENTER,
        t(lang, def.label),
        FontId::proportional(13.0),
        palette.text,
    );
    let mut right = rect.right() - 2.0;
    for action in def.actions.iter().rev() {
        let binding = keybinds.get(*action);
        let galley = painter.layout_no_wrap(binding.label(), font.clone(), palette.text);
        // 12px of padding a side (4px more than before, floor raised with
        // it): single-glyph caps like `→` or `]` keep some air around them.
        let width = (galley.size().x + 24.0).max(34.0);
        let cap = egui::Rect::from_min_size(
            egui::pos2(right - width, rect.center().y - 13.0),
            Vec2::new(width, 26.0),
        );
        // Keycap: a darker body, a soft shadow below and a bottom
        // edge — no grey outline.
        painter.rect_filled(
            cap.translate(Vec2::new(0.0, 2.0)),
            4,
            egui::Color32::from_black_alpha(55),
        );
        let body = icons::lerp_color(
            palette.raised,
            egui::Color32::BLACK,
            if palette.dark { 0.35 } else { 0.12 },
        );
        painter.rect_filled(cap, 4, body);
        painter.line_segment(
            [
                egui::pos2(cap.left() + 3.0, cap.bottom() - 1.5),
                egui::pos2(cap.right() - 3.0, cap.bottom() - 1.5),
            ],
            Stroke::new(2.0_f32, egui::Color32::from_black_alpha(50)),
        );
        painter.line_segment(
            [
                egui::pos2(cap.left() + 3.0, cap.top() + 1.0),
                egui::pos2(cap.right() - 3.0, cap.top() + 1.0),
            ],
            Stroke::new(
                1.0_f32,
                egui::Color32::from_white_alpha(if palette.dark { 26 } else { 110 }),
            ),
        );
        if matches!(binding.key, kb::Key::ArrowLeft | kb::Key::ArrowRight) {
            key_arrow(painter, cap, palette, binding.key == kb::Key::ArrowLeft);
        } else {
            painter.galley(cap.center() - galley.size() * 0.5, galley, palette.text);
        }
        right = cap.left() - 4.0;
    }
    if !def.hint.is_empty() {
        response.on_hover_text(t(lang, def.hint));
    }
}

/// The arrow keys get a drawn glyph instead of a glyph from the font.
fn key_arrow(painter: &egui::Painter, cap: egui::Rect, palette: Palette, left: bool) {
    let sign = if left { -1.0 } else { 1.0 };
    let center = cap.center();
    let tip = center + Vec2::new(sign * 4.0, 0.0);
    let stroke = Stroke::new(1.25_f32, palette.text);
    painter.line_segment([center - Vec2::new(sign * 4.0, 0.0), tip], stroke);
    painter.add(egui::Shape::line(
        vec![
            tip + Vec2::new(-sign * 3.0, -3.0),
            tip,
            tip + Vec2::new(-sign * 3.0, 3.0),
        ],
        stroke,
    ));
}
