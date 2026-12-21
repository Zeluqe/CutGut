//! The storage clean-up sheet: what the thumbnail cache and the clips on
//! disk weigh, ticked row by row, with the freed total updating live and
//! the actual removal running on a worker.

use std::path::PathBuf;

use super::general::size_label;
use super::*;
use crate::app::ToastKind;
use eframe::egui::Color32;

/// One row of the sheet: a file, or the whole cache folder, the sweep can
/// remove.
#[derive(Clone)]
pub(super) struct CleanupEntry {
    path: PathBuf,
    label: String,
    detail: String,
    date: String,
    group: String,
    size: u64,
    checked: bool,
    /// Clip rows must disappear from the gallery once they are gone.
    clip: bool,
    clip_data: Option<media::Clip>,
    clip_info: Option<media::ClipInfo>,
    thumbnail: Option<egui::TextureHandle>,
}

/// State of the clean-up sheet between frames.
#[derive(Default)]
pub(crate) struct CleanupSheet {
    pub(crate) open: bool,
    needs_collect: bool,
    entries: Vec<CleanupEntry>,
    sort_largest: bool,
    compress_request: Option<PathBuf>,
    preview_request: Option<PathBuf>,
    /// A sweep running on a worker: bytes freed, clips removed, failures.
    worker: Option<std::sync::mpsc::Receiver<(u64, Vec<PathBuf>, usize)>>,
}

impl CleanupSheet {
    /// Collects what the sheet offers: the thumbnail cache as one row, then
    /// the oldest and the heaviest clips, each listed once.
    /// Whether the sheet is on screen, so Escape can close it before the
    /// settings window under it.
    pub(super) fn is_open(&self) -> bool {
        self.open
    }

    fn collect(&mut self, gallery: &crate::gallery::Gallery, lang: Lang) {
        self.entries.clear();
        // Everything the gallery writes under the temp dir can be rebuilt,
        // so the whole folder is one row.
        let cache = media::get_temp_dir().join("gallery_cache");
        let mut files = 0;
        let mut size = 0;
        for entry in std::fs::read_dir(&cache).into_iter().flatten().flatten() {
            if let Ok(meta) = entry.metadata() {
                if meta.is_file() {
                    files += 1;
                    size += meta.len();
                }
            }
        }
        if size > 0 {
            self.entries.push(CleanupEntry {
                path: cache,
                label: t(lang, "cleanup_cache").to_owned(),
                detail: files_label(files, lang),
                date: String::new(),
                group: String::new(),
                size,
                checked: true,
                clip: false,
                clip_data: None,
                clip_info: None,
                thumbnail: None,
            });
        }
        // The oldest clips and the heaviest ones are the two honest reasons
        // to let a clip go, so both get a place.
        let mut clips: Vec<(media::Clip, String)> = gallery.clips_for_cleanup(lang);
        clips.sort_by_key(|(clip, _)| clip.mtime);
        let mut picked: Vec<(media::Clip, String)> = clips.iter().take(6).cloned().collect();
        clips.sort_by_key(|(clip, _)| std::cmp::Reverse(clip.size));
        for item in clips {
            if picked.len() >= 12 {
                break;
            }
            if !picked.iter().any(|(other, _)| other.path == item.0.path) {
                picked.push(item);
            }
        }
        picked.sort_by_key(|(clip, _)| std::cmp::Reverse(clip.size));
        for (clip, group) in picked {
            let date = chrono::DateTime::from_timestamp(clip.mtime as i64, 0)
                .map(|date| date.format("%Y-%m-%d").to_string())
                .unwrap_or_default();
            self.entries.push(CleanupEntry {
                path: clip.path.clone(),
                label: clip.name(),
                detail: if date.is_empty() {
                    group.clone()
                } else {
                    format!("{date} · {group}")
                },
                date,
                group,
                size: clip.size,
                // Clips are the user's work: nothing is ticked for them.
                checked: false,
                clip: true,
                clip_data: Some(clip.clone()),
                clip_info: None,
                thumbnail: None,
            });
        }
    }

