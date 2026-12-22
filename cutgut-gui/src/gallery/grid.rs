//! The gallery grid itself: toolbar/filter bars, sorting and layout
//! menus, section grouping for display, and the clip cards.
//!
//! Extracted from `gallery/mod.rs` as a second `impl Gallery` block; the
//! state and the scanning/preview lifecycle stay in the parent module.
//! Fields are not widened: as a child module this one sees the parent's
//! private items, and the two methods the parent also calls
//! (`sections`, `open_clip`) are `pub(super)` rather than `pub`.

use super::*;

impl Gallery {
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        lang: Lang,
        pause_overlay: bool,
        scroll_locked: bool,
    ) {
        self.poll_scan();
        self.game_icons.poll(ctx);
        self.poll_thumbnails(ctx);
        self.poll_clip_infos(ctx);
        self.poll_probe(lang);
        self.poll_player(ctx);
        self.poll_audio_merge(lang);
        self.poll_discord_export(lang);
        let palette = Palette::get(ui);
        let total = self.all_clips().count();
        let favorites = self
            .all_clips()
            .filter(|clip| self.library.favorites.contains(&clip.path))
            .count();
        // Id of the search field, so grid keyboard navigation can stay out of
        // the way while the user is typing a query.
        let mut search_id: Option<egui::Id> = None;

        ui.add_space(4.0);
        egui::Frame::NONE
            .inner_margin(egui::Margin::symmetric(4, 0))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let in_recordings = self.filter != Filter::Output && !self.dirs.is_empty();
                    let folder = if self.show_output && !in_recordings {
                        Some(self.output_dir.to_string_lossy().into_owned())
                    } else {
                        self.dirs.first().cloned()
                    };
                    // The search field grows with the query; the folder path gives
                    // up the space it needs instead of being pushed out.
                    let search_width =
                        widgets::search_width(ui, &self.search, 224.0, 224.0 + 280.0);
                    let path_width = (ui.available_width()
                        - 395.0
                        - (search_width - 224.0)
                        - ui.spacing().item_spacing.x)
                        .clamp(60.0, 580.0);
                    ui.allocate_ui_with_layout(
                        egui::vec2(path_width, widgets::TOOLBAR_HEIGHT),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            // Secondary folders are folded into a "+N" badge so the
                            // primary path keeps the whole row.
                            let path = folder.as_deref().unwrap_or(t(lang, "no_gallery_folders"));
                            let extra = self.dirs.len().saturating_sub(1);
                            let shown = if in_recordings && extra > 0 {
                                format!("{path}  +{extra}")
                            } else {
                                path.to_owned()
                            };
                            let label = ui.add(
                                egui::Label::new(
                                    RichText::new(shown).size(11.0).color(palette.muted),
                                )
                                .truncate(),
                            );
                            if folder.is_some() {
                                label.on_hover_text(if in_recordings {
                                    self.dirs.join("\n")
                                } else {
                                    path.to_owned()
                                });
                            }
                        },
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if widgets::icon_square(
                            ui,
                            Icon::Refresh,
                            t(lang, "refresh"),
                            widgets::TOOLBAR_HEIGHT,
                        )
                        .clicked()
                        {
                            self.reload();
                        }
                        let open = ui.add_enabled_ui(folder.is_some(), |ui| {
                            widgets::icon_square(
                                ui,
                                Icon::Folder,
                                t(lang, "open_folder"),
                                widgets::TOOLBAR_HEIGHT,
                            )
                            .clicked()
                        });
                        if let Some(path) = folder.filter(|_| open.inner) {
                            open_folder(&path);
                        }
                        widgets::icon_toggle(
                            ui,
                            &mut self.filters_open,
                            Icon::Filter,
                            t(lang, "filters"),
                            widgets::TOOLBAR_HEIGHT,
                        );
                        self.sort_menu(ui, lang);
                        self.layout_menu(ui, lang);
                        let search_response = widgets::search(
                            ui,
                            &mut self.search,
                            t(lang, "search"),
                            search_width,
                            search_width,
                        );
                        search_id = Some(search_response.id);
                        self.reset_scroll |= search_response.changed();
                    });
                });

                ui.add_space(4.0);
                let filter_id = ui.make_persistent_id("gallery_filters");
                let mut filters = egui::collapsing_header::CollapsingState::load_with_default_open(
                    ctx, filter_id, true,
                );
                filters.set_open(self.filters_open);
                filters.show_body_unindented(ui, |ui| self.filter_bar(ui, lang, total, favorites));
                if self.marked_count() > 0 {
                    ui.add_space(3.0);
                    self.marked_bar(ui, lang);
                }
            });

        if !self.scanned && total == 0 {
            ui.spinner();
            return;
        }

        let old_scroll_style = ui.spacing().scroll;
        ui.spacing_mut().scroll = egui::style::ScrollStyle {
            bar_width: 5.0,
            bar_inner_margin: 4.0,
            handle_min_length: 28.0,
            foreground_color: true,
            ..egui::style::ScrollStyle::solid()
        };
        let grid_rect = ui.available_rect_before_wrap();
        // The middle button has three jobs, told apart by how it is used:
        // - a single quick click (press + release, barely moved) latches
        //   the browser-style autoscroll on at the click point — the
        //   farther the pointer then strays, the faster the grid scrolls;
        // - holding and dragging pans the grid 1:1, exactly like before
        //   autoscroll existed, and letting go after a hold starts nothing;
        // - any button press while autoscroll runs stops it in place.
        // Everything reads raw pointer events, so it all works over
        // thumbnails too, not just on empty space.
        let middle = ctx.input(|input| {
            (
                input.pointer.button_pressed(egui::PointerButton::Middle),
                input.pointer.button_released(egui::PointerButton::Middle),
                input.pointer.middle_down(),
                input.pointer.primary_pressed()
                    || input.pointer.secondary_pressed()
                    || input.pointer.button_pressed(egui::PointerButton::Extra1)
                    || input.pointer.button_pressed(egui::PointerButton::Extra2),
                input.pointer.interact_pos(),
                input.time,
                input.raw_scroll_delta.y,
                input.key_pressed(egui::Key::Escape),
            )
        });
        const CLICK_MAX_MOVE: f32 = 6.0;
        const CLICK_MAX_TIME: f64 = 0.35;
        if self.has_modal() || scroll_locked || self.reset_scroll {
            self.autoscroll = None;
            self.pan = None;
            self.pan_glide = None;
            self.middle_press = None;
        } else {
            if middle.3 {
                self.autoscroll = None;
                self.pan_glide = None;
            }
            if middle.0 {
                if let Some(pos) = middle.4.filter(|pos| grid_rect.contains(*pos)) {
                    let was_on = self.autoscroll.is_some();
                    self.autoscroll = None;
                    self.middle_press = Some((pos, middle.5, self.grid_offset, was_on));
                    self.pan = Some((pos.y, self.grid_offset));
                    self.pan_glide = None;
                } else {
                    self.middle_press = None;
                }
            }
            if middle.1 {
                let released_inside = middle.4.is_some_and(|pos| grid_rect.contains(pos));
                if let Some((press_pos, pressed_at, _, was_on)) = self.middle_press.take() {
                    let click = released_inside
                        && !was_on
                        && middle.5 - pressed_at <= CLICK_MAX_TIME
                        && middle
                            .4
                            .is_some_and(|pos| (pos - press_pos).length() <= CLICK_MAX_MOVE);
                    if click {
                        self.autoscroll = Some((press_pos, self.grid_offset));
                    }
                }
                // A flick release keeps gliding — over thumbnails too,
                // where egui's own drag scrolling never engages.
                if self.pan.is_some() && self.autoscroll.is_none() {
                    let vel = ctx.input(|input| input.pointer.velocity().y);
                    if vel.abs() > 20.0 {
                        self.pan_glide = Some(vel);
                    }
                }
                self.pan = None;
            } else if !middle.2 {
                self.pan = None;
                self.middle_press = None;
            }
        }
        if middle.6 != 0.0 || middle.7 {
            self.autoscroll = None;
            self.pan_glide = None;
        }
        if self.pan.is_some() {
            ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
        } else if self.autoscroll.is_some() {
            ctx.set_cursor_icon(egui::CursorIcon::ResizeVertical);
        }
        // Drag scrolling stays off (`drag: false`): egui's native
        // drag-to-scroll only engages on the empty background (cards win
        // the drag over thumbnails), which made panning feel different
        // there; our own pan + glide below behaves the same everywhere.
        let mut scroll = egui::ScrollArea::vertical()
            .id_salt("gallery_grid_scroll")
            .scroll_source(if scroll_locked {
                egui::scroll_area::ScrollSource::NONE
            } else {
                egui::scroll_area::ScrollSource {
                    drag: false,
                    ..egui::scroll_area::ScrollSource::ALL
                }
            })
            .auto_shrink([false, false]);
        if self.reset_scroll {
            scroll = scroll.vertical_scroll_offset(0.0);
        }
        if let (Some((start_y, start_offset)), Some(pos)) = (self.pan, middle.4) {
            // Holding the middle button drags the grid along, 1:1.
            scroll = scroll.vertical_scroll_offset((start_offset - (pos.y - start_y)).max(0.0));
            ctx.request_repaint();
        } else if let (Some((anchor, offset)), Some(pos)) = (self.autoscroll, middle.4) {
            // Speed grows with the distance from the anchor, like in
            // browsers; right at the anchor the grid rests.
            let dy = pos.y - anchor.y;
            let dead_zone = 8.0;
            let velocity = if dy.abs() <= dead_zone {
                0.0
            } else {
                ((dy.abs() - dead_zone) * 11.0 * dy.signum()).clamp(-6000.0, 6000.0)
            };
            let dt = ctx.input(|input| input.stable_dt).clamp(0.0, 0.05);
            let offset = (offset + velocity * dt).max(0.0);
            self.autoscroll = Some((anchor, offset));
            scroll = scroll.vertical_scroll_offset(offset);
            ctx.request_repaint();
            // Anchor indicator: a ring with direction triangles, browser-style.
            let painter = ctx.layer_painter(egui::LayerId::new(
                egui::Order::Foreground,
                egui::Id::new("autoscroll_anchor"),
            ));
            let accent = Palette::get(ui).accent;
            painter.circle_stroke(anchor, 13.0, Stroke::new(1.5_f32, Color32::WHITE));
            painter.circle_filled(anchor, 2.0, Color32::WHITE);
            let triangle = |tip: Pos2, base_l: Pos2, base_r: Pos2, active: bool| {
                let color = if active {
                    accent
                } else {
                    Color32::from_white_alpha(120)
                };
                painter.add(egui::Shape::convex_polygon(
                    vec![tip, base_l, base_r],
                    color,
                    Stroke::NONE,
                ));
            };
            triangle(
                Pos2::new(anchor.x, anchor.y - 9.0),
                Pos2::new(anchor.x - 5.0, anchor.y - 3.0),
                Pos2::new(anchor.x + 5.0, anchor.y - 3.0),
                velocity < -40.0,
            );
            triangle(
                Pos2::new(anchor.x, anchor.y + 9.0),
                Pos2::new(anchor.x - 5.0, anchor.y + 3.0),
                Pos2::new(anchor.x + 5.0, anchor.y + 3.0),
                velocity > 40.0,
            );
        } else if let Some(mut vel) = self.pan_glide {
            // Glide after a pan flick, decaying with friction like egui's
            // kinetic scrolling — but the same over thumbnails and empty
            // space alike.
            let dt = ctx.input(|input| input.stable_dt).clamp(0.0, 0.05);
            let friction = 1000.0 * dt;
            if vel.abs() < 20.0 || friction > vel.abs() {
                self.pan_glide = None;
            } else {
                vel -= friction * vel.signum();
                self.pan_glide = Some(vel);
                scroll = scroll.vertical_scroll_offset((self.grid_offset - vel * dt).max(0.0));
                ctx.request_repaint();
            }
        }
        // One-shot jump to the highlighted card, once its position was located
        // during a previous frame's layout (the scan may still be running).
        let highlight_applied = self.highlight_scroll && self.highlight_y.is_some();
        if highlight_applied {
            scroll = scroll.vertical_scroll_offset((self.highlight_y.unwrap() - 12.0).max(0.0));
        }

        let mut opened = None;
        let mut open_from: Option<(PathBuf, Rect)> = None;
        let mut grid_columns = 1_usize;
        let mut clicked_path: Option<PathBuf> = None;
        let mut card_rects: HashMap<PathBuf, Rect> = HashMap::new();
        let mut drag_out = None;
        let mut mark_toggle: Option<Clip> = None;
        let mut mark_range: Option<Clip> = None;
        let mut menu_command: Option<(ClipCommand, Clip)> = None;
        let mut found_highlight_y = None;
        let mut dismiss_highlight = false;
        let mut visible_without_thumbnail = Vec::new();
        let mut visible_without_duration = Vec::new();
        // Keys of the thumbnails painted this frame; they must survive eviction.
        let mut visible_textures: Vec<String> = Vec::new();
        let can_wheel = !scroll_locked
            && !self.has_modal()
            && !egui::Popup::is_any_open(ctx)
            && ctx.input(|input| {
                !input.modifiers.ctrl
                    && input
                        .pointer
                        .hover_pos()
                        .is_some_and(|p| grid_rect.contains(p))
            });
        if can_wheel && !self.reset_scroll {
            ctx.input_mut(|input| {
                let delta = input.smooth_scroll_delta.y;
                if delta != 0.0 && delta.signum() != self.scroll_pending.signum() {
                    self.scroll_pending = 0.0;
                }
                self.scroll_pending += delta;
                let applied = self.scroll_pending * (1.0 - (-input.stable_dt * 18.0).exp());
                self.scroll_pending -= applied;
                input.smooth_scroll_delta.y = applied;
            });
            if self.scroll_pending.abs() > 0.25 {
                ctx.request_repaint();
            } else {
                self.scroll_pending = 0.0;
            }
        } else {
            self.scroll_pending = 0.0;
        }
        let wheel = ctx.input(|input| {
            if input
                .pointer
                .hover_pos()
                .is_some_and(|p| grid_rect.contains(p))
                && !input.modifiers.ctrl
            {
                input.raw_scroll_delta.y
            } else {
                0.0
            }
        });
        self.sort_gallery();
        let sections = self.sections(lang);
        // Flattened owned clones + section ranges for keyboard navigation.
        // Built before `sections` moves into the scroll closure so the
        // handler can take `&mut self` afterwards.
        let mut flat_clips: Vec<Clip> = Vec::new();
        let mut section_bounds: Vec<(usize, usize)> = Vec::new();
        for section in &sections {
            let start = flat_clips.len();
            flat_clips.extend(section.clips.iter().map(|clip| (*clip).clone()));
            section_bounds.push((start, flat_clips.len()));
        }
        let focused_before = self.focused_clip.clone();
        if self.sort_by == SortBy::Duration && self.duration_pending.len() < 24 {
            let available = 24 - self.duration_pending.len();
            visible_without_duration.extend(
                sections
                    .iter()
                    .flat_map(|section| &section.clips)
                    .copied()
                    .filter(|clip| {
                        !media::is_gallery_image(&clip.path)
                            && !self
                                .duration_versions
                                .contains_key(clip.path.to_string_lossy().as_ref())
                            && !self.duration_pending.contains(&(
                                clip.path.clone(),
                                clip.mtime,
                                clip.size,
                            ))
                    })
                    .take(available)
                    .cloned(),
            );
        }
        let no_matches = sections.is_empty() && total > 0;
        let scroll_output = if sections.is_empty() {
            scroll.show(ui, |ui| {
                ui.add_space(5.0);
                ui.vertical_centered(|ui| {
                    let heading = if self.filter == Filter::Favorites && favorites == 0 {
                        "no_favorites"
                    } else if total == 0 {
                        "empty"
                    } else {
                        "no_results"
                    };
                    ui.label(
                        RichText::new(t(lang, heading))
                            .size(18.0)
                            .color(palette.text),
                    );
                    if total == 0 || self.filter == Filter::Imported {
                        ui.add_space(5.0);
                        if widgets::upload_zone(
                            ui,
                            t(lang, "import_clips"),
                            t(lang, "import_hint"),
                            436.0,
                            170.0,
                        )
                        .clicked()
                        {
                            self.import_dialog(lang);
                        }
                    }
                    if no_matches {
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new(t(lang, "no_results"))
                                .size(13.0)
                                .color(palette.muted),
                        );
                        ui.add_space(4.0);
                        let clear = widgets::icon_button(
                            ui,
                            Icon::Refresh,
                            t(lang, "clear_filters"),
                            BtnKind::Secondary,
                            180.0,
                        )
                        .clicked();
                        if clear {
                            self.search.clear();
                            self.tag_filter.clear();
                            self.filter = Filter::All;
                            self.reset_scroll = true;
                        }
                    }
                });
            })
        } else {
            scroll.show_viewport(ui, |ui, viewport| {
                const HEADING: f32 = 28.0;
                const HEADING_GAP: f32 = 4.0;
                let gap = 5.0;
                let available = ui.available_width();
                let target = self.card_size.target_width();
                let columns = (((available + gap) / (target + gap)).floor() as usize).clamp(1, 8);
                grid_columns = columns;
                let card_width =
                    ((available - gap * (columns - 1) as f32) / columns as f32).floor();
                let card_height = card_width * 9.0 / 16.0 + 21.0;
                let row_height = card_height + gap;
                let origin = ui.max_rect().min;
                let mut top = 0.0;
                for section in sections {
                    let rows = section.clips.len().div_ceil(columns);
                    // "No grouping" has no heading, so it starts right at the top.
                    let heading = if section.name.is_empty() {
                        0.0
                    } else {
                        HEADING
                    };
                    let heading_top = top + if heading > 0.0 { 7.0 } else { 2.0 };
                    let body = heading_top + heading + HEADING_GAP;
                    let end = body + rows as f32 * row_height;
                    if let Some(highlight) = &self.highlight {
                        if let Some(index) = section
                            .clips
                            .iter()
                            .position(|clip| &clip.path == highlight)
                        {
                            let row = index / columns;
                            found_highlight_y = Some(body + row as f32 * row_height);
                        }
                    }
                    if viewport.min.y <= end && top <= viewport.max.y {
                        if heading > 0.0 && heading_top + heading >= viewport.min.y {
                            let header = Rect::from_min_size(
                                origin + egui::vec2(0.0, heading_top),
                                egui::vec2(available, HEADING),
                            );
                            section_heading(ui, &section, header, &self.game_icons);
                        }

                        let first =
                            ((viewport.min.y - body) / row_height).floor().max(0.0) as usize;
                        let last = (((viewport.max.y - body) / row_height).ceil().max(0.0)
                            as usize)
                            .min(rows);
                        for row in first..last {
                            let y = body + row as f32 * row_height;
                            let rect = Rect::from_min_size(
                                origin + egui::vec2(0.0, y),
                                egui::vec2(available, card_height),
                            );
                            let mut row_ui = ui.new_child(
                                egui::UiBuilder::new()
                                    .id_salt((section.name.as_ref(), section.imported, row))
                                    .max_rect(rect)
                                    .layout(Layout::left_to_right(Align::Min)),
                            );
                            row_ui.spacing_mut().item_spacing.x = gap;
                            let start = row * columns;
                            for &clip in
                                &section.clips[start..(start + columns).min(section.clips.len())]
                            {
                                if !media::is_gallery_audio(&clip.path)
                                    && !self
                                        .thumb_versions
                                        .contains_key(clip.path.to_string_lossy().as_ref())
                                {
                                    visible_without_thumbnail.push(clip.clone());
                                }
                                if !media::is_gallery_image(&clip.path)
                                    && !self
                                        .duration_versions
                                        .contains_key(clip.path.to_string_lossy().as_ref())
                                {
                                    visible_without_duration.push(clip.clone());
                                }
                                visible_textures.push(clip.path.to_string_lossy().into_owned());
                                let mut card_rect = Rect::ZERO;
                                let (action, dismiss) = row_ui
                                    .push_id(&clip.path, |ui| {
                                        card_rect = Rect::from_min_size(
                                            ui.cursor().min,
                                            Vec2::new(card_width, card_height),
                                        );
                                        card_rects.insert(clip.path.clone(), card_rect);
                                        self.card(ui, clip, card_width, card_height, lang)
                                    })
                                    .inner;
                                dismiss_highlight |= dismiss;
                                if !matches!(action, CardAction::None) {
                                    clicked_path = Some(clip.path.clone());
                                }
                                match action {
                                    CardAction::Open => {
                                        opened = Some(clip.clone());
                                        open_from = Some((clip.path.clone(), card_rect));
                                    }
                                    CardAction::DragOut => drag_out = Some(clip.path.clone()),
                                    CardAction::Mark => mark_toggle = Some(clip.clone()),
                                    CardAction::MarkRange => mark_range = Some(clip.clone()),
                                    CardAction::Menu(command) => {
                                        menu_command = Some((command, clip.clone()));
                                    }
                                    CardAction::None => {}
                                }
                                if focused_before.as_ref() == Some(&clip.path) {
                                    row_ui.painter().rect_stroke(
                                        card_rect.expand(1.5),
                                        egui::CornerRadius::same(6),
                                        Stroke::new(2.0_f32, palette.accent),
                                        egui::StrokeKind::Inside,
                                    );
                                }
                            }
                        }
                    }
                    top = end;
                }
                ui.set_min_height(top);
            })
        };
        ui.spacing_mut().scroll = old_scroll_style;
        for clip in visible_without_thumbnail {
            if self
                .thumb_pending
                .insert((clip.path.clone(), clip.mtime, clip.size))
            {
                let _ = self.thumb_pool.sender.send(clip);
            }
        }
        for clip in visible_without_duration {
            if self
                .duration_pending
                .insert((clip.path.clone(), clip.mtime, clip.size))
            {
                let _ = self.duration_pool.sender.send(clip);
            }
        }
        for key in &visible_textures {
            self.touch_texture(key);
        }
        self.trim_textures(&visible_textures);
        if let Some(path) = clicked_path {
            self.focused_clip = Some(path);
        }
        if opened.is_none() {
            opened =
                self.handle_grid_keys(ctx, &flat_clips, &section_bounds, grid_columns, search_id);
            if let Some(clip) = &opened {
                open_from = card_rects
                    .get(&clip.path)
                    .map(|rect| (clip.path.clone(), *rect));
            }
        }

        let offset = scroll_output.state.offset.y;
        self.grid_offset = offset;
        let height = scroll_output.inner_rect.height();
        let can_scroll = scroll_output.content_size.y > height + 1.0;
        if highlight_applied {
            // The jump consumed the pending scroll; the highlight itself stays.
            self.scroll_anchor = offset;
            self.highlight_scroll = false;
            self.highlight_y = None;
            self.reset_scroll = false;
        } else {
            if let Some(y) = found_highlight_y {
                if self.highlight_scroll {
                    self.highlight_y = Some(y);
                    ctx.request_repaint();
                }
            }
        }
        if highlight_applied {
            // Already handled above; skip the reset/filter-visibility logic.
        } else if self.reset_scroll {
            self.filters_open = true;
            self.scroll_anchor = 0.0;
            self.reset_scroll = false;
            ctx.request_repaint();
        } else if !scroll_locked && !self.has_modal() && can_scroll {
            if (height - self.scroll_height).abs() > 0.5 {
                // Expanding the viewport can clamp its offset near the last row.
                self.scroll_anchor = offset;
            }
            self.update_filter_visibility(ctx, offset, wheel);
        }
        self.scroll_height = height;
        if dismiss_highlight {
            self.highlight = None;
            self.highlight_y = None;
            self.highlight_scroll = false;
        }
        if let Some(clip) = mark_toggle {
            self.toggle_mark(&clip.path);
        }
        if let Some(clip) = mark_range {
            self.mark_range(&clip.path, lang);
        }
        if let Some(command) = menu_command {
            self.run_clip_command(command.0, &command.1, lang);
        }
        self.card_rects = card_rects;
        if let Some(clip) = opened {
            // Opening a clip is an explicit "just this one" gesture.
            self.marked.clear();
            let from = open_from
                .filter(|(path, _)| *path == clip.path)
                .map(|(_, rect)| {
                    Rect::from_min_max(rect.left_top() + egui::vec2(0.0, 21.0), rect.right_bottom())
                });
            if let Some(from) = from {
                let texture = self
                    .textures
                    .get(clip.path.to_string_lossy().as_ref())
                    .cloned();
                let now = self.ctx.input(|input| input.time);
                self.zoom = Some(ZoomAnim {
                    from,
                    to: from,
                    texture,
                    opened_at: now,
                    closing: None,
                    settled: false,
                });
            }
            self.open_clip(&clip);
        }
        if let Some(path) = drag_out {
            crate::drag_out::drag_file_out(&path);
        }
        if self.selected.is_some() {
            self.modal(ctx, lang, pause_overlay, scroll_locked);
        }
        self.rename_delete_modals(ctx, lang);
        self.assign_modal(ctx, lang);
        self.tag_edit_modal(ctx, lang);
        self.move_to_modal(ctx, lang);
    }

    fn update_filter_visibility(&mut self, ctx: &egui::Context, offset: f32, wheel: f32) {
        let delta = offset - self.scroll_anchor;
        let target = if wheel > 1.0 || delta < -8.0 || (delta < -0.5 && offset <= 1.0) {
            Some(true)
        } else if wheel < -1.0 || delta > 18.0 {
            Some(false)
        } else {
            None
        };
        if let Some(open) = target {
            self.scroll_anchor = offset;
            if self.filters_open != open {
                self.filters_open = open;
                ctx.request_repaint();
            }
        }
    }

    fn filter_bar(&mut self, ui: &mut egui::Ui, lang: Lang, total: usize, favorites: usize) {
        let palette = Palette::get(ui);
        let mut filter = None;
        let mut tag_toggle: Option<String> = None;
        // Chips wrap onto another line instead of hiding behind a scrollbar, so
        // every category stays one click away.
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(3.0, 3.0);
            let digits = total.to_string().len();
            let response = widgets::filter_tab(
                ui,
                t(lang, "all"),
                total,
                digits,
                self.filter == Filter::All,
                None,
            );
            if response.clicked() {
                filter = Some(Filter::All);
            }
            usage_menu(
                &response,
                t(lang, "all"),
                None,
                &self.game_icons,
                || (self.category_stats(&Filter::All), self.total_bytes()),
                lang,
            );

            // A heart marks favourites at a glance.
            let heart = |p: &egui::Painter, rect| {
                let accent = palette.accent;
                icons::heart(p, rect, accent, 1.0);
            };
            let response = widgets::filter_tab(
                ui,
                t(lang, "fav_chip"),
                favorites,
                digits,
                self.filter == Filter::Favorites,
                Some(&heart),
            );
            if response.clicked() {
                filter = Some(Filter::Favorites);
            }
            usage_menu(
                &response,
                t(lang, "favorites"),
                None,
                &self.game_icons,
                || (self.category_stats(&Filter::Favorites), self.total_bytes()),
                lang,
            );

            if self.show_output && (!self.output_paths.is_empty() || self.filter == Filter::Output)
            {
                let output = |p: &egui::Painter, rect| {
                    icons::paint(p, Icon::Folder, rect, palette.muted, 1.4)
                };
                let output_count = self.output_paths.len();
                let response = widgets::filter_tab(
                    ui,
                    t(lang, "cutgut_output"),
                    output_count,
                    output_count.to_string().len(),
                    self.filter == Filter::Output,
                    Some(&output),
                );
                if response.clicked() {
                    filter = Some(Filter::Output);
                }
                usage_menu(
                    &response,
                    t(lang, "cutgut_output"),
                    None,
                    &self.game_icons,
                    || (self.category_stats(&Filter::Output), self.total_bytes()),
                    lang,
                );
            }

            if !self.imported.is_empty() || self.filter == Filter::Imported {
                let upload = |p: &egui::Painter, rect| {
                    icons::paint(p, Icon::Upload, rect, palette.muted, 1.4)
                };
                let count = self.imported.len();
                let response = widgets::filter_tab(
                    ui,
                    t(lang, "imported"),
                    count,
                    count.to_string().len(),
                    self.filter == Filter::Imported,
                    Some(&upload),
                );
                if response.clicked() {
                    filter = Some(Filter::Imported);
                }
                usage_menu(
                    &response,
                    t(lang, "imported"),
                    None,
                    &self.game_icons,
                    || (self.category_stats(&Filter::Imported), self.total_bytes()),
                    lang,
                );
            }
            let group_count = self
                .groups
                .iter()
                .filter(|(name, _)| name != OUTPUT_GROUP)
                .count();
            if group_count > 0 {
                // The game chips are the bulk of this row; the pill folds
                // them away and the chevron points where they will go.
                let collapsed = self.groups_collapsed;
                let chevron = |p: &egui::Painter, rect: Rect| {
                    let tip = if collapsed { 2.0 } else { -2.0 };
                    let center = rect.center();
                    let stroke = egui::Stroke::new(1.5_f32, palette.muted);
                    p.line_segment(
                        [
                            center + egui::vec2(-4.0, -tip),
                            center + egui::vec2(0.0, tip),
                        ],
                        stroke,
                    );
                    p.line_segment(
                        [
                            center + egui::vec2(0.0, tip),
                            center + egui::vec2(4.0, -tip),
                        ],
                        stroke,
                    );
                };
                let response = widgets::filter_tab(
                    ui,
                    t(lang, "games"),
                    group_count,
                    group_count.to_string().len(),
                    false,
                    Some(&chevron),
                );
                if response.clicked() {
                    self.groups_collapsed = !collapsed;
                    self.groups_touched = true;
                    self.chip_drag = None;
                }
                response.on_hover_text(t(
                    lang,
                    if collapsed {
                        "show_games"
                    } else {
                        "hide_games"
                    },
                ));
            }

            let mut frame_rects: Vec<(String, Rect)> = Vec::new();
            let mut drag_stopped = false;
            if self.groups_collapsed {
                // Folded, the row still has to say which category is being
                // shown, so the active one stays as a chip of its own.
                if let Filter::Group(name) = &self.filter {
                    if let Some((_, clips)) = self.groups.iter().find(|(known, _)| known == name) {
                        let count = clips.len();
                        let icon = |p: &egui::Painter, rect| self.game_icons.paint(p, name, rect);
                        let response = widgets::filter_tab(
                            ui,
                            &truncate_middle(name, 24),
                            count,
                            count.to_string().len(),
                            true,
                            Some(&icon),
                        );
                        if response.clicked() {
                            filter = Some(self.chip_filter(name, true));
                        }
                        usage_menu(
                            &response,
                            name,
                            Some(name.as_str()),
                            &self.game_icons,
                            || {
                                (
                                    self.category_stats(&Filter::Group(name.clone())),
                                    self.total_bytes(),
                                )
                            },
                            lang,
                        );
                    }
                }
            }
            let groups: &[(String, Vec<Clip>)] = if self.groups_collapsed {
                &[]
            } else {
                &self.groups
            };
            for (name, clips) in groups {
                if name == OUTPUT_GROUP {
                    continue;
                }
                let selected = matches!(&self.filter, Filter::Group(group) if group == name);
                let icon = |p: &egui::Painter, rect| self.game_icons.paint(p, name, rect);
                let count = clips.len();
                let hidden = matches!(&self.chip_drag, Some((n, _, _)) if n == name);
                let response = widgets::filter_tab_drag(
                    ui,
                    &truncate_middle(name, 24),
                    count,
                    count.to_string().len(),
                    selected,
                    Some(&icon),
                    hidden,
                );
                frame_rects.push((name.clone(), response.rect));
                if response.clicked() {
                    filter = Some(self.chip_filter(name, selected));
                }
                if response.dragged() && self.chip_drag.is_none() {
                    if let Some(pos) = ui.ctx().input(|i| i.pointer.interact_pos()) {
                        self.chip_drag = Some((
                            name.clone(),
                            pos - response.rect.center(),
                            response.rect.size(),
                        ));
                    }
                }
                if response.drag_stopped() {
                    drag_stopped = true;
                }
                usage_menu(
                    &response,
                    name,
                    Some(name.as_str()),
                    &self.game_icons,
                    || {
                        (
                            self.category_stats(&Filter::Group(name.clone())),
                            self.total_bytes(),
                        )
                    },
                    lang,
                );
            }
            // While a chip is being dragged it follows the pointer as a
            // ghost and the row shuffles live around it; letting go
            // memorises the order in the library file.
            if let Some((name, grab, size)) = self.chip_drag.clone() {
                if let Some(pos) = ui.ctx().input(|i| i.pointer.interact_pos()) {
                    let center = pos - grab;
                    let insertion = chip_insertion_index(&self.chip_rects, center, &name);
                    move_group(&mut self.groups, &name, insertion);
                    ui.ctx().request_repaint();
                    ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                    let count = self
                        .groups
                        .iter()
                        .find(|(n, _)| n == &name)
                        .map(|(_, clips)| clips.len())
                        .unwrap_or(0);
                    let selected = matches!(&self.filter, Filter::Group(g) if g == &name);
                    let icon =
                        |p: &egui::Painter, rect: Rect| self.game_icons.paint(p, &name, rect);
                    widgets::paint_filter_tab(
                        ui,
                        Rect::from_center_size(center, size),
                        &truncate_middle(&name, 24),
                        count,
                        count.to_string().len(),
                        selected,
                        Some(&icon),
                    );
                }
                let released = drag_stopped || !ui.ctx().input(|i| i.pointer.primary_down());
                if released {
                    self.library.category_order = self
                        .groups
                        .iter()
                        .filter(|(n, _)| n != OUTPUT_GROUP)
                        .map(|(n, _)| n.clone())
                        .collect();
                    let _ = self.library.save();
                    self.chip_drag = None;
                }
            }
            self.chip_rects = frame_rects;
        });
        // Tags get their own row: one quiet heading with the number of tagged
        // clips, then the pills. They no longer read as extra game categories.
        let all_tags = self.library.all_tags();
        if !all_tags.is_empty() {
            let tagged = self
                .library
                .tags
                .values()
                .filter(|tags| !tags.is_empty())
                .count();
            ui.add_space(3.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(3.0, 3.0);
                let (mark, response) =
                    ui.allocate_exact_size(egui::vec2(15.0, 15.0), Sense::hover());
                icons::paint(ui.painter(), Icon::Tag, mark, palette.muted, 1.4);
                ui.label(
                    theme::mono(tagged.to_string())
                        .size(10.5)
                        .color(palette.muted),
                )
                .on_hover_text(format!("{tagged} · {}", t(lang, "tags")));
                response.on_hover_text(format!("{tagged} · {}", t(lang, "tags")));
                ui.add_space(2.0);
                for tag in all_tags {
                    let selected = self
                        .tag_filter
                        .iter()
                        .any(|active| active.eq_ignore_ascii_case(&tag));
                    if widgets::tag_pill(ui, &tag, selected).clicked() {
                        tag_toggle = Some(tag);
                    }
                }
            });
        }
        if let Some(tag) = tag_toggle {
            if let Some(existing) = self
                .tag_filter
                .iter()
                .find(|active| active.eq_ignore_ascii_case(&tag))
                .cloned()
            {
                self.tag_filter.remove(&existing);
            } else {
                self.tag_filter.insert(tag);
            }
            self.reset_scroll = true;
        }
        if let Some(filter) = filter {
            if self.filter != filter {
                // Remember where to go back to when a game chip is clicked twice.
                if !matches!(self.filter, Filter::Group(_)) {
                    self.filter_before_group = self.filter.clone();
                }
                self.filter = filter;
                self.reset_scroll = true;
            }
        }
    }

    /// Bar shown while clips are marked: how many, and what can be done with them.
    fn marked_bar(&mut self, ui: &mut egui::Ui, lang: Lang) {
        let palette = Palette::get(ui);
        let count = self.marked_count();
        let mut clear = false;
        let mut favorite = false;
        let mut copy = false;
        let mut reveal = false;
        let mut move_marked = false;
        let mut tag_marked = false;
        let mut delete: Option<Vec<String>> = None;
        egui::Frame::new()
            .fill(
                palette
                    .accent_tint
                    .gamma_multiply(if palette.dark { 0.5 } else { 0.75 }),
            )
            .corner_radius(6)
            .inner_margin(egui::Margin::symmetric(8, 3))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let (slot, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
                    icons::paint(ui.painter(), Icon::Check, slot, palette.accent, 1.8);
                    ui.label(
                        RichText::new(format!("{count} {}", t(lang, "marked_clips")))
                            .size(11.5)
                            .strong(),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if widgets::icon_square(ui, Icon::Close, t(lang, "clear_selection"), 28.0)
                            .clicked()
                        {
                            clear = true;
                        }
                        if widgets::icon_square(ui, Icon::Trash, t(lang, "delete"), 28.0).clicked()
                        {
                            delete = Some(
                                self.marked
                                    .iter()
                                    .map(|path| path.to_string_lossy().into_owned())
                                    .collect(),
                            );
                        }
                        if widgets::icon_square(ui, Icon::Folder, t(lang, "open_folder"), 28.0)
                            .clicked()
                        {
                            reveal = true;
                        }
                        if widgets::icon_square(ui, Icon::Folder, t(lang, "move_to"), 28.0)
                            .clicked()
                        {
                            move_marked = true;
                        }
                        if widgets::icon_square(ui, Icon::Star, t(lang, "edit_tags"), 28.0)
                            .clicked()
                        {
                            tag_marked = true;
                        }
                        if widgets::icon_square(ui, Icon::Copy, t(lang, "copy_path"), 28.0)
                            .clicked()
                        {
                            copy = true;
                        }
                        let all_favorite = self
                            .marked_clips()
                            .iter()
                            .all(|clip| self.library.favorites.contains(&clip.path));
                        let heart = if all_favorite {
                            Icon::Heart
                        } else {
                            Icon::HeartOutline
                        };
                        if widgets::icon_square(
                            ui,
                            heart,
                            t(
                                lang,
                                if all_favorite {
                                    "remove_favorite"
                                } else {
                                    "add_favorite"
                                },
                            ),
                            28.0,
                        )
                        .clicked()
                        {
                            favorite = true;
                        }
                    });
                });
            });
        if clear {
            self.clear_marks();
        }
        if move_marked {
            self.move_marked();
        }
        if tag_marked {
            self.tag_edit = Some((self.marked.clone(), String::new()));
        }
        if favorite {
            let clips = self.marked_clips();
            let all_favorite = clips
                .iter()
                .all(|clip| self.library.favorites.contains(&clip.path));
            let mut library = self.library.clone();
            for clip in &clips {
                if all_favorite {
                    library.favorites.remove(&clip.path);
                } else {
                    library.favorites.insert(clip.path.clone());
                }
            }
            if !self.store_library(library.clone(), lang) {
                self.library = library;
            }
        }
        if copy {
            let text = self
                .marked
                .iter()
                .map(|path| path.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("\n");
            ui.ctx().copy_text(text);
            self.notice = Some(t(lang, "path_copied").to_owned());
        }
        if reveal {
            let mut folders: Vec<String> = Vec::new();
            for clip in self.marked_clips().iter().take(3) {
                if let Some(parent) = clip.path.parent() {
                    let parent = parent.to_string_lossy().into_owned();
                    if !folders.contains(&parent) {
                        folders.push(parent);
                    }
                }
            }
            for folder in folders {
                open_folder(&folder);
            }
        }
        if let Some(paths) = delete {
            self.stop_playback();
            self.delete = Some(paths);
        }
    }

    /// One heading style across the gallery menus: quiet, tracked-out mono,
    /// with no hairline under it.
    fn menu_section(ui: &mut egui::Ui, label: &str) {
        let palette = Palette::get(ui);
        ui.add_space(2.0);
        ui.label(
            RichText::new(label.to_uppercase())
                .size(10.0)
                .extra_letter_spacing(0.3)
                .color(palette.muted),
        );
        ui.add_space(1.0);
    }

    fn sort_menu(&mut self, ui: &mut egui::Ui, lang: Lang) {
        let button = widgets::icon_square(
            ui,
            Icon::Sort,
            if lang == Lang::Pl {
                "Sortuj klipy"
            } else {
                "Sort clips"
            },
            widgets::TOOLBAR_HEIGHT,
        );
        let previous = (self.sort_by, self.descending);
        widgets::glass_menu(egui::Popup::menu(&button).width(220.0), |ui| {
            widgets::animate_menu(ui);
            ui.set_min_width(204.0);
            ui.set_max_width(214.0);
            Self::menu_section(ui, t(lang, "sort_by"));
            for sort in SortBy::ALL {
                let selected = self.sort_by == sort;
                if widgets::menu_row(ui, sort.icon(), sort.label(lang), selected).clicked()
                    && !selected
                {
                    self.sort_by = sort;
                    self.descending =
                        matches!(sort, SortBy::Date | SortBy::Size | SortBy::Duration);
                }
            }
            ui.add_space(4.0);
            Self::menu_section(ui, t(lang, "order_by"));
            let (ascending, descending) = if lang == Lang::Pl {
                ("Rosnąco", "Malejąco")
            } else {
                ("Ascending", "Descending")
            };
            for (value, icon, label) in [
                (false, Icon::Ascending, ascending),
                (true, Icon::Descending, descending),
            ] {
                let selected = self.descending == value;
                if widgets::menu_row(ui, Some(icon), label, selected).clicked() && !selected {
                    self.descending = value;
                }
            }
        });
        if previous != (self.sort_by, self.descending) {
            self.reset_scroll = true;
            self.sort_dirty = true;
        }
    }

    /// Grouping mode and thumbnail density, kept out of the sort menu so both
    /// stay short enough to scan in one glance.
    fn layout_menu(&mut self, ui: &mut egui::Ui, lang: Lang) {
        let button = widgets::icon_square(
            ui,
            Icon::Gallery,
            if lang == Lang::Pl {
                "Grupy i układ"
            } else {
                "Groups and layout"
            },
            widgets::TOOLBAR_HEIGHT,
        );
        let previous = (self.group_by, self.card_size);
        widgets::glass_menu(egui::Popup::menu(&button).width(220.0), |ui| {
            widgets::animate_menu(ui);
            ui.set_min_width(204.0);
            ui.set_max_width(214.0);
            Self::menu_section(ui, t(lang, "group_by"));
            for mode in GroupBy::ALL {
                let selected = self.group_by == mode;
                if widgets::menu_row(ui, Some(mode.icon()), mode.label(lang), selected).clicked()
                    && !selected
                {
                    self.group_by = mode;
                    self.reset_scroll = true;
                }
            }
            ui.add_space(4.0);
            Self::menu_section(ui, t(lang, "card_size"));
            for size in CardSize::ALL {
                let selected = self.card_size == size;
                if widgets::menu_row(ui, Some(size.icon()), size.label(lang), selected).clicked()
                    && !selected
                {
                    self.card_size = size;
                    self.reset_scroll = true;
                }
            }
        });
        if previous != (self.group_by, self.card_size) {
            self.sort_dirty = true;
        }
    }

    pub fn group_by(&self) -> GroupBy {
        self.group_by
    }

    pub fn card_size(&self) -> CardSize {
        self.card_size
    }

    /// Sort criterion and direction as plain numbers, for the settings file.
    pub fn sort_state(&self) -> (u8, bool) {
        (self.sort_by.index(), self.descending)
    }

    pub fn set_sort(&mut self, sort: u8, descending: bool) {
        let sort = SortBy::ALL.get(sort as usize).copied().unwrap_or_default();
        if self.sort_by != sort || self.descending != descending {
            self.sort_by = sort;
            self.descending = descending;
            self.sort_dirty = true;
            self.reset_scroll = true;
        }
    }

    pub fn set_layout(&mut self, group_by: GroupBy, card_size: CardSize) {
        if self.group_by != group_by || self.card_size != card_size {
            self.group_by = group_by;
            self.card_size = card_size;
            self.reset_scroll = true;
        }
    }

    fn sort_gallery(&mut self) {
        if !std::mem::take(&mut self.sort_dirty) {
            return;
        }
        let sort_by = self.sort_by;
        let descending = self.descending;
        for clips in self
            .groups
            .iter_mut()
            .map(|(_, clips)| clips)
            .chain([&mut self.imported])
        {
            sort_items(sort_by, descending, &self.durations, clips, |clip| clip);
        }
    }
    pub(super) fn sections(&self, lang: Lang) -> Vec<Section<'_>> {
        use std::borrow::Cow;
        let favorites_only = self.filter == Filter::Favorites;
        let output_only = self.filter == Filter::Output;
        let keep = |clip: &Clip, imported: bool| -> bool {
            let allowed = match &self.filter {
                Filter::All | Filter::Favorites | Filter::Output => true,
                Filter::Imported => imported,
                Filter::Group(active) => !imported && &clip.group == active,
            };
            allowed
                && clip_matches_filters(
                    clip,
                    &self.library,
                    &self.search,
                    &self.tag_filter,
                    favorites_only,
                )
                && (!output_only || self.output_paths.contains(&clip.path))
        };
        // Game order first, so the default grouping keeps the scanner's order.
        let mut entries: Vec<(bool, &Clip)> = Vec::new();
        for (_, clips) in &self.groups {
            entries.extend(
                clips
                    .iter()
                    .filter(|clip| keep(clip, false))
                    .map(|c| (false, c)),
            );
        }
        entries.extend(
            self.imported
                .iter()
                .filter(|clip| keep(clip, true))
                .map(|c| (true, c)),
        );
        if entries.is_empty() {
            return Vec::new();
        }
        // One order for the whole gallery, so sections (and the flat view)
        // always read newest first instead of group by group.
        sort_items(
            self.sort_by,
            self.descending,
            &self.durations,
            &mut entries,
            |(_, clip)| clip,
        );
        if self.group_by == GroupBy::None {
            return vec![Section {
                name: Cow::Borrowed(""),
                clips: entries.into_iter().map(|(_, clip)| clip).collect(),
                imported: false,
                icon: None,
            }];
        }

        // name, is-imported, heading icon, clips
        let mut buckets: Vec<Bucket<'_, '_>> = Vec::new();
        for (imported, clip) in entries {
            let is_image = media::is_gallery_image(&clip.path);
            let (name, is_imported, icon) = match self.group_by {
                GroupBy::None => (Cow::Borrowed(""), false, None),
                GroupBy::Game => {
                    if imported {
                        (Cow::Borrowed(t(lang, "imported")), true, None)
                    } else if clip.group == OUTPUT_GROUP {
                        (
                            Cow::Borrowed(t(lang, "cutgut_output")),
                            false,
                            Some(Icon::Film),
                        )
                    } else {
                        (Cow::Borrowed(clip.group.as_str()), false, None)
                    }
                }
                GroupBy::Folder => (
                    Cow::Owned(self.folder_label(clip, lang)),
                    imported,
                    Some(if imported { Icon::Upload } else { Icon::Folder }),
                ),
                GroupBy::FileType => (
                    Cow::Borrowed(if is_image {
                        t(lang, "media_images")
                    } else {
                        t(lang, "media_videos")
                    }),
                    false,
                    Some(if is_image { Icon::Image } else { Icon::Film }),
                ),
                GroupBy::Date => (Cow::Owned(date_label(clip)), false, Some(Icon::Calendar)),
            };
            // A section is a run of one category in the sorted order: a clip
            // from another category in between starts a new block rather
            // than being pushed below the whole category.
            let continues = buckets
                .last()
                .is_some_and(|(known, _, _, _)| known == &name);
            if continues {
                if let Some((_, _, _, clips)) = buckets.last_mut() {
                    clips.push(clip);
                }
            } else {
                buckets.push((name, is_imported, icon, vec![clip]));
            }
        }
        buckets
            .into_iter()
            .map(|(name, imported, icon, clips)| Section {
                name,
                clips,
                imported,
                icon,
            })
            .collect()
    }

    fn card(
        &self,
        ui: &mut egui::Ui,
        clip: &Clip,
        width: f32,
        height: f32,
        lang: Lang,
    ) -> (CardAction, bool) {
        let palette = Palette::get(ui);
        let (rect, response) =
            ui.allocate_exact_size(Vec2::new(width, height), Sense::click_and_drag());
        let title = clip.name();
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, response.enabled(), &title)
        });
        // Right-click: clip details plus the disk usage of its category.
        let category = if clip.group.is_empty() {
            t(lang, "imported").to_owned()
        } else if clip.group == OUTPUT_GROUP {
            t(lang, "cutgut_output").to_owned()
        } else {
            clip.group.clone()
        };
        let menu = clip_menu(&response, clip, &category, self, lang);
        let hovered = ui.ctx().animate_bool(
            response.id.with("card_hover"),
            response.hovered() || response.has_focus(),
        );
        let highlighted = self.highlight.as_ref() == Some(&clip.path);
        let dismiss_highlight = highlighted && response.hovered();
        let highlight_anim = ui.ctx().animate_bool_with_time(
            response.id.with("card_highlight"),
            highlighted && !dismiss_highlight,
            0.24,
        );
        let marked = self.is_marked(&clip.path);
        let painter = ui.painter().with_clip_rect(rect);
        let base = icons::lerp_color(palette.panel, palette.raised, hovered * 0.75);
        let base = icons::lerp_color(base, palette.accent_tint, highlight_anim * 0.55);
        let base = icons::lerp_color(base, palette.accent_tint, if marked { 0.55 } else { 0.0 });
        painter.rect_filled(rect, 6, base);
        let recorded = recording_date(clip);
        let date = recorded
            .clone()
            .unwrap_or_else(|| format_clip_date(clip.mtime));
        // Top strip: date on the left, duration in the middle, size on the
        // right (the duration sits between date and size, without separators).
        let font = FontId::proportional(11.0);
        let date_galley = painter.layout_no_wrap(date, font.clone(), palette.muted);
        let size = format!("{:.1} MB", clip.size as f64 / 1_000_000.0);
        let size_galley = painter.layout_no_wrap(size, font.clone(), palette.muted);
        let date_end = rect.left() + 5.0 + date_galley.size().x;
        let size_start = rect.right() - 5.0 - size_galley.size().x;
        let mid_y = rect.top() + 10.5;
        painter.galley(
            egui::pos2(rect.left() + 5.0, mid_y - date_galley.size().y * 0.5),
            date_galley,
            palette.muted,
        );
        painter.galley(
            egui::pos2(size_start, mid_y - size_galley.size().y * 0.5),
            size_galley,
            palette.muted,
        );
        if media::is_gallery_image(&clip.path) {
            let centre = (date_end + size_start) * 0.5;
            icons::paint(
                &painter,
                Icon::Image,
                Rect::from_center_size(egui::pos2(centre, mid_y), Vec2::splat(14.0)),
                palette.muted,
                1.15,
            );
        } else if let Some(duration) = self.durations.get(clip.path.to_string_lossy().as_ref()) {
            let duration_galley =
                painter.layout_no_wrap(format_duration(*duration), font, palette.muted);
            let centre = (date_end + size_start) * 0.5;
            painter.galley(
                egui::pos2(
                    centre - duration_galley.size().x * 0.5,
                    mid_y - duration_galley.size().y * 0.5,
                ),
                duration_galley,
                palette.muted,
            );
        }
        let image_rect =
            Rect::from_min_max(rect.left_top() + egui::vec2(0.0, 21.0), rect.right_bottom());
        let radius = CornerRadius {
            nw: 0,
            ne: 0,
            sw: 6,
            se: 6,
        };
        painter.rect_filled(image_rect, radius, Color32::from_rgb(30, 33, 36));
        let key = clip.path.to_string_lossy();
        if let Some(texture) = self.textures.get(key.as_ref()) {
            theme::rounded_image(
                &painter,
                image_rect,
                radius,
                texture.id(),
                theme::cover_uv(texture.size_vec2(), image_rect.size()),
            );
        } else {
            let icon_rect = Rect::from_center_size(image_rect.center(), Vec2::splat(29.0));
            icons::paint(
                &painter,
                if media::is_gallery_audio(&clip.path) {
                    Icon::Audio
                } else {
                    Icon::Film
                },
                icon_rect,
                Color32::from_gray(140),
                1.5,
            );
        }

        if recorded.is_none() {
            let label = Rect::from_min_size(image_rect.min, egui::vec2(width, 20.0));
            painter.rect_filled(label, 0, Color32::from_black_alpha(175));
            let stem = clip.path.file_stem().unwrap_or_default().to_string_lossy();
            let mut job = egui::text::LayoutJob::simple_singleline(
                stem.into_owned(),
                FontId::proportional(11.5),
                Color32::WHITE,
            );
            job.wrap.max_width = width - 10.0;
            job.wrap.max_rows = 1;
            let galley = painter.layout_job(job);
            painter.galley(
                label.min + egui::vec2(5.0, (20.0 - galley.size().y) * 0.5),
                galley,
                Color32::WHITE,
            );
        }

        if highlight_anim > 0.01 {
            let glow = ui.painter();
            let accent = palette.accent;
            glow.rect_stroke(
                rect.expand(2.0),
                8,
                Stroke::new(2.0_f32, accent.gamma_multiply(0.34 * highlight_anim)),
                egui::StrokeKind::Inside,
            );
            glow.rect_stroke(
                rect,
                6,
                Stroke::new(3.0_f32, accent.gamma_multiply(highlight_anim)),
                egui::StrokeKind::Inside,
            );
        }
        if marked {
            let accent = palette.accent;
            painter.rect_stroke(
                rect,
                6,
                Stroke::new(2.0_f32, accent),
                egui::StrokeKind::Inside,
            );
            // A tick in the corner says "included in the bulk action".
            let badge = Rect::from_center_size(
                egui::pos2(rect.right() - 15.0, image_rect.top() + 15.0),
                Vec2::splat(19.0),
            );
            painter.circle_filled(badge.center(), 9.5, accent);
            icons::paint(
                &painter,
                Icon::Check,
                Rect::from_center_size(badge.center(), Vec2::splat(12.0)),
                Color32::from_gray(24),
                1.9,
            );
        }
        let dragged_out = crate::drag_out::started(&response);
        let clicked = response.clicked();
        let modifiers = ui.input(|input| input.modifiers);
        response.on_hover_cursor(egui::CursorIcon::PointingHand);
        let action = if let Some(command) = menu {
            CardAction::Menu(command)
        } else if dragged_out {
            CardAction::DragOut
        } else if clicked {
            if modifiers.ctrl || modifiers.command {
                CardAction::Mark
            } else if modifiers.shift {
                CardAction::MarkRange
            } else {
                CardAction::Open
            }
        } else {
            CardAction::None
        };
        (action, dismiss_highlight)
    }

    /// QA hook entry: open the preview modal for a clip by path.
    pub fn open_path(&mut self, path: &std::path::Path) {
        if let Some(clip) = Clip::from_video_path(path, "") {
            self.open_clip(&clip);
        }
    }

    /// Screenshot QA (`CUTGUT_QA_POPOVER`): open the audio-tracks
    /// popover on the already opened clip.
    pub(crate) fn qa_open_tracks_popover(&mut self) {
        self.tracks_popover_open = true;
    }

    pub(super) fn open_clip(&mut self, clip: &Clip) {
        if self.preview_press.cancel() {
            self.playback_rate = PlaybackRate::Normal;
        }
        // Show the fullscreen controls again for every freshly opened clip.
        self.fullscreen_bar = None;
        // Opening the highlighted clip ends its highlight.
        if self.highlight.as_deref() == Some(clip.path.as_path()) {
            self.highlight = None;
            self.highlight_y = None;
            self.highlight_scroll = false;
        }
        self.stop_playback();
        self.preview_tracks = None;
        self.preview_track_gains = None;
        self.tracks_popover_open = false;
        self.tracks_button_rect = None;
        self.tracks_popover_rect = None;
        self.still.clear();
        self.scrub.clear();
        self.preview_cached = None;
        self.last_frame_request = None;
        self.preview_tex = None;
        self.backdrop = None;
        self.position = 0.0;
        self.duration = 0.0;
        self.flash = None;
        self.selected_info = None;
        self.modal_opened_at = None;
        self.picture_rect = None;
        self.selected = Some(clip.clone());
        if media::is_gallery_image(&clip.path) {
            self.probe = None;
            self.play_on_probe = false;
            let source = clip.path.clone();
            let ctx = self.ctx.clone();
            let (tx, rx) = mpsc::channel();
            self.backdrop_rx = Some(rx);
            let max_side = ctx.input(|input| input.max_texture_side).min(4096) as u32;
            std::thread::spawn(move || {
                let _ = tx.send(load_gallery_image(&source, max_side));
                ctx.request_repaint();
            });
            return;
        }
        // Opening a clip starts playing right away, keeping the user's volume.
        self.play_on_probe = true;

        let source = clip.path.clone();
        let ctx = self.ctx.clone();
        let (tx, rx) = mpsc::channel();
        self.probe = Some(rx);
        std::thread::spawn(move || {
            let result = if media::is_gallery_audio(&source) {
                media::probe_duration(&source)
                    .map(|duration| VideoInfo {
                        duration,
                        width: 0,
                        height: 0,
                        fps: 0.0,
                        bitrate: 0,
                        codec: String::new(),
                        audio_codec: None,
                        rotation: 0,
                        pix_fmt: String::new(),
                        color_transfer: String::new(),
                        audio_channels: 2,
                        audio_streams: Vec::new(),
                    })
                    .ok_or_else(|| "Could not read audio duration".to_owned())
            } else {
                #[allow(unused_mut)]
                let mut info = media::probe_video(&source.to_string_lossy());
                #[cfg(not(windows))]
                if let Ok(ref mut info) = info {
                    scan::apply_sidecar_tracks(&source, info);
                }
                info
            };
            let _ = tx.send(result);
            ctx.request_repaint();
        });
        let cache = thumb_cache_path(&self.thumb_cache_dir, clip);
        let ctx = self.ctx.clone();
        let (tx, rx) = mpsc::channel();
        self.backdrop_rx = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(blurred_backdrop(&cache));
            ctx.request_repaint();
        });
    }
}

