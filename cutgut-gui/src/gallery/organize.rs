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

/// Two-part label for a destination: the shared root name and the path under
/// it, so a long list keeps one stable left column.
fn move_labels(folder: &Path, base: Option<&Path>) -> (String, String) {
    let Some(base) = base else {
        return (
            folder
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| folder.to_string_lossy().into_owned()),
            String::new(),
        );
    };
    let group = base
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| base.to_string_lossy().into_owned());
    (group, relative_label(folder, base))
}

fn move_label(folder: &Path, base: Option<&Path>) -> String {
    let (group, path) = move_labels(folder, base);
    if path.is_empty() {
        group
    } else {
        format!("{group} {path}")
    }
}

struct MoveRow<'a> {
    group: &'a str,
    path: &'a str,
    count: Option<String>,
    size: Option<String>,
    current: bool,
    selected: bool,
}

/// One destination line: folder glyph, stable group column, path, and the
/// current folder's count and weight. The current row gets a 3 px success rail
/// and an inline badge; every other row stays flat until hover.
fn move_folder_row(
    ui: &mut egui::Ui,
    row: MoveRow<'_>,
    palette: &Palette,
    lang: Lang,
) -> egui::Response {
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 34.0), Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::SelectableLabel,
            response.enabled(),
            row.current || row.selected,
            format!("{} {}", row.group, row.path),
        )
    });
    let radius = CornerRadius::same(7);
    let fill = if row.current {
        icons::lerp_color(palette.canvas, palette.accent, 0.14)
    } else if row.selected {
        palette.accent_tint
    } else if response.hovered() {
        palette.raised
    } else {
        Color32::TRANSPARENT
    };
    if row.current {
        ui.painter().rect_filled(
            Rect::from_min_max(rect.min, Pos2::new(rect.left() + 3.0, rect.bottom())),
            CornerRadius {
                nw: 7,
                ne: 0,
                sw: 7,
                se: 0,
            },
            palette.accent,
        );
    }
    if fill != Color32::TRANSPARENT {
        let body = if row.current {
            Rect::from_min_max(Pos2::new(rect.left() + 3.0, rect.top()), rect.max)
        } else {
            rect
        };
        let body_radius = if row.current {
            CornerRadius {
                nw: 0,
                ne: 7,
                sw: 0,
                se: 7,
            }
        } else {
            radius
        };
        ui.painter().rect_filled(body, body_radius, fill);
    }
    let icon_rect = Rect::from_center_size(
        Pos2::new(rect.left() + 18.0, rect.center().y),
        Vec2::splat(13.0),
    );
    icons::paint(
        ui.painter(),
        Icon::Folder,
        icon_rect,
        if row.current {
            palette.accent
        } else {
            palette.muted
        },
        1.45,
    );
    let group = truncate_middle(row.group, 6);
    let group_galley = ui
        .painter()
        .layout_no_wrap(group, FontId::proportional(12.5), palette.text);
    ui.painter().galley(
        Pos2::new(
            rect.left() + 33.0,
            rect.center().y - group_galley.size().y * 0.5,
        ),
        group_galley,
        palette.text,
    );
    let mut right = rect.right() - 10.0;
    if let Some(size) = &row.size {
        let galley =
            ui.painter()
                .layout_no_wrap(size.clone(), FontId::proportional(10.5), palette.muted);
        right -= galley.size().x;
        ui.painter().galley(
            Pos2::new(right, rect.center().y - galley.size().y * 0.5),
            galley,
            palette.muted,
        );
        right -= 16.0;
    }
    if let Some(count) = &row.count {
        let galley =
            ui.painter()
                .layout_no_wrap(count.clone(), FontId::proportional(10.5), palette.muted);
        right -= galley.size().x;
        ui.painter().galley(
            Pos2::new(right, rect.center().y - galley.size().y * 0.5),
            galley,
            palette.muted,
        );
        right -= 12.0;
    }
    let path_x = rect.left() + 76.0;
    let badge_room = if row.current { 64.0 } else { 0.0 };
    let path_room = (right - path_x - badge_room).max(24.0);
    let path = truncate_middle(row.path, ((path_room / 6.0).max(4.0)) as usize);
    let path_galley = ui
        .painter()
        .layout_no_wrap(path, FontId::proportional(12.0), palette.text);
    let path_end = path_x + path_galley.size().x;
    ui.painter().galley(
        Pos2::new(path_x, rect.center().y - path_galley.size().y * 0.5),
        path_galley,
        palette.text,
    );
    if row.current {
        let badge_galley = ui.painter().layout_no_wrap(
            t(lang, "current_badge").to_owned(),
            FontId::proportional(8.5),
            palette.accent,
        );
        let badge = Rect::from_min_size(
            Pos2::new(path_end + 5.0, rect.center().y - 8.0),
            Vec2::new(badge_galley.size().x + 12.0, 16.0),
        );
        ui.painter().rect_filled(
            badge,
            CornerRadius::same(3),
            icons::lerp_color(palette.canvas, palette.accent, 0.30),
        );
        ui.painter().galley(
            Pos2::new(
                badge.center().x - badge_galley.size().x * 0.5,
                badge.center().y - badge_galley.size().y * 0.5,
            ),
            badge_galley,
            palette.accent,
        );
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Quiet line under the header: what the list changes, with the current
/// absolute folder tucked against the right edge.
fn move_subtitle(ui: &mut egui::Ui, palette: &Palette, lang: Lang, here: Option<&Path>) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 18.0), Sense::hover());
    let icon_rect = Rect::from_center_size(
        Pos2::new(rect.left() + 4.0, rect.center().y),
        Vec2::splat(9.0),
    );
    icons::paint(ui.painter(), Icon::Folder, icon_rect, palette.muted, 1.4);
    ui.painter().text(
        Pos2::new(rect.left() + 11.0, rect.center().y),
        Align2::LEFT_CENTER,
        t(lang, "choose_folder"),
        FontId::proportional(11.5),
        palette.muted,
    );
    if let Some(here) = here {
        let text = here.to_string_lossy();
        let room = rect.width() * 0.58;
        let label = truncate_middle(&text, ((room / 5.8).max(8.0)) as usize);
        ui.painter().text(
            Pos2::new(rect.right(), rect.center().y),
            Align2::RIGHT_CENTER,
            label,
            FontId::proportional(10.5),
            palette.muted,
        );
    }
}

