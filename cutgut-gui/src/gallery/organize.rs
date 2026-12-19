//! Library organisation dialogs: custom tags and moving clips between
//! folders. Kept out of `modals.rs` so the rename/delete/assign flows stay
//! readable; everything here is an `impl Gallery` block over the parent's
//! private state.

use super::*;

/// Every immediate subfolder of the gallery roots (and the clips folder),
/// deduplicated and sorted, as the destinations of "Move to…".
fn destination_folders(roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut folders = Vec::new();
    for root in roots {
        let Ok(entries) = std::fs::read_dir(root) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() && !folders.contains(&path) {
                folders.push(path);
            }
        }
    }
    folders.sort_by_key(|path| path.to_string_lossy().to_lowercase());
    folders
}

/// Longest common ancestor of two paths, compared case-insensitively so
/// Windows spellings of the same folder still collapse to one base.
fn common_path(a: &Path, b: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for (left, right) in a.components().zip(b.components()) {
        if left.as_os_str().eq_ignore_ascii_case(right.as_os_str()) {
            out.push(left.as_os_str());
        } else {
            break;
        }
    }
    out
}

fn shared_base(roots: &[PathBuf]) -> Option<PathBuf> {
    let mut roots = roots.iter().filter(|root| !root.as_os_str().is_empty());
    let first = roots.next()?.clone();
    Some(roots.fold(first, |base, root| common_path(&base, root)))
}

fn current_folder(paths: &[PathBuf]) -> Option<PathBuf> {
    let mut parents = paths.iter().filter_map(|path| path.parent());
    let first = parents.next()?.to_path_buf();
    Some(parents.fold(first, |base, parent| common_path(&base, parent)))
}

fn relative_label(path: &Path, base: &Path) -> String {
    path.strip_prefix(base)
        .ok()
        .filter(|relative| !relative.as_os_str().is_empty())
        .map(|relative| relative.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

/// A destination row with its clip count and weight on the right.
fn destination_row(
    ui: &mut egui::Ui,
    label: &str,
    detail: &str,
    palette: &Palette,
    selected: bool,
) -> egui::Response {
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 32.0), Sense::click());
    let radius = CornerRadius::same(7);
    if selected {
        ui.painter().rect_filled(rect, radius, palette.accent_tint);
        let bar = Rect::from_min_max(
            Pos2::new(rect.left() + 4.0, rect.top() + 7.0),
            Pos2::new(rect.left() + 7.0, rect.bottom() - 7.0),
        );
        ui.painter().rect_filled(bar, 1.5, palette.accent);
    } else if response.hovered() {
        ui.painter().rect_filled(rect, radius, palette.raised);
    }
    let icon_rect = Rect::from_center_size(
        Pos2::new(rect.left() + 20.0, rect.center().y),
        Vec2::splat(15.0),
    );
    let ink = if selected {
        palette.accent
    } else {
        palette.muted
    };
    icons::paint(ui.painter(), Icon::Folder, icon_rect, ink, 1.45);
    let detail_galley =
        ui.painter()
            .layout_no_wrap(detail.to_owned(), FontId::proportional(11.0), palette.muted);
    let detail_x = rect.right() - 10.0 - detail_galley.size().x;
    ui.painter().galley(
        Pos2::new(detail_x, rect.center().y - detail_galley.size().y * 0.5),
        detail_galley,
        palette.muted,
    );
    let room = (detail_x - rect.left() - 36.0).max(12.0);
    let max_chars = (room / 6.6).max(4.0) as usize;
    let label = truncate_middle(label, max_chars);
    ui.painter().text(
        Pos2::new(rect.left() + 34.0, rect.center().y),
        Align2::LEFT_CENTER,
        &label,
        FontId::proportional(12.5),
        palette.text,
    );
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::SelectableLabel,
            response.enabled(),
            selected,
            format!("{label} · {detail}"),
        )
    });
    response
}

/// Section caption with a short vertical accent bar, so the three parts of
/// the move sheet read as distinct bands instead of one long form.
fn accent_section(ui: &mut egui::Ui, label: &str, color: Color32) {
    ui.horizontal(|ui| {
        let (bar, _) = ui.allocate_exact_size(Vec2::new(3.0, 14.0), Sense::hover());
        ui.painter().rect_filled(bar, 1.5, color);
        ui.add_space(6.0);
        widgets::modal_section(ui, label);
    });
}

