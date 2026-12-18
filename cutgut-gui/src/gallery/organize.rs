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
        let mut close = false;
        let mut toggles: Vec<(String, bool)> = Vec::new();
        let mut add = false;
        let mut remove: Option<String> = None;
        let modal = egui::Modal::new(egui::Id::new("edit_tags"))
            .frame(theme::dialog(&ctx.style()))
            .show(ctx, |ui| {
                ui.set_width(420.0);
                widgets::heading(ui, Icon::Star, t(lang, "edit_tags"));
                ui.add_space(3.0);
                ui.label(
                    RichText::new(format!("{} {}", paths.len(), t(lang, "clips_short")))
                        .size(12.0)
                        .color(palette.muted),
                );
                ui.add_space(8.0);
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
                            let all_have = paths.iter().all(|path| self.library.has_tag(path, tag));
                            let any_have = paths.iter().any(|path| self.library.has_tag(path, tag));
                            let label = if all_have {
                                format!("{tag}  ×")
                            } else if any_have {
                                format!("{tag}  –")
                            } else {
                                tag.clone()
                            };
                            if widgets::tag_pill(ui, &label, all_have).clicked() {
                                toggles.push((tag.clone(), !all_have));
                            }
                            if any_have
                                && ui
                                    .small_button("×")
                                    .on_hover_text(t(lang, "remove_tag"))
                                    .clicked()
                            {
                                remove = Some(tag.clone());
                            }
                        }
                    });
                }
                ui.add_space(9.0);
                ui.horizontal(|ui| {
                    let entry = ui.add(
                        egui::TextEdit::singleline(&mut buffer)
                            .margin(egui::Margin::symmetric(9, 7))
                            .desired_width(ui.available_width() - 92.0)
                            .hint_text(t(lang, "tag_hint")),
                    );
                    add =
                        entry.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
                    add |= widgets::icon_button(
                        ui,
                        Icon::Plus,
                        t(lang, "add_tag"),
                        BtnKind::Primary,
                        86.0,
                    )
                    .clicked();
                });
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if widgets::icon_button(
                        ui,
                        Icon::Check,
                        t(lang, "done"),
                        BtnKind::Secondary,
                        ui.available_width(),
                    )
                    .clicked()
                    {
                        close = true;
                    }
                });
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
        self.move_to = Some((paths, String::new()));
    }

    pub(super) fn move_to_modal(&mut self, ctx: &egui::Context, lang: Lang) {
        let Some((paths, mut folder_name)) = self.move_to.clone() else {
            return;
        };
        let palette = Palette::for_context(ctx, ctx.style().visuals.dark_mode);
        let mut roots: Vec<PathBuf> = self.dirs.iter().map(PathBuf::from).collect();
        if !self.storage_clips_dir.trim().is_empty() {
            roots.push(PathBuf::from(&self.storage_clips_dir));
        }
        let folders = destination_folders(&roots);
        let mut destination: Option<PathBuf> = None;
        let mut create = false;
        let mut close = false;
        let name_problem = !folder_name.trim().is_empty()
            && cutgut::media::check_file_name(folder_name.trim()).is_err();
        let modal = egui::Modal::new(egui::Id::new("move_to"))
            .frame(theme::dialog(&ctx.style()))
            .show(ctx, |ui| {
                ui.set_width(460.0);
                widgets::heading(ui, Icon::Folder, t(lang, "move_to"));
                ui.add_space(3.0);
                ui.label(
                    RichText::new(format!("{} {}", paths.len(), t(lang, "clips_short")))
                        .size(12.0)
                        .color(palette.muted),
                );
                ui.add_space(8.0);
                ui.label(RichText::new(t(lang, "choose_folder")).color(palette.muted));
                egui::ScrollArea::vertical()
                    .id_salt("move_to_folders")
                    .max_height(190.0)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        if folders.is_empty() {
                            ui.label(
                                RichText::new(t(lang, "no_folders_yet"))
                                    .size(12.0)
                                    .color(palette.muted),
                            );
                        }
                        for folder in &folders {
                            let label = folder
                                .strip_prefix(
                                    roots.first().map(PathBuf::as_path).unwrap_or(Path::new("")),
                                )
                                .map(|relative| relative.to_string_lossy().into_owned())
                                .unwrap_or_else(|_| folder.to_string_lossy().into_owned());
                            if widgets::menu_row(ui, Some(Icon::Folder), &label, false).clicked() {
                                destination = Some(folder.clone());
                            }
                        }
                    });
                ui.add_space(9.0);
                ui.label(RichText::new(t(lang, "new_folder")).color(palette.muted));
                ui.horizontal(|ui| {
                    let entry = ui.add(
                        egui::TextEdit::singleline(&mut folder_name)
                            .margin(egui::Margin::symmetric(9, 7))
                            .desired_width(ui.available_width() - 106.0)
                            .hint_text(t(lang, "folder_name_hint")),
                    );
                    let valid = !folder_name.trim().is_empty() && !name_problem;
                    create = entry.lost_focus()
                        && ui.input(|input| input.key_pressed(egui::Key::Enter))
                        && valid;
                    ui.add_enabled_ui(valid, |ui| {
                        create |= widgets::icon_button(
                            ui,
                            Icon::Plus,
                            t(lang, "create"),
                            BtnKind::Primary,
                            100.0,
                        )
                        .clicked();
                    });
                });
                if name_problem {
                    ui.label(
                        RichText::new(t(lang, "invalid_name"))
                            .size(11.5)
                            .color(palette.danger),
                    );
                }
                ui.add_space(10.0);
                if widgets::icon_button(
                    ui,
                    Icon::Close,
                    t(lang, "cancel"),
                    BtnKind::Secondary,
                    ui.available_width(),
                )
                .clicked()
                {
                    close = true;
                }
            });
        if create {
            if let Some(root) = roots.first() {
                let target = root.join(folder_name.trim());
                if std::fs::create_dir_all(&target).is_ok() {
                    destination = Some(target);
                }
            }
        }
        if let Some(destination) = destination {
            self.move_to = None;
            self.move_clips(paths, destination, lang);
        } else if close || modal.should_close() {
            self.move_to = None;
        } else {
            self.move_to = Some((paths, folder_name));
        }
    }

    /// Opens the destination picker for the marked clips (the bulk bar's
    /// move button).
    pub(super) fn move_marked(&mut self) {
        if self.marked.is_empty() {
            return;
        }
        self.move_to = Some((self.marked.clone(), String::new()));
    }
}