    /// Removes every ticked row on a worker: clips go to the Recycle Bin,
    /// cache files are deleted outright.
    fn run(&mut self) {
        let chosen: Vec<CleanupEntry> = self
            .entries
            .iter()
            .filter(|entry| entry.checked)
            .cloned()
            .collect();
        if chosen.is_empty() || self.worker.is_some() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut freed = 0;
            let mut removed = Vec::new();
            let mut failed = 0;
            for entry in chosen {
                if entry.clip {
                    if ffmpeg::recycle_path(&entry.path.to_string_lossy()) {
                        freed += entry.size;
                        removed.push(entry.path);
                    } else {
                        failed += 1;
                    }
                } else {
                    for file in std::fs::read_dir(&entry.path)
                        .into_iter()
                        .flatten()
                        .flatten()
                    {
                        let path = file.path();
                        let size = file.metadata().map(|meta| meta.len()).unwrap_or(0);
                        if path.is_file() && std::fs::remove_file(&path).is_ok() {
                            freed += size;
                        } else {
                            failed += 1;
                        }
                    }
                }
            }
            let _ = tx.send((freed, removed, failed));
        });
        self.worker = Some(rx);
    }
}

impl CutGutApp {
    /// Opens the clean-up sheet from the storage card.
    pub(crate) fn open_cleanup(&mut self, _lang: Lang) {
        self.cleanup_sheet.sort_largest = true;
        self.cleanup_sheet.compress_request = None;
        self.cleanup_sheet.preview_request = None;
        self.cleanup_sheet.entries.clear();
        self.cleanup_sheet.needs_collect = true;
        self.cleanup_sheet.open = true;
    }

