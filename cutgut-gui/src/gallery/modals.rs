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
            suggestions_open: false,
            highlight: 0,
            scroll_to_highlight: false,
        });
    }

    pub(super) fn assign_modal(&mut self, ctx: &egui::Context, lang: Lang) {
        let Some(mut assign) = self.assign.take() else {
            return;
        };
        let existing: Vec<(String, usize)> = self
            .groups
            .iter()
            .map(|(name, clips)| (name.clone(), clips.len()))
            .collect();
        let mut known = self.game_icons.known_games();
        known.extend(self.library.game_icons.keys().cloned());
        known.sort_by_key(|name| name.to_lowercase());
        known.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
        let existing_icon = self
            .library
            .game_icons
            .iter()
            .find(|(known, _)| known.eq_ignore_ascii_case(assign.name.trim()))
            .map(|(_, path)| path.clone());
        let game_icons = &self.game_icons;
        let mut confirm = false;
        let mut cancel = false;
        let palette = Palette::for_context(ctx, ctx.style().visuals.dark_mode);
        let count_text = clip_count(lang, assign.paths.len());
        let modal = egui::Modal::new(egui::Id::new("assign_game"))
            .frame(widgets::modal_frame(palette))
            .show(ctx, |ui| {
                ui.set_width(430.0);
                ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
                widgets::modal_header(ui, Icon::Gamepad, t(lang, "assign_game"), Some(&count_text));
                widgets::modal_body(ui, |ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
                    widgets::modal_section(ui, t(lang, "game_name"));
                    ui.add_space(4.0);

                    // Read these keys before the text field: while the list is
                    // open, Enter and the arrows belong to the suggestions.
                    if assign.suggestions_open {
                        let rows = game_suggestions(&assign.name, &existing, &known);
                        let mut close_list = false;
                        let mut step = 0_i32;
                        let mut accept = false;
                        ui.input_mut(|input| {
                            if input.consume_key(egui::Modifiers::NONE, egui::Key::Escape) {
                                close_list = true;
                            } else if input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown)
                            {
                                step = 1;
                            } else if input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp) {
                                step = -1;
                            } else if input.consume_key(egui::Modifiers::NONE, egui::Key::Enter) {
                                accept = true;
                            }
                        });
                        if close_list {
                            assign.suggestions_open = false;
                        }
                        if step != 0 && !rows.is_empty() {
                            let len = rows.len();
                            assign.highlight = if step > 0 {
                                (assign.highlight + 1) % len
                            } else {
                                (assign.highlight + len - 1) % len
                            };
                            assign.scroll_to_highlight = true;
                        }
                        if accept {
                            if let Some(row) =
                                rows.get(assign.highlight.min(rows.len().saturating_sub(1)))
                            {
                                assign.name = row.name.clone();
                                assign.suggestions_open = false;
                                assign.highlight = 0;
                            }
                        }
                    }

                    let entry =
                        widgets::modal_text_field(ui, &mut assign.name, t(lang, "game_name_hint"));
                    if entry.clicked() || entry.gained_focus() {
                        assign.suggestions_open = true;
                    }
                    if entry.changed() {
                        assign.suggestions_open = true;
                        assign.highlight = 0;
                        assign.scroll_to_highlight = false;
                    }

                    if assign.suggestions_open {
                        let rows = game_suggestions(&assign.name, &existing, &known);
                        if assign.highlight >= rows.len() {
                            assign.highlight = rows.len().saturating_sub(1);
                        }
                        egui::Frame::new()
                            .fill(theme::modal::field(palette))
                            .corner_radius(CornerRadius::ZERO)
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                egui::ScrollArea::vertical()
                                    .id_salt("assign_game_suggestions")
                                    .max_height(180.0)
                                    .auto_shrink([false, true])
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        for (index, row) in rows.iter().enumerate() {
                                            let response = game_suggestion_row(
                                                ui,
                                                game_icons,
                                                row,
                                                index == assign.highlight,
                                                lang,
                                            );
                                            if assign.scroll_to_highlight
                                                && index == assign.highlight
                                            {
                                                response.scroll_to_me(Some(Align::Center));
                                            }
                                            if response.clicked() {
                                                assign.name = row.name.clone();
                                                assign.suggestions_open = false;
                                                assign.highlight = 0;
                                            }
                                        }
                                    });
                            });
                        assign.scroll_to_highlight = false;
                    }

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
                    // Label on the left, value on the right - one row, no gap.
                    ui.horizontal(|ui| {
                        widgets::modal_section(ui, t(lang, "game_icon"));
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
                        if widgets::modal_flat_button(
                            ui,
                            Icon::Image,
                            t(lang, "choose_image"),
                            egui::vec2(button, 30.0),
                            BtnKind::Secondary,
                        ) {
                            if let Some(path) = rfd::FileDialog::new()
                                .add_filter("Images", &["png", "jpg", "jpeg"])
                                .pick_file()
                            {
                                assign.icon = Some(path);
                                assign.clear_icon = false;
                            }
                        }
                        if widgets::modal_flat_button(
                            ui,
                            Icon::Refresh,
                            t(lang, "use_automatic"),
                            egui::vec2(button, 30.0),
                            BtnKind::Secondary,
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
                let empty = assign.name.trim().is_empty();
                let clicked = widgets::modal_actions(
                    ui,
                    &[
                        widgets::ModalAction::new(Icon::Check, t(lang, "save"), BtnKind::Primary)
                            .enabled(!empty),
                        widgets::ModalAction::new(
                            Icon::Close,
                            t(lang, "cancel"),
                            BtnKind::Secondary,
                        ),
                    ],
                );
                confirm = clicked == Some(0);
                cancel = clicked == Some(1);
            });
        let should_close = modal.should_close();
        if confirm && !assign.name.trim().is_empty() {
            self.apply_assign(assign, lang);
        } else if cancel || should_close {
            // The dialog is gone; `assign` was already taken out of `self`.
        } else {
            // Keep every keystroke: the field edits the live buffer, not a
            // per-frame clone that would be thrown away.
            self.assign = Some(assign);
        }
    }

    fn apply_assign(&mut self, assign: AssignGame, lang: Lang) {
        let name = assign.name.trim().to_owned();
        if name.is_empty() {
            return;
        }
        // Use the spelling the gallery already shows for this game. Keeps an
        // old `chrome` category intact instead of forking a second `Chrome`.
        let canonical = game_icons::game_name(&name);
        let target = self
            .groups
            .iter()
            .map(|(known, _)| known)
            .chain(self.library.game_icons.keys())
            .find(|known| known.eq_ignore_ascii_case(canonical))
            .cloned()
            .unwrap_or_else(|| canonical.to_owned());
        let mut library = self.library.clone();
        if let Some(source) = assign.icon.as_ref() {
            match store_custom_icon(&target, source) {
                Ok(path) => {
                    library
                        .game_icons
                        .retain(|known, _| !known.eq_ignore_ascii_case(&target));
                    library.game_icons.insert(target.clone(), path);
                }
                Err(error) => {
                    self.notice = Some(format!("{}: {error}", t(lang, "icon_failed")));
                    return;
                }
            }
        } else if assign.clear_icon {
            library
                .game_icons
                .retain(|known, _| !known.eq_ignore_ascii_case(&target));
        }
        for path in &assign.paths {
            library.game_overrides.insert(path.clone(), target.clone());
        }
        let icon = library
            .game_icons
            .iter()
            .find(|(known, _)| known.eq_ignore_ascii_case(&target))
            .map(|(_, path)| path.clone());
        if !self.store_library(library, lang) {
            return;
        }

        let paths: HashSet<PathBuf> = assign.paths.iter().cloned().collect();
        self.groups = apply_game_overrides(self.groups.clone(), &self.library.game_overrides);
        apply_category_order(&mut self.groups, &self.library.category_order);
        for clip in &mut self.imported {
            if paths.contains(&clip.path) {
                clip.group = target.clone();
            }
        }
        if let Some(selected) = &mut self.selected {
            if paths.contains(&selected.path) {
                selected.group = target.clone();
            }
        }
        if let Filter::Group(active) = &self.filter {
            if active.eq_ignore_ascii_case(&target) {
                self.filter = Filter::Group(target.clone());
            }
        }
        self.sort_dirty = true;
        self.game_icons
            .set_custom(&self.ctx, &target, icon.as_deref());
        if icon.is_none() {
            self.game_icons.request_steam([target.as_str()]);
        }
        self.notice = Some(format!("{} → {target}", t(lang, "assigned")));
    }

    pub(super) fn rename_delete_modals(&mut self, ctx: &egui::Context, lang: Lang) {
        if let Some((_, buffer)) = self.rename.as_mut() {
            let palette = Palette::for_context(ctx, ctx.style().visuals.dark_mode);
            let mut confirm = false;
            let mut cancel = false;
            let modal = egui::Modal::new(egui::Id::new("rename"))
                .frame(widgets::modal_frame(palette))
                .show(ctx, |ui| {
                    ui.set_width(380.0);
                    ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
                    widgets::modal_header(ui, Icon::Pencil, t(lang, "rename"), None);
                    widgets::modal_body(ui, |ui| {
                        widgets::modal_section(ui, t(lang, "new_name"));
                        ui.add_space(4.0);
                        let entry = widgets::modal_text_field(ui, buffer, "");
                        confirm = entry.lost_focus()
                            && ui.input(|input| input.key_pressed(egui::Key::Enter));
                    });
                    let clicked = widgets::modal_actions(
                        ui,
                        &[
                            widgets::ModalAction::new(
                                Icon::Check,
                                t(lang, "save"),
                                BtnKind::Primary,
                            ),
                            widgets::ModalAction::new(
                                Icon::Close,
                                t(lang, "cancel"),
                                BtnKind::Secondary,
                            ),
                        ],
                    );
                    confirm |= clicked == Some(0);
                    cancel = clicked == Some(1);
                });
            if confirm {
                if let Some((path, name)) = self.rename.clone() {
                    match self.perform_rename(&path, &name, lang) {
                        Ok(()) => self.rename = None,
                        Err(key) => self.notice = Some(t(lang, key).to_owned()),
                    }
                }
            } else if cancel || modal.should_close() {
                self.rename = None;
            }
        }

        if let Some(paths) = self.delete.clone() {
            let palette = Palette::for_context(ctx, ctx.style().visuals.dark_mode);
            let mut confirm = false;
            let mut cancel = false;
            let modal = egui::Modal::new(egui::Id::new("delete"))
                .frame(widgets::modal_frame(palette))
                .show(ctx, |ui| {
                    ui.set_width(392.0);
                    ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
                    let title = if paths.len() > 1 {
                        t(lang, "confirm_delete_many")
                    } else {
                        t(lang, "confirm_delete")
                    };
                    widgets::modal_header(ui, Icon::Trash, title, None);
                    widgets::modal_body(ui, |ui| {
                        // The files themselves get their own card, so it is
                        // obvious what the dialog is about even when several
                        // clips are selected.
                        let clips: Vec<Clip> = self
                            .all_clips()
                            .filter(|clip| paths.iter().any(|path| clip.path == Path::new(path)))
                            .cloned()
                            .collect();
                        egui::Frame::new()
                            .fill(theme::modal::field(palette))
                            .corner_radius(egui::CornerRadius::same(theme::modal::RADIUS))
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
                                    ui.add(
                                        egui::Label::new(RichText::new(name).strong()).truncate(),
                                    );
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
                                            clip_count(lang, paths.len())
                                        } else {
                                            clips
                                                .first()
                                                .and_then(recording_date)
                                                .unwrap_or_default()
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
                    });
                    let clicked = widgets::modal_actions(
                        ui,
                        &[
                            widgets::ModalAction::new(Icon::Trash, t(lang, "yes"), BtnKind::Danger),
                            widgets::ModalAction::new(
                                Icon::Check,
                                t(lang, "keep_clip"),
                                BtnKind::Secondary,
                            ),
                        ],
                    );
                    confirm = clicked == Some(0);
                    cancel = clicked == Some(1);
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
            } else if cancel || modal.should_close() {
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
        let frame = widgets::modal_frame(palette);
        let modal = egui::Modal::new(egui::Id::new("clip_storage_limit_alert"))
            .frame(frame)
            .show(ctx, |ui| {
                let width = (ctx.content_rect().width() - 24.0).clamp(340.0, 680.0);
                ui.set_width(width);
                ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
                widgets::modal_header(ui, Icon::Warning, t(lang, "storage_limit_title"), None);
                widgets::modal_body(ui, |ui| {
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
                    let (bar, _) = ui
                        .allocate_exact_size(Vec2::new(ui.available_width(), 10.0), Sense::hover());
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
                                                        let date = recording_date(clip)
                                                            .unwrap_or_else(|| {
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
                });
                let clicked = widgets::modal_actions(
                    ui,
                    &[
                        widgets::ModalAction::new(
                            Icon::Close,
                            t(lang, "storage_limit_ignore"),
                            BtnKind::Secondary,
                        ),
                        widgets::ModalAction::new(
                            Icon::Trash,
                            t(lang, "storage_limit_delete_selected"),
                            BtnKind::Danger,
                        )
                        .enabled(!selected.is_empty()),
                    ],
                );
                ignore_clicked = clicked == Some(0);
                delete_clicked = clicked == Some(1);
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SuggestionKind {
    Existing,
    Known,
    New,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct GameSuggestion {
    name: String,
    count: Option<usize>,
    kind: SuggestionKind,
}

/// Builds the autocomplete rows for the game name field.
///
/// Gallery categories always come first (prefix matches first, then by clip
/// count). Known icon names fill in the rest only once the user types, and a
/// final "use this name" row appears when the text matches nothing exactly.
/// Matching is case-insensitive and keeps the original spelling of every name.
fn game_suggestions(
    query: &str,
    existing: &[(String, usize)],
    known: &[String],
) -> Vec<GameSuggestion> {
    let trimmed = query.trim();
    let needle = trimmed.to_lowercase();
    let matches = |name: &str| needle.is_empty() || name.to_lowercase().contains(&needle);
    let rank = |name: &str| {
        if !needle.is_empty() && name.to_lowercase().starts_with(&needle) {
            0
        } else {
            1
        }
    };

    let mut rows = Vec::new();
    let mut seen = std::collections::HashSet::new();

    let mut gallery: Vec<(String, usize)> = existing
        .iter()
        .filter(|(name, _)| matches(name))
        .cloned()
        .collect();
    gallery
        .sort_by_key(|(name, count)| (rank(name), std::cmp::Reverse(*count), name.to_lowercase()));
    for (name, count) in gallery {
        if seen.insert(name.to_lowercase()) {
            rows.push(GameSuggestion {
                name,
                count: Some(count),
                kind: SuggestionKind::Existing,
            });
        }
    }

    if !needle.is_empty() {
        let mut games: Vec<String> = known.iter().filter(|name| matches(name)).cloned().collect();
        games.sort_by_key(|name| (rank(name), name.to_lowercase()));
        for name in games {
            if seen.insert(name.to_lowercase()) {
                rows.push(GameSuggestion {
                    name,
                    count: None,
                    kind: SuggestionKind::Known,
                });
            }
        }

        if !seen.contains(&needle) {
            rows.push(GameSuggestion {
                name: trimmed.to_owned(),
                count: None,
                kind: SuggestionKind::New,
            });
        }
    }

    rows
}

/// One flat row of the game autocomplete list: icon, name and clip count.
fn game_suggestion_row(
    ui: &mut egui::Ui,
    game_icons: &GameIcons,
    row: &GameSuggestion,
    highlighted: bool,
    lang: Lang,
) -> egui::Response {
    let palette = Palette::get(ui);
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 30.0), egui::Sense::click());
    if highlighted || response.hovered() {
        ui.painter()
            .rect_filled(rect, CornerRadius::ZERO, widgets::menu_hover(palette));
    }

    let icon_rect = Rect::from_center_size(
        egui::pos2(rect.left() + 16.0, rect.center().y),
        Vec2::splat(16.0),
    );
    if row.kind == SuggestionKind::New {
        icons::paint(ui.painter(), Icon::Plus, icon_rect, palette.accent, 1.5);
    } else {
        game_icons.paint(ui.painter(), &row.name, icon_rect);
    }

    let count_room = if row.count.is_some() { 72.0 } else { 10.0 };
    let label_rect = Rect::from_min_max(
        egui::pos2(rect.left() + 32.0, rect.top()),
        egui::pos2(rect.right() - count_room, rect.bottom()),
    );
    let label = match row.kind {
        SuggestionKind::New => format!("{} \"{}\"", t(lang, "use_game_name"), row.name),
        _ => row.name.clone(),
    };
    let color = if row.kind == SuggestionKind::New {
        palette.accent
    } else {
        palette.text
    };
    ui.painter().with_clip_rect(label_rect).text(
        egui::pos2(label_rect.left(), rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(12.5),
        color,
    );

    if let Some(count) = row.count {
        ui.painter().text(
            egui::pos2(rect.right() - 10.0, rect.center().y),
            Align2::RIGHT_CENTER,
            clip_count(lang, count),
            FontId::proportional(10.5),
            palette.muted,
        );
    }

    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gallery() -> Vec<(String, usize)> {
        vec![
            ("Minecraft".to_owned(), 2),
            ("chrome".to_owned(), 3),
            ("Desktop".to_owned(), 8),
        ]
    }

    #[test]
    fn suggestions_match_case_insensitively_and_rank_prefixes() {
        let known = vec!["Chromium".to_owned(), "Chrome".to_owned()];
        let rows = game_suggestions("CHR", &gallery(), &known);
        assert_eq!(rows[0].name, "chrome");
        assert!(rows.iter().any(|row| row.name == "Chromium"));
        assert_eq!(
            rows.iter()
                .filter(|row| row.name.eq_ignore_ascii_case("chrome"))
                .count(),
            1
        );
        assert_eq!(rows.last().map(|row| row.kind), Some(SuggestionKind::New));
    }

    #[test]
    fn an_exact_existing_name_hides_the_new_name_row() {
        let rows = game_suggestions("chrome", &gallery(), &[]);
        assert_eq!(rows[0].name, "chrome");
        assert!(!rows.iter().any(|row| row.kind == SuggestionKind::New));
    }

    #[test]
    fn empty_query_lists_gallery_categories_by_clip_count() {
        let rows = game_suggestions("", &gallery(), &["Valorant".to_owned()]);
        assert_eq!(rows[0].name, "Desktop");
        assert_eq!(rows[1].name, "chrome");
        assert_eq!(rows[2].name, "Minecraft");
        assert!(!rows.iter().any(|row| row.kind == SuggestionKind::Known));
    }

    #[test]
    fn known_games_are_not_duplicated_and_a_new_name_keeps_its_case() {
        let known = vec!["Minecraft".to_owned(), "Minesweeper".to_owned()];
        let rows = game_suggestions("mine", &gallery(), &known);
        assert_eq!(rows.iter().filter(|row| row.name == "Minecraft").count(), 1);
        assert!(rows.iter().any(|row| row.name == "Minesweeper"));
        let new_rows = game_suggestions("My New Game", &gallery(), &known);
        assert_eq!(
            new_rows.last().map(|row| row.name.as_str()),
            Some("My New Game")
        );
    }
}
