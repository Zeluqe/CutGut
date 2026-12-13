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

    fn general_settings(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, lang: Lang) -> bool {
        let card = settings_card(Palette::get(ui));
        let flash = self.search_flash;
        let mut changed = glass_card_key(
            ui,
            card.inner_margin(egui::Margin::symmetric(14, APPEARANCE_GAP)),
            "appearance",
            flash,
            |ui| {
                ui.set_min_width(ui.available_width());
                self.appearance_settings(ui, ctx, lang)
            },
        );
        ui.add_space(CARD_GAP);
        changed |= glass_card_key(ui, card, "playback", flash, |ui| {
            ui.set_min_width(ui.available_width());
            section_heading(ui, t(lang, "settings_playback_export"));
            self.playback_settings(ui, lang)
        });
        ui.add_space(CARD_GAP);
        glass_card_key(ui, card, "storage", flash, |ui| {
            ui.set_min_width(ui.available_width());
            storage_usage_ui(ui, &self.gallery, lang, &mut self.storage_pie, |ui| {
                section_heading(ui, t(lang, "storage"));
            });
        });
        if !ffmpeg::ffmpeg_available()
            && widgets::icon_button(
                ui,
                Icon::Upload,
                t(lang, "install_ffmpeg"),
                BtnKind::Secondary,
                0.0,
            )
            .clicked()
        {
            self.ffmpeg_setup.prompt();
        }
        changed
    }

    fn appearance_settings(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, lang: Lang) -> bool {
        ui.spacing_mut().item_spacing.y = f32::from(APPEARANCE_GAP);
        ui.spacing_mut().interact_size.y = widgets::SETTINGS_CONTROL_HEIGHT;
        let mut changed = false;
        section_heading(ui, t(lang, "settings_appearance"));
        // Three rows, one decision each: the language is a page of its own, the
        // theme is a single toggle, and the accent is a row of swatches.
        changed |= settings_row(ui, t(lang, "language"), |ui| {
            widgets::language_picker(ui, &mut self.lang)
        });
        if let Some(origin) = settings_row(ui, t(lang, "theme"), |ui| {
            widgets::theme_switch(ui, self.settings.dark_theme, lang)
        }) {
            self.toggle_theme(ctx, origin);
        }
        changed |= settings_row(ui, t(lang, "settings_accent"), |ui| {
            accent_picker(ui, lang, &mut self.settings.accent)
        });
        changed |= self.background_settings(ui, ctx, lang);
        changed
    }

    fn background_settings(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, lang: Lang) -> bool {
        let mut changed = false;
        let (label, default, reset, failure) = if lang == Lang::Pl {
            (
                "Tło",
                "Domyślne",
                "Przywróć",
                "Nie udało się zmienić pliku tła",
            )
        } else {
            (
                "Background",
                "Default",
                "Reset",
                "Could not change the background file",
            )
        };
        let (custom_preset, picked) = ui
            .horizontal(|ui| {
                ui.label(label);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let is_default = self.settings.background_theme.is_empty();
                    let selected = theme::background_preset(&self.settings.background_theme)
                        .map_or(default, |preset| preset.label(lang));
                    widgets::settings_combo(
                        ui,
                        "background_theme",
                        selected,
                        BACKGROUND_CONTROL_WIDTH,
                        |ui| {
                            ui.set_max_width(316.0);
                            if widgets::theme_row(ui, None, default, is_default).clicked()
                                && !is_default
                            {
                                self.settings.background_theme.clear();
                                changed = true;
                            }
                            for preset in theme::BACKGROUND_PRESETS {
                                let thumb = if preset.id == "custom-media" {
                                    self.background
                                        .recent_previews(preset, ctx)
                                        .ok()
                                        .and_then(|previews| previews.first())
                                        .map(|preview| preview.texture.clone())
                                } else {
                                    preset_thumb(ctx, &mut self.theme_thumbs, preset)
                                };
                                let selected = self.settings.background_theme == preset.id;
                                if widgets::theme_row(
                                    ui,
                                    thumb.as_ref(),
                                    preset.label(lang),
                                    selected,
                                )
                                .clicked()
                                    && !selected
                                {
                                    self.settings.background_theme = preset.id.to_owned();
                                    changed = true;
                                }
                            }
                        },
                    );
                    let preset = theme::background_preset(&self.settings.background_theme)
                        .filter(|preset| preset.id == "custom-media");
                    let picked = preset.and_then(|preset| {
                        let mut picked = None;
                        match self.background.recent_previews(preset, ctx) {
                            Ok(previews) => {
                                let size = Vec2::new(36.0, widgets::SETTINGS_CONTROL_HEIGHT);
                                for preview in previews {
                                    let response = ui
                                        .add(
                                            egui::Image::new((preview.texture.id(), size))
                                                .uv(theme::cover_uv(
                                                    preview.texture.size_vec2(),
                                                    size,
                                                ))
                                                .corner_radius(
                                                    ui.visuals().widgets.inactive.corner_radius,
                                                )
                                                .sense(Sense::click()),
                                        )
                                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                                        .on_hover_text(&preview.name);
                                    response.widget_info(|| {
                                        egui::WidgetInfo::labeled(
                                            egui::WidgetType::Button,
                                            true,
                                            &preview.name,
                                        )
                                    });
                                    if response.clicked() {
                                        picked = Some(preview.path.clone());
                                    }
                                }
                            }
                            Err(error) => {
                                let message = format!("{failure} · {error}");
                                ui.add(egui::Label::new(&message).truncate())
                                    .on_hover_text(message);
                            }
                        }
                        picked
                    });
                    (preset, picked)
                })
                .inner
            })
            .inner;

        if let Some(preset) = custom_preset {
            if let Some(path) = picked {
                if let Err(error) = self.background.use_recent_image(preset, &path) {
                    self.show_toast(format!("{failure} · {error}"));
                }
            }
            let (choose, reset_clicked) = ui
                .horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let width = (BACKGROUND_CONTROL_WIDTH - ui.spacing().item_spacing.x) / 2.0;
                        let choose = widgets::icon_button(
                            ui,
                            Icon::Image,
                            t(lang, "choose"),
                            BtnKind::Secondary,
                            width,
                        )
                        .clicked();
                        let reset = ui
                            .add_enabled_ui(preset.has_custom_image(), |ui| {
                                widgets::icon_button(
                                    ui,
                                    Icon::Refresh,
                                    reset,
                                    BtnKind::Secondary,
                                    width,
                                )
                            })
                            .inner
                            .clicked();
                        (choose, reset)
                    })
                    .inner
                })
                .inner;
            if choose {
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter(
                        "PNG / JPEG / GIF / Video",
                        &[
                            "png", "jpg", "jpeg", "gif", "mp4", "mkv", "webm", "mov", "avi", "m4v",
                        ],
                    )
                    .pick_file()
                {
                    if let Err(error) = self.background.set_custom_image(preset, &path) {
                        self.show_toast(format!("{failure} · {error}"));
                    }
                }
            }
            if reset_clicked {
                if let Err(error) = self.background.reset_custom_image(preset) {
                    self.show_toast(format!("{failure} · {error}"));
                }
            }
        }

        changed
    }

    fn playback_settings(&mut self, ui: &mut egui::Ui, lang: Lang) -> bool {
        let mut changed = false;
        changed |= widgets::switch_row(
            ui,
            &mut self.settings.pause_overlay,
            t(lang, "pause_overlay"),
        )
        .changed();
        changed |= widgets::switch_row(
            ui,
            &mut self.settings.gallery_on_startup,
            t(lang, "gallery_startup"),
        )
        .changed();
        ui.horizontal(|ui| {
            ui.label(t(lang, "original_cleanup"));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let current = t(lang, self.settings.original_cleanup.label());
                widgets::settings_combo(ui, "original_cleanup_mode", current, 172.0, |ui| {
                    for (mode, label) in OriginalCleanup::OPTIONS {
                        let selected = self.settings.original_cleanup == mode;
                        if widgets::menu_row_sized(
                            ui,
                            None,
                            t(lang, label),
                            selected,
                            None,
                            22.0,
                            7.0,
                        )
                        .clicked()
                            && !selected
                        {
                            self.settings.original_cleanup = mode;
                            changed = true;
                        }
                    }
                });
            });
        });
        changed
    }

    fn folder_settings(&mut self, ui: &mut egui::Ui, lang: Lang) -> bool {
        let palette = Palette::get(ui);
        let card = settings_card(palette);
        let flash = self.search_flash;
        let control_height = widgets::SETTINGS_CONTROL_HEIGHT;
        let mut action = None;
        let mut same_changed = false;
        glass_card_key(ui, card, "output", flash, |ui| {
            ui.set_min_width(ui.available_width());
            section_heading(ui, t(lang, "output_dir"));
            ui.label(
                RichText::new(t(lang, "output_folder_hint"))
                    .size(12.0)
                    .color(palette.muted),
            );
            ui.add_space(4.0);
            // With "next to the edited clip" on, the fixed output folder is
            // dormant: exports follow the source clip instead.
            ui.add_enabled_ui(!self.settings.output_same_as_source, |ui| {
                action = output_bar(ui, &self.settings.output_dir, palette, lang);
            });
            ui.add_space(6.0);
            same_changed |= widgets::switch_row(
                ui,
                &mut self.settings.output_same_as_source,
                t(lang, "output_same_as_source"),
            )
            .changed();
            ui.label(
                RichText::new(t(lang, "output_same_as_source_hint"))
                    .size(11.0)
                    .color(palette.muted),
            );
        });
        let path = &self.settings.output_dir;
        let mut output_changed = same_changed;
        match action {
            Some(OutputAction::Choose) => {
                if let Some(folder) = folder_picker(t(lang, "output_dir"), Some(path)).pick_folder()
                {
                    self.settings.output_dir = folder.to_string_lossy().into_owned();
                    output_changed = true;
                }
            }
            Some(OutputAction::Open) => {
                if let Some(message) = open_settings_folder(path, lang) {
                    self.show_toast(message);
                }
            }
            Some(OutputAction::Reset) => {
                self.settings.output_dir = media::get_default_output_dir()
                    .to_string_lossy()
                    .into_owned();
                output_changed = true;
            }
            None => {}
        }

        ui.add_space(CARD_GAP);
        let mut action = None;
        glass_card_key(ui, card, "folders", flash, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                section_heading(ui, t(lang, "gallery_dir"));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if widgets::icon_button(
                        ui,
                        Icon::Plus,
                        t(lang, "add_watch_folder"),
                        BtnKind::Ghost,
                        0.0,
                    )
                    .clicked()
                    {
                        action = Some(FolderAction::Add);
                    }
                });
            });
            let folders = &self.settings.gallery_dirs;
            if folders.is_empty() {
                ui.label(RichText::new(t(lang, "no_gallery_folders")).color(palette.muted));
                if ui.link(t(lang, "add_default_gallery_folder")).clicked() {
                    action = Some(FolderAction::UseDefault);
                }
            }
            for (index, path) in folders.iter().enumerate() {
                let (clips, bytes) = self.gallery.folder_stats(path);
                ui.push_id(index, |ui| {
                    egui::Frame::new()
                        .inner_margin(egui::Margin::symmetric(7, 4))
                        .fill(theme::glass_card(palette))
                        .corner_radius(4)
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if widgets::icon_square(
                                        ui,
                                        Icon::Trash,
                                        t(lang, "remove_folder"),
                                        control_height,
                                    )
                                    .clicked()
                                    {
                                        action = Some(FolderAction::Remove(index));
                                    }
                                    let menu = widgets::icon_square(
                                        ui,
                                        Icon::Settings,
                                        t(lang, "gallery_folder_actions"),
                                        control_height,
                                    );
                                    // Screenshot-QA hook (see `--screenshot`):
                                    // opens the last folder's gear menu so a
                                    // capture can show it without a synthetic
                                    // click. Inert unless the env var is set.
                                    static QA_FOLDER_MENU: std::sync::OnceLock<bool> =
                                        std::sync::OnceLock::new();
                                    if *QA_FOLDER_MENU
                                        .get_or_init(|| std::env::var("CUTGUT_FOLDER_MENU").is_ok())
                                        && index + 1 == folders.len()
                                    {
                                        ui.ctx().memory_mut(|mem| {
                                            mem.open_popup(egui::Popup::default_response_id(&menu))
                                        });
                                    }
                                    // As wide as the longest label, not the
                                    // whole card: without an explicit popup
                                    // width the menu rows stretch to the
                                    // row's full available width.
                                    let widest = [
                                        "open_folder",
                                        "replace_gallery_folder",
                                        "move_folder_up",
                                        "move_folder_down",
                                    ]
                                    .iter()
                                    .map(|key| {
                                        ui.painter()
                                            .layout_no_wrap(
                                                t(lang, key).to_owned(),
                                                FontId::proportional(13.0),
                                                palette.text,
                                            )
                                            .size()
                                            .x
                                    })
                                    .fold(0.0_f32, f32::max);
                                    widgets::opaque_menu(
                                        egui::Popup::menu(&menu).width(widest + 44.0),
                                        |ui| {
                                        for (enabled, label, command) in [
                                            (true, "open_folder", FolderAction::Open(index)),
                                            (
                                                true,
                                                "replace_gallery_folder",
                                                FolderAction::Replace(index),
                                            ),
                                            (
                                                index > 0,
                                                "move_folder_up",
                                                FolderAction::Move(index, index.saturating_sub(1)),
                                            ),
                                            (
                                                index + 1 < folders.len(),
                                                "move_folder_down",
                                                FolderAction::Move(index, index + 1),
                                            ),
                                        ] {
                                            if ui
                                                .add_enabled_ui(enabled, |ui| {
                                                    widgets::menu_row_sized(
                                                        ui,
                                                        None,
                                                        t(lang, label),
                                                        false,
                                                        None,
                                                        22.0,
                                                        7.0,
                                                    )
                                                    .clicked()
                                                })
                                                .inner
                                            {
                                                action = Some(command);
                                                ui.close();
                                            }
                                        }
                                    });
                                    let width = ui.available_width();
                                    ui.allocate_ui_with_layout(
                                        Vec2::new(width, control_height),
                                        Layout::left_to_right(Align::Center),
                                        |ui| {
                                            ui.spacing_mut().item_spacing.x = 8.0;
                                            if index == 0 {
                                                primary_pill(ui, lang, palette);
                                            }
                                            // The stats sit on the far right, so
                                            // the path keeps the room it needs.
                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    ui.label(
                                                        theme::mono(&folder_stats_label(
                                                            lang, clips, bytes,
                                                        ))
                                                        .size(10.5)
                                                        .color(palette.muted),
                                                    );
                                                    ui.with_layout(
                                                        Layout::left_to_right(Align::Center),
                                                        |ui| folder_path(ui, path),
                                                    );
                                                },
                                            );
                                        },
                                    );
                                });
                            });
                        });
                });
            }
            ui.add_space(5.0);
            ui.separator();
            output_changed |= widgets::switch_row(
                ui,
                &mut self.settings.gallery_show_output,
                t(lang, "gallery_show_output"),
            )
            .changed();
            ui.label(
                RichText::new(t(lang, "gallery_show_output_hint"))
                    .size(11.0)
                    .color(palette.muted),
            );
        });
        let list_changed = action.is_some_and(|action| self.apply_folder_action(action, lang));
        if output_changed {
            self.gallery
                .set_output_dir(&self.settings.output_dir, self.settings.gallery_show_output);
        }
        if list_changed {
            self.gallery.set_dirs(self.settings.gallery_dirs.clone());
        }
        output_changed || list_changed
    }

    fn apply_folder_action(&mut self, action: FolderAction, lang: Lang) -> bool {
        match action {
            FolderAction::Add => {
                let Some(paths) = folder_picker(
                    t(lang, "add_folder"),
                    self.settings.gallery_dirs.first().map(String::as_str),
                )
                .pick_folders() else {
                    return false;
                };
                let mut changed = false;
                for path in paths {
                    changed |= self
                        .settings
                        .add_gallery_folder(path.to_string_lossy().into_owned());
                }
                if !changed {
                    self.show_toast(t(lang, "gallery_folder_duplicate"));
                }
                changed
            }
            FolderAction::UseDefault => self
                .settings
                .add_gallery_folder(media::default_gallery_dir().to_string_lossy().into_owned()),
            FolderAction::Open(index) => {
                if let Some(message) =
                    open_settings_folder(&self.settings.gallery_dirs[index], lang)
                {
                    self.show_toast(message);
                }
                false
            }
            FolderAction::Replace(index) => {
                let old = &self.settings.gallery_dirs[index];
                let Some(path) =
                    folder_picker(t(lang, "replace_gallery_folder"), Some(old)).pick_folder()
                else {
                    return false;
                };
                let path = path.to_string_lossy().into_owned();
                if Path::new(&path) == Path::new(old) {
                    return false;
                }
                if self.settings.has_gallery_folder(&path) {
                    self.show_toast(t(lang, "gallery_folder_duplicate"));
                    return false;
                }
                self.settings.gallery_dirs[index] = path;
                true
            }
            FolderAction::Move(from, to) => {
                self.settings.gallery_dirs.swap(from, to);
                true
            }
            FolderAction::Remove(index) => {
                self.settings.gallery_dirs.remove(index);
                true
            }
        }
    }

    fn clips_settings(&mut self, ui: &mut egui::Ui, lang: Lang) -> bool {
        let palette = Palette::get(ui);
        let card = settings_card(palette);
        let flash = self.search_flash;
        let mut changed = false;
        let mut restart = false;
        let mut restart_now = false;
        let mut picked_dir: Option<String> = None;
        let mut refresh_mics = false;
        glass_card_key(ui, card, "recorder", flash, |ui| {
            ui.set_min_width(ui.available_width());
            section_heading(ui, t(lang, "recorder_clips"));
            let status = match self.recorder.state() {
                RecorderState::Disabled => t(lang, "recorder_off").to_string(),
                RecorderState::Starting => t(lang, "recorder_starting").to_string(),
                RecorderState::Stopping => t(lang, "recorder_stopping").to_string(),
                RecorderState::Running {
                    encoder,
                    buffered_s,
                } => format!(
                    "{} \u{b7} {encoder} \u{b7} {buffered_s}s",
                    t(lang, "recorder_active")
                ),
                RecorderState::Failed(message) => {
                    format!("{}: {message}", t(lang, "recorder_failed"))
                }
            };
            ui.label(RichText::new(status).size(12.0).color(palette.muted));
            ui.label(
                RichText::new(t(lang, "recorder_hint"))
                    .size(12.0)
                    .color(palette.muted),
            );
            ui.add_space(4.0);
            // The master switch owns the process lifecycle directly:
            // on spawns the recorder, off terminates it (see
            // `CutGutApp::set_recorder_enabled`).
            let mut enabled = self.settings.recorder.enabled;
            if widgets::switch_row(ui, &mut enabled, t(lang, "recorder_enable")).changed()
                && enabled != self.settings.recorder.enabled
            {
                self.set_recorder_enabled(enabled);
                changed = true;
            }
            if self.settings.recorder.enabled {
                ui.add_space(10.0);
                group_heading(ui, t(lang, "recorder_group_buffer"));
                ui.add_space(6.0);
                // Hotkey applies live to the running recorder.
                settings_row(ui, t(lang, "recorder_hotkey"), |ui| {
                    // Click the button, then press the wanted combination.
                    // The binding applies to the running recorder at once.
                    let listening = self.recorder_hotkey_listening;
                    let label = if listening {
                        format!("{}…", t(lang, "recorder_hotkey_press"))
                    } else {
                        crate::keybinds::Binding::decode(&self.settings.recorder.hotkey)
                            .map(|binding| binding.label())
                            .unwrap_or_else(|| self.settings.recorder.hotkey.clone())
                    };
                    if ui
                        .add(egui::Button::new(label).min_size(egui::vec2(172.0, 0.0)))
                        .clicked()
                    {
                        self.recorder_hotkey_listening = !self.recorder_hotkey_listening;
                    }
                    if self.recorder_hotkey_listening {
                        ui.ctx().request_repaint();
                        let mut captured: Option<crate::keybinds::Binding> = None;
                        let mut cancel = false;
                        ui.input(|input| {
                            let modifiers = input.modifiers;
                            for event in &input.events {
                                if let egui::Event::Key {
                                    key,
                                    pressed: true,
                                    repeat: false,
                                    ..
                                } = event
                                {
                                    if *key == egui::Key::Escape {
                                        cancel = true;
                                    } else if let Some(key) = crate::keybinds::Key::from_egui(*key)
                                    {
                                        let binding = crate::keybinds::Binding {
                                            key,
                                            ctrl: modifiers.ctrl,
                                            shift: modifiers.shift,
                                            alt: modifiers.alt,
                                            unbound: false,
                                        };
                                        // Only combinations RegisterHotKey
                                        // can actually take are accepted;
                                        // anything else keeps listening.
                                        if crate::keybinds::vk_for_binding(binding).is_some() {
                                            captured = Some(binding);
                                        }
                                    }
                                }
                            }
                        });
                        if cancel {
                            self.recorder_hotkey_listening = false;
                        } else if let Some(binding) = captured {
                            let text = binding.encode();
                            self.settings.recorder.hotkey = text.clone();
                            self.recorder.set_hotkey(&text);
                            self.recorder_hotkey_listening = false;
                            changed = true;
                        }
                    }
                });
                settings_row(ui, t(lang, "recorder_seconds"), |ui| {
                    // 10 s to 5 min on a slider: the value applies live
                    // while dragging, and the recorder restarts once when
                    // the drag ends (or a keyboard step lands).
                    let previous = self.settings.recorder.clip_seconds;
                    let shown = previous.clamp(10, 300);
                    let (label_rect, _) = ui.allocate_exact_size(
                        egui::vec2(38.0, widgets::SETTINGS_CONTROL_HEIGHT),
                        egui::Sense::hover(),
                    );
                    ui.painter().text(
                        label_rect.right_center(),
                        egui::Align2::RIGHT_CENTER,
                        format!("{shown}s"),
                        egui::FontId::proportional(12.5),
                        palette.text,
                    );
                    let mut seconds = shown as f32;
                    let slider =
                        widgets::rail_slider(ui, &mut seconds, 10.0, 300.0, 132.0, true);
                    let seconds = seconds.round() as u32;
                    if slider.changed() && seconds != previous {
                        self.settings.recorder.clip_seconds = seconds;
                    }
                    if seconds != previous
                        && (slider.drag_stopped() || (slider.changed() && !slider.dragged()))
                    {
                        changed = true;
                        restart = true;
                    }
                });
                settings_row(ui, t(lang, "recorder_fps"), |ui| {
                    let current = self.settings.recorder.fps.to_string();
                    widgets::settings_combo(ui, "recorder_fps", &current, 172.0, |ui| {
                        for fps in [30u32, 60, 120] {
                            let selected = self.settings.recorder.fps == fps;
                            let label = fps.to_string();
                            if widgets::menu_row_sized(
                                ui,
                                None,
                                &label,
                                selected,
                                None,
                                22.0,
                                7.0,
                            )
                            .clicked()
                                && !selected
                            {
                                self.settings.recorder.fps = fps;
                                changed = true;
                                restart = true;
                            }
                        }
                    });
                });
                settings_row(ui, t(lang, "recorder_monitor"), |ui| {
                    let current = if self.settings.recorder.monitor < 0 {
                        t(lang, "recorder_monitor_auto").to_string()
                    } else {
                        (self.settings.recorder.monitor + 1).to_string()
                    };
                    widgets::settings_combo(ui, "recorder_monitor", &current, 172.0, |ui| {
                        let options: [(String, i32); 4] = [
                            (t(lang, "recorder_monitor_auto").to_string(), -1),
                            ("1".to_string(), 0),
                            ("2".to_string(), 1),
                            ("3".to_string(), 2),
                        ];
                        for (label, value) in options {
                            let selected = self.settings.recorder.monitor == value;
                            if widgets::menu_row_sized(
                                ui,
                                None,
                                &label,
                                selected,
                                None,
                                22.0,
                                7.0,
                            )
                            .clicked()
                                && !selected
                            {
                                self.settings.recorder.monitor = value;
                                changed = true;
                                restart = true;
                            }
                        }
                    });
                });
                if self.settings.recorder.monitor < 0 {
                    // Auto is an option, not a fixed behaviour: with the
                    // follow switch off, auto resolves once at recorder
                    // start; on, capture moves to the focused window's
                    // monitor (see the hint).
                    let mut follow = self.settings.recorder.monitor_follow_focus;
                    if widgets::switch_row(ui, &mut follow, t(lang, "recorder_monitor_follow"))
                        .changed()
                    {
                        self.settings.recorder.monitor_follow_focus = follow;
                        changed = true;
                        restart = true;
                    }
                    if self.settings.recorder.monitor_follow_focus {
                        ui.label(
                            RichText::new(t(lang, "recorder_monitor_auto_hint"))
                                .size(11.0)
                                .color(palette.muted),
                        );
                        ui.add_space(2.0);
                    }
                }
                ui.add_space(14.0);
                group_heading(ui, t(lang, "recorder_group_audio"));
                ui.add_space(6.0);
                settings_row(ui, t(lang, "recorder_audio"), |ui| {
                    let current = t(
                        lang,
                        match self.settings.recorder.audio_mode {
                            1 => "recorder_audio_system",
                            2 => "recorder_audio_apps",
                            _ => "recorder_audio_both",
                        },
                    );
                    widgets::settings_combo(ui, "recorder_audio_mode", current, 198.0, |ui| {
                        for (mode, label) in [
                            (0u8, "recorder_audio_both"),
                            (2u8, "recorder_audio_apps"),
                            (1u8, "recorder_audio_system"),
                        ] {
                            let selected = self.settings.recorder.audio_mode == mode;
                            if widgets::menu_row_sized(
                                ui,
                                None,
                                t(lang, label),
                                selected,
                                None,
                                22.0,
                                7.0,
                            )
                            .clicked()
                                && !selected
                            {
                                self.settings.recorder.audio_mode = mode;
                                changed = true;
                                restart = true;
                            }
                        }
                    });
                });
                if self.settings.recorder.audio_mode == 0 {
                    ui.label(
                        RichText::new(t(lang, "recorder_audio_both_hint"))
                            .size(11.0)
                            .color(palette.muted),
                    );
                    ui.add_space(2.0);
                }
                if self.settings.recorder.audio_mode != 1 {
                    let mut auto = self.settings.recorder.audio_auto_detect;
                    if widgets::switch_row(ui, &mut auto, t(lang, "recorder_audio_auto"))
                        .changed()
                        && auto != self.settings.recorder.audio_auto_detect
                    {
                        self.settings.recorder.audio_auto_detect = auto;
                        changed = true;
                        restart = true;
                    }
                    if self.settings.recorder.audio_auto_detect {
                        ui.label(
                            RichText::new(t(lang, "recorder_audio_auto_hint"))
                                .size(11.0)
                                .color(palette.muted),
                        );
                        ui.add_space(2.0);
                    }
                    // Threshold + app lists sit under Auto-detect as a
                    // subordinate group: indented, with a hairline down
                    // the left edge like a tree branch.
                    let threshold_db = &mut self.settings.recorder.audio_threshold_db;
                    let include_input = &mut self.audio_include_input;
                    let exclude_input = &mut self.audio_exclude_input;
                    let group_w = ui.available_width() - 14.0;
                    let mut group_rect = egui::Rect::NOTHING;
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        ui.add_space(14.0);
                        let resp = ui.allocate_ui(egui::vec2(group_w, 0.0), |ui| {
                            let resp = ui.vertical(|ui| {
                    settings_row(ui, t(lang, "recorder_audio_threshold"), |ui| {
                        // Peak gate (dBFS): apps quieter than this count
                        // as silent and earn no track of their own.
                        let previous = *threshold_db;
                        let (label_rect, _) = ui.allocate_exact_size(
                            egui::vec2(92.0, widgets::SETTINGS_CONTROL_HEIGHT),
                            egui::Sense::hover(),
                        );
                        ui.painter().text(
                            label_rect.right_center(),
                            egui::Align2::RIGHT_CENTER,
                            format!("{} dB", previous.round() as i32),
                            egui::FontId::proportional(12.5),
                            palette.text,
                        );
                        let mut db = previous;
                        let slider = widgets::rail_slider(ui, &mut db, -60.0, 0.0, 96.0, true);
                        let db = db.round().clamp(-60.0, 0.0);
                        if slider.changed() && db != previous {
                            *threshold_db = db;
                        }
                        if slider.changed()
                            && db != previous
                            && (slider.drag_stopped() || !slider.dragged())
                        {
                            changed = true;
                            restart = true;
                        }
                    });
                    ui.label(
                        RichText::new(t(lang, "recorder_audio_threshold_hint"))
                            .size(11.0)
                            .color(palette.muted),
                    );
                    ui.add_space(8.0);
                    let picker_was_open =
                        self.audio_include_picker_open || self.audio_exclude_picker_open;
                    // Always-capture (left, green) and never-capture
                    // (right, red) side by side, split by a hairline.
                    // The content column is a fixed 520 px, so each
                    // editor gets ~252 px — enough for name + dB + add.
                    // Bindings are pre-taken so the editor closures can
                    // capture plain locals instead of `self` fields.
                    let include_list = &mut self.settings.recorder.audio_include_apps;
                    let exclude_list = &mut self.settings.recorder.audio_exclude_apps;
                    let exclude_snapshot = exclude_list.clone();
                    let include_snapshot = include_list.clone();
                    let include_picker = &mut self.audio_include_picker_open;
                    let include_box_h = &mut self.audio_include_box_height;
                    let exclude_box_h = &mut self.audio_exclude_box_height;
                    // Both tag boxes stretch to the taller one's height
                    // (measured last frame) so their bottoms align.
                    let tag_box_target = (*include_box_h).max(*exclude_box_h);
                    let list_info = &mut self.audio_list_info;
                    let qa_scroll = self.audio_lists_qa_scroll;
                    let apps_cache = &mut self.audio_apps_cache;
                    let col_w = (ui.available_width() - 17.0) / 2.0;
                    let mut sep_x = 0.0f32;
                    let mut cols_top = 0.0f32;
                    let mut cols_bottom = 0.0f32;
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        // `allocate_ui` inherits the horizontal layout,
                        // so each column re-declares a vertical one and
                        // reports its real rect for the separator line.
                        let left = ui.allocate_ui(egui::vec2(col_w, 0.0), |ui| {
                            let resp = ui.vertical(|ui| {
                                app_list_editor(
                                    ui,
                                    lang,
                                    &palette,
                                    "recorder_audio_include",
                                    "recorder_audio_include_hint",
                                    &mut *include_list,
                                    &exclude_snapshot,
                                    &mut *include_input,
                                    &mut *include_picker,
                                    tag_box_target,
                                    &mut *include_box_h,
                                    palette.good,
                                    list_info,
                                    qa_scroll,
                                )
                            });
                            (resp.inner, resp.response.rect)
                        });
                        if left.inner.0 {
                            changed = true;
                            restart = true;
                        }
                        cols_top = left.inner.1.top();
                        cols_bottom = left.inner.1.bottom();
                        ui.add_space(8.0);
                        let (sep_slot, _) = ui.allocate_exact_size(
                            egui::vec2(1.0, 0.0),
                            egui::Sense::hover(),
                        );
                        sep_x = sep_slot.center().x;
                        ui.add_space(8.0);
                        let right = ui.allocate_ui(egui::vec2(col_w, 0.0), |ui| {
                            let resp = ui.vertical(|ui| {
                                app_list_editor(
                                    ui,
                                    lang,
                                    &palette,
                                    "recorder_audio_exclude",
                                    "recorder_audio_exclude_hint",
                                    &mut *exclude_list,
                                    &include_snapshot,
                                    &mut *exclude_input,
                                    &mut *include_picker,
                                    tag_box_target,
                                    &mut *exclude_box_h,
                                    palette.danger,
                                    list_info,
                                    false,
                                )
                            });
                            (resp.inner, resp.response.rect)
                        });
                        if right.inner.0 {
                            changed = true;
                            restart = true;
                        }
                        cols_bottom = cols_bottom.max(right.inner.1.bottom());
                    });
                    ui.painter().rect_filled(
                        egui::Rect::from_min_max(
                            egui::pos2(sep_x, cols_top),
                            egui::pos2(sep_x + 1.0, cols_bottom),
                        ),
                        0,
                        palette.line,
                    );
                    if *include_picker && !picker_was_open {
                        *apps_cache = crate::recorder_engine::list_audio_session_apps();
                    }
                    if *include_picker {
                        ui.add_space(10.0);
                        // One shared picker spanning both columns in a
                        // two-column grid. Text typed in either tag box
                        // filters it (Always box wins).
                        let needle = if include_input.trim().is_empty() {
                            (*exclude_input).clone()
                        } else {
                            (*include_input).clone()
                        };
                        let picked = ui.allocate_ui(egui::vec2(ui.available_width(), 0.0), |ui| {
                            let resp = ui.vertical(|ui| {
                                sounding_apps_picker(
                                    ui,
                                    lang,
                                    &palette,
                                    &mut *apps_cache,
                                    include_list,
                                    exclude_list,
                                    &needle,
                                )
                            });
                            resp.inner
                        });
                        if picked.inner {
                            changed = true;
                            restart = true;
                        }
                    }
                    ui.add_space(4.0);
                            });
                            resp.response.rect
                        });
                        group_rect = resp.inner;
                    });
                    ui.painter().rect_filled(
                        egui::Rect::from_min_max(
                            egui::pos2(group_rect.left() - 7.0, group_rect.top()),
                            egui::pos2(group_rect.left() - 6.0, group_rect.bottom()),
                        ),
                        0,
                        palette.line,
                    );
                }
                let mut mic = self.settings.recorder.include_mic;
                if widgets::switch_row(ui, &mut mic, t(lang, "recorder_mic")).changed()
                    && mic != self.settings.recorder.include_mic
                {
                    self.settings.recorder.include_mic = mic;
                    changed = true;
                    restart = true;
                }
                if self.settings.recorder.include_mic {
                    if !self.mic_devices_loaded {
                        self.mic_devices = crate::recorder_engine::list_capture_devices();
                        self.mic_devices_loaded = true;
                    }
                    let mic_current = if self.settings.recorder.microphone_id.is_empty() {
                        t(lang, "recorder_mic_default").to_string()
                    } else if let Some(device) = self
                        .mic_devices
                        .iter()
                        .find(|device| device.id == self.settings.recorder.microphone_id)
                    {
                        device.label.clone()
                    } else if !self.settings.recorder.microphone_label.is_empty() {
                        self.settings.recorder.microphone_label.clone()
                    } else {
                        t(lang, "recorder_mic").to_string()
                    };
                    settings_row(ui, t(lang, "recorder_mic_device"), |ui| {
                        widgets::settings_combo(ui, "recorder_mic_device", &mic_current, 236.0, |ui| {
                            let options: Vec<(String, String, String)> = std::iter::once((
                                String::new(),
                                String::new(),
                                t(lang, "recorder_mic_default").to_string(),
                            ))
                            .chain(self.mic_devices.iter().map(|device| {
                                (device.id.clone(), device.label.clone(), device.label.clone())
                            }))
                            .collect();
                            for (id, label, shown) in options {
                                let selected = self.settings.recorder.microphone_id == id;
                                if widgets::menu_row_sized(ui, None, &shown, selected, None, 22.0, 7.0)
                                    .clicked()
                                    && !selected
                                {
                                    self.settings.recorder.microphone_id = id;
                                    self.settings.recorder.microphone_label = label;
                                    changed = true;
                                    restart = true;
                                }
                            }
                        });
                        if widgets::icon_square(
                            ui,
                            Icon::Refresh,
                            t(lang, "recorder_mic_refresh"),
                            widgets::SETTINGS_CONTROL_HEIGHT,
                        )
                        .clicked()
                        {
                            refresh_mics = true;
                        }
                    });
                }
                // Discord's own switch only matters while Discord is on
                // neither list: on Always capture the list already
                // guarantees its track, on Never capture the exclusion
                // wins over the switch, and in system-only audio mode
                // there are no per-app tracks at all. Say so instead of
                // showing a switch that would do nothing.
                if self.settings.recorder.audio_mode != 1 {
                    let discord_listed = |list: &[String]| {
                        list.iter().any(|stem| stem.eq_ignore_ascii_case("discord"))
                    };
                    if discord_listed(&self.settings.recorder.audio_include_apps) {
                        ui.label(
                            RichText::new(t(lang, "recorder_discord_on_always"))
                                .size(11.5)
                                .color(palette.muted),
                        );
                    } else if discord_listed(&self.settings.recorder.audio_exclude_apps) {
                        ui.label(
                            RichText::new(t(lang, "recorder_discord_on_never"))
                                .size(11.5)
                                .color(palette.muted),
                        );
                    } else {
                        let mut discord = self.settings.recorder.include_discord;
                        if widgets::switch_row(ui, &mut discord, t(lang, "recorder_discord"))
                            .changed()
                            && discord != self.settings.recorder.include_discord
                        {
                            self.settings.recorder.include_discord = discord;
                            changed = true;
                            restart = true;
                        }
                    }
                }
                ui.add_space(14.0);
                group_heading(ui, t(lang, "recorder_group_video"));
                ui.add_space(6.0);
                settings_row(ui, t(lang, "recorder_encoder"), |ui| {
                    let current = match self.settings.recorder.encoder {
                        1 => "NVENC",
                        2 => "AMF",
                        3 => "QSV",
                        4 => "CPU",
                        _ => "",
                    };
                    let current = if current.is_empty() {
                        t(lang, "recorder_encoder_auto")
                    } else {
                        current
                    };
                    widgets::settings_combo(ui, "recorder_encoder", current, 172.0, |ui| {
                        let options: [(&str, u8); 5] = [
                            ("recorder_encoder_auto", 0),
                            ("NVENC", 1),
                            ("AMF", 2),
                            ("QSV", 3),
                            ("CPU", 4),
                        ];
                        for (label_key, value) in options {
                            let label = if label_key.starts_with("recorder_") {
                                t(lang, label_key).to_string()
                            } else {
                                label_key.to_string()
                            };
                            let selected = self.settings.recorder.encoder == value;
                            if widgets::menu_row_sized(
                                ui,
                                None,
                                &label,
                                selected,
                                None,
                                22.0,
                                7.0,
                            )
                            .clicked()
                                && !selected
                            {
                                self.settings.recorder.encoder = value;
                                changed = true;
                                restart = true;
                            }
                        }
                    });
                    // Circled-i explainer next to the encoder picker:
                    // clicking it opens a centered dialog spelling out
                    // what each choice costs (see `encoder_info_window`).
                    if circled_info_button(
                        ui,
                        &palette,
                        palette.accent,
                        widgets::SETTINGS_CONTROL_HEIGHT,
                    ) {
                        self.encoder_info_open = !self.encoder_info_open;
                    }
                });
                settings_row(ui, t(lang, "recorder_format"), |ui| {
                    let current = t(
                        lang,
                        if self.settings.recorder.format == 0 {
                            "recorder_format_h264"
                        } else {
                            "recorder_format_av1"
                        },
                    );
                    widgets::settings_combo(ui, "recorder_format", current, 172.0, |ui| {
                        let options: [(&str, u8); 2] = [
                            ("recorder_format_av1", 1),
                            ("recorder_format_h264", 0),
                        ];
                        for (label_key, value) in options {
                            let selected = self.settings.recorder.format == value;
                            if widgets::menu_row_sized(
                                ui,
                                None,
                                t(lang, label_key),
                                selected,
                                None,
                                22.0,
                                7.0,
                            )
                            .clicked()
                                && !selected
                            {
                                self.settings.recorder.format = value;
                                changed = true;
                                restart = true;
                            }
                        }
                    });
                });
                settings_row(ui, t(lang, "recorder_bitrate"), |ui| {
                    // 2-50 Mb/s on a slider. Untouched, the setting stays on
                    // Auto (0) and the slider rests at the auto value; the
                    // first drag/step makes it an explicit bitrate.
                    let previous = self.settings.recorder.bitrate_mbps;
                    let effective = cutgut::clipcap::RecorderConfig::effective_bitrate_for(
                        self.settings.recorder.format_name(),
                        self.settings.recorder.fps,
                        previous,
                    );
                    let shown = if previous == 0 { effective } else { previous }.clamp(2, 50);
                    let caption = if previous == 0 {
                        format!("{effective} \u{b7} {}", t(lang, "recorder_encoder_auto"))
                    } else {
                        format!("{shown} Mb/s")
                    };
                    let (label_rect, _) = ui.allocate_exact_size(
                        egui::vec2(92.0, widgets::SETTINGS_CONTROL_HEIGHT),
                        egui::Sense::hover(),
                    );
                    ui.painter().text(
                        label_rect.right_center(),
                        egui::Align2::RIGHT_CENTER,
                        caption,
                        egui::FontId::proportional(12.5),
                        palette.text,
                    );
                    let mut mbps = shown as f32;
                    let slider = widgets::rail_slider(ui, &mut mbps, 2.0, 50.0, 96.0, true);
                    let mbps = mbps.round() as u32;
                    if slider.changed() && mbps != previous {
                        self.settings.recorder.bitrate_mbps = mbps;
                    }
                    if slider.changed()
                        && mbps != previous
                        && (slider.drag_stopped() || !slider.dragged())
                    {
                        changed = true;
                        restart = true;
                    }
                });
                {
                    // Live price tag for the current choice: the estimate
                    // follows the slider while dragging.
                    let effective = cutgut::clipcap::RecorderConfig::effective_bitrate_for(
                        self.settings.recorder.format_name(),
                        self.settings.recorder.fps,
                        self.settings.recorder.bitrate_mbps,
                    );
                    let audio_tracks = (self.settings.recorder.audio_mode != 2) as usize
                        + (self.settings.recorder.audio_mode != 1) as usize
                        + self.settings.recorder.include_discord as usize
                        + self.settings.recorder.include_mic as usize;
                    let seconds = self.settings.recorder.clip_seconds;
                    let total = cutgut::clipcap::RecorderConfig::estimated_clip_bytes(
                        effective,
                        seconds,
                        audio_tracks,
                    );
                    let audio = cutgut::clipcap::RecorderConfig::estimated_clip_bytes(
                        0,
                        seconds,
                        audio_tracks,
                    );
                    let text = t(lang, "recorder_clip_size_estimate")
                        .replace("{size}", &format_size_mb(total))
                        .replace("{seconds}", &seconds.to_string())
                        .replace("{mbps}", &effective.to_string())
                        .replace("{audio}", &format_size_mb(audio));
                    ui.label(RichText::new(text).size(11.5).color(palette.muted));
                }
                settings_row(ui, t(lang, "recorder_clips_dir"), |ui| {
                    if widgets::icon_square(
                        ui,
                        Icon::Folder,
                        t(lang, "recorder_clips_dir"),
                        widgets::SETTINGS_CONTROL_HEIGHT,
                    )
                    .clicked()
                    {
                        picked_dir = Some(self.settings.recorder.clips_dir.clone());
                    }
                });
                ui.label(
                    RichText::new(&self.settings.recorder.clips_dir)
                        .size(12.0)
                        .color(palette.muted),
                );
                ui.add_space(4.0);
                // NVIDIA-style layout: clips land in a subfolder named
                // after the game/app inside the clips folder.
                let mut organize = self.settings.recorder.organize_by_app;
                if widgets::switch_row(
                    ui,
                    &mut organize,
                    t(lang, "recorder_organize_by_app"),
                )
                .changed()
                    && organize != self.settings.recorder.organize_by_app
                {
                    self.settings.recorder.organize_by_app = organize;
                    changed = true;
                    restart = true;
                }
                ui.label(
                    RichText::new(t(lang, "recorder_organize_by_app_hint"))
                        .size(11.0)
                        .color(palette.muted),
                );
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if widgets::icon_button(
                        ui,
                        Icon::Film,
                        t(lang, "recorder_clip_now"),
                        BtnKind::Primary,
                        0.0,
                    )
                    .clicked()
                    {
                        self.recorder.clip_now();
                    }
                    if widgets::icon_button(
                        ui,
                        Icon::Refresh,
                        t(lang, "recorder_restart"),
                        BtnKind::Ghost,
                        0.0,
                    )
                    .clicked()
                    {
                        restart_now = true;
                    }
                });
            }
        });
        if let Some(current) = picked_dir {
            if let Some(folder) =
                folder_picker(t(lang, "recorder_clips_dir"), Some(&current)).pick_folder()
            {
                self.settings.recorder.clips_dir = folder.to_string_lossy().into_owned();
                changed = true;
                restart = true;
                self.ensure_clips_dir_in_gallery(true);
            }
        }
        if refresh_mics {
            self.mic_devices = crate::recorder_engine::list_capture_devices();
            self.mic_devices_loaded = true;
        }
        if restart_now {
            self.restart_recorder();
        } else if restart {
            self.restart_recorder();
        }
        if self.encoder_info_open {
            self.encoder_info_window(ui, lang);
        }
        if self.audio_list_info.is_some() {
            self.audio_list_info_window(ui, lang);
        }
        changed
    }

    /// Centered encoder explainer, opened by the circled-i button.
    /// A modal, not a hover tooltip: it sits in the middle of the
    /// window, fully opaque, with bold lead-ins per choice, and
    /// closes on backdrop click, Esc, or the Close button — so it
    /// never overlaps the settings rows behind it.
    fn encoder_info_window(&mut self, ui: &mut egui::Ui, lang: Lang) {
        let palette = Palette::get(ui);
        let frame = egui::Frame::new()
            .fill(theme::opaque_window_fill(ui.style()))
            .stroke(Stroke::new(1.0, palette.line))
            .corner_radius(egui::CornerRadius::same(10))
            .shadow(egui::Shadow::default())
            .inner_margin(18.0);
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::new("recorder_encoder_info"))
            .frame(frame)
            .show(ui.ctx(), |ui| {
                ui.set_width(380.0);
                ui.label(
                    RichText::new(t(lang, "recorder_encoder"))
                        .strong()
                        .size(16.0)
                        .color(palette.text),
                );
                ui.add_space(8.0);
                for (lead, body) in [
                    (
                        t(lang, "recorder_encoder_auto"),
                        t(lang, "recorder_encoder_info_auto"),
                    ),
                    (
                        "NVENC \u{b7} AMF \u{b7} QSV",
                        t(lang, "recorder_encoder_info_hw"),
                    ),
                    ("CPU", t(lang, "recorder_encoder_info_cpu")),
                ] {
                    ui.label(RichText::new(lead).strong().size(13.0).color(palette.text));
                    ui.label(
                        RichText::new(body)
                            .size(12.5)
                            .color(palette.muted),
                    );
                    ui.add_space(6.0);
                }
                ui.separator();
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    close = ui.button(t(lang, "close")).clicked();
                });
            });
        if close || modal.should_close() {
            self.encoder_info_open = false;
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

    fn update_settings(&mut self, ui: &mut egui::Ui, lang: Lang) -> bool {
        let palette = Palette::get(ui);
        if !self.history_loaded && self.history_rx.is_none() {
            self.history_rx = Some(update::history(self.ctx.clone()));
        }
        let (title, tint) = match &self.update_status {
            Status::Idle => ("update_ready", palette.accent),
            Status::Checking => ("update_checking", palette.accent),
            Status::UpToDate => ("update_current", palette.good),
            Status::LocalAhead => ("update_local_ahead", palette.good),
            Status::Available(_) => ("update_available", palette.accent),
            Status::Failed(_) => ("update_failed", palette.danger),
        };
        let available = match &self.update_status {
            Status::Available(release) => Some(release.clone()),
            _ => None,
        };
        let checking = matches!(self.update_status, Status::Checking);
        let failure = match &self.update_status {
            Status::Failed(error) => Some(error.clone()),
            _ => None,
        };
        let downloading = self.update_download.is_some();
        let progress = self.update_download.as_ref().map(|job| {
            let total = available
                .as_ref()
                .and_then(|release| release.asset_size)
                .filter(|size| *size > 0)
                .unwrap_or_default();
            if total == 0 {
                0.0
            } else {
                let written = job
                    .bytes
                    .load(std::sync::atomic::Ordering::Relaxed)
                    .min(total);
                written as f32 / total as f32
            }
        });
        let download_error = self.update_download_error.clone();
        let downloaded = self.update_downloaded.is_some();
        let rows = self.history_rows(palette, available.as_ref());
        let mut check = false;
        let mut details = false;
        let mut start_download = false;
        let mut channel_changed = false;
        let mut changed = false;
        let card = settings_card(palette);

        let hero_fill = icons::lerp_color(theme::glass_card(palette), tint, 0.07);
        glass_card_key(ui, card.fill(hero_fill), "updates", self.search_flash, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                let heading = section_heading(ui, t(lang, title));
                if let Some(error) = &failure {
                    heading.on_hover_text(error);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    check = ui
                        .add_enabled_ui(!checking, |ui| {
                            widgets::icon_button(
                                ui,
                                Icon::Refresh,
                                t(lang, "check_now"),
                                BtnKind::Secondary,
                                0.0,
                            )
                            .clicked()
                        })
                        .inner;
                    if checking {
                        ui.add(egui::Spinner::new().size(15.0).color(tint));
                    }
                });
            });
            if let Some(release) = &available {
                ui.add_space(4.0);
                ui.label(
                    theme::mono(build_label(&release.version, &release.date))
                        .size(12.5)
                        .color(palette.text),
                );
                let bullets = update::summary_bullets(&release.notes, 3, 120);
                if !bullets.is_empty() {
                    ui.add_space(8.0);
                    for bullet in &bullets {
                        changelog_row(ui, bullet, palette);
                    }
                }
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    if downloading {
                        let percent = (progress.unwrap_or_default() * 100.0).round() as i32;
                        let label = format!("{} {percent}%", t(lang, "download_progress"));
                        let response = widgets::icon_button_sized(
                            ui,
                            Icon::Upload,
                            &label,
                            BtnKind::Primary,
                            0.0,
                            ACTION_HEIGHT,
                        );
                        download_progress_bar(ui, &response, progress.unwrap_or_default(), palette);
                    } else if widgets::icon_button_sized(
                        ui,
                        Icon::Upload,
                        t(lang, "download_restart"),
                        BtnKind::Primary,
                        0.0,
                        ACTION_HEIGHT,
                    )
                    .clicked()
                    {
                        start_download = true;
                    }
                    // A ghost button: the changelog is the secondary path, so
                    // it must not compete with the solid primary.
                    if widgets::icon_button_sized(
                        ui,
                        Icon::External,
                        t(lang, "view_update"),
                        BtnKind::Ghost,
                        0.0,
                        ACTION_HEIGHT,
                    )
                    .clicked()
                    {
                        details = true;
                    }
                });
                if downloaded {
                    ui.add_space(7.0);
                    ui.label(
                        RichText::new(t(lang, "download_done_hint"))
                            .size(11.5)
                            .color(palette.good),
                    );
                }
            }
            if let Some(error) = &download_error {
                ui.add_space(7.0);
                ui.label(RichText::new(error).size(11.5).color(palette.danger));
            }
            ui.add_space(12.0);
            let rule = ui.available_rect_before_wrap();
            ui.painter().hline(
                rule.x_range(),
                ui.cursor().top(),
                Stroke::new(1.0_f32, theme::glass_edge(palette, 30)),
            );
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(t(lang, "installed_version"))
                        .size(12.0)
                        .color(palette.muted),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(
                        theme::mono(update::current_label())
                            .size(11.5)
                            .color(palette.muted),
                    );
                });
            });
            ui.add_space(2.0);
            changed = widgets::switch_row(
                ui,
                &mut self.settings.update_check,
                t(lang, "check_updates_startup"),
            )
            .changed();
        });

        ui.add_space(CARD_GAP);
        glass_card_key(ui, card, "channel", self.search_flash, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                section_heading(ui, t(lang, "release_channel"));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    channel_changed = channel_switch(ui, &mut self.settings.update_channel, lang);
                });
            });
            ui.add_space(3.0);
            ui.label(
                RichText::new(t(lang, "channel_hint"))
                    .size(11.5)
                    .color(palette.muted),
            );
        });

        ui.add_space(CARD_GAP);
        glass_card_key(ui, card, "history", self.search_flash, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                section_heading(ui, t(lang, "release_history"));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    // A labelled link instead of an arrow: the history is
                    // already open here, so the control is "see it on GitHub".
                    if widgets::icon_button(
                        ui,
                        Icon::GitHub,
                        "GitHub",
                        BtnKind::Ghost,
                        0.0,
                    )
                    .on_hover_text(t(lang, "all_releases"))
                    .clicked()
                    {
                        update::open(update::RELEASES);
                    }
                });
            });
            ui.add_space(11.0);
            release_timeline(ui, lang, &rows, palette);
        });

        if details {
            if let Some(release) = &available {
                update::open(&release.url);
            }
        }
        if channel_changed {
            changed = true;
        }
        if check || channel_changed {
            self.start_update_check(true);
        }
        if start_download {
            if let Some(release) = &available {
                self.update_download_error = None;
                self.update_downloaded = None;
                self.update_download = Some(update::download(release, self.ctx.clone()));
            }
        }
        changed
    }

    /// Newest-first release rows: the fetched history, or the local builds
    /// when the feed is unreachable. The running build always closes the list.
    fn history_rows(
        &self,
        palette: Palette,
        available: Option<&update::Release>,
    ) -> Vec<HistoryRow> {
        let mut rows: Vec<HistoryRow> = self
            .history
            .iter()
            .map(|release| history_row(release, palette))
            .collect();
        if rows.is_empty() {
            if let Some(release) = available {
                rows.push(history_row(release, palette));
            }
        }
        let installed = update::effective_current();
        if !rows.iter().any(|row| row.version == installed) {
            rows.push(HistoryRow {
                version: installed.clone(),
                date: update::BUILD_DATE.to_owned(),
                tag: "tag_installed",
                color: palette.muted,
                notes: Vec::new(),
                url: update::RELEASES.to_owned(),
            });
        }
        for (index, row) in rows.iter_mut().enumerate() {
            if row.version == installed {
                row.tag = "tag_installed";
                row.color = palette.muted;
            } else if index > 0 && row.tag == "tag_latest" {
                // Only the newest build earns the Latest tag.
                row.tag = "";
            }
        }
        rows.truncate(6);
        rows
    }
}