    /// Shows the sheet, if open, and finishes a sweep that ran between frames.
    pub(crate) fn cleanup_sheet(&mut self, ctx: &egui::Context, lang: Lang) {
        if let Some(worker) = self.cleanup_sheet.worker.take() {
            match worker.try_recv() {
                Ok((freed, removed, failed)) => {
                    if !removed.is_empty() {
                        self.gallery.clips_removed(&removed, lang);
                    }
                    let text = format!("{} {}", t(lang, "cleanup_freed"), size_label(freed));
                    if failed > 0 {
                        self.show_toast_kind(
                            ToastKind::Error,
                            format!("{} · {text}", t(lang, "cleanup_failed")),
                        );
                    } else {
                        self.show_toast_kind(ToastKind::Success, text);
                    }
                    self.cleanup_sheet.open = false;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    self.cleanup_sheet.worker = Some(worker);
                    ctx.request_repaint_after(std::time::Duration::from_millis(60));
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {}
            }
        }
        if let Some(path) = self.cleanup_sheet.compress_request.take() {
            self.cleanup_sheet.open = false;
            self.load_video(&path.to_string_lossy());
        }
        if let Some(path) = self.cleanup_sheet.preview_request.take() {
            self.cleanup_sheet.open = false;
            self.show_gallery = true;
            self.opened_from_cleanup = true;
            self.gallery.open_preview_path(&path);
        }
        if self.cleanup_sheet.needs_collect {
            self.cleanup_sheet.collect(&self.gallery, self.lang);
            self.cleanup_sheet.needs_collect = false;
        }
        if !self.cleanup_sheet.open {
            return;
        }
        let palette = Palette::for_context(ctx, ctx.style().visuals.dark_mode);
        let busy = self.cleanup_sheet.worker.is_some();
        let selected: u64 = self
            .cleanup_sheet
            .entries
            .iter()
            .filter(|entry| entry.checked)
            .map(|entry| entry.size)
            .sum();
        let mut run = false;
        let mut close = false;
        // Keep clip metadata and thumbnails fresh without blocking the UI:
        // durations/resolutions appear as soon as their probe finishes.
        for entry in &mut self.cleanup_sheet.entries {
            if !entry.clip {
                continue;
            }
            let base = if entry.date.is_empty() {
                entry.group.clone()
            } else {
                format!("{} · {}", entry.date, entry.group)
            };
            let mut parts = vec![base];
            if let Some(clip) = &entry.clip_data {
                if let Some(info) = self.gallery.clip_info(&clip.path) {
                    let mut seg = Vec::new();
                    if info.duration > 0.0 {
                        seg.push(format_duration_short(info.duration));
                    }
                    if info.height > 0 && info.fps > 0.0 {
                        seg.push(format!("{}p{}", info.height, info.fps.round() as u32));
                    }
                    if !seg.is_empty() {
                        parts.push(seg.join(" · "));
                    }
                }
            }
            entry.detail = parts.join(" · ");
            if entry.thumbnail.is_none() {
                if let Some(clip) = entry.clip_data.clone() {
                    let path = self.gallery.thumb_cache_path_for(&clip);
                    if path.is_file() {
                        if let Ok(image) = crate::image_loader::load_image_bounded(
                            &path,
                            crate::image_loader::SMALL_MAX_SIDE,
                            crate::image_loader::SMALL_MAX_ALLOC,
                        ) {
                            let rgba = image.to_rgba8();
                            let color = egui::ColorImage::from_rgba_unmultiplied(
                                [rgba.width() as usize, rgba.height() as usize],
                                rgba.as_raw(),
                            );
                            entry.thumbnail = Some(ctx.load_texture(
                                "cleanup_thumb",
                                color,
                                egui::TextureOptions::LINEAR,
                            ));
                        }
                    }
                }
            }
        }

        // Load thumbnails and metadata eagerly, including a fallback probe
        // when the gallery has not probed the clip yet.
        for entry in &mut self.cleanup_sheet.entries {
            if !entry.clip {
                continue;
            }
            if entry.clip_info.is_none() {
                if let Some(clip) = &entry.clip_data {
                    let info = self
                        .gallery
                        .clip_info(&clip.path)
                        .or_else(|| media::probe_clip_info(&clip.path));
                    if let Some(info) = info {
                        self.gallery.set_clip_info(&clip.path, info.clone());
                        entry.clip_info = Some(info);
                    }
                }
            }
            let base = if entry.date.is_empty() {
                entry.group.clone()
            } else {
                format!("{} · {}", entry.date, entry.group)
            };
            let mut parts = vec![base];
            if let Some(info) = &entry.clip_info {
                let mut seg = Vec::new();
                if info.duration > 0.0 {
                    seg.push(format_duration_short(info.duration));
                }
                if info.height > 0 && info.fps > 0.0 {
                    seg.push(format!("{}p{}", info.height, info.fps.round() as u32));
                }
                if !seg.is_empty() {
                    parts.push(seg.join(" · "));
                }
            }
            entry.detail = parts.join(" · ");

            if entry.thumbnail.is_none() {
                if let Some(clip) = entry.clip_data.clone() {
                    let path = self.gallery.thumb_cache_path_for(&clip);
                    if !path.is_file() {
                        let source = clip.path.to_string_lossy();
                        let target = path.to_string_lossy();
                        let _ = media::generate_thumbnail(&source, &target, Some(0.8))
                            .or_else(|_| media::generate_thumbnail(&source, &target, Some(0.0)));
                    }
                    if path.is_file() {
                        if let Ok(image) = crate::image_loader::load_image_bounded(
                            &path,
                            crate::image_loader::SMALL_MAX_SIDE,
                            crate::image_loader::SMALL_MAX_ALLOC,
                        ) {
                            let rgba = image.to_rgba8();
                            let color = egui::ColorImage::from_rgba_unmultiplied(
                                [rgba.width() as usize, rgba.height() as usize],
                                rgba.as_raw(),
                            );
                            entry.thumbnail = Some(ctx.load_texture(
                                "cleanup_thumb",
                                color,
                                egui::TextureOptions::LINEAR,
                            ));
                        }
                    }
                }
            }
        }

        let modal = widgets::modal("cleanup_sheet", palette).show(ctx, |ui| {
            ui.set_width(620.0);
            ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
            widgets::modal_header(ui, Icon::Trash, t(lang, "cleanup_title"), None);
            widgets::modal_body(ui, |ui| {
                ui.label(
                    RichText::new(t(lang, "cleanup_hint"))
                        .size(12.0)
                        .color(palette.muted),
                );
                ui.add_space(9.0);
                ui.horizontal(|ui| {
                    let label = if self.cleanup_sheet.sort_largest {
                        "Sort: Largest"
                    } else {
                        "Sort: Oldest"
                    };
                    let (sort_rect, sort_response) =
                        ui.allocate_exact_size(egui::vec2(132.0, 28.0), Sense::click());
                    let sort_bg = if sort_response.hovered() {
                        egui::Color32::from_gray(72)
                    } else {
                        egui::Color32::from_gray(58)
                    };
                    ui.painter().rect_filled(sort_rect, 7.0, sort_bg);
                    icons::paint(
                        ui.painter(),
                        Icon::Sort,
                        egui::Rect::from_min_size(
                            sort_rect.min + egui::vec2(8.0, 6.0),
                            Vec2::splat(16.0),
                        ),
                        egui::Color32::WHITE,
                        1.4,
                    );
                    ui.painter().text(
                        egui::pos2(sort_rect.min.x + 30.0, sort_rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        label,
                        egui::FontId::default(),
                        egui::Color32::WHITE,
                    );
                    if sort_response.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    if sort_response.clicked() {
                        self.cleanup_sheet.sort_largest = !self.cleanup_sheet.sort_largest;
                        if self.cleanup_sheet.sort_largest {
                            self.cleanup_sheet
                                .entries
                                .sort_by_key(|e| std::cmp::Reverse(e.size));
                        } else {
                            self.cleanup_sheet.entries.sort_by_key(|e| {
                                e.clip_data.as_ref().map(|c| c.mtime).unwrap_or(0)
                            });
                        }
                    }
                });
                ui.add_space(4.0);
                egui::Frame::new()
                    .fill(theme::modal::field(palette))
                    .corner_radius(egui::CornerRadius::same(theme::modal::RADIUS))
                    .inner_margin(egui::Margin::symmetric(8, 7))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        // The sheet can list a dozen clips; on a short window
                        // it scrolls instead of pushing the buttons off screen.
                        let rows = (ctx.content_rect().height() - 310.0).max(120.0);
                        egui::ScrollArea::vertical()
                            .max_height(rows)
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.spacing_mut().item_spacing.y = 2.0;
                                if self.cleanup_sheet.entries.is_empty() {
                                    ui.add_space(4.0);
                                    ui.label(
                                        RichText::new(t(lang, "cleanup_empty"))
                                            .size(12.0)
                                            .color(palette.muted),
                                    );
                                    ui.add_space(4.0);
                                }
                                for entry in &mut self.cleanup_sheet.entries {
                                    cleanup_row(
                                        ui,
                                        palette,
                                        entry,
                                        !busy,
                                        &mut self.cleanup_sheet.compress_request,
                                        &mut self.cleanup_sheet.preview_request,
                                    );
                                }
                            });
                    });
                ui.add_space(9.0);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!(
                            "{} {}",
                            t(lang, "cleanup_frees"),
                            size_label(selected)
                        ))
                        .size(12.0)
                        .color(palette.text),
                    );
                    if busy {
                        ui.add(egui::Spinner::new().size(12.0));
                    }
                });
            });
            let clicked = widgets::modal_actions(
                ui,
                &[
                    widgets::ModalAction::new(
                        Icon::Trash,
                        t(lang, "cleanup_move"),
                        BtnKind::DangerSolid,
                    )
                    .enabled(!busy && selected > 0),
                    widgets::ModalAction::new(Icon::Close, t(lang, "cancel"), BtnKind::Secondary),
                ],
            );
            run = clicked == Some(0);
            close = clicked == Some(1);
        });
        if run {
            self.cleanup_sheet.run();
        }
        if close || modal.should_close() {
            self.cleanup_sheet.open = false;
        }
    }
}