/// One grid-navigation key, as a plain value so [`nav_target`] can be tested
/// without an egui context.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum NavKey {
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
}

/// Flat index a navigation key moves to.
///
/// `sections` are `(start, end)` flat-index ranges, one per displayed
/// section. Left/Right step through the flattened list (crossing section
/// boundaries), Up/Down move by a row *within* the current section and
/// clamp onto its first/last row, and Home/End jump to the section edges.
/// With nothing focused yet, Right/Down/Home seed the first clip and
/// Left/Up/End the last.
pub(super) fn nav_target(
    current: Option<usize>,
    sections: &[(usize, usize)],
    columns: usize,
    key: NavKey,
) -> Option<usize> {
    let total = sections.last().map_or(0, |&(_, end)| end);
    if total == 0 {
        return None;
    }
    let Some(index) = current else {
        return Some(match key {
            NavKey::Left | NavKey::Up | NavKey::End => total - 1,
            NavKey::Right | NavKey::Down | NavKey::Home => 0,
        });
    };
    let (start, end) = sections
        .iter()
        .find(|&&(s, e)| index >= s && index < e)
        .copied()
        .unwrap_or((0, total));
    let cols = columns.max(1);
    let col = (index - start) % cols;
    Some(match key {
        NavKey::Left => index.saturating_sub(1),
        NavKey::Right => (index + 1).min(total - 1),
        NavKey::Home => start,
        NavKey::End => end - 1,
        NavKey::Up => {
            if index >= start + cols {
                index - cols
            } else {
                start + col
            }
        }
        NavKey::Down => {
            let below = index + cols;
            if below < end {
                below
            } else {
                let last_row = start + ((end - 1 - start) / cols) * cols;
                (last_row + col).min(end - 1)
            }
        }
    })
}

