use std::path::Path;

use cutgut::{ffmpeg, media};
use eframe::egui::{self, Align, Align2, FontId, Layout, RichText, Sense, Stroke, Vec2};

use crate::i18n::{t, Lang};
use crate::icons::{self, Icon};
use crate::keybinds as kb;
use crate::recorder_service::RecorderState;
use crate::settings::{OriginalCleanup, UpdateChannel};
use crate::theme::{self, Palette};
use crate::update::{self, Status};
use crate::widgets::{self, BtnKind};

use super::{preset_thumb, storage_usage_ui, CutGutApp};
mod general;

const PANEL_WIDTH: f32 = 520.0;
/// Gutter kept free on the right of the page for the scroll bar, so the bar
/// never sits on top of a card.
const SCROLL_GUTTER: f32 = 9.0;
const SIDEBAR_WIDTH: f32 = 158.0;
const CARD_GAP: f32 = 9.0;
/// Height of the paired actions in the update card: one primary, one ghost.
const ACTION_HEIGHT: f32 = 32.0;
const APPEARANCE_GAP: i8 = 9;
const BACKGROUND_CONTROL_WIDTH: f32 = 202.0;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SettingsPage {
    General,
    Folders,
    Updates,
    Keybinds,
    // Last on purpose: `page as usize` indexes NAVIGATION for headings.
    Clips,
}

impl SettingsPage {
    const NAVIGATION: [(Self, Icon, &str); 5] = [
        (Self::General, Icon::Settings, "settings_general"),
        (Self::Folders, Icon::Folder, "settings_folders"),
        (Self::Updates, Icon::Refresh, "updates"),
        (Self::Keybinds, Icon::Keyboard, "keybinds"),
        (Self::Clips, Icon::Film, "recorder_clips"),
    ];
}

/// One option the settings search can find.
struct SearchEntry {
    page: SettingsPage,
    /// The card that lights up when the hit is opened.
    section: &'static str,
    /// The card's own heading, used as the breadcrumb.
    group: &'static str,
    /// i18n key of the option.
    label: &'static str,
}

/// Every row of every page, in reading order.
const SEARCH_INDEX: &[SearchEntry] = &[
    SearchEntry { page: SettingsPage::General, section: "appearance", group: "settings_appearance", label: "theme" },
    SearchEntry { page: SettingsPage::General, section: "appearance", group: "settings_appearance", label: "settings_accent" },
    SearchEntry { page: SettingsPage::General, section: "appearance", group: "settings_appearance", label: "language" },
    SearchEntry { page: SettingsPage::General, section: "appearance", group: "settings_appearance", label: "settings_background" },
    SearchEntry { page: SettingsPage::General, section: "playback", group: "settings_playback_export", label: "pause_overlay" },
    SearchEntry { page: SettingsPage::General, section: "playback", group: "settings_playback_export", label: "gallery_startup" },
    SearchEntry { page: SettingsPage::General, section: "playback", group: "settings_playback_export", label: "original_cleanup" },
    SearchEntry { page: SettingsPage::General, section: "storage", group: "storage", label: "storage" },
    SearchEntry { page: SettingsPage::Folders, section: "output", group: "output_dir", label: "output_dir" },
    SearchEntry { page: SettingsPage::Folders, section: "folders", group: "gallery_dir", label: "gallery_dir" },
    SearchEntry { page: SettingsPage::Folders, section: "folders", group: "gallery_dir", label: "add_watch_folder" },
    SearchEntry { page: SettingsPage::Updates, section: "updates", group: "updates", label: "check_now" },
    SearchEntry { page: SettingsPage::Updates, section: "updates", group: "updates", label: "check_updates_startup" },
    SearchEntry { page: SettingsPage::Updates, section: "channel", group: "release_channel", label: "release_channel" },
    SearchEntry { page: SettingsPage::Updates, section: "history", group: "release_history", label: "release_history" },
    SearchEntry { page: SettingsPage::Keybinds, section: "keybinds", group: "keybinds", label: "keybinds" },
    SearchEntry { page: SettingsPage::Keybinds, section: "keybinds", group: "keybinds", label: "edit_keybinds" },
    SearchEntry { page: SettingsPage::Clips, section: "recorder", group: "recorder_clips", label: "recorder_enable" },
    SearchEntry { page: SettingsPage::Clips, section: "recorder", group: "recorder_clips", label: "recorder_hotkey" },
    SearchEntry { page: SettingsPage::Clips, section: "recorder", group: "recorder_clips", label: "recorder_seconds" },
    SearchEntry { page: SettingsPage::Clips, section: "recorder", group: "recorder_clips", label: "recorder_fps" },
    SearchEntry { page: SettingsPage::Clips, section: "recorder", group: "recorder_clips", label: "recorder_audio" },
    SearchEntry { page: SettingsPage::Clips, section: "recorder", group: "recorder_clips", label: "recorder_mic" },
    SearchEntry { page: SettingsPage::Clips, section: "recorder", group: "recorder_clips", label: "recorder_discord" },
    SearchEntry { page: SettingsPage::Clips, section: "recorder", group: "recorder_clips", label: "recorder_mic_device" },
    SearchEntry { page: SettingsPage::Clips, section: "recorder", group: "recorder_clips", label: "recorder_bitrate" },
    SearchEntry { page: SettingsPage::Clips, section: "recorder", group: "recorder_clips", label: "recorder_clips_dir" },
];