/// One tickable row: a box, the name over its details, and the weight on the
/// right. The whole row toggles, so the box is a state, not a target.
fn cleanup_row(
    ui: &mut egui::Ui,
    palette: Palette,
    entry: &mut CleanupEntry,
    enabled: bool,
    compress_request: &mut Option<PathBuf>,
    preview_request: &mut Option<PathBuf>,
) {
    let height = 46.0;
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, mut response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), height), sense);
    if let Some(texture) = entry.thumbnail.clone() {
        response = response.on_hover_ui(move |ui| {
            ui.image((texture.id(), Vec2::new(240.0, 135.0)));
        });
    }
    let hover = ui
        .ctx()
        .animate_bool(response.id, response.hovered() && enabled);
    if hover > 0.0 {
        let wash = if palette.dark {
            Color32::from_white_alpha((10.0 * hover) as u8)
        } else {
            Color32::from_black_alpha((8.0 * hover) as u8)
        };
        ui.painter().rect_filled(rect, 5.0, wash);
    }
    let painter = ui.painter();
    let check = egui::Rect::from_center_size(
        egui::pos2(rect.left() + 18.0, rect.center().y),
        Vec2::splat(28.0),
    );
    if entry.checked {
        painter.rect_filled(check, 6.0, palette.accent);
        icons::paint(painter, Icon::Check, check.shrink(4.0), Color32::WHITE, 1.6);
    } else {
        painter.rect_filled(check, 6.0, Color32::from_white_alpha(24));
    }
    if ui
        .interact(
            check,
            ui.id().with(("check_hover", &entry.path)),
            Sense::hover(),
        )
        .hovered()
    {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let check_clicked = enabled
        && ui
            .interact(check, ui.id().with(("check", &entry.path)), Sense::click())
            .clicked();
    if check_clicked {
        entry.checked = !entry.checked;
    }
    let content_rect = egui::Rect::from_min_max(
        egui::pos2(check.right() + 4.0, rect.top()),
        egui::pos2(rect.right() - 44.0, rect.bottom()),
    );
    let content_clicked = enabled
        && ui
            .interact(
                content_rect,
                ui.id().with(("content", &entry.path)),
                Sense::click(),
            )
            .clicked();
    if content_clicked {
        *preview_request = Some(entry.path.clone());
    }
    if ui
        .interact(
            content_rect,
            ui.id().with(("content_hover", &entry.path)),
            Sense::hover(),
        )
        .hovered()
    {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }

    let size_galley = painter.layout_no_wrap(
        size_label(entry.size),
        FontId::proportional(11.0),
        palette.muted,
    );
    let size_left = rect.right() - 8.0 - size_galley.size().x - 28.0;
    let btn_rect = egui::Rect::from_center_size(
        egui::pos2(size_left + 14.0, rect.center().y),
        Vec2::splat(20.0),
    );
    let btn_response = ui.interact(
        btn_rect,
        ui.id().with(("compress", &entry.path)),
        Sense::click(),
    );
    if enabled && btn_response.clicked() {
        *compress_request = Some(entry.path.clone());
    }
    let edit_bg = if btn_response.hovered() {
        egui::Color32::from_gray(72)
    } else {
        egui::Color32::from_gray(58)
    };
    ui.painter().rect_filled(btn_rect, 5.0, edit_bg);
    ui.painter().text(
        btn_rect.center(),
        egui::Align2::CENTER_CENTER,
        "Edit",
        egui::FontId::proportional(11.0),
        egui::Color32::WHITE,
    );
    if btn_response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let _ = btn_response.on_hover_text("Trim or compress in Editor");
    let size_label_left = size_left + 28.0;
    painter.galley(
        egui::pos2(
            size_label_left,
            rect.center().y - size_galley.size().y / 2.0,
        ),
        size_galley,
        palette.muted,
    );
    let mut label_left = check.right() + 9.0;
    if let Some(texture) = &entry.thumbnail {
        let thumb = egui::Rect::from_min_size(
            egui::pos2(label_left, rect.center().y - 14.0),
            Vec2::splat(28.0),
        );
        ui.painter().image(
            texture.id(),
            thumb,
            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            Color32::WHITE,
        );
        label_left = thumb.right() + 8.0;
    }
    let max = (size_left - label_left - 10.0).max(24.0);
    let label = elided(
        painter,
        &entry.label,
        FontId::proportional(12.5),
        if enabled { palette.text } else { palette.muted },
        max,
    );
    painter.galley(
        egui::pos2(label_left, rect.center().y - 6.5 - label.size().y / 2.0),
        label,
        palette.text,
    );
    let detail = elided(
        painter,
        &entry.detail,
        FontId::proportional(10.5),
        palette.muted,
        max,
    );
    painter.galley(
        egui::pos2(label_left, rect.center().y + 6.5 - detail.size().y / 2.0),
        detail,
        palette.muted,
    );
}

/// A single line of text cut with an ellipsis instead of wrapping.
fn elided(
    painter: &egui::Painter,
    text: &str,
    font: FontId,
    color: Color32,
    max: f32,
) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::single_section(
        text.to_owned(),
        egui::TextFormat {
            font_id: font,
            color,
            ..Default::default()
        },
    );
    job.wrap = egui::text::TextWrapping {
        max_width: max,
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    painter.layout_job(job)
}

/// File count for the cache row, with the Polish plural forms.
fn files_label(count: usize, lang: Lang) -> String {
    let word = match (lang, count) {
        (Lang::Pl, 1) => "plik",
        (Lang::Pl, n) if n % 10 >= 2 && n % 10 <= 4 && !(11..=14).contains(&(n % 100)) => "pliki",
        (Lang::Pl, _) => "plików",
        (Lang::En, 1) => "file",
        (Lang::En, _) => "files",
    };
    format!("{count} {word}")
}

fn format_duration_short(seconds: f64) -> String {
    let total = seconds.round().max(0.0) as i64;
    let minutes = total / 60;
    let secs = total % 60;
    format!("{minutes}:{secs:02}")
}