/// One release in the timeline.
struct HistoryRow {
    version: String,
    date: String,
    tag: &'static str,
    color: egui::Color32,
    notes: Vec<String>,
    url: String,
}

fn history_row(release: &update::Release, palette: Palette) -> HistoryRow {
    let hotfix = release.notes.to_ascii_lowercase().contains("hotfix");
    let (tag, color) = if release.prerelease {
        ("channel_beta", palette.accent)
    } else if hotfix {
        ("tag_hotfix", palette.danger)
    } else {
        ("tag_latest", palette.good)
    };
    HistoryRow {
        version: release.version.clone(),
        date: release.date.clone(),
        tag,
        color,
        notes: update::summary_bullets(&release.notes, 1, 78),
        url: release.url.clone(),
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

/// One changelog line. The dot is painted at the row's left edge and the text
/// gets an explicit width, because a plain horizontal layout would hand the
/// label infinite space and let a long sentence run past the card.
fn changelog_row(ui: &mut egui::Ui, text: &str, palette: Palette) {
    let width = ui.available_width();
    let top = ui.cursor().top();
    let left = ui.cursor().left();
    let base = egui::TextFormat {
        font_id: FontId::proportional(12.0),
        color: palette.text,
        ..Default::default()
    };
    let mut job = egui::text::LayoutJob::default();
    // "Backgrounds: ..." reads as a keyword and its explanation.
    if let Some((keyword, rest)) = text.split_once(": ") {
        let mut key = base.clone();
        key.color = if palette.dark {
            egui::Color32::from_white_alpha(238)
        } else {
            egui::Color32::from_black_alpha(238)
        };
        job.append(keyword, 0.0, key);
        job.append(": ", 0.0, base.clone());
        job.append(rest, 0.0, base);
    } else {
        job.append(text, 0.0, base);
    }
    ui.horizontal_top(|ui| {
        ui.add_space(15.0);
        ui.scope(|ui| {
            ui.set_width((width - 15.0).max(60.0));
            ui.add(egui::Label::new(job).wrap());
        });
    });
    ui.painter()
        .circle_filled(egui::pos2(left + 3.0, top + 8.0), 2.0, palette.accent);
}

/// A pill painted in place, so it shares the row with the version instead of
/// pushing the line taller and knocking the text off its baseline.
fn tag_chip(ui: &mut egui::Ui, label: &str, ink: egui::Color32, fill: egui::Color32) {
    let font = FontId::proportional(10.0);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_uppercase(), font, ink);
    let size = Vec2::new(galley.size().x + 12.0, 15.0);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter().rect_filled(rect, 7, fill);
    ui.painter()
        .galley(rect.center() - galley.size() * 0.5, galley, ink);
}

/// The `INSTALLED` pill is green whatever the release is: it marks this copy,
/// not the release itself.
fn installed_chip(ui: &mut egui::Ui, label: &str) {
    tag_chip(
        ui,
        label,
        egui::Color32::from_rgb(52, 211, 153),
        egui::Color32::from_rgba_unmultiplied(16, 185, 129, 35),
    );
}

/// Vertical spine with one dot per release; painted after the rows so the line
/// follows the final layout.
fn release_timeline(ui: &mut egui::Ui, lang: Lang, rows: &[HistoryRow], palette: Palette) {
    let left = ui.available_rect_before_wrap().left();
    let mut dots: Vec<f32> = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        if index > 0 {
            ui.add_space(13.0);
        }
        dots.push(ui.cursor().top() + 7.0);
        ui.horizontal(|ui| {
            ui.add_space(18.0);
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    let version = ui.add(
                        egui::Label::new(
                            theme::mono(&row.version).size(12.5).color(palette.text),
                        )
                        .sense(Sense::click()),
                    );
                    if version
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        update::open(&row.url);
                    }
                    if row.tag == "tag_installed" {
                        installed_chip(ui, t(lang, row.tag));
                    } else if !row.tag.is_empty() {
                        tag_chip(ui, t(lang, row.tag), row.color, row.color.gamma_multiply(0.18));
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(theme::mono(&row.date).size(11.0).color(palette.muted));
                    });
                });
                if row.notes.is_empty() {
                    ui.label(
                        RichText::new(t(lang, "installed_build_running"))
                            .size(11.5)
                            .color(palette.muted),
                    );
                } else {
                    let width = (ui.available_width() - 6.0).max(60.0);
                    for note in &row.notes {
                        ui.scope(|ui| {
                            ui.set_width(width);
                            ui.add(
                                egui::Label::new(
                                    RichText::new(note.clone())
                                        .size(11.5)
                                        .color(palette.muted),
                                )
                                .wrap(),
                            );
                        });
                    }
                }
            });
        });
    }
    let x = left + 4.0;
    if let (Some(first), Some(last)) = (dots.first(), dots.last()) {
        ui.painter().vline(
            x,
            *first..=*last,
            Stroke::new(1.0_f32, theme::glass_edge(palette, 24)),
        );
    }
    for y in &dots {
        ui.painter()
            .circle_filled(egui::pos2(x, *y), 3.0, palette.accent);
    }
}