/// A live search hit, already translated.
#[derive(Clone)]
struct SearchHit {
    page: SettingsPage,
    section: &'static str,
    label: String,
    group: String,
}

impl CutGutApp {
    pub(super) fn settings_window(&mut self, ctx: &egui::Context) {
        // The keyboard sheet replaces the dialog while it is open, so the
        // two never fight for the same clicks.
        if !self.show_settings || self.keyboard.is_open() {
            return;
        }
        if !self.show_gallery && self.settings_page == SettingsPage::General {
            self.gallery.poll_usage(ctx);
        }
        // Escape first drops the query, then the dialog: clearing is the
        // cheaper of the two.
        if !self.settings_search.is_empty()
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            self.settings_search.clear();
        }
        let lang = self.lang;
        let had_glass = !self.settings.background_theme.is_empty();
        let previous_accent = self.settings.accent;
        let mut close = false;
        let mut changed = false;
        let modal_id = egui::Id::new("settings");
        // Leave the blurred gallery visible around the sheet: the dialog is
        // inset ~55px from the window edges, so it floats instead of filling.
        let height = (ctx.content_rect().height() - 200.0).clamp(240.0, 760.0);
        let mut tuned = theme::settings_style(&ctx.style(), self.settings.accent);
        // A thin bar in its own gutter: it fades in on hover and never
        // covers the cards.
        tuned.spacing.scroll = egui::style::ScrollStyle {
            bar_width: 6.0,
            floating_width: 3.0,
            floating_allocated_width: SCROLL_GUTTER,
            dormant_handle_opacity: 0.0,
            active_handle_opacity: 0.55,
            interact_handle_opacity: 0.9,
            dormant_background_opacity: 0.0,
            active_background_opacity: 0.0,
            interact_background_opacity: 0.0,
            ..egui::style::ScrollStyle::floating()
        };
        let style = std::sync::Arc::new(tuned);
        let dark = self.settings.dark_theme;
        let shadow = egui::epaint::Shadow {
            offset: [0, 26],
            blur: 70,
            spread: 0,
            color: egui::Color32::from_black_alpha(if dark { 168 } else { 104 }),
        };
        // The frame stays transparent: the glass is painted inside so the
        // sidebar can be darker than the content area.
        let frame = theme::dialog(&style)
            .inner_margin(0)
            .corner_radius(12)
            .fill(egui::Color32::TRANSPARENT)
            .stroke(Stroke::NONE)
            .shadow(shadow);
        let query = self.settings_search.trim().to_lowercase();
        let modal = egui::Modal::new(modal_id)
            .backdrop_color(egui::Color32::from_black_alpha(if dark { 124 } else { 80 }))
            .area(
                egui::Modal::default_area(modal_id)
                    .default_size([PANEL_WIDTH + SIDEBAR_WIDTH + 46.0, height + 72.0]),
            )
            .frame(frame)
            .show(ctx, |ui| {
                ui.set_style(style);
                ui.spacing_mut().item_spacing.x = 0.0;
                let palette = Palette::get(ui);
                let searching = !query.is_empty();
                let hits = self.search_hits(lang, &query);
                let hit_count = hits.len();
                let panel_bg = ui.painter().add(egui::Shape::Noop);
                let sheen = ui.painter().add(egui::Shape::Noop);
                let grain = ui.painter().add(egui::Shape::Noop);
                let sidebar_bg = ui.painter().add(egui::Shape::Noop);
                let settings = egui::UiBuilder::new().ui_stack_info(
                    egui::UiStackInfo::default().with_tag(widgets::SETTINGS_CONTROLS_TAG),
                );
                let mut split_x = 0.0;
                ui.scope_builder(settings, |ui| {
                    ui.horizontal_top(|ui| {
                        let palette = Palette::get(ui);
                        let sidebar = ui
                            .vertical(|ui| {
                                egui::Frame::new().inner_margin(14).show(ui, |ui| {
                                    ui.set_width(SIDEBAR_WIDTH);
                                    ui.set_min_height(height + 40.0);
                                    ui.add_space(4.0);
                                    ui.label(
                                        RichText::new(t(lang, "settings_title"))
                                            .size(19.0)
                                            .strong(),
                                    );
                                    ui.add_space(12.0);
                                    settings_search_field(ui, lang, &mut self.settings_search);
                                    ui.add_space(4.0);
                                    self.settings_navigation(ui, lang);
                                });
                            })
                            .response
                            .rect;
                        // No divider: the darker navigation column is
                        // already an edge of its own.
                        split_x = sidebar.right();
                        ui.vertical(|ui| {
                            egui::Frame::new()
                                .inner_margin(egui::Margin::symmetric(22, 16))
                                .show(ui, |ui| {
                                    ui.set_width(PANEL_WIDTH);
                                    ui.spacing_mut().item_spacing = Vec2::new(9.0, 6.0);
                                    ui.horizontal(|ui| {
                                        if searching {
                                            ui.label(
                                                RichText::new(t(lang, "search_results"))
                                                    .size(22.0)
                                                    .strong(),
                                            );
                                            let (badge, _) = ui.allocate_exact_size(
                                                Vec2::new(22.0, 18.0),
                                                Sense::hover(),
                                            );
                                            ui.painter().rect_filled(
                                                badge,
                                                9,
                                                if palette.dark {
                                                    egui::Color32::from_white_alpha(14)
                                                } else {
                                                    egui::Color32::from_black_alpha(12)
                                                },
                                            );
                                            ui.painter().text(
                                                badge.center(),
                                                Align2::CENTER_CENTER,
                                                hit_count.to_string(),
                                                FontId::proportional(11.0),
                                                palette.muted,
                                            );
                                        } else {
                                            let key = SettingsPage::NAVIGATION
                                                [self.settings_page as usize]
                                                .2;
                                            ui.label(
                                                RichText::new(t(lang, key)).size(22.0).strong(),
                                            );
                                        }
                                        ui.with_layout(
                                            Layout::right_to_left(Align::Center),
                                            |ui| {
                                                close = widgets::icon_square(
                                                    ui,
                                                    Icon::Close,
                                                    t(lang, "close"),
                                                    28.0,
                                                )
                                                .clicked();
                                            },
                                        );
                                    });
                                    ui.add_space(9.0);
                                    let page = self.settings_page;
                                    // The keyboard page keeps its way in
                                    // pinned under the list, so the button
                                    // is reachable without scrolling.
                                    let pinned = page == SettingsPage::Keybinds && !searching;
                                    let scroll_height = if pinned {
                                        height - 54.0
                                    } else {
                                        height
                                    };
                                    egui::ScrollArea::vertical()
                                        .id_salt((
                                            "settings_page",
                                            if searching { u8::MAX } else { page as u8 },
                                        ))
                                        // The scrollbar keeps its gutter even
                                        // on a short page, so every card is
                                        // exactly as wide as the others.
                                        .scroll_bar_visibility(
                                            egui::scroll_area::ScrollBarVisibility::AlwaysVisible,
                                        )
                                        .max_height(scroll_height)
                                        .auto_shrink([false, false])
                                        .show(ui, |ui| {
                                            // Fill whatever the viewport
                                            // leaves after the scrollbar
                                            // gutter, so no card is clipped.
                                            let width =
                                                ui.available_width().min(PANEL_WIDTH);
                                            ui.set_width(width);
                                            ui.add_space(9.0);
                                            let entered = self.settings_page_time;
                                            let mut page_changed = false;
                                            if searching {
                                                page_in(ui, entered, |ui| {
                                                    self.search_results(ui, lang, hits);
                                                });
                                            } else {
                                            page_in(ui, entered, |ui| {
                                                page_changed = match page {
                                                    SettingsPage::General => {
                                                        self.general_settings(ui, ctx, lang)
                                                    }
                                                    SettingsPage::Folders => {
                                                        self.folder_settings(ui, lang)
                                                    }
                                                    SettingsPage::Updates => {
                                                        self.update_settings(ui, lang)
                                                    }
                                                    SettingsPage::Keybinds => {
                                                        keybind_settings(
                                                            ui,
                                                            lang,
                                                            &query,
                                                            &self.settings.keybinds,
                                                            self.search_flash,
                                                        );
                                                        false
                                                    }
                                                    SettingsPage::Clips => {
                                                        self.clips_settings(ui, lang)
                                                    }
                                                };
                                            });
                                            }
                                            changed = page_changed;
                                        });
                                    if pinned {
                                        ui.add_space(6.0);
                                        if edit_keybinds_button(ui, lang, palette) {
                                            self.keyboard.open(
                                                None,
                                                &self.settings.keybinds,
                                            );
                                        }
                                    }
                                });
                        });
                    })
                });
                // Painted once the size is known: the glass sheet, the darker
                // navigation column and the rim of the pane.
                let full = ui.min_rect();

                ui.painter().set(
                    panel_bg,
                    egui::Shape::rect_filled(full, 12, theme::glass_panel(palette)),
                );
                // Both washes are queued behind the content: the sheet reads as a
                // material, while the text on it stays exactly as crisp.
                ui.painter().set(sheen, theme::glass_sheen(full, palette));
                ui.painter()
                    .set(grain, theme::glass_grain(ui.ctx(), full, palette));
                let band = egui::Rect::from_min_max(full.min, egui::pos2(split_x, full.max.y));
                ui.painter().set(
                    sidebar_bg,
                    egui::Shape::rect_filled(
                        band,
                        egui::CornerRadius {
                            nw: 12,
                            sw: 12,
                            ne: 0,
                            se: 0,
                        },
                        theme::glass_sidebar(palette),
                    ),
                );

                // The keyboard page ends in a pinned button, so the fade
                // would only band the strip above it.
                if self.settings_page != SettingsPage::Keybinds {
                    let fade = egui::Rect::from_min_max(
                        egui::pos2(split_x + 1.0, full.bottom() - 30.0),
                        egui::pos2(full.right() - 1.0, full.bottom() - 1.0),
                    );
                    theme::paint_scroll_fade(ui.painter(), fade, palette);
                }
            });
        if close || modal.should_close() {
            self.show_settings = false;
            self.settings_page = SettingsPage::General;
            self.settings_search.clear();
        }
        if changed {
            self.settings.lang = self.lang;
            let glass = !self.settings.background_theme.is_empty();
            if glass != had_glass || self.settings.accent != previous_accent {
                theme::configure(ctx, self.settings.dark_theme, glass, self.settings.accent);
            }
            self.queue_settings_save();
            if self.lang != lang || self.plan_error.is_some() {
                self.request_plan();
            }
        }
    }

    fn settings_navigation(&mut self, ui: &mut egui::Ui, lang: Lang) {
        let palette = Palette::get(ui);
        let row_height = 34.0;
        let row_step = row_height + ui.spacing().item_spacing.y;
        // The search never empties the menu: the results open beside it, so
        // the user can always see where a hit lives.
        let pages: Vec<(SettingsPage, Icon, &str)> = SettingsPage::NAVIGATION.to_vec();
        if let Some(index) = pages
            .iter()
            .position(|(page, _, _)| *page == self.settings_page)
        {
            let position = ui.ctx().animate_value_with_time(
                ui.id().with("selected_tab"),
                index as f32,
                0.18,
            );
            let top = ui.available_rect_before_wrap().min + Vec2::new(0.0, row_step * position);
            let highlight =
                egui::Rect::from_min_size(top, Vec2::new(ui.available_width(), row_height));
            ui.painter().rect_filled(highlight, 8, palette.accent_tint);
        }
        for &(page, icon, key) in &pages {
            let label = t(lang, key);
            let selected = self.settings_page == page;
            let (rect, response) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), row_height), Sense::click());
            response.widget_info(|| {
                egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, selected, label)
            });
            let painter = ui.painter();
            if !selected && response.hovered() {
                // Glass hover: never brighter than the selected row.
                let wash = if palette.dark {
                    egui::Color32::from_white_alpha(12)
                } else {
                    egui::Color32::from_black_alpha(10)
                };
                painter.rect_filled(rect, 8, wash);
            }
            let foreground = if selected {
                palette.text
            } else {
                palette.muted
            };
            let icon_rect = egui::Rect::from_center_size(
                egui::pos2(rect.left() + 17.0, rect.center().y),
                Vec2::splat(15.0),
            );
            icons::paint(painter, icon, icon_rect, foreground, 1.4);
            painter.text(
                egui::pos2(rect.left() + 30.0, rect.center().y),
                Align2::LEFT_CENTER,
                label,
                FontId::proportional(13.0),
                foreground,
            );
            if response
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                if self.settings_page != page {
                    self.settings_page_time = ui.input(|i| i.time);
                }
                // A page click leaves the results behind: the query goes.
                self.settings_search.clear();
                self.settings_page = page;
                ui.ctx().request_repaint();
            }
        }
    }

    /// Every option whose label matches the query, keybinds included.
    fn search_hits(&self, lang: Lang, query: &str) -> Vec<SearchHit> {
        if query.is_empty() {
            return Vec::new();
        }
        let mut hits: Vec<SearchHit> = SEARCH_INDEX
            .iter()
            .filter(|entry| matches_query(query, t(lang, entry.label)))
            .map(|entry| SearchHit {
                page: entry.page,
                section: entry.section,
                label: t(lang, entry.label).to_owned(),
                group: t(lang, entry.group).to_owned(),
            })
            .collect();
        for group in &KEYBIND_GROUPS {
            let group_label = t(lang, group.title);
            for row in group.rows {
                let label = t(lang, row.label);
                // Labels spell the `+` out (`ctrl + o`); compare without
                // spaces so `ctrl+o` typed either way still finds the row.
                let keys = row
                    .actions
                    .iter()
                    .map(|action| self.settings.keybinds.get(*action).label())
                    .collect::<Vec<_>>()
                    .join(" ")
                    .to_lowercase()
                    .replace(' ', "");
                let keys_query = query.replace(' ', "");
                if matches_query(query, label)
                    || matches_query(query, group_label)
                    || keys.contains(&keys_query)
                {
                    hits.push(SearchHit {
                        page: SettingsPage::Keybinds,
                        section: "keybinds",
                        label: label.to_owned(),
                        group: group_label.to_owned(),
                    });
                }
            }
        }
        hits
    }

    /// The right pane while the field holds text: grouped, clickable hits.
    fn search_results(&mut self, ui: &mut egui::Ui, lang: Lang, hits: Vec<SearchHit>) {
        let palette = Palette::get(ui);
        if hits.is_empty() {
            let card = settings_card(palette);
            glass_card(ui, card, |ui| {
                ui.set_min_width(ui.available_width());
                ui.add_space(18.0);
                ui.vertical_centered(|ui| {
                    ui.label(
                        RichText::new(t(lang, "search_no_hits"))
                            .size(14.0)
                            .color(palette.text),
                    );
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(t(lang, "search_hint"))
                            .size(12.0)
                            .color(palette.muted),
                    );
                });
                ui.add_space(18.0);
            });
            return;
        }
        let mut jump: Option<SearchHit> = None;
        let card = settings_card(palette);
        glass_card(ui, card, |ui| {
            ui.set_min_width(ui.available_width());
            let mut page: Option<SettingsPage> = None;
            for hit in &hits {
                if page != Some(hit.page) {
                    if page.is_some() {
                        ui.add_space(9.0);
                    }
                    page = Some(hit.page);
                    let heading = SettingsPage::NAVIGATION[hit.page as usize].2;
                    ui.label(
                        RichText::new(t(lang, heading).to_uppercase())
                            .size(10.5)
                            .strong()
                            .color(palette.muted),
                    );
                    ui.add_space(3.0);
                }
                if search_result_row(ui, hit, palette) {
                    jump = Some(hit.clone());
                }
            }
        });
        if let Some(hit) = jump {
            let now = ui.input(|i| i.time);
            self.settings_search.clear();
            self.settings_page = hit.page;
            self.settings_page_time = now;
            self.search_flash = Some((hit.section, now));
            ui.ctx().request_repaint();
        }
    }

    /// Centered explainer for an audio list editor (always-capture /
    /// never-capture), opened by its circled-i button. Same modal
    /// treatment as the encoder explainer.
    fn audio_list_info_window(&mut self, ui: &mut egui::Ui, lang: Lang) {
        let Some((title_key, hint_key)) = self.audio_list_info else {
            return;
        };
        let palette = Palette::get(ui);
        let frame = egui::Frame::new()
            .fill(theme::opaque_window_fill(ui.style()))
            .stroke(Stroke::new(1.0, palette.line))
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

/// Content of a freshly selected page slips into place: it starts a little
/// lower, almost invisible, and settles within a quarter of a second.
fn page_in(ui: &mut egui::Ui, entered: f64, add: impl FnOnce(&mut egui::Ui)) {
    let elapsed = (ui.input(|i| i.time) - entered) as f32;
    let progress = (elapsed / 0.26).clamp(0.0, 1.0);
    if progress >= 1.0 {
        add(ui);
        return;
    }
    // Cubic-out: a quick start and a soft landing, like a drop of water.
    let eased = 1.0 - (1.0 - progress).powi(3);
    ui.ctx().request_repaint();
    ui.add_space((1.0 - eased) * 14.0);
    ui.scope(|ui| {
        ui.set_opacity(eased);
        add(ui);
    });
}

fn section_heading(ui: &mut egui::Ui, label: &str) -> egui::Response {
    let palette = Palette::get(ui);
    ui.label(
        theme::mono(label.to_uppercase())
            .size(12.0)
            .extra_letter_spacing(0.35)
            .color(palette.text),
    )
}

/// Circled-i explainer button: one treatment everywhere (encoder
/// picker, audio list editors) — muted at rest, accent on hover.
/// `height` only sizes the hit area; the circle itself never changes.
/// Returns true when clicked.
fn circled_info_button(
    ui: &mut egui::Ui,
    palette: &Palette,
    hover: egui::Color32,
    height: f32,
) -> bool {
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(22.0, height), egui::Sense::click());
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    let ink = if response.hovered() { hover } else { palette.muted };
    // Kept small (12.5 px across) so the badge sits at the same visual
    // weight as the other iconography instead of shouting over it; the
    // 22 px hit area above stays generous.
    ui.painter()
        .circle_stroke(rect.center(), 6.25, egui::Stroke::new(1.2_f32, ink));
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        "i",
        egui::FontId::proportional(11.0),
        ink,
    );
    response.clicked()
}

