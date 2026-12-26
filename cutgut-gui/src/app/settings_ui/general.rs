//! General sections of the settings window: general/appearance/
//! background/playback preferences, folders, the clips page (storage
//! and encoder info), and updates (channel, download progress,
//! release history).
//!
//! Extracted from `settings_ui/mod.rs`; the dispatcher
//! (`settings_window`) stays there and calls these pages via
//! `pub(super)` methods. Shared widgets (cards, headings, rows) stay
//! in the parent module and are reached through `super::*`.

use super::recording::{app_list_editor, sounding_apps_picker};
use super::*;
use crate::app::ToastKind;
use cutgut::clipcap::RecordingContainer;
use cutgut::plan::SizeUnit;

const CONTROL_WIDTH: f32 = 172.0;

impl CutGutApp {
    pub(super) fn general_settings(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        lang: Lang,
    ) -> bool {
        // Appearance on the left, playback and file handling on the right,
        // storage across the bottom. The right card is grown to the height the
        // left one took, so the pair reads as one band.
        let card = settings_card(Palette::get(ui)).corner_radius(7);
        let flash = self.search_flash;
        let mut changed = false;
        let mut appearance_height = 0.0;
        ui.columns(2, |columns| {
            changed |= glass_card_key(&mut columns[0], card, "appearance", flash, |ui| {
                let changed = self.appearance_settings(ui, ctx, lang);
                appearance_height = ui.min_rect().height();
                changed
            });
            changed |= glass_card_key(&mut columns[1], card, "playback", flash, |ui| {
                ui.set_min_height(appearance_height);
                self.playback_settings(ui, lang)
            });
        });
        ui.add_space(CARD_GAP);
        let limit_gb = self.settings.recorder.clip_storage_limit_gb;
        let folder = self.settings.recorder.clips_dir.clone();
        let actions = glass_card_key(ui, card, "storage", flash, |ui| {
            storage_usage_ui(
                ui,
                &self.gallery,
                lang,
                &mut self.storage_pie,
                limit_gb,
                &folder,
                |ui| {
                    ui.label(
                        RichText::new(t(lang, "storage"))
                            .size(13.5)
                            .color(Palette::get(ui).text),
                    );
                },
            )
        });
        if actions.clean_up {
            self.open_cleanup(lang);
        }
        if actions.open_folder {
            if let Some(message) = open_settings_folder(&folder, lang) {
                self.show_toast_kind(ToastKind::Error, message);
            }
        }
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
        card_heading(ui, t(lang, "settings_appearance"));
        // One decision per row: the language is a page of its own, the theme is
        // a single toggle, and the accent is a row of swatches.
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
        ui.add_space(0.0);
        let palette = Palette::get(ui);
        changed |= settings_row(ui, t(lang, "background_opacity"), |ui| {
            let mut fraction = f32::from(self.settings.background_opacity);
            let response =
                widgets::thin_slider(ui, &mut fraction, 0.0, 100.0, 150.0, palette.accent);
            if response.changed() {
                self.settings.background_opacity = fraction.round().clamp(0.0, 100.0) as u8;
            }
            ui.label(format!("{}%", self.settings.background_opacity));
            response.changed()
        });
        changed |= settings_row(ui, t(lang, "background_blur"), |ui| {
            let mut fraction = f32::from(self.settings.background_blur);
            let response =
                widgets::thin_slider(ui, &mut fraction, 0.0, 32.0, 150.0, palette.accent);
            if response.changed() {
                self.settings.background_blur = fraction.round().clamp(0.0, 32.0) as u8;
            }
            ui.label(format!("{}px", self.settings.background_blur));
            response.changed()
        });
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
        let mut custom_preset = None;
        ui.horizontal(|ui| {
            ui.label(label);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let is_default = self.settings.background_theme.is_empty();
                let selected = theme::background_preset(&self.settings.background_theme)
                    .map_or(default, |preset| preset.label(lang));
                let combo_width = ui.available_width().min(BACKGROUND_CONTROL_WIDTH);
                widgets::settings_combo(ui, "background_theme", selected, combo_width, |ui| {
                    ui.set_max_width(316.0);
                    if widgets::theme_row(ui, None, default, is_default).clicked() && !is_default {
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
                        if widgets::theme_row(ui, thumb.as_ref(), preset.label(lang), selected)
                            .clicked()
                            && !selected
                        {
                            self.settings.background_theme = preset.id.to_owned();
                            changed = true;
                        }
                    }
                });
                custom_preset = theme::background_preset(&self.settings.background_theme)
                    .filter(|preset| preset.id == "custom-media");
            });
        });

        let mut picked = None;
        if let Some(preset) = custom_preset {
            // The recent-image strip gets a row of its own under the
            // dropdown: sharing the row with the label is what used to clip
            // `Background` to `Backg…`.
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    match self.background.recent_previews(preset, ctx) {
                        Ok(previews) => {
                            let size = Vec2::new(48.0, 27.0);
                            for preview in previews {
                                let response = ui
                                    .add(
                                        egui::Image::new((preview.texture.id(), size))
                                            .uv(theme::cover_uv(preview.texture.size_vec2(), size))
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
                });
            });
        }
        if let Some(preset) = custom_preset {
            if let Some(path) = picked {
                if let Err(error) = self.background.use_recent_image(preset, &path) {
                    self.show_toast_kind(ToastKind::Error, format!("{failure} · {error}"));
                }
            }
            let (choose, reset_clicked) = ui
                .horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        // Both buttons take the wider label so the pair stays
                        // even, but never so wide that they overflow the row.
                        let measure = |text: &str| {
                            ui.painter()
                                .layout_no_wrap(
                                    text.to_owned(),
                                    FontId::proportional(13.0),
                                    egui::Color32::WHITE,
                                )
                                .size()
                                .x
                                + 48.0
                        };
                        let gap = ui.spacing().item_spacing.x;
                        let width = measure(t(lang, "choose"))
                            .max(measure(reset))
                            .min((ui.available_width() - gap) / 2.0);
                        let choose =
                            flat_button(ui, Icon::Image, t(lang, "choose"), width).clicked();
                        let reset = ui
                            .add_enabled_ui(preset.has_custom_image(), |ui| {
                                flat_button(ui, Icon::Refresh, reset, width)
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
                    if let Err(error) = self.background.set_custom_image(ctx, preset, &path) {
                        self.show_toast_kind(ToastKind::Error, format!("{failure} · {error}"));
                    }
                }
            }
            if reset_clicked {
                if let Err(error) = self.background.reset_custom_image(preset) {
                    self.show_toast_kind(ToastKind::Error, format!("{failure} · {error}"));
                }
            }
            if let Some(error) = self.background.take_custom_error() {
                self.show_toast_kind(ToastKind::Error, format!("{failure} · {error}"));
            }
        }

        changed
    }

    fn playback_settings(&mut self, ui: &mut egui::Ui, lang: Lang) -> bool {
        let palette = Palette::get(ui);
        ui.spacing_mut().item_spacing.y = 10.0;
        ui.spacing_mut().interact_size.y = widgets::SETTINGS_CONTROL_HEIGHT;
        let mut changed = false;
        card_heading(ui, t(lang, "settings_playback_export"));
        changed |= widgets::switch_row_hint(
            ui,
            &mut self.settings.pause_overlay,
            t(lang, "pause_overlay"),
            t(lang, "pause_overlay_hint"),
        )
        .changed();
        row_separator(ui, palette);
        changed |= widgets::switch_row_hint(
            ui,
            &mut self.settings.pause_on_minimize,
            t(lang, "pause_on_minimize"),
            t(lang, "pause_on_minimize_hint"),
        )
        .changed();
        row_separator(ui, palette);
        changed |= widgets::switch_row(
            ui,
            &mut self.settings.gallery_on_startup,
            t(lang, "gallery_startup"),
        )
        .changed();
        row_separator(ui, palette);
        let launch_before = self.settings.launch_on_startup;
        changed |= widgets::switch_row(
            ui,
            &mut self.settings.launch_on_startup,
            t(lang, "launch_on_startup"),
        )
        .changed();
        if self.settings.launch_on_startup != launch_before {
            crate::app::system::sync_autostart(self.settings.launch_on_startup);
        }
        row_separator(ui, palette);
        changed |= settings_row(ui, t(lang, "export_size_unit"), |ui| {
            let current = match self.settings.export.size_unit {
                SizeUnit::Megabyte => "MB (1000)",
                SizeUnit::Mebibyte => "MiB (1024)",
            };
            let combo_width = ui.available_width().min(172.0);
            let mut unit_changed = false;
            widgets::settings_combo(ui, "export_size_unit", current, combo_width, |ui| {
                for (unit, label) in [
                    (SizeUnit::Megabyte, "MB (1000)"),
                    (SizeUnit::Mebibyte, "MiB (1024)"),
                ] {
                    let selected = self.settings.export.size_unit == unit;
                    if widgets::menu_row_sized(ui, None, label, selected, None, 22.0, 7.0).clicked()
                        && !selected
                    {
                        self.settings.export.size_unit = unit;
                        self.request_plan();
                        unit_changed = true;
                    }
                }
            });
            unit_changed
        });
        row_separator(ui, palette);
        ui.horizontal(|ui| {
            ui.label(t(lang, "original_cleanup"));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let current = t(lang, self.settings.original_cleanup.label());
                let combo_width = ui.available_width().min(172.0);
                widgets::settings_combo(ui, "original_cleanup_mode", current, combo_width, |ui| {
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

    pub(super) fn folder_settings(&mut self, ui: &mut egui::Ui, lang: Lang) -> bool {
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
                    self.show_toast_kind(ToastKind::Error, message);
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
                    if widgets::bar_text_button(
                        ui,
                        &format!("+ {}", t(lang, "add_watch_folder")),
                        24.0,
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
                                    if *QA_FOLDER_MENU.get_or_init(|| {
                                        crate::app::qa_env("CUTGUT_FOLDER_MENU").is_some()
                                    }) && index + 1 == folders.len()
                                    {
                                        egui::Popup::open_id(
                                            ui.ctx(),
                                            egui::Popup::default_response_id(&menu),
                                        );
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
                                    widgets::glass_menu(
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
                                                    FolderAction::Move(
                                                        index,
                                                        index.saturating_sub(1),
                                                    ),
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
                                        },
                                    );
                                    let width = ui.available_width();
                                    ui.allocate_ui_with_layout(
                                        Vec2::new(width, control_height),
                                        Layout::left_to_right(Align::Center),
                                        |ui| {
                                            ui.spacing_mut().item_spacing.x = 8.0;
                                            // Widths are measured first so the
                                            // path elides without pushing the
                                            // chip or the stats off the row.
                                            let stats = folder_stats_label(lang, clips, bytes);
                                            let stats_width = mono_width(ui, &stats, 10.5);
                                            let pill_width = if index == 0 {
                                                primary_pill_width(ui, lang)
                                            } else {
                                                0.0
                                            };
                                            // One gap per neighbour the path has.
                                            let gaps = if index == 0 { 16.0 } else { 8.0 };
                                            let path_width = (ui.available_width()
                                                - stats_width
                                                - pill_width
                                                - gaps)
                                                .max(48.0);
                                            // The path elides, never pushes: the
                                            // chip keeps its place right beside
                                            // whatever of the path is shown.
                                            ui.scope(|ui| {
                                                ui.set_max_width(path_width);
                                                folder_path(ui, path);
                                            });
                                            // The chip marks where new recordings
                                            // land, right of the path it names.
                                            if index == 0 {
                                                primary_pill(ui, lang, palette);
                                            }
                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    ui.label(
                                                        theme::mono(stats)
                                                            .size(10.5)
                                                            .color(palette.muted),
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
            // The list closes with its own add row, dashed like a drop target.
            ui.add_space(6.0);
            if add_folder_row(ui, lang) {
                action = Some(FolderAction::Add);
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
                    self.show_toast_kind(ToastKind::Error, t(lang, "gallery_folder_duplicate"));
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
                    self.show_toast_kind(ToastKind::Error, message);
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
                    self.show_toast_kind(ToastKind::Error, t(lang, "gallery_folder_duplicate"));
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

    pub(super) fn clips_settings(&mut self, ui: &mut egui::Ui, lang: Lang) -> bool {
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
            ui.set_max_width(600.0);
            section_heading(ui, t(lang, "recorder_clips"));
            let status = match self.recorder.state() {
                RecorderState::Disabled if self.recorder_restart_pending => {
                    t(lang, "recorder_restarting").to_string()
                }
                RecorderState::Disabled => t(lang, "recorder_off").to_string(),
                RecorderState::Starting => t(lang, "recorder_starting").to_string(),
                RecorderState::Stopping if self.recorder_restart_pending => {
                    t(lang, "recorder_restarting").to_string()
                }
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
            ui.add_space(4.0);
            // The master switch owns the process lifecycle directly:
            // on spawns the recorder, off terminates it (see
            // `CutGutApp::set_recorder_enabled`).
            let mut enabled = self.settings.recorder.enabled;
            if widgets::switch_row_info(
                ui,
                &mut enabled,
                t(lang, "recorder_enable"),
                t(lang, "recorder_hint"),
            )
            .changed()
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
                // The desktop owns the shortcut: its editor can rebind it, so
                // what is in effect may differ from the combination above.
                #[cfg(target_os = "linux")]
                if let Some(bound) = self.recorder_bound_hotkey.as_deref() {
                    let asked =
                        crate::recorder_hotkey::portal_trigger(&self.settings.recorder.hotkey)
                            .unwrap_or_default();
                    let same = !asked.is_empty()
                        && bound
                            .replace(' ', "")
                            .eq_ignore_ascii_case(&asked.replace(' ', ""));
                    if !same {
                        let text = if bound.trim().is_empty() {
                            t(lang, "recorder_hotkey_unavailable").to_string()
                        } else {
                            t(lang, "recorder_hotkey_bound").replace("{keys}", bound)
                        };
                        ui.label(RichText::new(text).size(11.5).color(palette.muted));
                    }
                }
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
                    let slider = widgets::thin_slider(
                        ui,
                        &mut seconds,
                        10.0,
                        300.0,
                        132.0,
                        palette.control_accent,
                    );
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
                    widgets::settings_combo(ui, "recorder_fps", &current, CONTROL_WIDTH, |ui| {
                        for fps in [30u32, 60, 120] {
                            let selected = self.settings.recorder.fps == fps;
                            let label = fps.to_string();
                            if widgets::menu_row_sized(ui, None, &label, selected, None, 22.0, 7.0)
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
                    #[cfg(windows)]
                    let options: Vec<(String, i32)> = {
                        let detected = self.monitor_options.get_or_insert_with(|| {
                            crate::recorder_engine::dxgi_output_device_names()
                                .into_iter()
                                .enumerate()
                                .map(|(index, name)| {
                                    let label = if name.trim().is_empty() {
                                        format!("DXGI output {}", index + 1)
                                    } else {
                                        name
                                    };
                                    (label, index as i32)
                                })
                                .collect()
                        });
                        std::iter::once((t(lang, "recorder_monitor_auto").to_string(), -1))
                            .chain(detected.iter().cloned())
                            .collect()
                    };
                    #[cfg(not(windows))]
                    let options = vec![(t(lang, "recorder_monitor_auto").to_string(), -1)];
                    let current = if self.settings.recorder.monitor < 0 {
                        t(lang, "recorder_monitor_auto").to_string()
                    } else {
                        options
                            .iter()
                            .find(|(_, value)| *value == self.settings.recorder.monitor)
                            .map(|(label, _)| label.clone())
                            .unwrap_or_else(|| {
                                format!(
                                    "DXGI output {} ({})",
                                    self.settings.recorder.monitor + 1,
                                    t(lang, "recorder_monitor_unavailable")
                                )
                            })
                    };
                    widgets::settings_combo(
                        ui,
                        "recorder_monitor",
                        &current,
                        CONTROL_WIDTH,
                        |ui| {
                            for (label, value) in options {
                                let selected = self.settings.recorder.monitor == value;
                                if widgets::menu_row_sized(
                                    ui, None, &label, selected, None, 22.0, 7.0,
                                )
                                .clicked()
                                    && !selected
                                {
                                    self.settings.recorder.monitor = value;
                                    changed = true;
                                    restart = true;
                                }
                            }
                        },
                    );
                });
                if cfg!(windows) && self.settings.recorder.monitor < 0 {
                    // Auto is an option, not a fixed behaviour: game-aware
                    // lock and the native DXGI temporary ~2 s switch work
                    // even with classic Follow off; this switch adds the
                    // legacy 3 s non-game follow (see the hint).
                    let mut follow = self.settings.recorder.monitor_follow_focus;
                    if widgets::switch_row_info(
                        ui,
                        &mut follow,
                        t(lang, "recorder_monitor_follow"),
                        t(lang, "recorder_monitor_auto_hint"),
                    )
                    .changed()
                    {
                        self.settings.recorder.monitor_follow_focus = follow;
                        changed = true;
                        restart = true;
                    }
                }
                // Games-only mode: while the bare desktop is focused the
                // capture session (ddagrab/NVENC) does not start at all;
                // it begins automatically when a game/app is focused.
                {
                    let mut only_in_games = self.settings.recorder.only_in_games;
                    if widgets::switch_row_info(
                        ui,
                        &mut only_in_games,
                        t(lang, "recorder_only_in_games"),
                        t(lang, "recorder_only_in_games_hint"),
                    )
                    .changed()
                    {
                        self.settings.recorder.only_in_games = only_in_games;
                        changed = true;
                        restart = true;
                    }
                }
                // Smart Idle Pause: after 15 s without input or audible
                // audio the capture process stops (the GPU idles down)
                // and wakes instantly on any activity; the RAM buffer
                // is kept across the pause.
                {
                    let mut pause_on_idle = self.settings.recorder.pause_on_idle;
                    if widgets::switch_row_info(
                        ui,
                        &mut pause_on_idle,
                        t(lang, "recorder_pause_on_idle"),
                        t(lang, "recorder_pause_on_idle_hint"),
                    )
                    .changed()
                    {
                        self.settings.recorder.pause_on_idle = pause_on_idle;
                        changed = true;
                        restart = true;
                    }
                }
                ui.add_space(14.0);
                group_heading(ui, t(lang, "recorder_group_audio"));
                ui.add_space(6.0);
                settings_row_info(
                    ui,
                    t(lang, "recorder_audio"),
                    t(lang, "recorder_audio_both_hint"),
                    |ui| {
                        let current = t(
                            lang,
                            match self.settings.recorder.audio_mode {
                                1 => "recorder_audio_system",
                                2 => "recorder_audio_apps",
                                _ => "recorder_audio_both",
                            },
                        );
                        widgets::settings_combo(
                            ui,
                            "recorder_audio_mode",
                            current,
                            CONTROL_WIDTH,
                            |ui| {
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
                            },
                        );
                    },
                );
                if self.settings.recorder.audio_mode != 1 {
                    let mut auto = self.settings.recorder.audio_auto_detect;
                    if widgets::switch_row_info(
                        ui,
                        &mut auto,
                        t(lang, "recorder_audio_auto"),
                        t(lang, "recorder_audio_auto_hint"),
                    )
                    .changed()
                        && auto != self.settings.recorder.audio_auto_detect
                    {
                        self.settings.recorder.audio_auto_detect = auto;
                        changed = true;
                        restart = true;
                    }
                    // Threshold + app lists sit under Auto-detect as a
                    // subordinate group: indented like a tree branch, with
                    // no rule to keep the surface borderless.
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
                                settings_row_info(
                                    ui,
                                    t(lang, "recorder_audio_threshold"),
                                    t(lang, "recorder_audio_threshold_hint"),
                                    |ui| {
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
                                        let slider = widgets::thin_slider(
                                            ui,
                                            &mut db,
                                            -60.0,
                                            0.0,
                                            96.0,
                                            palette.control_accent,
                                        );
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
                                    },
                                );
                                ui.add_space(8.0);
                                let picker_was_open = self.audio_include_picker_open
                                    || self.audio_exclude_picker_open;
                                // Always-capture (left, green) and never-capture
                                // (right, red) side by side, separated by a plain
                                // gap. The content column is a fixed 520 px, so
                                // each editor gets ~252 px — enough for name +
                                // dB + add.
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
                                let qa_scroll = self.audio_lists_qa_scroll;
                                let apps_cache = &mut self.audio_apps_cache;
                                let app_icons = self.gallery.game_icons();
                                let col_w = (ui.available_width() - 16.0) / 2.0;
                                ui.horizontal_top(|ui| {
                                    ui.spacing_mut().item_spacing.x = 0.0;
                                    // `allocate_ui` inherits the horizontal layout,
                                    // so each column re-declares a vertical one.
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
                                                qa_scroll,
                                            )
                                        });
                                        resp.inner
                                    });
                                    if left.inner {
                                        changed = true;
                                        restart = true;
                                    }
                                    ui.add_space(16.0);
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
                                                false,
                                            )
                                        });
                                        resp.inner
                                    });
                                    if right.inner {
                                        changed = true;
                                        restart = true;
                                    }
                                });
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
                                    let picked = ui.allocate_ui(
                                        egui::vec2(ui.available_width(), 0.0),
                                        |ui| {
                                            let resp = ui.vertical(|ui| {
                                                sounding_apps_picker(
                                                    ui,
                                                    lang,
                                                    &palette,
                                                    app_icons,
                                                    &mut *apps_cache,
                                                    include_list,
                                                    exclude_list,
                                                    &needle,
                                                )
                                            });
                                            resp.inner
                                        },
                                    );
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
                        widgets::settings_combo(
                            ui,
                            "recorder_mic_device",
                            &mic_current,
                            CONTROL_WIDTH,
                            |ui| {
                                let options: Vec<(String, String, String)> = std::iter::once((
                                    String::new(),
                                    String::new(),
                                    t(lang, "recorder_mic_default").to_string(),
                                ))
                                .chain(self.mic_devices.iter().map(|device| {
                                    (
                                        device.id.clone(),
                                        device.label.clone(),
                                        device.label.clone(),
                                    )
                                }))
                                .collect();
                                for (id, label, shown) in options {
                                    let selected = self.settings.recorder.microphone_id == id;
                                    if widgets::menu_row_sized(
                                        ui, None, &shown, selected, None, 22.0, 7.0,
                                    )
                                    .clicked()
                                        && !selected
                                    {
                                        self.settings.recorder.microphone_id = id;
                                        self.settings.recorder.microphone_label = label;
                                        changed = true;
                                        restart = true;
                                    }
                                }
                            },
                        );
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
                        // Already visible as a chip in the Always list above.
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
                if cfg!(windows) {
                    let sdk_available = cutgut::ffmpeg_sdk::locate_ffmpeg_sdk().is_some();
                    let hardware_selected = self.settings.recorder.capture_backend == "dxgi_hw";
                    settings_row(ui, t(lang, "recorder_capture_backend"), |ui| {
                        let current = if hardware_selected {
                            t(lang, "capture_backend_dxgi_hw")
                        } else {
                            t(lang, "capture_backend_ddagrab")
                        };
                        widgets::settings_combo(
                            ui,
                            "capture_backend",
                            current,
                            CONTROL_WIDTH,
                            |ui| {
                                if widgets::menu_row_sized(
                                    ui,
                                    None,
                                    t(lang, "capture_backend_ddagrab"),
                                    !hardware_selected,
                                    None,
                                    22.0,
                                    7.0,
                                )
                                .clicked()
                                    && hardware_selected
                                {
                                    self.settings.recorder.capture_backend = "ddagrab".into();
                                    changed = true;
                                    restart = true;
                                }
                                ui.add_enabled_ui(sdk_available, |ui| {
                                    let response = widgets::menu_row_sized(
                                        ui,
                                        None,
                                        t(lang, "capture_backend_dxgi_hw"),
                                        hardware_selected,
                                        None,
                                        22.0,
                                        7.0,
                                    );
                                    if response.clicked() && !hardware_selected {
                                        self.settings.recorder.capture_backend = "dxgi_hw".into();
                                        changed = true;
                                        restart = true;
                                    }
                                    if !sdk_available {
                                        response.on_disabled_hover_text(t(
                                            lang,
                                            "capture_backend_sdk_missing",
                                        ));
                                    }
                                });
                            },
                        );
                        let info = format!(
                            "{}\n\n{}",
                            t(lang, "capture_backend_ddagrab_info"),
                            t(lang, "capture_backend_dxgi_hw_info")
                        );
                        widgets::info_button(
                            ui,
                            &palette,
                            palette.accent,
                            widgets::SETTINGS_CONTROL_HEIGHT,
                            &info,
                        );
                    });
                    if hardware_selected && !sdk_available {
                        ui.label(
                            RichText::new(t(lang, "capture_backend_sdk_missing"))
                                .size(11.5)
                                .color(palette.muted),
                        );
                    }
                    ui.add_space(8.0);
                }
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
                    widgets::settings_combo(ui, "recorder_encoder", current, CONTROL_WIDTH, |ui| {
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
                            if widgets::menu_row_sized(ui, None, &label, selected, None, 22.0, 7.0)
                                .clicked()
                                && !selected
                            {
                                self.settings.recorder.encoder = value;
                                changed = true;
                                restart = true;
                            }
                        }
                    });
                    // Circled-i explainer next to the encoder picker. It
                    // pins a tooltip instead of covering the page with a
                    // dialog, so the settings stay visible while reading.
                    let info = format!(
                        "{}: {}\n\nNVENC · AMF · QSV: {}\n\nCPU: {}",
                        t(lang, "recorder_encoder_auto"),
                        t(lang, "recorder_encoder_info_auto"),
                        t(lang, "recorder_encoder_info_hw"),
                        t(lang, "recorder_encoder_info_cpu"),
                    );
                    widgets::info_button(
                        ui,
                        &palette,
                        palette.accent,
                        widgets::SETTINGS_CONTROL_HEIGHT,
                        &info,
                    );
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
                    widgets::settings_combo(ui, "recorder_format", current, CONTROL_WIDTH, |ui| {
                        let options: [(&str, u8); 2] =
                            [("recorder_format_av1", 1), ("recorder_format_h264", 0)];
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
                settings_row(ui, t(lang, "recorder_container"), |ui| {
                    let mut container = self.settings.recorder.container;
                    widgets::settings_combo(
                        ui,
                        "recorder_container",
                        container.label(),
                        CONTROL_WIDTH,
                        |ui| {
                            for value in RecordingContainer::ALL {
                                let selected = container == value;
                                if widgets::menu_row_sized(
                                    ui,
                                    None,
                                    value.label(),
                                    selected,
                                    None,
                                    22.0,
                                    7.0,
                                )
                                .clicked()
                                    && !selected
                                {
                                    container = value;
                                    self.settings.recorder.container = value;
                                    changed = true;
                                    restart = true;
                                }
                            }
                        },
                    );
                });
                let container_hint = match self.settings.recorder.container {
                    RecordingContainer::Mkv => "recorder_container_mkv_hint",
                    RecordingContainer::Mp4 => "recorder_container_mp4_hint",
                };
                ui.label(
                    RichText::new(t(lang, container_hint))
                        .size(11.5)
                        .color(palette.muted),
                );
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
                    let slider = widgets::thin_slider(
                        ui,
                        &mut mbps,
                        2.0,
                        50.0,
                        96.0,
                        palette.control_accent,
                    );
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
                if widgets::switch_row_info(
                    ui,
                    &mut organize,
                    t(lang, "recorder_organize_by_app"),
                    t(lang, "recorder_organize_by_app_hint"),
                )
                .changed()
                    && organize != self.settings.recorder.organize_by_app
                {
                    self.settings.recorder.organize_by_app = organize;
                    changed = true;
                    restart = true;
                }
                ui.add_space(4.0);
                // Storage budget for this very folder and what happens
                // when a clip pushes it over (GUI-side enforcement, so
                // no recorder restart on change).
                {
                    let used = self.gallery.clip_storage_used_bytes();
                    changed |= super::recording::clip_storage_limit_settings(
                        ui,
                        lang,
                        &palette,
                        &mut self.settings.recorder.clip_storage_limit_gb,
                        &mut self.settings.recorder.clip_storage_limit_action,
                        &mut self.settings.recorder.clip_storage_limit_enabled,
                        used,
                    );
                }
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if widgets::icon_button(
                        ui,
                        Icon::Film,
                        t(lang, "recorder_clip_now"),
                        BtnKind::PlainPrimary,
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
        if restart_now || restart {
            self.restart_recorder();
        }
        changed
    }

    pub(super) fn update_settings(&mut self, ui: &mut egui::Ui, lang: Lang) -> bool {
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
            Status::Unsupported => ("update_unsupported", palette.muted),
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
        glass_card_key(
            ui,
            card.fill(hero_fill),
            "updates",
            self.search_flash,
            |ui| {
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
                                    BtnKind::PlainSecondary,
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
                            download_progress_bar(
                                ui,
                                &response,
                                progress.unwrap_or_default(),
                                palette,
                            );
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
            },
        );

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
                    if widgets::icon_button(ui, Icon::GitHub, "GitHub", BtnKind::Ghost, 0.0)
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
pub(super) struct HistoryRow {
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
    let galley = ui.painter().layout_no_wrap(label.to_uppercase(), font, ink);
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
                        egui::Label::new(theme::mono(&row.version).size(12.5).color(palette.text))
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
                        tag_chip(
                            ui,
                            t(lang, row.tag),
                            row.color,
                            row.color.gamma_multiply(0.18),
                        );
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
                                    RichText::new(note.clone()).size(11.5).color(palette.muted),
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
    ui.painter()
        .rect_filled(rect, 7, theme::glass_track(palette));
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
            icons::lerp_color(
                palette.accent,
                egui::Color32::WHITE,
                if palette.dark { 0.55 } else { 0.0 },
            )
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

/// Card heading: the section name in tracked-out mono, quiet enough that the
/// rows below stay the loudest thing on the card.
fn card_heading(ui: &mut egui::Ui, label: &str) {
    let palette = Palette::get(ui);
    ui.label(
        theme::mono(label.to_uppercase())
            .size(10.5)
            .extra_letter_spacing(0.6)
            .color(palette.muted),
    );
    ui.add_space(1.0);
}

/// Hairline between two rows of the same card.
fn row_separator(ui: &mut egui::Ui, palette: Palette) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
    ui.painter()
        .rect_filled(rect, 0, palette.line.gamma_multiply(0.45));
}

/// A slider that only shows a value: the design's opacity and blur rows, drawn
/// until there is a setting behind them to drag.
/// A labelled slider with its value on the label line: the caption stays put
/// while the number follows the drag.
#[allow(dead_code)]
fn look_slider(
    ui: &mut egui::Ui,
    width: f32,
    label: &str,
    value: &mut u8,
    max: u8,
    unit: &str,
) -> bool {
    let palette = Palette::get(ui);
    ui.allocate_ui_with_layout(Vec2::new(width, 40.0), Layout::top_down(Align::Min), |ui| {
        ui.set_min_height(40.0);
        ui.spacing_mut().item_spacing.y = 3.0;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.label(
                RichText::new(format!("{label}: "))
                    .size(11.5)
                    .color(palette.muted),
            );
            ui.label(
                RichText::new(format!("{value}{unit}"))
                    .size(11.5)
                    .color(palette.text),
            );
        });
        let mut fraction = f32::from(*value);
        let response = widgets::thin_slider(
            ui,
            &mut fraction,
            0.0,
            f32::from(max),
            width,
            palette.accent,
        );
        if response.changed() {
            *value = fraction.round().clamp(0.0, f32::from(max)) as u8;
            true
        } else {
            false
        }
    })
    .inner
}

fn accent_picker(ui: &mut egui::Ui, lang: Lang, current: &mut theme::Accent) -> bool {
    use theme::Accent;

    // Compact enough that the swatch row still fits beside its label in the
    // half-width Appearance card.
    const SLOT: f32 = 22.0;
    const GAP: f32 = 3.0;
    const PIPETTE: f32 = 24.0;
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
                let disk = SLOT * 0.5 - 3.0;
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
            widgets::glass_menu(popup, |ui| {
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

enum OutputAction {
    Choose,
    Open,
    Reset,
}

pub(super) enum FolderAction {
    Add,
    UseDefault,
    Open(usize),
    Replace(usize),
    Move(usize, usize),
    Remove(usize),
}

/// The output folder: an address bar with the folder glyph, the path and a
/// dot that says whether the folder is still there, then the three actions
/// that belong to it.
fn output_bar(ui: &mut egui::Ui, path: &str, palette: Palette, lang: Lang) -> Option<OutputAction> {
    let mut action = None;
    let exists = Path::new(path).is_dir();
    let fill = if palette.dark {
        egui::Color32::from_black_alpha(82)
    } else {
        egui::Color32::from_black_alpha(14)
    };
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        // The actions keep their room on the right; the bar takes the rest.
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
            let width = ui.available_width();
            ui.allocate_ui_with_layout(
                Vec2::new(width, 24.0),
                Layout::left_to_right(Align::Center),
                |ui| {
                    egui::Frame::new()
                        .fill(fill)
                        .corner_radius(8)
                        .inner_margin(egui::Margin::symmetric(10, 4))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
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
                },
            );
        });
    });
    action
}

/// Accent pill that marks the folder every new recording lands in: a solid
/// CutGut badge with a star, a lit top edge and ink chosen for contrast
/// against whatever the accent happens to be.
fn primary_pill_width(ui: &egui::Ui, lang: Lang) -> f32 {
    let text = t(lang, "primary_short").to_uppercase();
    let font = FontId::new(9.5, egui::FontFamily::Name("Geist Mono".into()));
    ui.painter()
        .layout_no_wrap(text, font, egui::Color32::WHITE)
        .size()
        .x
        + 26.0
}

fn primary_pill(ui: &mut egui::Ui, lang: Lang, palette: Palette) {
    let text = t(lang, "primary_short").to_uppercase();
    let accent = palette.accent;
    let luminance = (0.299 * f32::from(accent.r())
        + 0.587 * f32::from(accent.g())
        + 0.114 * f32::from(accent.b()))
        / 255.0;
    let ink = if luminance > 0.62 {
        egui::Color32::from_rgb(28, 30, 36)
    } else {
        egui::Color32::WHITE
    };
    let font = FontId::new(9.5, egui::FontFamily::Name("Geist Mono".into()));
    let galley = ui.painter().layout_no_wrap(text, font, ink);
    let (rect, _) = ui.allocate_exact_size(
        Vec2::new(primary_pill_width(ui, lang), 17.0),
        Sense::hover(),
    );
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

pub(super) fn size_label(bytes: u64) -> String {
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

/// Width a mono label will take, so a row can reserve room before placing it.
fn mono_width(ui: &egui::Ui, text: &str, size: f32) -> f32 {
    ui.painter()
        .layout_no_wrap(
            text.to_owned(),
            FontId::new(size, egui::FontFamily::Monospace),
            egui::Color32::WHITE,
        )
        .size()
        .x
}

/// Dashed full-width row under the folder list: adds another watch folder.
fn add_folder_row(ui: &mut egui::Ui, lang: Lang) -> bool {
    let palette = Palette::get(ui);
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 30.0), Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::WidgetType::Button,
            response.enabled(),
            t(lang, "add_watch_folder"),
        )
    });
    let lit = response.hovered();
    let stroke = Stroke::new(
        1.0_f32,
        icons::lerp_color(palette.line, palette.accent, if lit { 1.0 } else { 0.0 }),
    );
    let border = rect.shrink(0.5);
    let corners = [
        border.left_top(),
        border.right_top(),
        border.right_bottom(),
        border.left_bottom(),
        border.left_top(),
    ];
    let painter = ui.painter();
    for edge in corners.windows(2) {
        painter.extend(egui::Shape::dashed_line(edge, stroke, 4.0, 5.0));
    }
    let color = if lit { palette.accent } else { palette.muted };
    let galley = painter.layout_no_wrap(
        format!("+ {}", t(lang, "add_watch_folder")),
        FontId::proportional(12.0),
        color,
    );
    let label_pos = egui::pos2(rect.left() + 10.0, rect.center().y - galley.size().y * 0.5);
    painter.galley(label_pos, galley, color);
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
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

/// Opens a settings folder in the file manager; a missing folder becomes a
/// toast instead of a silent no-op.
pub(super) fn open_settings_folder(path: &str, lang: Lang) -> Option<String> {
    let folder = Path::new(path);
    if !folder.is_dir() {
        return Some(t(lang, "folder_missing").to_owned());
    }
    match crate::shell::open_folder(folder) {
        Ok(()) => None,
        Err(error) => Some(format!("{} · {error}", t(lang, "open_failed"))),
    }
}

fn flat_button(ui: &mut egui::Ui, icon: Icon, label: &str, width: f32) -> egui::Response {
    let height = 30.0;
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::click());
    let bg = if response.hovered() {
        egui::Color32::from_gray(72)
    } else {
        egui::Color32::from_gray(58)
    };
    ui.painter().rect_filled(rect, 7.0, bg);
    let icon_rect = egui::Rect::from_min_size(
        rect.min + egui::vec2(8.0, (height - 16.0) / 2.0),
        egui::vec2(16.0, 16.0),
    );
    icons::paint(ui.painter(), icon, icon_rect, egui::Color32::WHITE, 1.5);
    let galley = ui.painter().layout_no_wrap(
        label.to_owned(),
        egui::FontId::default(),
        egui::Color32::WHITE,
    );
    ui.painter().galley(
        egui::pos2(
            icon_rect.right() + 6.0,
            rect.center().y - galley.size().y / 2.0,
        ),
        galley,
        egui::Color32::WHITE,
    );
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}