/// Stable / Beta segmented control.
fn channel_switch(ui: &mut egui::Ui, current: &mut UpdateChannel, lang: Lang) -> bool {
    let palette = Palette::get(ui);
    let font = FontId::proportional(12.0);
    let labels = [t(lang, "channel_stable"), t(lang, "channel_beta")];
    let widths: Vec<f32> = labels
        .iter()
        .map(|label| {
            ui.painter()
                .layout_no_wrap((*label).to_owned(), font.clone(), palette.text)
                .size()
                .x
                + 24.0
        })
        .collect();
    let height = 27.0;
    let total = widths.iter().sum::<f32>() + 4.0;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(total, height), Sense::hover());
    ui.painter().rect_filled(rect, 7, theme::glass_track(palette));
    let mut changed = false;
    let mut x = rect.left() + 2.0;
    for (index, channel) in UpdateChannel::ALL.into_iter().enumerate() {
        let segment = egui::Rect::from_min_size(
            egui::pos2(x, rect.top() + 2.0),
            Vec2::new(widths[index], height - 4.0),
        );
        let response = ui.interact(segment, ui.id().with(("channel", index)), Sense::click());
        let selected = *current == channel;
        if selected {
            ui.painter().rect_filled(
                segment,
                5,
                palette
                    .accent
                    .gamma_multiply(if palette.dark { 0.42 } else { 0.20 }),
            );
        } else if response.hovered() {
            ui.painter()
                .rect_filled(segment, 5, theme::glass_edge(palette, 14));
        }
        let color = if selected {
            icons::lerp_color(palette.accent, egui::Color32::WHITE, if palette.dark { 0.55 } else { 0.0 })
        } else {
            palette.muted
        };
        ui.painter().text(
            segment.center(),
            Align2::CENTER_CENTER,
            labels[index],
            font.clone(),
            color,
        );
        if !selected
            && response
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
        {
            *current = channel;
            changed = true;
        }
        x += widths[index];
    }
    changed
}