/// A section whose accent rail runs the full height of both its caption and
/// its field, instead of stopping at the caption. The rail is painted in the
/// reserved left margin after the content, so it always matches the real
/// height without measuring the widgets first.
fn accent_block<R>(
    ui: &mut egui::Ui,
    label: &str,
    color: Color32,
    emphasized: bool,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.add_space(10.0);
        let inner = ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            if emphasized {
                widgets::modal_field_label(ui, label, Palette::get(ui).text, 27.0);
            } else {
                widgets::modal_section(ui, label);
                ui.add_space(2.0);
            }
            add(ui)
        });
        let rect = inner.response.rect;
        ui.painter().rect_filled(
            Rect::from_min_size(
                Pos2::new(rect.left() - 10.0, rect.top()),
                Vec2::new(4.0, rect.height()),
            ),
            CornerRadius::ZERO,
            color,
        );
        inner.inner
    })
    .inner
}

impl Gallery {
    /// Tag editor for one clip, or for the marked set when the clicked clip
    /// belongs to it.
    pub(super) fn open_tag_edit(&mut self, clip: &Clip) {
        let paths = if self.marked.len() > 1 && self.marked.iter().any(|path| path == &clip.path) {
            self.marked.clone()
        } else {
            vec![clip.path.clone()]
        };
        self.tag_edit = Some((paths, String::new()));
    }

