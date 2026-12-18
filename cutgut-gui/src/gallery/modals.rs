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
        let palette = Palette::for_context(ctx, ctx.style().visuals.dark_mode);
        let panel = Color32::from_rgba_unmultiplied(
            palette.panel.r(),
            palette.panel.g(),
            palette.panel.b(),
            230,
        );
        let modal = egui::Modal::new(egui::Id::new("assign_game"))
            .frame(
                egui::Frame::new()
                    .fill(panel)
                    .inner_margin(egui::Margin::ZERO)
                    .corner_radius(egui::CornerRadius::same(OUTER_PX))
                    .stroke(egui::Stroke::NONE),
            )
            .show(ctx, |ui| {
                ui.set_width(430.0);
                ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
                let width = ui.available_width();
                let count = assign.paths.len();
                let count_text = format!(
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
                );

                // Header strip: darker than the sheet, square bottom corners.
                let (header, _) = ui.allocate_exact_size(egui::vec2(width, 40.0), Sense::hover());
                ui.painter().rect_filled(
                    header,
                    egui::CornerRadius {
                        nw: OUTER_PX,
                        ne: OUTER_PX,
                        sw: INNER_PX,
                        se: INNER_PX,
                    },
                    Color32::from_rgba_unmultiplied(18, 18, 22, 230),
                );
                ui.scope_builder(
                    egui::UiBuilder::new()
                        .max_rect(header)
                        .layout(Layout::left_to_right(Align::Center)),
                    |ui| {
                        ui.add_space(14.0);
                        let (icon_rect, _) =
                            ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
                        icons::paint(ui.painter(), Icon::Gamepad, icon_rect, palette.accent, 1.55);
                        ui.add_space(8.0);
                        ui.label(
                            RichText::new(t(lang, "assign_game"))
                                .size(15.0)
                                .strong()
                                .color(palette.text),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.add_space(14.0);
                            ui.label(RichText::new(count_text).size(11.5).color(palette.muted));
                        });
                    },
                );

                // Sheet body: no border, flush controls.
                egui::Frame::new()
                    .inner_margin(egui::Margin {
                        left: 14,
                        right: 14,
                        top: 10,
                        bottom: 12,
                    })
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
                        ui.label(
                            RichText::new(t(lang, "game_name"))
                                .size(12.0)
                                .color(palette.muted),
                        );
                        ui.add_space(4.0);
                        ui.scope(|ui| {
                            let visuals = ui.visuals_mut();
                            visuals.extreme_bg_color = palette.well;
                            visuals.text_edit_bg_color = Some(palette.well);
                            visuals.selection.stroke = egui::Stroke::NONE;
                            visuals.override_text_color = Some(palette.text);
                            for widget in [
                                &mut visuals.widgets.inactive,
                                &mut visuals.widgets.hovered,
                                &mut visuals.widgets.active,
                                &mut visuals.widgets.open,
                            ] {
                                widget.bg_stroke = egui::Stroke::NONE;
                                widget.corner_radius = egui::CornerRadius::ZERO;
                            }
                            ui.add(
                                egui::TextEdit::singleline(&mut assign.name)
                                    .margin(egui::Margin::symmetric(9, 7))
                                    .desired_width(ui.available_width())
                                    .hint_text(t(lang, "game_name_hint")),
                            );
                        });
                        ui.add_space(8.0);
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
                            ui.label(
                                RichText::new(t(lang, "game_icon"))
                                    .size(12.0)
                                    .color(palette.muted),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(icon_name).size(11.5).color(palette.muted),
                                    )
                                    .truncate(),
                                );
                            });
                        });
                        ui.add_space(6.0);
                        let gap = 4.0;
                        let button = (ui.available_width() - gap) * 0.5;
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = gap;
                            if modal_flat_button(
                                ui,
                                Icon::Image,
                                t(lang, "choose_image"),
                                egui::vec2(button, 30.0),
                            ) {
                                if let Some(path) = rfd::FileDialog::new()
                                    .add_filter("Images", &["png", "jpg", "jpeg"])
                                    .pick_file()
                                {
                                    assign.icon = Some(path);
                                    assign.clear_icon = false;
                                }
                            }
                            if modal_flat_button(
                                ui,
                                Icon::Refresh,
                                t(lang, "use_automatic"),
                                egui::vec2(button, 30.0),
                            ) {
                                assign.icon = None;
                                assign.clear_icon = true;
                            }
                        });
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new(t(lang, "auto_icon_note"))
                                .size(11.0)
                                .color(palette.muted),
                        );
                    });

                // Edge-to-edge action bar, sharing the sheet's bottom corners.
                let (bar, _) = ui.allocate_exact_size(egui::vec2(width, 40.0), Sense::hover());
                let half = bar.width() * 0.5;
                let save_rect =
                    Rect::from_min_max(bar.min, egui::pos2(bar.left() + half, bar.bottom()));
                let cancel_rect =
                    Rect::from_min_max(egui::pos2(bar.left() + half, bar.top()), bar.max);
                let empty = assign.name.trim().is_empty();
                confirm = modal_action_button(
                    ui,
                    save_rect,
                    Icon::Check,
                    t(lang, "save"),
                    palette.control_accent,
                    icons::lerp_color(palette.control_accent, Color32::WHITE, 0.08),
                    egui::CornerRadius {
                        nw: INNER_PX,
                        ne: INNER_PX,
                        sw: OUTER_PX,
                        se: INNER_PX,
                    },
                    Color32::WHITE,
                    !empty,
                    "assign_save",
                );
                cancel = modal_action_button(
                    ui,
                    cancel_rect,
                    Icon::Close,
                    t(lang, "cancel"),
                    Color32::from_rgba_unmultiplied(
                        palette.well.r(),
                        palette.well.g(),
                        palette.well.b(),
                        230,
                    ),
                    icons::lerp_color(palette.well, palette.text, 0.07),
                    egui::CornerRadius {
                        nw: INNER_PX,
                        ne: INNER_PX,
                        sw: INNER_PX,
                        se: OUTER_PX,
                    },
                    palette.text,
                    true,
                    "assign_cancel",
                );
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

    /// The big red storage-limit alert (`WarnOverlay` mode), painted in
    /// the middle of the window. The app only calls this with
    /// `window_active` when the window is open and not minimized, so the
    /// alert can never steal focus from a game or pop out of the tray:
    /// while hidden, the tray balloon (see `poll_storage_limit`) carries
    /// the news and `storage_alert_pending` keeps the flag raised until
    /// the user comes back. Returns the clips this call deleted, so the
    /// app can unload one open in the editor.
    pub(crate) fn storage_limit_alert(
        &mut self,
        ctx: &egui::Context,
        lang: Lang,
        window_active: bool,
    ) -> Vec<PathBuf> {
        if !window_active
            || !self.storage_alert_pending
            || !self.storage_limit_enabled
            || self.storage_limit_gb == 0
        {
            return Vec::new();
        }
        let palette = Palette::for_context(ctx, ctx.style().visuals.dark_mode);
        let used = self.storage_snapshot_used;
        let limit_gb = self.storage_limit_gb;
        let limit_bytes = storage_limit_bytes(limit_gb);
        let largest = self.storage_largest_clips();
        let oldest = self.storage_oldest_clips();
        // Effective (video + sidecar) sizes by path, for the freed-space
        // preview under the lists.
        let sizes: HashMap<PathBuf, u64> = self
            .storage_snapshot
            .iter()
            .map(|clip| (clip.path.clone(), clip_effective_size(clip)))
            .collect();
        let mut selected = self.storage_selected.clone();
        let mut delete_clicked = false;
        let mut ignore_clicked = false;
        let frame = egui::Frame::new()
            .fill(icons::lerp_color(
                theme::opaque_window_fill(&ctx.style()),
                palette.danger,
                0.20,
            ))
            .stroke(Stroke::new(1.5_f32, palette.danger))
            .corner_radius(egui::CornerRadius::same(10))
            .shadow(egui::Shadow::default())
            .inner_margin(18.0);
        let modal = egui::Modal::new(egui::Id::new("clip_storage_limit_alert"))
            .frame(frame)
            .show(ctx, |ui| {
                let width = (ctx.content_rect().width() - 24.0).clamp(340.0, 680.0);
                ui.set_width(width);
                ui.horizontal(|ui| {
                    let (rect, _) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::hover());
                    icons::paint(ui.painter(), Icon::Warning, rect, palette.danger, 1.6);
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(t(lang, "storage_limit_title"))
                            .size(17.0)
                            .strong()
                            .color(palette.text),
                    );
                });
                ui.add_space(4.0);
                ui.label(
                    RichText::new(
                        t(lang, "storage_limit_usage")
                            .replace("{used}", &format_bytes(used))
                            .replace("{limit}", &limit_gb.to_string())
                            .replace("{over}", &format_bytes(used.saturating_sub(limit_bytes))),
                    )
                    .size(12.5)
                    .color(palette.danger),
                );
                // Usage vs limit bar: full-blooded red, because the
                // whole point of the dialog is that this bar overflowed.
                ui.add_space(6.0);
                let (bar, _) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), 10.0), Sense::hover());
                let painter = ui.painter();
                painter.rect_filled(bar, 5, palette.well);
                let fill = (used as f32 / limit_bytes.max(1) as f32).clamp(0.0, 1.0);
                if fill > 0.0 {
                    let filled = Rect::from_min_max(
                        bar.min,
                        Pos2::new(bar.min.x + bar.width() * fill, bar.max.y),
                    );
                    painter.rect_filled(filled, 5, palette.danger);
                }
                ui.add_space(6.0);
                ui.label(
                    RichText::new(t(lang, "storage_limit_hint"))
                        .size(12.0)
                        .color(palette.muted),
                );
                ui.add_space(8.0);
                // Two quick-pick lists side by side: the fastest way
                // back under the limit (largest) and the oldest clips,
                // which are usually the ones nobody misses any more.
                // Both read/write the same selection set.
                let col_w = (ui.available_width() - 8.0) / 2.0;
                let selected = &mut selected;
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    for (index, (title_key, clips)) in [
                        ("storage_limit_largest", &largest),
                        ("storage_limit_oldest", &oldest),
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        if index > 0 {
                            ui.add_space(8.0);
                        }
                        ui.allocate_ui(Vec2::new(col_w, 0.0), |ui| {
                            ui.vertical(|ui| {
                                ui.label(
                                    RichText::new(t(lang, title_key))
                                        .strong()
                                        .size(13.0)
                                        .color(palette.text),
                                );
                                ui.add_space(4.0);
                                egui::ScrollArea::vertical()
                                    .id_salt(title_key)
                                    .max_height(152.0)
                                    .auto_shrink([false, true])
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        for clip in clips {
                                            let mut on = selected.contains(&clip.path);
                                            ui.horizontal(|ui| {
                                                if ui.checkbox(&mut on, "").changed() {
                                                    if on {
                                                        selected.insert(clip.path.clone());
                                                    } else {
                                                        selected.remove(&clip.path);
                                                    }
                                                }
                                                ui.vertical(|ui| {
                                                    ui.add(
                                                        egui::Label::new(
                                                            RichText::new(clip.name())
                                                                .size(12.0)
                                                                .color(palette.text),
                                                        )
                                                        .truncate(),
                                                    );
                                                    let date =
                                                        recording_date(clip).unwrap_or_else(|| {
                                                            format_clip_date(clip.mtime)
                                                        });
                                                    ui.label(
                                                        theme::mono(format!(
                                                            "{}  ·  {}",
                                                            format_bytes(clip.size),
                                                            date
                                                        ))
                                                        .size(10.5)
                                                        .color(palette.muted),
                                                    );
                                                });
                                            });
                                            ui.add_space(3.0);
                                        }
                                    });
                            });
                        });
                    }
                });
                ui.add_space(8.0);
                let free: u64 = selected
                    .iter()
                    .map(|path| sizes.get(path).copied().unwrap_or(0))
                    .sum();
                let remaining = used.saturating_sub(free);
                let summary = t(lang, "storage_limit_will_free")
                    .replace("{free}", &format_bytes(free))
                    .replace("{left}", &format_bytes(remaining))
                    .replace("{limit}", &limit_gb.to_string());
                ui.label(RichText::new(summary).size(12.0).strong().color(
                    if remaining <= limit_bytes {
                        palette.good
                    } else {
                        palette.danger
                    },
                ));
                ui.add_space(10.0);
                let gap = ui.spacing().item_spacing.x;
                let button = (ui.available_width() - gap) * 0.5;
                ui.horizontal(|ui| {
                    // "Ignore" is a dismissal with memory (see
                    // `storage_silenced_at`), explained by its tooltip.
                    if widgets::icon_button(
                        ui,
                        Icon::Close,
                        t(lang, "storage_limit_ignore"),
                        BtnKind::Secondary,
                        button,
                    )
                    .on_hover_text(t(lang, "storage_limit_ignore_hint"))
                    .clicked()
                    {
                        ignore_clicked = true;
                    }
                    ui.add_enabled_ui(!selected.is_empty(), |ui| {
                        delete_clicked = widgets::icon_button(
                            ui,
                            Icon::Trash,
                            t(lang, "storage_limit_delete_selected"),
                            BtnKind::Danger,
                            button,
                        )
                        .clicked();
                    });
                });
            });
        self.storage_selected = selected;
        // Backdrop click / Escape counts as "Ignore": without silencing
        // there would be no way out of the modal at all.
        if ignore_clicked || modal.should_close() {
            self.storage_silenced_at = Some(used);
            self.storage_alert_pending = false;
            self.storage_notify_pending = false;
            self.storage_selected.clear();
            return Vec::new();
        }
        if delete_clicked {
            let paths: Vec<PathBuf> = self
                .storage_snapshot
                .iter()
                .map(|clip| clip.path.clone())
                .filter(|path| self.storage_selected.contains(path))
                .collect();
            let (deleted, failed) = self.delete_storage_clips(&paths, lang);
            if failed.is_empty() {
                self.storage_selected.clear();
                if self.storage_snapshot_used <= storage_limit_bytes(self.storage_limit_gb) {
                    self.storage_alert_pending = false;
                    self.storage_silenced_at = None;
                }
            } else {
                self.notice = Some(t(lang, "storage_limit_delete_failed").to_owned());
            }
            return deleted;
        }
        Vec::new()
    }
}