/// Include/exclude app list editor for the Clips audio section:
/// removable chips for the current list plus an "add" picker over the
/// applications holding a live audio session. Returns true on any
/// change (the caller then flags settings changed + recorder restart).
#[allow(clippy::too_many_arguments)]
fn app_list_editor(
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
            let (tick, _) =
                ui.allocate_exact_size(egui::vec2(10.0, 18.0), egui::Sense::hover());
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
                        .stroke(Stroke::new(1.0, palette.line))
                        .corner_radius(4)
                        .inner_margin(egui::Margin::symmetric(8, 3))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(stem).size(12.5).color(palette.text),
                                );
                                // Bare × (no button chrome): muted at
                                // rest, plain text color and slightly
                                // larger on hover.
                                let (xrect, xresp) = ui.allocate_exact_size(
                                    egui::vec2(18.0, 18.0),
                                    egui::Sense::click(),
                                );
                                let xresp =
                                    xresp.on_hover_cursor(egui::CursorIcon::PointingHand);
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
                    &t(lang, "recorder_audio_show_sounding"),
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
fn sounding_apps_picker(
    ui: &mut egui::Ui,
    lang: Lang,
    palette: &Palette,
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
            if widgets::icon_square(
                ui,
                Icon::Refresh,
                &t(lang, "recorder_audio_refresh"),
                24.0,
            )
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
                        let never_bg =
                            icons::lerp_color(palette.danger, egui::Color32::BLACK, 0.55);
                        let never_fg =
                            icons::lerp_color(palette.danger, egui::Color32::WHITE, 0.2);
                        let always_bg =
                            icons::lerp_color(palette.good, egui::Color32::BLACK, 0.55);
                        let always_fg =
                            icons::lerp_color(palette.good, egui::Color32::WHITE, 0.2);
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

/// A subheading that separates a group of settings: an accent tick, the
/// group name in tracked-out mono, and a hairline running to the card edge,
/// so Buffer / Audio / Video read as chapter titles, not just labels.
fn group_heading(ui: &mut egui::Ui, label: &str) {
    let palette = Palette::get(ui);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let (tick, _) = ui.allocate_exact_size(egui::vec2(14.0, 16.0), egui::Sense::hover());
        let bar = egui::Rect::from_center_size(tick.center(), egui::vec2(14.0, 3.0));
        ui.painter().rect_filled(bar, 1, palette.accent);
        let response = ui.label(
            theme::mono(label.to_uppercase())
                .size(11.5)
                .extra_letter_spacing(0.35)
                .color(palette.text),
        );
        let (line, _) = ui.allocate_exact_size(
            egui::vec2(ui.available_width().max(0.0), 16.0),
            egui::Sense::hover(),
        );
        ui.painter().hline(
            line.x_range(),
            response.rect.center().y,
            egui::Stroke::new(1.0_f32, palette.line),
        );
    });
}