/// Fills the lower edge of the download button while the file is written.
fn download_progress_bar(
    ui: &mut egui::Ui,
    response: &egui::Response,
    progress: f32,
    palette: Palette,
) {
    let rect = response.rect;
    let track = egui::Rect::from_min_max(
        egui::pos2(rect.left() + 3.0, rect.bottom() - 4.0),
        egui::pos2(rect.right() - 3.0, rect.bottom() - 2.0),
    );
    ui.painter()
        .rect_filled(track, 1, theme::glass_edge(palette, 34));
    let mut filled = track;
    filled.set_right(track.left() + track.width() * progress.clamp(0.0, 1.0));
    ui.painter().rect_filled(filled, 1, palette.accent);
}
fn build_label(version: &str, date: &str) -> String {
    if date.trim().is_empty() {
        return format!("CutGut {version}");
    }
    let date = chrono::NaiveDate::parse_from_str(date, "%Y.%m.%d")
        .map_or_else(|_| date.to_owned(), |date| date.to_string());
    format!("CutGut {version} — {date}")
}

/// A card heading is plain text.
///
/// The icon that used to sit in front of every section title is how a generated
/// interface looks: a glyph per card, none of them carrying information the
/// title does not already carry.
/// Human size for the clip estimate line (decimal MB, like the gallery).
fn format_size_mb(bytes: u64) -> String {
    let mb = bytes as f64 / 1_000_000.0;
    if mb >= 1000.0 {
        format!("{:.2} GB", mb / 1000.0)
    } else {
        format!("{mb:.1} MB")
    }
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

fn accent_picker(ui: &mut egui::Ui, lang: Lang, current: &mut theme::Accent) -> bool {
    use theme::Accent;

    const SLOT: f32 = 24.0;
    const GAP: f32 = 4.0;
    const PIPETTE: f32 = 26.0;
    let palette = Palette::get(ui);
    let mut changed = false;
    let count = Accent::ALL.len() as f32;
    let width = count * SLOT + (count - 1.0) * GAP + 2.0 * GAP + 1.0 + PIPETTE;
    ui.allocate_ui_with_layout(
        Vec2::new(width, widgets::SETTINGS_CONTROL_HEIGHT),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.spacing_mut().item_spacing.x = GAP;
            for preset in Accent::ALL {
                let selected = preset == *current;
                let name = t(lang, preset.code());
                let (rect, response) = ui.allocate_exact_size(Vec2::splat(SLOT), Sense::click());
                response.widget_info(|| {
                    egui::WidgetInfo::selected(
                        egui::WidgetType::SelectableLabel,
                        true,
                        selected,
                        name,
                    )
                });
                let center = rect.center();
                let disk = SLOT * 0.5 - 3.5;
                let painter = ui.painter();
                // The check alone marks the choice; a focus ring joins it only
                // for the keyboard, so the row never shows two markers at once.
                if response.has_focus() {
                    painter.circle_stroke(center, disk + 2.5, Stroke::new(1.0_f32, palette.text));
                } else if response.hovered() {
                    painter.circle_stroke(center, disk + 2.5, Stroke::new(1.0_f32, palette.line));
                }
                painter.circle_filled(center, disk, preset.swatch());
                if selected {
                    icons::paint(
                        painter,
                        Icon::Check,
                        egui::Rect::from_center_size(center, Vec2::splat(10.0)),
                        if preset == Accent::Neutral {
                            egui::Color32::from_gray(40)
                        } else {
                            egui::Color32::WHITE
                        },
                        1.5,
                    );
                }
                if response
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(name)
                    .clicked()
                    && !selected
                {
                    *current = preset;
                    changed = true;
                }
            }
            let (divider, _) = ui.allocate_exact_size(Vec2::new(1.0, 16.0), Sense::hover());
            ui.painter().vline(
                divider.center().x,
                divider.y_range(),
                Stroke::new(1.0_f32, palette.line),
            );

            let custom = t(lang, "accent_custom");
            let response = widgets::icon_square(ui, Icon::Eyedropper, custom, PIPETTE);
            if let Accent::Custom(_) = *current {
                ui.painter().rect_stroke(
                    response.rect,
                    4,
                    Stroke::new(1.0_f32, palette.accent),
                    egui::StrokeKind::Inside,
                );
            }
            let popup = egui::Popup::menu(&response)
                .align(egui::RectAlign::BOTTOM_END)
                .width(202.0)
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
            widgets::opaque_menu(popup, |ui| {
                ui.set_min_width(194.0);
                let mut hue = match *current {
                    Accent::Custom(hue) => hue,
                    preset => {
                        let h = egui::ecolor::HsvaGamma::from(preset.swatch()).h;
                        (h * 360.0).round() as u16 % 360
                    }
                };
                ui.horizontal(|ui| {
                    let label = ui.label(t(lang, "accent_hue"));
                    if ui
                        .add(egui::Slider::new(&mut hue, 0..=359).show_value(false))
                        .labelled_by(label.id)
                        .changed()
                    {
                        *current = Accent::Custom(hue);
                        changed = true;
                    }
                    let (preview, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                    ui.painter()
                        .rect_filled(preview, 3, Accent::Custom(hue).swatch());
                });
            });
        },
    );
    changed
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
enum OutputAction {
    Choose,
    Open,
    Reset,
}

enum FolderAction {
    Add,
    UseDefault,
    Open(usize),
    Replace(usize),
    Move(usize, usize),
    Remove(usize),
}

/// The output folder as one integrated bar: a folder glyph, the path, a dot
/// that says whether the folder is still there and the three actions that
/// belong to it. Shaped like an address bar, because that is what it is.
fn output_bar(
    ui: &mut egui::Ui,
    path: &str,
    palette: Palette,
    lang: Lang,
) -> Option<OutputAction> {
    let mut action = None;
    let exists = Path::new(path).is_dir();
    let fill = if palette.dark {
        egui::Color32::from_black_alpha(82)
    } else {
        egui::Color32::from_black_alpha(14)
    };
    egui::Frame::new()
        .fill(fill)
        .corner_radius(8)
        .inner_margin(egui::Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 7.0;
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    for (label, command) in [
                        (t(lang, "folder_reset"), OutputAction::Reset),
                        (t(lang, "folder_open"), OutputAction::Open),
                        (t(lang, "folder_browse"), OutputAction::Choose),
                    ] {
                        if widgets::bar_text_button(ui, label, 24.0).clicked() {
                            action = Some(command);
                        }
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 7.0;
                        let (glyph, _) =
                            ui.allocate_exact_size(Vec2::splat(15.0), Sense::hover());
                        icons::paint(ui.painter(), Icon::Folder, glyph, palette.muted, 1.4);
                        let (dot, response) =
                            ui.allocate_exact_size(Vec2::new(7.0, 15.0), Sense::hover());
                        ui.painter().circle_filled(
                            dot.center(),
                            3.4,
                            if exists { palette.good } else { palette.danger },
                        );
                        response.on_hover_text(if exists {
                            t(lang, "folder_ready")
                        } else {
                            t(lang, "folder_missing")
                        });
                        path_label(ui, path, palette.text);
                    });
                });
            });
        });
    action
}

