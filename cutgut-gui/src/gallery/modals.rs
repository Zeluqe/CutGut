//! The gallery's assign-game picker and rename/delete confirmation
//! modals.
//!
//! Extracted from `gallery/mod.rs` as another `impl Gallery` block.
//! `open_assign` is `pub(super)` (the parent module's clip commands call
//! it) and `assign_modal`/`rename_delete_modals` are `pub(super)`
//! because `grid.rs` paints them; `apply_assign` stays private here.

use super::*;

impl Gallery {
    /// Opens the game/category picker for one clip, or for the marked set when
    /// the clicked card belongs to it.
    pub(super) fn open_assign(&mut self, clip: &Clip) {
        let paths = if self.marked.len() > 1 && self.marked.iter().any(|path| path == &clip.path) {
            self.marked.clone()
        } else {
            vec![clip.path.clone()]
        };
        let game = clip.group.trim();
        let name = if game.is_empty() || game == "Desktop" || game == OUTPUT_GROUP {
            String::new()
        } else {
            game.to_owned()
        };
        self.assign = Some(AssignGame {
            paths,
            name,
            icon: None,
            clear_icon: false,
        });
    }

    pub(super) fn assign_modal(&mut self, ctx: &egui::Context, lang: Lang) {
        let Some(mut assign) = self.assign.clone() else {
            return;
        };
        let existing_icon = self.library.game_icons.get(assign.name.trim()).cloned();
        let mut confirm = false;
        let mut cancel = false;
        let modal = egui::Modal::new(egui::Id::new("assign_game"))
            .frame(theme::dialog(&ctx.style()))
            .show(ctx, |ui| {
                ui.set_width(430.0);
                widgets::heading(ui, Icon::Gallery, t(lang, "assign_game"));
                ui.add_space(3.0);
                let count = assign.paths.len();
                ui.label(
                    RichText::new(format!(
                        "{} {}",
                        count,
                        t(
                            lang,
                            if count == 1 {
                                "clip_one"
                            } else {
                                "clips_short"
                            }
                        )
                    ))
                    .size(12.0)
                    .color(Palette::get(ui).muted),
                );
                ui.add_space(8.0);
                ui.label(RichText::new(t(lang, "game_name")).color(Palette::get(ui).muted));
                ui.add(
                    egui::TextEdit::singleline(&mut assign.name)
                        .margin(egui::Margin::symmetric(9, 7))
                        .desired_width(ui.available_width())
                        .hint_text(t(lang, "game_name_hint")),
                );
                ui.add_space(7.0);
                let icon_name = if let Some(path) = assign.icon.as_ref() {
                    file_name(path)
                } else if assign.clear_icon {
                    t(lang, "icon_automatic").to_owned()
                } else {
                    existing_icon
                        .as_ref()
                        .map(|path| file_name(path))
                        .unwrap_or_else(|| t(lang, "icon_automatic").to_owned())
                };
                ui.horizontal(|ui| {
                    ui.label(t(lang, "game_icon"));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add(egui::Label::new(RichText::new(icon_name).size(11.5)).truncate());
                    });
                });
                ui.horizontal(|ui| {
                    if widgets::icon_button(
                        ui,
                        Icon::Image,
                        t(lang, "choose_image"),
                        BtnKind::Secondary,
                        150.0,
                    )
                    .clicked()
                    {
                        if let Some(path) = rfd::FileDialog::new()
                            .add_filter("Images", &["png", "jpg", "jpeg"])
                            .pick_file()
                        {
                            assign.icon = Some(path);
                            assign.clear_icon = false;
                        }
                    }
                    if widgets::icon_button(
                        ui,
                        Icon::Refresh,
                        t(lang, "use_automatic"),
                        BtnKind::Secondary,
                        150.0,
                    )
                    .clicked()
                    {
                        assign.icon = None;
                        assign.clear_icon = true;
                    }
                });
                ui.add_space(5.0);
                ui.label(
                    RichText::new(t(lang, "auto_icon_note"))
                        .size(11.5)
                        .color(Palette::get(ui).muted),
                );
                ui.add_space(10.0);
                let gap = ui.spacing().item_spacing.x;
                let button = (ui.available_width() - gap) * 0.5;
                ui.horizontal(|ui| {
                    let empty = assign.name.trim().is_empty();
                    ui.add_enabled_ui(!empty, |ui| {
                        confirm = widgets::icon_button(
                            ui,
                            Icon::Check,
                            t(lang, "save"),
                            BtnKind::Primary,
                            button,
                        )
                        .clicked();
                    });
                    if widgets::icon_button(
                        ui,
                        Icon::Close,
                        t(lang, "cancel"),
                        BtnKind::Secondary,
                        button,
                    )
                    .clicked()
                    {
                        cancel = true;
                    }
                });
            });
        if confirm && !assign.name.trim().is_empty() {
            self.assign = None;
            self.apply_assign(assign, lang);
        } else if cancel || modal.should_close() {
            self.assign = None;
        }
    }

    fn apply_assign(&mut self, assign: AssignGame, lang: Lang) {
        let name = assign.name.trim().to_owned();
        if name.is_empty() {
            return;
        }
        let mut library = self.library.clone();
        if let Some(source) = assign.icon.as_ref() {
            match store_custom_icon(&name, source) {
                Ok(path) => {
                    library.game_icons.insert(name.clone(), path);
                }
                Err(error) => {
                    self.notice = Some(format!("{}: {error}", t(lang, "icon_failed")));
                    return;
                }
            }
        } else if assign.clear_icon {
            library.game_icons.remove(&name);
        }
        for path in &assign.paths {
            library.game_overrides.insert(path.clone(), name.clone());
        }
        let icon = library.game_icons.get(&name).cloned();
        if !self.store_library(library, lang) {
            return;
        }

        let paths: HashSet<PathBuf> = assign.paths.iter().cloned().collect();
        for (_, clips) in &mut self.groups {
            for clip in clips {
                if paths.contains(&clip.path) {
                    clip.group = name.clone();
                }
            }
        }
        self.groups = group_games(self.groups.clone());
        apply_category_order(&mut self.groups, &self.library.category_order);
        for clip in &mut self.imported {
            if paths.contains(&clip.path) {
                clip.group = name.clone();
            }
        }
        if let Some(selected) = &mut self.selected {
            if paths.contains(&selected.path) {
                selected.group = name.clone();
            }
        }
        self.sort_dirty = true;
        self.game_icons
            .set_custom(&self.ctx, &name, icon.as_deref());
        if icon.is_none() {
            self.game_icons.request_steam([name.as_str()]);
        }
        self.notice = Some(format!("{} → {name}", t(lang, "assigned")));
    }

    pub(super) fn rename_delete_modals(&mut self, ctx: &egui::Context, lang: Lang) {
        if let Some((_, buffer)) = self.rename.as_mut() {
            let mut confirm = false;
            let modal = egui::Modal::new(egui::Id::new("rename"))
                .frame(theme::dialog(&ctx.style()))
                .show(ctx, |ui| {
                    ui.set_width(380.0);
                    widgets::heading(ui, Icon::Pencil, t(lang, "rename"));
                    ui.add_space(4.0);
                    ui.label(RichText::new(t(lang, "new_name")).color(Palette::get(ui).muted));
                    let entry = ui.add(
                        egui::TextEdit::singleline(buffer)
                            .margin(egui::Margin::symmetric(9, 7))
                            .desired_width(ui.available_width()),
                    );
                    confirm =
                        entry.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
                    ui.add_space(10.0);
                    let gap = ui.spacing().item_spacing.x;
                    let button = (ui.available_width() - gap) * 0.5;
                    ui.horizontal(|ui| {
                        confirm |= widgets::icon_button(
                            ui,
                            Icon::Pencil,
                            t(lang, "save"),
                            BtnKind::Primary,
                            button,
                        )
                        .clicked();
                        if widgets::icon_button(
                            ui,
                            Icon::Close,
                            t(lang, "cancel"),
                            BtnKind::Secondary,
                            button,
                        )
                        .clicked()
                        {
                            ui.close();
                        }
                    });
                });
            if confirm {
                if let Some((path, name)) = self.rename.clone() {
                    match self.perform_rename(&path, &name, lang) {
                        Ok(()) => self.rename = None,
                        Err(key) => self.notice = Some(t(lang, key).to_owned()),
                    }
                }
            } else if modal.should_close() {
                self.rename = None;
            }
        }

        if let Some(paths) = self.delete.clone() {
            let mut confirm = false;
            let modal = egui::Modal::new(egui::Id::new("delete"))
                .frame(theme::dialog(&ctx.style()))
                .show(ctx, |ui| {
                    ui.set_width(392.0);
                    let palette = Palette::get(ui);
                    let title = if paths.len() > 1 {
                        t(lang, "confirm_delete_many")
                    } else {
                        t(lang, "confirm_delete")
                    };
                    widgets::heading(ui, Icon::Trash, title);
                    ui.add_space(4.0);
                    // The files themselves get their own card, so it is obvious
                    // what the dialog is about even when several clips are selected.
                    let clips: Vec<Clip> = self
                        .all_clips()
                        .filter(|clip| paths.iter().any(|path| clip.path == Path::new(path)))
                        .cloned()
                        .collect();
                    egui::Frame::new()
                        .fill(palette.well)
                        .corner_radius(6)
                        .inner_margin(egui::Margin::symmetric(11, 9))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            for (index, path) in paths.iter().take(4).enumerate() {
                                if index > 0 {
                                    ui.add_space(3.0);
                                }
                                let name = Path::new(path)
                                    .file_name()
                                    .unwrap_or_default()
                                    .to_string_lossy()
                                    .into_owned();
                                ui.add(egui::Label::new(RichText::new(name).strong()).truncate());
                            }
                            if paths.len() > 4 {
                                ui.add_space(3.0);
                                ui.label(
                                    RichText::new(format!("+{}", paths.len() - 4))
                                        .size(11.0)
                                        .color(palette.muted),
                                );
                            }
                            let total: u64 = clips.iter().map(|clip| clip.size).sum();
                            ui.add_space(3.0);
                            ui.label(
                                theme::mono(format!(
                                    "{}  ·  {:.1} MB",
                                    if paths.len() > 1 {
                                        format!("{} {}", paths.len(), t(lang, "clips_short"))
                                    } else {
                                        clips.first().and_then(recording_date).unwrap_or_default()
                                    },
                                    total as f64 / 1_000_000.0
                                ))
                                .size(11.0)
                                .color(palette.muted),
                            );
                        });
                    ui.add_space(9.0);
                    ui.label(
                        RichText::new(t(lang, "delete_warning"))
                            .size(12.0)
                            .color(palette.muted),
                    );
                    ui.add_space(11.0);
                    let gap = ui.spacing().item_spacing.x;
                    let button = (ui.available_width() - gap) * 0.5;
                    ui.horizontal(|ui| {
                        confirm = widgets::icon_button(
                            ui,
                            Icon::Trash,
                            t(lang, "yes"),
                            BtnKind::Danger,
                            button,
                        )
                        .clicked();
                        if widgets::icon_button(
                            ui,
                            Icon::Check,
                            t(lang, "keep_clip"),
                            BtnKind::Secondary,
                            button,
                        )
                        .clicked()
                        {
                            ui.close();
                        }
                    });
                });
            if confirm {
                self.delete = None;
                // If the open clip is among them, the preview should not vanish:
                // it slides to the neighbour the user would have seen next.
                let land = self
                    .selected
                    .as_ref()
                    .filter(|clip| paths.iter().any(|path| Path::new(path) == clip.path))
                    .map(|clip| {
                        let (previous, next) = self.neighbors(&clip.path, lang);
                        previous.or(next)
                    });
                // Release the decoder first: Windows cannot move a file that is
                // still open by FFmpeg.
                let was_playing = self.playing;
                let resume_at = self.current_position();
                self.stop_playback();
                let mut library = self.library.clone();
                let mut failed = false;
                for path in &paths {
                    if ffmpeg::recycle_path(path) {
                        library.replace_path(Path::new(path), None);
                    } else {
                        failed = true;
                    }
                }
                self.store_library(library, lang);
                self.marked
                    .retain(|marked| !paths.iter().any(|path| marked == Path::new(path)));
                if failed {
                    if was_playing {
                        self.start_playback(resume_at);
                    }
                    self.notice = Some(t(lang, "delete_failed").to_owned());
                }
                self.reload();
                if !failed {
                    if let Some(Some(clip)) = land {
                        // The neighbour rides in from the left, like a step back.
                        self.slide_at = Some(self.ctx.input(|input| input.time));
                        self.slide_dir = -1.0;
                        self.open_clip(&clip);
                    }
                }
            } else if modal.should_close() {
                self.delete = None;
            }
        }
    }
}