    pub(super) fn tag_edit_modal(&mut self, ctx: &egui::Context, lang: Lang) {
        let Some((paths, mut buffer)) = self.tag_edit.clone() else {
            return;
        };
        let palette = Palette::for_context(ctx, ctx.style().visuals.dark_mode);
        let known = self.library.all_tags();
        let count_text = clip_count(lang, paths.len());
        let mut close = false;
        let mut toggles: Vec<(String, bool)> = Vec::new();
        let mut add = false;
        let mut remove: Option<String> = None;
        let modal = widgets::modal("edit_tags", palette).show(ctx, |ui| {
            ui.set_width(420.0);
            ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
            widgets::modal_header(ui, Icon::Tag, t(lang, "edit_tags"), Some(&count_text));
            widgets::modal_body(ui, |ui| {
                // A long tag list scrolls inside the body, so the Done
                // button never falls off the bottom of the sheet.
                let body_height = (ctx.content_rect().height() * 0.55).clamp(160.0, 420.0);
                egui::ScrollArea::vertical()
                    .id_salt("edit_tags_body")
                    .max_height(body_height)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        if known.is_empty() {
                            ui.label(
                                RichText::new(t(lang, "no_tags_yet"))
                                    .size(12.0)
                                    .color(palette.muted),
                            );
                        } else {
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
                                for tag in &known {
                                    let all_have =
                                        paths.iter().all(|path| self.library.has_tag(path, tag));
                                    let any_have =
                                        paths.iter().any(|path| self.library.has_tag(path, tag));
                                    let (pill, removed) =
                                        widgets::tag_pill_editable(ui, tag, all_have, any_have);
                                    if removed {
                                        remove = Some(tag.clone());
                                    } else if pill.clicked() {
                                        toggles.push((tag.clone(), !all_have));
                                    }
                                }
                            });
                        }
                        ui.add_space(9.0);
                        ui.horizontal(|ui| {
                            let field = (ui.available_width() - 94.0).max(80.0);
                            let entry = widgets::modal_text_field_sized(
                                ui,
                                &mut buffer,
                                t(lang, "tag_hint"),
                                field,
                            );
                            add = entry.lost_focus()
                                && ui.input(|input| input.key_pressed(egui::Key::Enter));
                            add |= widgets::modal_flat_button(
                                ui,
                                Icon::Plus,
                                t(lang, "add_tag"),
                                egui::vec2(86.0, 30.0),
                                BtnKind::Primary,
                            );
                        });
                    });
            });
            if widgets::modal_actions(
                ui,
                &[widgets::ModalAction::new(
                    Icon::Check,
                    t(lang, "done"),
                    BtnKind::Success,
                )],
            ) == Some(0)
            {
                close = true;
            }
        });
        let mut library = self.library.clone();
        for (tag, on) in toggles {
            for path in &paths {
                if on {
                    library.add_tag(path, &tag);
                } else {
                    library.remove_tag(path, &tag);
                }
            }
        }
        if let Some(tag) = remove {
            for path in &paths {
                library.remove_tag(path, &tag);
            }
        }
        if add {
            let tag = buffer.trim();
            if !tag.is_empty() {
                for path in &paths {
                    library.add_tag(path, tag);
                }
                buffer.clear();
            }
        }
        let changed = library.tags != self.library.tags;
        if changed {
            self.store_library(library, lang);
        }
        if close || modal.should_close() {
            self.tag_edit = None;
        } else {
            self.tag_edit = Some((paths, buffer));
        }
    }

    /// Destination picker for one clip, or for the marked set when the
    /// clicked clip belongs to it.
    pub(super) fn open_move_to(&mut self, clip: &Clip) {
        let paths = if self.marked.len() > 1 && self.marked.iter().any(|path| path == &clip.path) {
            self.marked.clone()
        } else {
            vec![clip.path.clone()]
        };
        self.move_to = Some(MoveToState {
            paths,
            folder_name: String::new(),
            destination: None,
        });
    }

    pub(super) fn move_to_modal(&mut self, ctx: &egui::Context, lang: Lang) {
        let Some(state) = self.move_to.clone() else {
            return;
        };
        let paths = state.paths.clone();
        let mut folder_name = state.folder_name.clone();
        let mut destination = state.destination.clone();
        let palette = Palette::for_context(ctx, ctx.style().visuals.dark_mode);
        let mut roots: Vec<PathBuf> = self.dirs.iter().map(PathBuf::from).collect();
        if !self.storage_clips_dir.trim().is_empty() {
            roots.push(PathBuf::from(&self.storage_clips_dir));
        }
        let folders = destination_folders(&roots);
        // One base for every row: the common ancestor of the watched roots
        // when they share one, otherwise the primary root. Folders outside it
        // keep their absolute path instead of pretending to be nested.
        let base = shared_base(&roots)
            .filter(|base| base.components().count() >= 2)
            .or_else(|| roots.first().cloned());
        let here = current_folder(&paths);
        let source_label = here
            .as_ref()
            .map(|here| relative_label(here, base.as_deref().unwrap_or(here)))
            .unwrap_or_else(|| clip_count(lang, paths.len()));
        let here_stats = here
            .as_ref()
            .map(|folder| self.folder_stats(&folder.to_string_lossy()))
            .unwrap_or((0, 0));
        let mut create = false;
        let mut close = false;
        let mut confirm = false;
        let name_problem = !folder_name.trim().is_empty()
            && cutgut::media::check_file_name(folder_name.trim()).is_err();
        let count_text = clip_count(lang, paths.len());
        let modal = widgets::modal("move_to", palette).show(ctx, |ui| {
            ui.set_width(460.0);
            ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
            widgets::modal_header(ui, Icon::MoveFolder, t(lang, "move_to"), Some(&count_text));
            widgets::modal_body(ui, |ui| {
                if let Some(here) = &here {
                    accent_block(ui, t(lang, "current_folder"), palette.muted, false, |ui| {
                        egui::Frame::new()
                            .fill(theme::glass_track(palette))
                            .corner_radius(7)
                            .inner_margin(egui::Margin::symmetric(10, 5))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.set_height(30.0);
                                ui.horizontal(|ui| {
                                    let (icon, _) =
                                        ui.allocate_exact_size(Vec2::splat(15.0), Sense::hover());
                                    icons::paint(
                                        ui.painter(),
                                        Icon::Folder,
                                        icon,
                                        palette.muted,
                                        1.45,
                                    );
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(relative_label(
                                                here,
                                                base.as_deref().unwrap_or(here),
                                            ))
                                            .monospace()
                                            .size(11.5),
                                        )
                                        .truncate(),
                                    );
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            ui.label(
                                                egui::RichText::new(format!(
                                                    "{} · {}",
                                                    clip_count(lang, here_stats.0),
                                                    super::usage::format_bytes(here_stats.1)
                                                ))
                                                .size(11.0)
                                                .color(palette.muted),
                                            );
                                        },
                                    );
                                });
                            });
                    });
                    ui.add_space(9.0);
                }
                accent_section(ui, t(lang, "choose_folder"), palette.accent);
                if let Some(base) = &base {
                    ui.add_space(2.0);
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(base.to_string_lossy())
                                .monospace()
                                .size(10.5)
                                .color(palette.muted),
                        )
                        .truncate(),
                    );
                }
                ui.add_space(4.0);
                egui::ScrollArea::vertical()
                    .id_salt("move_to_folders")
                    .max_height(190.0)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        if folders.is_empty() {
                            ui.label(
                                egui::RichText::new(t(lang, "no_folders_yet"))
                                    .size(12.0)
                                    .color(palette.muted),
                            );
                        }
                        for folder in &folders {
                            let (count, size) = self.folder_stats(&folder.to_string_lossy());
                            let label = base
                                .as_deref()
                                .map(|base| relative_label(folder, base))
                                .unwrap_or_else(|| folder.to_string_lossy().into_owned());
                            let detail = format!(
                                "{} · {}",
                                clip_count(lang, count),
                                super::usage::format_bytes(size)
                            );
                            let selected = destination.as_deref() == Some(folder.as_path());
                            if destination_row(ui, &label, &detail, &palette, selected).clicked() {
                                destination = Some(folder.clone());
                            }
                        }
                    });
                ui.add_space(9.0);
                accent_block(ui, t(lang, "new_folder"), palette.good, true, |ui| {
                    let height = 40.0;
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        let button = 100.0;
                        let field = (ui.available_width() - button).max(90.0);
                        let entry = widgets::modal_text_field_sized_height(
                            ui,
                            &mut folder_name,
                            t(lang, "folder_name_hint"),
                            field,
                            height,
                        );
                        let valid = !folder_name.trim().is_empty() && !name_problem;
                        create = entry.lost_focus()
                            && ui.input(|input| input.key_pressed(egui::Key::Enter))
                            && valid;
                        create |= widgets::modal_flat_button_enabled(
                            ui,
                            Icon::Plus,
                            t(lang, "create"),
                            egui::vec2(button, height),
                            BtnKind::Primary,
                            valid,
                        );
                    });
                    if name_problem {
                        ui.add_space(4.0);
                        ui.label(
                            egui::RichText::new(t(lang, "invalid_name"))
                                .size(11.5)
                                .color(palette.danger),
                        );
                    }
                });
                ui.add_space(9.0);
                // Read-only preview: where the clips are now and where the
                // selected destination will put them. The move itself waits
                // for the footer action, so a stray folder click is harmless.
                let destination_label = destination
                    .as_ref()
                    .map(|destination| {
                        relative_label(destination, base.as_deref().unwrap_or(destination))
                    })
                    .unwrap_or_else(|| t(lang, "choose_folder").to_string());
                let max_chars = ((ui.available_width() - 18.0) / 6.2).max(12.0) as usize;
                egui::Frame::new()
                    .fill(theme::glass_track(palette))
                    .corner_radius(7)
                    .inner_margin(egui::Margin::symmetric(10, 8))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new(truncate_middle(&source_label, max_chars / 2))
                                    .monospace()
                                    .size(11.0)
                                    .color(palette.muted),
                            );
                            let (arrow, _) = ui
                                .allocate_exact_size(egui::vec2(13.0, 13.0), egui::Sense::hover());
                            icons::paint(
                                ui.painter(),
                                Icon::ChevronRight,
                                arrow,
                                palette.accent,
                                1.45,
                            );
                            ui.label(
                                egui::RichText::new(truncate_middle(
                                    &destination_label,
                                    max_chars / 2,
                                ))
                                .monospace()
                                .size(11.0)
                                .color(if destination.is_some() {
                                    palette.text
                                } else {
                                    palette.muted
                                }),
                            );
                        });
                    });
            });
            if let Some(index) = widgets::modal_actions(
                ui,
                &[
                    widgets::ModalAction::new(Icon::Close, t(lang, "cancel"), BtnKind::Danger),
                    widgets::ModalAction::new(Icon::MoveFolder, t(lang, "move"), BtnKind::Accent)
                        .enabled(destination.is_some()),
                ],
            ) {
                if index == 0 {
                    close = true;
                } else {
                    confirm = true;
                }
            }
        });
        if create {
            if let Some(root) = roots.first() {
                let target = root.join(folder_name.trim());
                if std::fs::create_dir_all(&target).is_ok() {
                    destination = Some(target);
                    folder_name.clear();
                }
            }
        }
        if confirm {
            if let Some(destination) = destination.clone() {
                self.move_to = None;
                self.move_clips(paths, destination, lang);
                return;
            }
        }
        if close || modal.should_close() {
            self.move_to = None;
        } else {
            self.move_to = Some(MoveToState {
                folder_name,
                destination,
                ..state
            });
        }
    }

    /// Opens the destination picker for the marked clips (the bulk bar's
    /// move button).
    pub(super) fn move_marked(&mut self) {
        if self.marked.is_empty() {
            return;
        }
        self.move_to = Some(MoveToState {
            paths: self.marked.clone(),
            folder_name: String::new(),
            destination: None,
        });
    }
}