fn modal_flat_button(ui: &mut egui::Ui, icon: Icon, label: &str, size: Vec2) -> bool {
    let palette = Palette::get(ui);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let hover = ui
        .ctx()
        .animate_bool_responsive(response.id.with("hover"), response.hovered());
    let fill = icons::lerp_color(palette.well, palette.text, 0.06 * hover);
    ui.painter().rect_filled(rect, CornerRadius::ZERO, fill);
    let color = icons::lerp_color(palette.muted, palette.text, 0.4 + 0.6 * hover);
    paint_modal_button(ui, rect, icon, label, color, 1.45, 12.5);
    response.clicked()
}

#[allow(clippy::too_many_arguments)]
fn modal_action_button(
    ui: &mut egui::Ui,
    rect: Rect,
    icon: Icon,
    label: &str,
    fill: Color32,
    hover_fill: Color32,
    radius: egui::CornerRadius,
    text_color: Color32,
    enabled: bool,
    id_salt: &str,
) -> bool {
    let palette = Palette::get(ui);
    let id = ui.make_persistent_id(id_salt);
    let response = ui.interact(
        rect,
        id,
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let hover = if enabled {
        ui.ctx()
            .animate_bool_responsive(id.with("hover"), response.hovered())
    } else {
        0.0
    };
    let fill = icons::lerp_color(fill, hover_fill, hover);
    if enabled {
        ui.painter().rect_filled(rect, radius, fill);
    } else {
        ui.painter()
            .rect_filled(rect, radius, icons::lerp_color(fill, palette.well, 0.55));
    }
    let color = if enabled {
        text_color
    } else {
        icons::lerp_color(text_color, palette.muted, 0.8)
    };
    paint_modal_button(ui, rect, icon, label, color, 1.5, 13.0);
    let clicked = enabled && response.clicked();
    if enabled {
        response.on_hover_cursor(egui::CursorIcon::PointingHand);
    }
    clicked
}

fn paint_modal_button(
    ui: &egui::Ui,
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
    let gap = 6.0;
    let total = icon_size + gap + galley.size().x;
    let left = rect.center().x - total * 0.5;
    let icon_rect = Rect::from_center_size(
        egui::pos2(left + icon_size * 0.5, rect.center().y),
        Vec2::splat(icon_size),
    );
    icons::paint(ui.painter(), icon, icon_rect, color, icon_width);
    ui.painter().galley(
        egui::pos2(
            left + icon_size + gap,
            rect.center().y - galley.size().y * 0.5,
        ),
        galley,
        color,
    );
}