/// A settings row: label on the left, its control on the right edge.
///
/// Every row ends on the same vertical line, which is what makes a page of
/// unrelated settings read as one column instead of a stack of forms.
fn settings_row<R>(ui: &mut egui::Ui, label: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.horizontal(|ui| {
        ui.label(label);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| add(ui))
            .inner
    })
    .inner
}

/// A settings section: a translucent pane with a lit top rim, so the layers
/// of the dialog read through each other.
fn settings_card(palette: Palette) -> egui::Frame {
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(14, 12))
        .corner_radius(10)
        .fill(theme::glass_card(palette))
}

/// Shows a card and paints its glass rim on top, once its size is known.
fn glass_card<R>(
    ui: &mut egui::Ui,
    frame: egui::Frame,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    glass_card_key(ui, frame, "", None, add)
}

/// The same card, but it pulses when the search jumps to it.
fn glass_card_key<R>(
    ui: &mut egui::Ui,
    frame: egui::Frame,
    key: &'static str,
    flash: Option<(&'static str, f64)>,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    // The pane itself is the material: a translucent fill and one bright pixel
    // along the top edge. No per-card bloom; the dialog gets its single light
    // from the sheet's own top gradient.
    let palette = Palette::get(ui);
    let inner = frame.show(ui, add);
    let rect = inner.response.rect;
    let inset = 12.0_f32.min(rect.width() * 0.25);
    ui.painter().rect_filled(
        egui::Rect::from_min_max(
            egui::pos2(rect.left() + inset, rect.top() + 0.5),
            egui::pos2(rect.right() - inset, rect.top() + 1.5),
        ),
        0.5,
        egui::Color32::from_white_alpha(if palette.dark { 26 } else { 165 }),
    );
    if let Some((target, start)) = flash {
        if target == key {
            let now = ui.input(|i| i.time);
            let progress = ((now - start) / 1.6).clamp(0.0, 1.0) as f32;
            if progress < 1.0 {
                // Bring the card into view on the first frames, then fade a
                // soft halo out of it: light, never a frame.
                if progress < 0.12 {
                    ui.scroll_to_rect(rect, Some(Align::Center));
                }
                let palette = Palette::get(ui);
                let alpha = (1.0 - progress).powf(1.6);
                let painter = ui.painter();
                painter.rect_filled(
                    rect.expand(8.0),
                    18,
                    palette.accent.gamma_multiply(0.05 * alpha),
                );
                painter.rect_filled(
                    rect.expand(3.0),
                    14,
                    palette.accent.gamma_multiply(0.09 * alpha),
                );
                painter.rect_filled(rect, 10, palette.accent.gamma_multiply(0.13 * alpha));
                ui.ctx().request_repaint();
            }
        }
    }
    inner.inner
}

/// One row of the search results: the option on the left, its card on the
/// right, a quiet hover wash linking the two.
fn search_result_row(ui: &mut egui::Ui, hit: &SearchHit, palette: Palette) -> bool {
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 32.0), Sense::click());
    let painter = ui.painter();
    if response.hovered() {
        painter.rect_filled(
            rect,
            6,
            if palette.dark {
                egui::Color32::from_white_alpha(8)
            } else {
                egui::Color32::from_black_alpha(7)
            },
        );
    }
    painter.text(
        egui::pos2(rect.left() + 8.0, rect.center().y),
        Align2::LEFT_CENTER,
        &hit.label,
        FontId::proportional(13.0),
        palette.text,
    );
    if hit.group != hit.label {
        painter.text(
            egui::pos2(rect.right() - 8.0, rect.center().y),
            Align2::RIGHT_CENTER,
            &hit.group,
            FontId::proportional(11.5),
            palette.muted,
        );
    }
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