/// Read-only path strip: where the clips are now and where the selection will
/// put them. The arrow is the only accent so the two paths stay legible.
fn move_breadcrumb(
    ui: &mut egui::Ui,
    palette: &Palette,
    lang: Lang,
    source: &str,
    destination: Option<&str>,
) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 30.0), Sense::hover());
    ui.painter()
        .rect_filled(rect, CornerRadius::same(7), theme::modal::field(*palette));
    let font = FontId::proportional(10.5);
    let inner = rect.shrink2(Vec2::new(10.0, 0.0));
    let has_destination = destination.is_some();
    let destination_text = destination.unwrap_or_else(|| t(lang, "select_destination"));
    let arrow = 12.0;
    let gap = 6.0;
    let source_room = (inner.width() - arrow - gap * 2.0) * 0.52;
    let source = truncate_middle(source, ((source_room / 5.8).max(6.0)) as usize);
    let source_galley = ui
        .painter()
        .layout_no_wrap(source, font.clone(), palette.muted);
    let source_end = inner.left() + source_galley.size().x;
    ui.painter().galley(
        Pos2::new(inner.left(), rect.center().y - source_galley.size().y * 0.5),
        source_galley,
        palette.muted,
    );
    let arrow_rect = Rect::from_center_size(
        Pos2::new(source_end + gap + arrow * 0.5, rect.center().y),
        Vec2::splat(arrow),
    );
    icons::paint(
        ui.painter(),
        Icon::ChevronRight,
        arrow_rect,
        palette.accent,
        1.4,
    );
    let destination_x = arrow_rect.right() + gap;
    let destination_room = (inner.right() - destination_x).max(12.0);
    let destination_text = truncate_middle(
        destination_text,
        ((destination_room / 5.8).max(4.0)) as usize,
    );
    ui.painter().text(
        Pos2::new(destination_x, rect.center().y),
        Align2::LEFT_CENTER,
        destination_text,
        font,
        if has_destination {
            palette.text
        } else {
            palette.muted
        },
    );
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
            ui.set_width(380.0);
            ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
            widgets::modal_header_pill(ui, Icon::Tag, t(lang, "edit_tags"), &count_text);
            widgets::modal_body(ui, |ui| {
                ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
                // A long tag list scrolls inside the body, so the Done
                // button never falls off the bottom of the sheet.
                let body_height = (ctx.content_rect().height() * 0.55).clamp(120.0, 420.0);
                egui::ScrollArea::vertical()
                    .id_salt("edit_tags_body")
                    .max_height(body_height)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        // The tagged field: pills when the clips carry tags,
                        // one centered line when there are none yet.
                        egui::Frame::new()
                            .fill(theme::modal::field(palette))
                            .corner_radius(CornerRadius::same(theme::modal::RADIUS))
                            .inner_margin(egui::Margin::symmetric(7, 6))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                if known.is_empty() {
                                    let (rect, _) = ui.allocate_exact_size(
                                        egui::vec2(ui.available_width(), 24.0),
                                        Sense::hover(),
                                    );
                                    ui.painter().text(
                                        rect.center(),
                                        Align2::CENTER_CENTER,
                                        t(lang, "no_tags_yet"),
                                        FontId::proportional(12.0),
                                        palette.muted,
                                    );
                                } else {
                                    ui.horizontal_wrapped(|ui| {
                                        ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
                                        for tag in &known {
                                            let all_have = paths
                                                .iter()
                                                .all(|path| self.library.has_tag(path, tag));
                                            let any_have = paths
                                                .iter()
                                                .any(|path| self.library.has_tag(path, tag));
                                            let (pill, removed) = widgets::tag_pill_editable(
                                                ui, tag, all_have, any_have,
                                            );
                                            if removed {
                                                remove = Some(tag.clone());
                                            } else if pill.clicked() {
                                                toggles.push((tag.clone(), !all_have));
                                            }
                                        }
                                    });
                                }
                            });
                    });
                ui.add_space(9.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    let button = 63.0;
                    let height = 36.0;
                    let field = (ui.available_width() - button).max(80.0);
                    let entry = widgets::modal_text_field_styled(
                        ui,
                        &mut buffer,
                        t(lang, "tag_hint"),
                        field,
                        height,
                        CornerRadius {
                            nw: 7,
                            ne: 0,
                            sw: 7,
                            se: 0,
                        },
                        None,
                    );
                    add =
                        entry.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
                    add |= widgets::modal_flat_button_radius(
                        ui,
                        Icon::Plus,
                        t(lang, "add_tag"),
                        egui::vec2(button, height),
                        BtnKind::Secondary,
                        CornerRadius {
                            nw: 0,
                            ne: 7,
                            sw: 0,
                            se: 7,
                        },
                        true,
                    );
                });
            });
            if widgets::modal_actions(
                ui,
                &[widgets::ModalAction::new(
                    Icon::Check,
                    t(lang, "done"),
                    BtnKind::Accent,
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
        let mut folders = destination_folders(&roots);
        // One base for every row: the common ancestor of the watched roots
        // when they share one, otherwise the primary root. Folders outside it
        // keep their absolute path instead of pretending to be nested.
        let base = shared_base(&roots)
            .filter(|base| base.components().count() >= 2)
            .or_else(|| roots.first().cloned());
        let here = current_folder(&paths);
        let here_stats = here
            .as_ref()
            .map(|folder| self.folder_stats(&folder.to_string_lossy()))
            .unwrap_or((0, 0));
        if let Some(here) = &here {
            if !folders.contains(here) {
                folders.push(here.clone());
            }
        }
        folders.sort_by_key(|path| path.to_string_lossy().to_lowercase());
        // The current folder is the anchor of the sheet: keep it first so it
        // stays visible with its badge and weight even when the list is long.
        if let Some(here) = &here {
            if let Some(index) = folders.iter().position(|folder| folder == here) {
                let current = folders.remove(index);
                folders.insert(0, current);
            }
        }
        let mut create = false;
        let mut close = false;
        let mut confirm = false;
        let name_problem = !folder_name.trim().is_empty()
            && cutgut::media::check_file_name(folder_name.trim()).is_err();
        let modal = widgets::modal("move_to", palette).show(ctx, |ui| {
            ui.set_width(440.0);
            ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
            widgets::modal_header_sized(ui, Icon::MoveFolder, t(lang, "move_to"), None, 44.0);
            egui::Frame::new()
                .inner_margin(egui::Margin {
                    left: 17,
                    right: 17,
                    top: 8,
                    bottom: 0,
                })
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
                    move_subtitle(ui, &palette, lang, here.as_deref());
                    ui.add_space(8.0);
                    egui::ScrollArea::vertical()
                        .id_salt("move_to_folders")
                        .max_height(182.0)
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
                                let current = here.as_deref() == Some(folder.as_path());
                                let selected = destination.as_deref() == Some(folder.as_path());
                                let (group, path) = move_labels(folder, base.as_deref());
                                let (count, size) = if current {
                                    (
                                        Some(clip_count(lang, here_stats.0)),
                                        Some(super::usage::format_bytes(here_stats.1)),
                                    )
                                } else {
                                    (None, None)
                                };
                                let row = MoveRow {
                                    group: &group,
                                    path: &path,
                                    count,
                                    size,
                                    current,
                                    selected,
                                };
                                if move_folder_row(ui, row, &palette, lang).clicked() {
                                    destination = Some(folder.clone());
                                }
                                ui.add_space(3.0);
                            }
                        });
                    ui.add_space(13.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        let button = 78.0;
                        let height = 38.0;
                        let field = (ui.available_width() - button).max(90.0);
                        let entry = widgets::modal_text_field_styled(
                            ui,
                            &mut folder_name,
                            t(lang, "folder_name_hint"),
                            field,
                            height,
                            CornerRadius {
                                nw: 7,
                                ne: 0,
                                sw: 7,
                                se: 0,
                            },
                            Some((Icon::Folder, palette.accent)),
                        );
                        let valid = !folder_name.trim().is_empty() && !name_problem;
                        create = entry.lost_focus()
                            && ui.input(|input| input.key_pressed(egui::Key::Enter))
                            && valid;
                        create |= widgets::modal_flat_button_radius(
                            ui,
                            Icon::Plus,
                            t(lang, "create"),
                            egui::vec2(button, height),
                            BtnKind::Primary,
                            CornerRadius {
                                nw: 0,
                                ne: 7,
                                sw: 0,
                                se: 7,
                            },
                            valid,
                        );
                    });
                    if name_problem {
                        ui.add_space(4.0);
                        ui.label(
                            egui::RichText::new(t(lang, "invalid_name"))
                                .size(11.0)
                                .color(palette.danger),
                        );
                    }
                    ui.add_space(13.0);
                    // Read-only preview: where the clips are now and where the
                    // selected destination will put them. The move itself waits
                    // for the footer action, so a stray folder click is harmless.
                    let destination_label = destination
                        .as_ref()
                        .map(|destination| move_label(destination, base.as_deref()));
                    let source_label = here
                        .as_ref()
                        .map(|here| move_label(here, base.as_deref()))
                        .unwrap_or_else(|| clip_count(lang, paths.len()));
                    move_breadcrumb(
                        ui,
                        &palette,
                        lang,
                        &source_label,
                        destination_label.as_deref(),
                    );
                    ui.add_space(13.0);
                });
            if let Some(index) = widgets::modal_actions_sized(
                ui,
                &[
                    widgets::ModalAction::new(Icon::Close, t(lang, "cancel"), BtnKind::DangerSolid),
                    widgets::ModalAction::new(Icon::MoveFolder, t(lang, "move"), BtnKind::Accent)
                        .enabled(destination.is_some()),
                ],
                44.0,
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