impl Gallery {
    /// Arrow/Home/End keyboard navigation for the clip grid, Enter/Space to
    /// open the focused card. Stays out of the way while a modal is open,
    /// while the search field has focus, or when Ctrl/Alt/Cmd is held (so
    /// browser-style shortcuts keep working). Returns the clip to open.
    fn handle_grid_keys(
        &mut self,
        ctx: &egui::Context,
        flat: &[Clip],
        sections: &[(usize, usize)],
        columns: usize,
        search_id: Option<egui::Id>,
    ) -> Option<Clip> {
        if flat.is_empty() || self.has_modal() {
            return None;
        }
        let search_focused =
            search_id.is_some_and(|id| ctx.memory(|memory| memory.focused()) == Some(id));
        if search_focused {
            return None;
        }
        let (open_requested, key) = ctx.input(|input| {
            if input.modifiers.ctrl || input.modifiers.alt || input.modifiers.command {
                return (false, None);
            }
            let open = input.key_pressed(egui::Key::Enter) || input.key_pressed(egui::Key::Space);
            let key = if input.key_pressed(egui::Key::ArrowLeft) {
                Some(NavKey::Left)
            } else if input.key_pressed(egui::Key::ArrowRight) {
                Some(NavKey::Right)
            } else if input.key_pressed(egui::Key::ArrowUp) {
                Some(NavKey::Up)
            } else if input.key_pressed(egui::Key::ArrowDown) {
                Some(NavKey::Down)
            } else if input.key_pressed(egui::Key::Home) {
                Some(NavKey::Home)
            } else if input.key_pressed(egui::Key::End) {
                Some(NavKey::End)
            } else {
                None
            };
            (open, key)
        });
        let current = self
            .focused_clip
            .as_ref()
            .and_then(|path| flat.iter().position(|clip| &clip.path == path));
        if open_requested {
            return current.map(|index| flat[index].clone());
        }
        let target = nav_target(current, sections, columns, key?)?;
        let clip = &flat[target];
        self.focused_clip = Some(clip.path.clone());
        self.highlight = Some(clip.path.clone());
        self.highlight_y = None;
        self.highlight_scroll = true;
        ctx.request_repaint();
        None
    }
}