/// Accent pill that marks the folder every new recording lands in: a solid
/// CutGut badge with a star, a lit top edge and ink chosen for contrast
/// against whatever the accent happens to be.
fn primary_pill(ui: &mut egui::Ui, lang: Lang, palette: Palette) {
    let text = t(lang, "primary_short").to_uppercase();
    let accent = palette.accent;
    let luminance =
        (0.299 * f32::from(accent.r()) + 0.587 * f32::from(accent.g()) + 0.114 * f32::from(accent.b()))
            / 255.0;
    let ink = if luminance > 0.62 {
        egui::Color32::from_rgb(28, 30, 36)
    } else {
        egui::Color32::WHITE
    };
    let font = FontId::new(9.5, egui::FontFamily::Name("Geist Mono".into()));
    let galley =
        ui.painter()
            .layout_no_wrap(text, font, ink);
    let (rect, _) =
        ui.allocate_exact_size(Vec2::new(galley.size().x + 26.0, 17.0), Sense::hover());
    ui.painter().rect_filled(rect, 8, accent);
    // One bright pixel along the top edge: glass, not a flat sticker.
    let top = egui::Rect::from_min_max(
        egui::pos2(rect.left() + 4.0, rect.top() + 1.0),
        egui::pos2(rect.right() - 4.0, rect.top() + 2.0),
    );
    ui.painter()
        .rect_filled(top, 0, egui::Color32::from_white_alpha(90));
    let star = egui::Rect::from_center_size(
        egui::pos2(rect.left() + 9.0, rect.center().y),
        Vec2::splat(9.0),
    );
    icons::paint(ui.painter(), Icon::Star, star, ink, 1.5);
    ui.painter().galley(
        egui::pos2(rect.left() + 16.0, rect.center().y - galley.size().y * 0.5),
        galley,
        ink,
    );
}