/// A plain search box: one soft wash, no outline, text inset from the edge.
fn settings_search_field(ui: &mut egui::Ui, lang: Lang, query: &mut String) {
    let palette = Palette::get(ui);
    let width = ui.available_width();
    let height = 30.0;
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click());
    let hover = response.hovered();
    let fill = if palette.dark {
        egui::Color32::from_white_alpha(if hover { 17 } else { 11 })
    } else {
        egui::Color32::from_black_alpha(if hover { 10 } else { 7 })
    };
    ui.painter().rect_filled(rect, 8, fill);
    let mut field = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect.shrink2(Vec2::new(10.0, 0.0)))
            .layout(Layout::left_to_right(Align::Center)),
    );
    let has_text = !query.is_empty();
    let inset = if has_text { 20.0 } else { 0.0 };
    let edit = field.add(
        egui::TextEdit::singleline(query)
            .frame(false)
            .hint_text(
                RichText::new(t(lang, "settings_search"))
                    .size(12.0)
                    .color(palette.muted),
            )
            .font(egui::TextStyle::Small)
            .margin(egui::Margin::ZERO)
            .desired_width(rect.width() - 20.0 - inset),
    );
    let mut cleared = false;
    if has_text {
        let clear = egui::Rect::from_center_size(
            egui::pos2(rect.right() - 14.0, rect.center().y),
            Vec2::splat(18.0),
        );
        let response = ui.interact(clear, ui.id().with("search_clear"), Sense::click());
        let lit = response.hovered();
        if lit {
            ui.painter().rect_filled(
                clear,
                9,
                if palette.dark {
                    egui::Color32::from_white_alpha(26)
                } else {
                    egui::Color32::from_black_alpha(18)
                },
            );
        }
        icons::paint(
            ui.painter(),
            Icon::Close,
            clear.shrink(4.5),
            if lit { palette.text } else { palette.muted },
            1.3,
        );
        cleared = response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(t(lang, "search_clear"))
            .clicked();
        if cleared {
            query.clear();
        }
    }
    if response.clicked() || cleared {
        edit.request_focus();
    }
}

