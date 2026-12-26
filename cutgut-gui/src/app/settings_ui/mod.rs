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
mod cleanup;
mod general;
mod recording;
mod system;
pub(crate) use cleanup::CleanupSheet;
use recording::{edit_keybinds_button, keybind_settings, KEYBIND_GROUPS};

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
    Clips,
    // Last on purpose: `page as usize` indexes NAVIGATION for headings.
    System,
}

impl SettingsPage {
    const NAVIGATION: [(Self, Icon, &str); 6] = [
        (Self::General, Icon::Settings, "settings_general"),
        (Self::Folders, Icon::Folder, "settings_folders"),
        (Self::Updates, Icon::Refresh, "updates"),
        (Self::Keybinds, Icon::Keyboard, "keybinds"),
        (Self::Clips, Icon::Clapper, "recorder_clips"),
        (Self::System, Icon::Storage, "settings_system"),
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
    SearchEntry {
        page: SettingsPage::General,
        section: "appearance",
        group: "settings_appearance",
        label: "theme",
    },
    SearchEntry {
        page: SettingsPage::General,
        section: "appearance",
        group: "settings_appearance",
        label: "settings_accent",
    },
    SearchEntry {
        page: SettingsPage::General,
        section: "appearance",
        group: "settings_appearance",
        label: "language",
    },
    SearchEntry {
        page: SettingsPage::General,
        section: "appearance",
        group: "settings_appearance",
        label: "settings_background",
    },
    SearchEntry {
        page: SettingsPage::General,
        section: "playback",
        group: "settings_playback_export",
        label: "pause_overlay",
    },
    SearchEntry {
        page: SettingsPage::General,
        section: "playback",
        group: "settings_playback_export",
        label: "pause_on_minimize",
    },
    SearchEntry {
        page: SettingsPage::General,
        section: "playback",
        group: "settings_playback_export",
        label: "gallery_startup",
    },
    SearchEntry {
        page: SettingsPage::General,
        section: "playback",
        group: "settings_playback_export",
        label: "launch_on_startup",
    },
    SearchEntry {
        page: SettingsPage::General,
        section: "playback",
        group: "settings_playback_export",
        label: "export_size_unit",
    },
    SearchEntry {
        page: SettingsPage::General,
        section: "playback",
        group: "settings_playback_export",
        label: "original_cleanup",
    },
    SearchEntry {
        page: SettingsPage::General,
        section: "storage",
        group: "storage",
        label: "storage",
    },
    SearchEntry {
        page: SettingsPage::Folders,
        section: "output",
        group: "output_dir",
        label: "output_dir",
    },
    SearchEntry {
        page: SettingsPage::Folders,
        section: "folders",
        group: "gallery_dir",
        label: "gallery_dir",
    },
    SearchEntry {
        page: SettingsPage::Folders,
        section: "folders",
        group: "gallery_dir",
        label: "add_watch_folder",
    },
    SearchEntry {
        page: SettingsPage::Updates,
        section: "updates",
        group: "updates",
        label: "check_now",
    },
    SearchEntry {
        page: SettingsPage::Updates,
        section: "updates",
        group: "updates",
        label: "check_updates_startup",
    },
    SearchEntry {
        page: SettingsPage::Updates,
        section: "channel",
        group: "release_channel",
        label: "release_channel",
    },
    SearchEntry {
        page: SettingsPage::Updates,
        section: "history",
        group: "release_history",
        label: "release_history",
    },
    SearchEntry {
        page: SettingsPage::Keybinds,
        section: "keybinds",
        group: "keybinds",
        label: "keybinds",
    },
    SearchEntry {
        page: SettingsPage::Keybinds,
        section: "keybinds",
        group: "keybinds",
        label: "edit_keybinds",
    },
    SearchEntry {
        page: SettingsPage::Clips,
        section: "recorder",
        group: "recorder_clips",
        label: "recorder_enable",
    },
    SearchEntry {
        page: SettingsPage::Clips,
        section: "recorder",
        group: "recorder_clips",
        label: "recorder_hotkey",
    },
    SearchEntry {
        page: SettingsPage::Clips,
        section: "recorder",
        group: "recorder_clips",
        label: "recorder_seconds",
    },
    SearchEntry {
        page: SettingsPage::Clips,
        section: "recorder",
        group: "recorder_clips",
        label: "recorder_fps",
    },
    SearchEntry {
        page: SettingsPage::Clips,
        section: "recorder",
        group: "recorder_clips",
        label: "recorder_audio",
    },
    SearchEntry {
        page: SettingsPage::Clips,
        section: "recorder",
        group: "recorder_clips",
        label: "recorder_mic",
    },
    SearchEntry {
        page: SettingsPage::Clips,
        section: "recorder",
        group: "recorder_clips",
        label: "recorder_discord",
    },
    SearchEntry {
        page: SettingsPage::Clips,
        section: "recorder",
        group: "recorder_clips",
        label: "recorder_mic_device",
    },
    SearchEntry {
        page: SettingsPage::Clips,
        section: "recorder",
        group: "recorder_clips",
        label: "recorder_container",
    },
    SearchEntry {
        page: SettingsPage::Clips,
        section: "recorder",
        group: "recorder_clips",
        label: "recorder_bitrate",
    },
    SearchEntry {
        page: SettingsPage::Clips,
        section: "recorder",
        group: "recorder_clips",
        label: "recorder_clips_dir",
    },
    SearchEntry {
        page: SettingsPage::Clips,
        section: "recorder",
        group: "recorder_clips",
        label: "clip_storage_limit",
    },
    SearchEntry {
        page: SettingsPage::Clips,
        section: "recorder",
        group: "recorder_clips",
        label: "clip_storage_limit_action",
    },
    SearchEntry {
        page: SettingsPage::System,
        section: "system_storage",
        group: "system_storage",
        label: "system_thumbnail_cache",
    },
    SearchEntry {
        page: SettingsPage::System,
        section: "system_storage",
        group: "system_storage",
        label: "system_clear_cache",
    },
    SearchEntry {
        page: SettingsPage::System,
        section: "system_performance",
        group: "system_performance",
        label: "system_gpu_budget",
    },
    SearchEntry {
        page: SettingsPage::System,
        section: "system_performance",
        group: "system_performance",
        label: "system_gallery_workers",
    },
    SearchEntry {
        page: SettingsPage::System,
        section: "system_diagnostics",
        group: "system_diagnostics",
        label: "system_open_log_folder",
    },
    SearchEntry {
        page: SettingsPage::System,
        section: "system_diagnostics",
        group: "system_diagnostics",
        label: "system_log_size",
    },
    SearchEntry {
        page: SettingsPage::System,
        section: "system_diagnostics",
        group: "system_diagnostics",
        label: "system_reset",
    },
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
        // The sheet fills the window width (keeping the ~55 px inset on each
        // side), so every page gets the whole content column instead of a
        // narrow centred strip.
        let modal_width =
            (ctx.content_rect().width() - 110.0).max(PANEL_WIDTH + SIDEBAR_WIDTH + 46.0);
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
            .corner_radius(theme::modal::RADIUS)
            .fill(egui::Color32::TRANSPARENT)
            .stroke(Stroke::NONE)
            .shadow(shadow);
        let query = self.settings_search.trim().to_lowercase();
        let modal = egui::Modal::new(modal_id)
            .backdrop_color(widgets::modal_backdrop(Palette::for_context(ctx, dark)))
            .area(egui::Modal::default_area(modal_id).default_size([modal_width, height + 72.0]))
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
                                    ui.horizontal(|ui| {
                                        ui.add_space(8.0);
                                        ui.spacing_mut().item_spacing.x = 4.0;
                                        let (gear, _) = ui
                                            .allocate_exact_size(Vec2::splat(18.0), Sense::hover());
                                        icons::paint(
                                            ui.painter(),
                                            Icon::Settings,
                                            gear,
                                            palette.text,
                                            1.4,
                                        );
                                        ui.label(
                                            RichText::new(t(lang, "settings_title"))
                                                .size(19.0)
                                                .strong(),
                                        );
                                    });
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
                                    ui.spacing_mut().item_spacing = Vec2::new(9.0, 6.0);
                                    ui.horizontal(|ui| {
                                        ui.add_space(14.0);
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
                                    let scroll_height = if pinned { height - 54.0 } else { height };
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
                                            ui.set_width(ui.available_width());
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
                                                        SettingsPage::System => {
                                                            self.system_settings(ui, lang)
                                                        }
                                                    };
                                                });
                                            }
                                            changed = page_changed;
                                        });
                                    if pinned {
                                        ui.add_space(6.0);
                                        if edit_keybinds_button(ui, lang, palette) {
                                            self.keyboard.open(None, &self.settings.keybinds);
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
                    egui::Shape::rect_filled(
                        full,
                        theme::modal::RADIUS,
                        theme::glass_panel(palette),
                    ),
                );
                // Both washes are queued behind the content: the sheet reads as a
                // material, while the text on it stays exactly as crisp.
                ui.painter().set(
                    sheen,
                    theme::glass_sheen(full, theme::modal::RADIUS, palette),
                );
                ui.painter()
                    .set(grain, theme::glass_grain(ui.ctx(), full, palette));
                let band = egui::Rect::from_min_max(full.min, egui::pos2(split_x, full.max.y));
                ui.painter().set(
                    sidebar_bg,
                    egui::Shape::rect_filled(
                        band,
                        egui::CornerRadius {
                            nw: theme::modal::RADIUS,
                            sw: theme::modal::RADIUS,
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
        // While the clean-up sheet is on top, Escape belongs to it.
        if (close || modal.should_close()) && !self.cleanup_sheet.is_open() {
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
            let position =
                ui.ctx()
                    .animate_value_with_time(ui.id().with("selected_tab"), index as f32, 0.18);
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
                if page == SettingsPage::System {
                    self.system_cache_refresh = true;
                    self.system_log_refresh = true;
                }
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
            if hit.page == SettingsPage::System {
                self.system_cache_refresh = true;
                self.system_log_refresh = true;
            }
            self.search_flash = Some((hit.section, now));
            ui.ctx().request_repaint();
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

/// A subheading that separates a group of settings: an accent tick and the
/// group name in tracked-out mono, so Buffer / Audio / Video read as chapter
/// titles, not just labels. No hairline: the tick carries the hierarchy.
fn group_heading(ui: &mut egui::Ui, label: &str) {
    let palette = Palette::get(ui);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let (tick, _) = ui.allocate_exact_size(egui::vec2(14.0, 16.0), egui::Sense::hover());
        let bar = egui::Rect::from_center_size(tick.center(), egui::vec2(14.0, 3.0));
        ui.painter().rect_filled(bar, 1, palette.accent);
        ui.label(
            theme::mono(label.to_uppercase())
                .size(11.5)
                .extra_letter_spacing(0.35)
                .color(palette.text),
        );
    });
}

/// A settings row: label on the left, its control on the right edge.
///
/// Every row ends on the same vertical line, which is what makes a page of
/// unrelated settings read as one column instead of a stack of forms.
fn settings_row<R>(ui: &mut egui::Ui, label: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.horizontal(|ui| {
        ui.set_min_height(widgets::SETTINGS_CONTROL_HEIGHT);
        ui.label(label);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| add(ui))
            .inner
    })
    .inner
}

/// A settings row whose label carries a pinned `(i)` explainer. The hint is
/// read on demand instead of taking a line under every control.
fn settings_row_info<R>(
    ui: &mut egui::Ui,
    label: &str,
    tip: &str,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    let palette = Palette::get(ui);
    ui.horizontal(|ui| {
        ui.label(label);
        widgets::info_button(ui, &palette, palette.accent, 20.0, tip);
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
fn glass_card<R>(ui: &mut egui::Ui, frame: egui::Frame, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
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

/// A plain search box: one soft wash, no outline, a magnifier and the text
/// inset from it - the same field the gallery toolbar uses.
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
    // The icon keeps its slot whether or not there is a query, so the text
    // never shifts while typing.
    let magnifier = egui::Rect::from_center_size(
        egui::pos2(rect.left() + 18.0, rect.center().y),
        Vec2::splat(16.0),
    );
    icons::paint(ui.painter(), Icon::Search, magnifier, palette.muted, 1.45);
    let text_left = 32.0;
    let mut field = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(egui::Rect::from_min_max(
                egui::pos2(rect.left() + text_left, rect.top()),
                egui::pos2(rect.right() - 10.0, rect.bottom()),
            ))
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
            .desired_width(rect.width() - text_left - 10.0 - inset),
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