fn clips_label(lang: Lang, count: usize) -> String {
    let word = if lang == Lang::Pl {
        let last = count % 10;
        let tens = (count / 10) % 10;
        if count == 1 {
            "klip"
        } else if (2..=4).contains(&last) && tens != 1 {
            "klipy"
        } else {
            "klipów"
        }
    } else if count == 1 {
        "clip"
    } else {
        "clips"
    };
    format!("{count} {word}")
}

fn size_label(bytes: u64) -> String {
    let gb = bytes as f64 / 1_000_000_000.0;
    if gb >= 1.0 {
        format!("{gb:.1} GB")
    } else if bytes >= 10_000_000 {
        format!("{:.0} MB", bytes as f64 / 1_000_000.0)
    } else {
        format!("{:.1} MB", bytes as f64 / 1_000_000.0)
    }
}

fn folder_stats_label(lang: Lang, count: usize, bytes: u64) -> String {
    if count == 0 {
        return t(lang, "folder_empty").to_owned();
    }
    format!("{} · {}", clips_label(lang, count), size_label(bytes))
}

fn folder_path(ui: &mut egui::Ui, path: &str) {
    let palette = Palette::get(ui);
    path_label(ui, path, palette.muted);
}

fn path_label(ui: &mut egui::Ui, path: &str, color: egui::Color32) {
    ui.add(
        egui::Label::new(theme::mono(path).size(11.5).color(color))
            .truncate()
            .sense(Sense::click()),
    )
    .on_hover_text(path);
}

fn folder_picker(title: &str, path: Option<&str>) -> rfd::FileDialog {
    let dialog = rfd::FileDialog::new().set_title(title);
    match path {
        Some(path) if Path::new(path).is_dir() => dialog.set_directory(path),
        _ => dialog,
    }
}

/// Opens a settings folder in Explorer; a missing folder becomes a toast
/// instead of a silent no-op.
fn open_settings_folder(path: &str, lang: Lang) -> Option<String> {
    let folder = Path::new(path);
    if !folder.is_dir() {
        return Some(t(lang, "folder_missing").to_owned());
    }
    match std::process::Command::new("explorer").arg(folder).spawn() {
        Ok(_) => None,
        Err(error) => Some(format!("{} · {error}", t(lang, "open_failed"))),
    }
}