fn matches_query(query: &str, label: &str) -> bool {
    query.is_empty() || label.to_lowercase().contains(query)
}

struct KeybindRowDef {
    label: &'static str,
    /// The editable shortcuts of this row, left to right.
    actions: &'static [kb::Action],
    /// Fixed alternatives, spelled out in the row's tooltip.
    hint: &'static str,
}

struct KeybindGroup {
    title: &'static str,
    rows: &'static [KeybindRowDef],
}

const KEYBIND_GROUPS: [KeybindGroup; 3] = [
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
fn keybind_settings(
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
fn edit_keybinds_button(ui: &mut egui::Ui, lang: Lang, palette: Palette) -> bool {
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
    let lit = ui.ctx().animate_bool(
        response.id.with("hover"),
        ui.rect_contains_pointer(rect),
    );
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
    painter.text(
        egui::pos2(rect.left() + 2.0, rect.center().y),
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
        painter.rect_filled(
            cap,
            3,
            if palette.dark {
                egui::Color32::from_white_alpha(12)
            } else {
                egui::Color32::from_black_alpha(12)
            },
        );
        painter.rect_stroke(
            cap,
            3,
            Stroke::new(2.0_f32, theme::glass_edge(palette, 18)),
            egui::StrokeKind::Inside,
        );
        if matches!(binding.key, kb::Key::ArrowLeft | kb::Key::ArrowRight) {
            key_arrow(
                painter,
                cap,
                palette,
                binding.key == kb::Key::ArrowLeft,
            );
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
