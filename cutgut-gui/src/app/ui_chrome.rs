//! All drawing for the editor window: the top bar, view switching,
//! theme transitions, the preview and timeline panels, transport
//! controls, the export/quality cards and their fields, the popup
//! windows (errors, original-file cleanup, toasts), and the shared
//! painting helpers (storage charts, scroll fades, checkboxes,
//! timeline/rule math used by the ruler).
//!
//! Extracted from `app/mod.rs` as the closing slice of the `app/`
//! split: `mod.rs` is now the core (state, `new()`, the
//! `eframe::App::update` dispatcher, video loading, shortcuts),
//! while every pixel is painted from here. Methods and the helpers
//! shared with `settings_ui`/tests are `pub(super)`.

use super::*;
use crate::timeline_lod;

// Dark enough for white percentage text in both light and dark themes.
const EXPORT_PROGRESS_FILL: Color32 = Color32::from_rgb(32, 128, 64);

impl CutGutApp {
    pub(super) fn switch_view(&mut self, gallery: bool) {
        if self.show_gallery == gallery {
            if gallery {
                // Already on the gallery: clicking its tab again puts
                // an open preview away (fly-back animation included).
                self.gallery.begin_close_preview();
            }
            return;
        }
        if self.preview_press.cancel() {
            self.playback_rate = PlaybackRate::Normal;
        }
        self.show_gallery = gallery;
        self.view_entered = Some(Instant::now());
        if gallery {
            self.pause_playback();
            self.gallery.set_dirs(self.settings.gallery_dirs.clone());
            if self.editing_from_cleanup {
                self.editing_from_cleanup = false;
                self.show_settings = true;
                self.cleanup_sheet.open = true;
                self.cleanup_sheet.needs_collect = true;
            }
        } else {
            self.gallery.close_modal();
        }
    }

    pub(super) fn top_bar(&mut self, ctx: &egui::Context) {
        let lang = self.lang;
        // The window controls reach the window edge, so the panel itself has no
        // margin; the left section carries the only padding.
        // One constant for both views: the identity keeps the same gutter
        // whether the gallery or the editor is on screen.
        let left_pad = 9.0;
        let palette = Palette::for_context(ctx, self.settings.dark_theme);
        let mut frame = egui::Frame::side_top_panel(&ctx.style()).inner_margin(egui::Margin::ZERO);
        if palette.glass {
            frame.fill = palette.panel;
        }
        let panel = egui::TopBottomPanel::top("topbar")
            .frame(frame)
            .exact_height(TOP_BAR_HEIGHT)
            .show_separator_line(false)
            .show(ctx, |ui| {
                let palette = Palette::get(ui);
                let bar = ui.max_rect();
                // The bar is the window's drag handle. It is registered before its
                // contents, so buttons on top of it still receive their clicks.
                let drag =
                    ui.interact(bar, ui.id().with("title_bar_drag"), Sense::click_and_drag());

                // The rule under the bar runs its whole width. It is painted
                // before the contents, so the flush buttons cover it while
                // they are hovered.
                ui.painter().hline(
                    bar.x_range(),
                    bar.bottom() - 0.5,
                    Stroke::new(1.0_f32, palette.line),
                );

                // Left: the identity and the two views.
                let mut left_end = bar.left() + left_pad;
                ui.scope_builder(
                    egui::UiBuilder::new()
                        .id_salt("topbar_left")
                        .max_rect(bar)
                        .layout(Layout::left_to_right(Align::Center)),
                    |ui| {
                        // No item spacing: every gap in the bar is explicit, so
                        // both views pad the identity by exactly one constant
                        // and the two tabs meet without a seam.
                        ui.spacing_mut().item_spacing.x = 0.0;
                        ui.add_space(left_pad);
                        ui.image((self.logo.id(), Vec2::splat(32.0)));
                        ui.add_space(8.0);
                        ui.label(RichText::new("CutGut").strong().size(26.0));
                        ui.add_space(10.0);
                        // Both tabs take the width of the wider label so the
                        // icons and the labels line up in one column.
                        let tab_width =
                            widgets::tab_width(ui, t(lang, "editor"), Some(Icon::EditorTab)).max(
                                widgets::tab_width(ui, t(lang, "gallery"), Some(Icon::GalleryTab)),
                            );
                        if widgets::tab(
                            ui,
                            t(lang, "editor"),
                            !self.show_gallery,
                            Some(Icon::EditorTab),
                            TOP_BAR_HEIGHT,
                            tab_width,
                        )
                        .clicked()
                        {
                            self.switch_view(false);
                        }
                        let gallery_tab = widgets::tab(
                            ui,
                            t(lang, "gallery"),
                            self.show_gallery,
                            Some(Icon::GalleryTab),
                            TOP_BAR_HEIGHT,
                            tab_width,
                        );
                        left_end = gallery_tab.rect.right();
                        if gallery_tab.clicked() {
                            self.switch_view(true);
                        }
                    },
                );

                // Right corner: window controls, settings and the current
                // view's action, each one the full height of the bar and
                // flush with its neighbours and with the window edge, like
                // the buttons of a native title bar.
                let mut right_width =
                    widgets::WINDOW_CONTROL_WIDTH * 3.0 + widgets::BAR_ICON_ACTION_WIDTH;
                if self.show_gallery {
                    right_width += widgets::bar_action_width(ui, t(lang, "import_clips"));
                } else if self.video.is_some() {
                    right_width += widgets::bar_action_width(ui, t(lang, "change"))
                        + widgets::bar_action_width(ui, t(lang, "unload"));
                }
                let right_start = bar.right() - right_width;
                let right_rect = Rect::from_min_max(egui::pos2(right_start, bar.top()), bar.max);
                ui.scope_builder(
                    egui::UiBuilder::new()
                        .id_salt("topbar_right")
                        .max_rect(right_rect)
                        // Right to left, so the window controls own the corner
                        // and the view's action ends up next to the pill.
                        .layout(Layout::right_to_left(Align::Center)),
                    |ui| {
                        // No item spacing and no gaps: the actions tile the
                        // corner edge to edge.
                        ui.spacing_mut().item_spacing.x = 0.0;
                        widgets::window_controls(ui, ctx, lang, TOP_BAR_HEIGHT);
                        if widgets::bar_icon_action(
                            ui,
                            Icon::Settings,
                            t(lang, "settings"),
                            TOP_BAR_HEIGHT,
                        )
                        .clicked()
                        {
                            self.show_settings = true;
                            self.settings_page_time = ui.input(|i| i.time);
                        }
                        if self.show_gallery {
                            if widgets::bar_action(
                                ui,
                                Icon::Upload,
                                t(lang, "import_clips"),
                                TOP_BAR_HEIGHT,
                            )
                            .clicked()
                            {
                                self.gallery.import_dialog(lang);
                            }
                        } else if self.video.is_some() {
                            let mut changed = false;
                            if widgets::bar_action(
                                ui,
                                Icon::Folder,
                                t(lang, "change"),
                                TOP_BAR_HEIGHT,
                            )
                            .clicked()
                            {
                                self.open_dialog();
                                changed = true;
                            }
                            if !changed
                                && widgets::bar_action(
                                    ui,
                                    Icon::Close,
                                    t(lang, "unload"),
                                    TOP_BAR_HEIGHT,
                                )
                                .clicked()
                            {
                                self.unload_video();
                            }
                        }
                    },
                );

                // "Update CutGut" sits in the middle of the empty strip between
                // the view tabs and the right-hand controls, not flush with
                // either side.
                if let crate::update::Status::Available(release) = &self.update_status {
                    let label = "Update CutGut";
                    let width = widgets::update_pill_width(ui, label);
                    let lo = left_end + 10.0;
                    let hi = right_start - 10.0;
                    if hi - lo >= width {
                        let center = ((lo + hi) * 0.5).clamp(lo + width * 0.5, hi - width * 0.5);
                        let pill = Rect::from_center_size(
                            egui::pos2(center, bar.center().y),
                            Vec2::new(width, widgets::UPDATE_PILL_HEIGHT),
                        );
                        let url = release.url.clone();
                        ui.scope_builder(
                            egui::UiBuilder::new()
                                .id_salt("topbar_update")
                                .max_rect(pill)
                                .layout(Layout::left_to_right(Align::Center)),
                            |ui| {
                                ui.spacing_mut().item_spacing.x = 0.0;
                                if widgets::update_pill(ui, label)
                                    .on_hover_text(t(lang, "open_release"))
                                    .clicked()
                                {
                                    crate::update::open(&url);
                                }
                            },
                        );
                    }
                }

                if super::window_resize::pointer_resize_direction(ctx).is_none() {
                    if drag.double_clicked() {
                        let maximized =
                            ctx.input(|input| input.viewport().maximized.unwrap_or(false));
                        ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
                    } else if drag.drag_started() {
                        ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                    }
                }
            });
        // The preview starts exactly below this bar; record its bottom
        // edge before the gallery (and any open preview) is drawn.
        self.gallery
            .set_top_bar_bottom(panel.response.rect.bottom());
    }

    pub(super) fn toggle_theme(&mut self, ctx: &egui::Context, origin: egui::Pos2) {
        if self.pending_theme.take().is_some() {
            return;
        }
        let capture = egui::UserData::new("theme_reveal");
        ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(capture.clone()));
        self.pending_theme = Some(PendingTheme {
            capture,
            origin,
            requested: Instant::now(),
        });
        ctx.request_repaint();
    }

    pub(super) fn poll_theme(&mut self, ctx: &egui::Context) {
        let Some(pending) = &self.pending_theme else {
            return;
        };
        let viewport = ctx.viewport_id();
        let image = ctx.input(|input| {
            input.events.iter().find_map(|event| match event {
                egui::Event::Screenshot {
                    viewport_id,
                    user_data,
                    image,
                } if *viewport_id == viewport && user_data == &pending.capture => {
                    Some(image.clone())
                }
                _ => None,
            })
        });
        let elapsed = pending.requested.elapsed();
        let timeout = Duration::from_millis(160);
        if image.is_none() && elapsed < timeout {
            ctx.request_repaint_after(timeout - elapsed);
            return;
        }
        let texture_limit = ctx.input(|input| input.max_texture_side);
        self.theme_reveal = image
            .filter(|image| image.size.iter().all(|&length| length <= texture_limit))
            .map(|image| theme::Reveal::new(ctx, image, pending.origin));
        self.pending_theme = None;
        self.settings.dark_theme = !self.settings.dark_theme;
        theme::configure(
            ctx,
            self.settings.dark_theme,
            !self.settings.background_theme.is_empty(),
            self.settings.accent,
        );
        self.queue_settings_save();
        ctx.request_repaint();
    }

    pub(super) fn editor_ui(&mut self, ui: &mut egui::Ui) {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Default);
        let lang = self.lang;
        let view_height = ui.available_height();
        let mut editor_scroll = egui::ScrollArea::vertical();
        if let Some(offset) = self.editor_qa_scroll {
            editor_scroll = editor_scroll.vertical_scroll_offset(offset);
        }
        editor_scroll
            .scroll_source(
                if self.show_settings || matches!(self.cleanup, Some(Cleanup::Ask(_))) {
                    egui::scroll_area::ScrollSource::NONE
                } else {
                    egui::scroll_area::ScrollSource::ALL
                },
            )
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let gap = 5.0;
                let width = ui.available_width();
                ui.spacing_mut().item_spacing.x = gap;
                // The player and the bottom sheet are one continuous surface:
                // zero outer spacing, while the player keeps its own rhythm.
                let row_gap = ui.spacing().item_spacing.y;
                ui.spacing_mut().item_spacing.y = 0.0;
                // Player + timeline take the full window width. Borderless:
                // the fill alone separates the panel from the backdrop.
                theme::surface(ui)
                    .corner_radius(0)
                    .stroke(egui::Stroke::NONE)
                    .inner_margin(5)
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = row_gap;
                        if let Some(video) = &self.video {
                            let file =
                                egui::Label::new(RichText::new(&video.name).size(16.0).strong())
                                    .truncate();
                            let (width, height) = video.info.display_size();
                            ui.add(file).on_hover_text(format!(
                                "{}
{} × {} · {:.0} FPS",
                                video.path, width, height, video.info.fps
                            ));
                            self.preview_ui(ui, (view_height - 205.0).max(180.0));
                            self.timeline_ui(ui);
                            self.controls_ui(ui);
                        } else if self.pending_video.is_some() {
                            ui.add_space(5.0);
                            ui.vertical_centered(|ui| {
                                ui.spinner();
                                ui.label(t(lang, "loading"));
                            });
                            ui.add_space(5.0);
                        } else {
                            ui.vertical_centered(|ui| {
                                if widgets::upload_zone(
                                    ui,
                                    t(lang, "open"),
                                    t(lang, "open_hint"),
                                    ui.available_width(),
                                    ui.available_height(),
                                )
                                .clicked()
                                {
                                    self.open_dialog();
                                }
                            });
                        }
                    });

                // No clip, no export controls: the empty editor is the drop
                // zone alone, stretched over the whole available height.
                if self.video.is_some() {
                    // One flat band under the player: fields, limit and audio
                    // controls on top, the quality line and the export
                    // actions across the bottom. No section titles.
                    theme::surface(ui)
                        .fill(egui::Color32::from_rgba_unmultiplied(14, 16, 22, 230))
                        .corner_radius(0)
                        .stroke(egui::Stroke::NONE)
                        .inner_margin(egui::Margin::same(3))
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing = Vec2::ZERO;
                            self.export_sheet(ui, width >= 860.0);
                        });
                }
                ui.add_space(gap);
            });
    }

    fn preview_ui(&mut self, ui: &mut egui::Ui, height: f32) {
        let palette = Palette::get(ui);
        let aspect = self
            .video
            .as_ref()
            .map(|v| {
                let (width, height) = v.info.display_size();
                width as f32 / height.max(1) as f32
            })
            .unwrap_or(16.0 / 9.0);

        let full_width = ui.available_width();
        let height = height.min(full_width / aspect);
        let image_size = egui::vec2(
            full_width.min(height * aspect),
            height.min(full_width / aspect),
        );
        let (rect, response) =
            ui.allocate_exact_size(Vec2::new(full_width, height), Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        let stage = Self::preview_stage(rect);
        ui.painter()
            .rect_filled(stage, 0, Color32::from_rgb(13, 15, 17));

        let image_rect = Rect::from_center_size(rect.center(), image_size);
        if let Some(texture) = &self.preview_tex {
            theme::rounded_image(
                &painter,
                image_rect,
                CornerRadius::ZERO,
                texture.id(),
                Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            );
        } else {
            painter.text(
                image_rect.center(),
                Align2::CENTER_CENTER,
                t(
                    self.lang,
                    if self.still.pending {
                        "loading"
                    } else {
                        "media_missing"
                    },
                ),
                FontId::proportional(13.0),
                Color32::from_gray(177),
            );
        }

        // Framing overlay (9:16 / 1:1 / 16:9)
        if let Some(video) = &self.video {
            if let Some(crop) = self.crop_box() {
                let (frame_w, frame_h) = video.info.display_size();
                let width = frame_w.max(1) as f32;
                let height = frame_h.max(1) as f32;
                let left = image_rect.left() + crop.x as f32 / width * image_rect.width();
                let top = image_rect.top() + crop.y as f32 / height * image_rect.height();
                let right = left + crop.w as f32 / width * image_rect.width();
                let bottom = top + crop.h as f32 / height * image_rect.height();
                let crop_rect =
                    Rect::from_min_max(egui::pos2(left, top), egui::pos2(right, bottom));
                let mask = Color32::from_black_alpha(150);
                painter.rect_filled(
                    Rect::from_min_max(
                        image_rect.left_top(),
                        egui::pos2(crop_rect.left(), image_rect.bottom()),
                    ),
                    CornerRadius::same(0),
                    mask,
                );
                painter.rect_filled(
                    Rect::from_min_max(
                        egui::pos2(crop_rect.right(), image_rect.top()),
                        image_rect.right_bottom(),
                    ),
                    CornerRadius::same(0),
                    mask,
                );
                painter.rect_filled(
                    Rect::from_min_max(
                        egui::pos2(crop_rect.left(), image_rect.top()),
                        egui::pos2(crop_rect.right(), crop_rect.top()),
                    ),
                    CornerRadius::same(0),
                    mask,
                );
                painter.rect_filled(
                    Rect::from_min_max(
                        egui::pos2(crop_rect.left(), crop_rect.bottom()),
                        egui::pos2(crop_rect.right(), image_rect.bottom()),
                    ),
                    CornerRadius::same(0),
                    mask,
                );
                painter.rect_stroke(
                    crop_rect,
                    CornerRadius::same(0),
                    Stroke::new(1.5_f32, palette.accent),
                    egui::StrokeKind::Inside,
                );
                let third = Color32::from_white_alpha(50);
                for i in 1..3 {
                    let x = crop_rect.left() + crop_rect.width() * i as f32 / 3.0;
                    let y = crop_rect.top() + crop_rect.height() * i as f32 / 3.0;
                    painter.line_segment(
                        [
                            egui::pos2(x, crop_rect.top()),
                            egui::pos2(x, crop_rect.bottom()),
                        ],
                        Stroke::new(1.0_f32, third),
                    );
                    painter.line_segment(
                        [
                            egui::pos2(crop_rect.left(), y),
                            egui::pos2(crop_rect.right(), y),
                        ],
                        Stroke::new(1.0_f32, third),
                    );
                }
            }
        }

        // Play/pause feedback: a short (||) after pausing and (>) after
        // resuming; nothing at all while the clip is running.
        if self.settings.pause_overlay && self.video.is_some() {
            if let Some((paused, created)) = self.overlay {
                const HOLD: f32 = 0.40;
                const FADE: f32 = 0.32;
                let elapsed = created.elapsed().as_secs_f32();
                if elapsed > HOLD + FADE {
                    self.overlay = None;
                } else {
                    let alpha = if elapsed <= HOLD {
                        1.0
                    } else {
                        1.0 - (elapsed - HOLD) / FADE
                    };
                    let radius = (height * 0.09).clamp(24.0, 44.0);
                    let center = image_rect.center();
                    painter.circle_filled(
                        center,
                        radius,
                        Color32::from_black_alpha((150.0 * alpha) as u8),
                    );
                    painter.circle_stroke(
                        center,
                        radius,
                        Stroke::new(1.0_f32, Color32::from_white_alpha((45.0 * alpha) as u8)),
                    );
                    let icon = if paused { Icon::Pause } else { Icon::Play };
                    let icon_color = Color32::from_white_alpha((238.0 * alpha) as u8);
                    if paused {
                        let bar_w = radius * 0.20;
                        let bar_h = radius * 0.86;
                        let gap = radius * 0.16;
                        let left = Rect::from_center_size(
                            center - Vec2::new(gap + bar_w * 0.5, 0.0),
                            Vec2::new(bar_w, bar_h),
                        );
                        let right = Rect::from_center_size(
                            center + Vec2::new(gap + bar_w * 0.5, 0.0),
                            Vec2::new(bar_w, bar_h),
                        );
                        painter.rect_filled(left, CornerRadius::same(2), icon_color);
                        painter.rect_filled(right, CornerRadius::same(2), icon_color);
                    } else {
                        icons::paint(
                            &painter,
                            icon,
                            Rect::from_center_size(center, Vec2::splat(radius * 0.9)),
                            icon_color,
                            2.0,
                        );
                    }
                    ui.ctx().request_repaint();
                }
            }
        }

        // Speed badge: slides down from the top edge of the picture and stays
        // while the picture is held down, then fades. Half transparent, so the
        // footage underneath still reads.
        if let Some((rate, since)) = self.rate_osd {
            const SLIDE: f32 = 0.15;
            const HOLD: f32 = 0.85;
            const FADE: f32 = 0.35;
            let elapsed = since.elapsed().as_secs_f32();
            if !self.rate_osd_held && elapsed > HOLD + FADE {
                self.rate_osd = None;
            } else {
                let slide = (elapsed / SLIDE).clamp(0.0, 1.0).powf(0.65);
                let alpha = if self.rate_osd_held || elapsed <= HOLD {
                    1.0
                } else {
                    (1.0 - (elapsed - HOLD) / FADE).clamp(0.0, 1.0)
                };
                let galley = painter.layout_no_wrap(
                    rate.label().to_owned(),
                    FontId::proportional(28.0),
                    Color32::from_white_alpha((240.0 * alpha) as u8),
                );
                let size = galley.size() + egui::vec2(34.0, 14.0);
                let center = egui::pos2(
                    image_rect.center().x,
                    image_rect.top() + 10.0 + size.y * 0.5 - (1.0 - slide) * (size.y + 14.0),
                );
                let pill = Rect::from_center_size(center, size);
                let cut = Rect::intersect(pill, image_rect);
                if cut.height() > 1.0 {
                    painter.rect_filled(
                        pill,
                        theme::modal::RADIUS,
                        Color32::from_black_alpha((165.0 * alpha) as u8),
                    );
                    painter.galley(pill.center() - galley.size() * 0.5, galley, Color32::WHITE);
                }
                ui.ctx().request_repaint();
            }
        }

        use widgets::PreviewAction;
        let enabled = self.video.is_some()
            && !self.show_settings
            && !matches!(self.cleanup, Some(Cleanup::Ask(_)));
        match self
            .preview_press
            .update(&response, Some(image_rect), enabled)
        {
            PreviewAction::Drag => {
                if let Some(video) = &self.video {
                    crate::drag_out::drag_file_out(Path::new(&video.path));
                }
            }
            PreviewAction::Click => self.toggle_play(self.playback.unwrap_or(Playback::Full)),
            PreviewAction::Hold(rate) => {
                self.change_preview_rate(rate);
                self.rate_osd = Some((rate, Instant::now()));
                self.rate_osd_held = true;
                if self.playback.is_none() {
                    self.toggle_play(Playback::Full);
                }
            }
            PreviewAction::Release => {
                self.rate_osd_held = false;
                let shown = self.rate_osd.map(|(rate, _)| rate);
                self.change_preview_rate(PlaybackRate::Normal);
                // Let the badge fade out instead of vanishing the moment the
                // button comes up.
                if let Some(rate) = shown {
                    self.rate_osd = Some((rate, Instant::now()));
                }
            }
            PreviewAction::None => {}
        }
        response.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::WidgetType::Button,
                response.enabled(),
                t(
                    self.lang,
                    if self.playback == Some(Playback::Full) {
                        "pause"
                    } else {
                        "play"
                    },
                ),
            )
        });
        response.on_hover_cursor(egui::CursorIcon::PointingHand);
    }

    /// The preview's dark stage, grown sideways into the player's own padding so
    /// its left and right edges land exactly on the timeline slab's, the
    /// transport strip's and the export band's edge instead of leaving a tooth of
    /// pale surface there. Sideways only: the picture keeps its size, only the
    /// backdrop grows, not the frame.
    pub(super) fn preview_stage(rect: Rect) -> Rect {
        let bleed = widgets::SURFACE_PADDING;
        Rect::from_min_max(
            egui::pos2(rect.left() - bleed, rect.top()),
            egui::pos2(rect.right() + bleed, rect.bottom()),
        )
    }

    /// Ruler band and filmstrip. Split out so a test can prove the frame-step and
    /// zoom buttons sit outside the scrubbing area: an interaction registered later
    /// on top of them swallows their clicks.
    pub(super) fn timeline_geometry(rect: Rect) -> (Rect, Rect) {
        // One continuous slab: the ruler band and the filmstrip touch each
        // other, and both run to the band's own top and bottom edge so the
        // strip meets the transport bar below it without a sliver of backdrop.
        let ruler = Rect::from_min_max(
            egui::pos2(rect.left() + 7.0, rect.top()),
            egui::pos2(rect.right() - 7.0, rect.top() + RULER_HEIGHT),
        );
        let strip = Rect::from_min_max(
            egui::pos2(ruler.left(), ruler.bottom()),
            egui::pos2(ruler.right(), rect.bottom()),
        );
        (ruler, strip)
    }

    /// Hit rects in the ruler: frame back, frame forward, zoom out, zoom in.
    pub(super) fn ruler_buttons(ruler: Rect) -> [Rect; 4] {
        let y = ruler.center().y;
        let size = Vec2::splat(20.0);
        [
            Rect::from_center_size(egui::pos2(ruler.left() + 11.0, y), size),
            Rect::from_center_size(egui::pos2(ruler.left() + 33.0, y), size),
            Rect::from_center_size(egui::pos2(ruler.right() - 62.0, y), size),
            Rect::from_center_size(egui::pos2(ruler.right() - 40.0, y), size),
        ]
    }

    /// The part of the clip the timeline shows: a zoomed span and its left edge.
    fn timeline_view(&self, duration: f64) -> (f64, f64) {
        timeline_window(self.zoom, self.view_start, duration)
    }

    /// Zooms the timeline while keeping `anchor` (a clip time) where it is on
    /// screen, which is what makes wheel-zoom feel like it targets the pointer.
    pub(super) fn zoom_timeline(&mut self, factor: f64, anchor: f64, duration: f64) {
        let (zoom, start) = zoomed_window(self.zoom, self.view_start, duration, factor, anchor);
        self.zoom = zoom;
        self.view_start = start;
    }

    fn timeline_ui(&mut self, ui: &mut egui::Ui) {
        let palette = Palette::get(ui);
        let duration = self.duration();
        let (rect, _) = ui.allocate_exact_size(
            Vec2::new(ui.available_width(), TIMELINE_HEIGHT),
            Sense::hover(),
        );
        let painter = ui.painter_at(rect);
        // One continuous slab under the ruler and the filmstrip: no rounded
        // corners, no frame, so it reads as the same glass as the transport
        // bar it sits on top of.
        painter.rect_filled(rect, 0, palette.well.gamma_multiply(0.92));

        // Fixed geometry: a ruler band above the filmstrip.
        let (ruler, strip) = Self::timeline_geometry(rect);
        let strip_width = strip.width().max(1.0);

        // Wheel or pinch zooms around the pointer instead of the view centre.
        // App-level dialogs sit above the timeline, so they must freeze it too.
        if ui.rect_contains_pointer(strip)
            && self.update_prompt.is_none()
            && !self.ffmpeg_setup.visible()
        {
            let (zoom, pointer) = ui.input(|input| (input.zoom_delta(), input.pointer.hover_pos()));
            if (zoom - 1.0).abs() > 0.001 {
                let (start, span) = self.timeline_view(duration);
                let fraction = pointer.map_or(0.5, |p| {
                    f64::from(((p.x - strip.left()) / strip_width).clamp(0.0, 1.0))
                });
                self.zoom_timeline(f64::from(zoom), start + fraction * span, duration);
            }
        }

        // A frame step outside a zoomed window must not hide the playhead.
        let (mut view_start, mut view_span) = self.timeline_view(duration);
        if self.position < view_start || self.position > view_start + view_span {
            self.view_start =
                (self.position - view_span * 0.5).clamp(0.0, (duration - view_span).max(0.0));
            (view_start, view_span) = self.timeline_view(duration);
        }

        // --- ruler buttons: frame steps on the left, zoom on the right. They are
        // the discoverable version of `,` `.` `+` `-`, and they work with a mouse.
        let lang = self.lang;
        let button = |center: egui::Pos2, label: Option<Icon>, text: &str, tip: &str| -> bool {
            let hit = Rect::from_center_size(center, Vec2::splat(19.0));
            let response = ui.interact(hit, ui.id().with(tip), Sense::click());
            // Flat controls: no box at rest, not even a 1 px frame — only a
            // soft wash under the pointer, like every other control here.
            let wash = ui
                .ctx()
                .animate_bool(response.id.with("hover"), response.hovered());
            if wash > 0.0 {
                let mut fill = palette.raised;
                fill = fill.gamma_multiply(1.0).linear_multiply(wash);
                painter.rect_filled(hit, 4, fill);
            }
            let ink = if response.hovered() {
                palette.text
            } else {
                palette.muted
            };
            match label {
                Some(icon) => icons::paint(&painter, icon, hit.shrink(5.0), ink, 1.5),
                None => {
                    painter.text(
                        hit.center(),
                        Align2::CENTER_CENTER,
                        text,
                        FontId::proportional(12.0),
                        ink,
                    );
                }
            }
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            response.on_hover_text(t(lang, tip)).clicked()
        };
        let [back_hit, forward_hit, zoom_out_hit, zoom_in_hit] = Self::ruler_buttons(ruler);
        let step_back = button(back_hit.center(), Some(Icon::Previous), "", "kb_frame_back");
        let step_forward = button(
            forward_hit.center(),
            Some(Icon::Next),
            "",
            "kb_frame_forward",
        );
        let zoom_out = button(zoom_out_hit.center(), None, "-", "kb_zoom_out");
        let zoom_in = button(zoom_in_hit.center(), None, "+", "kb_zoom_in");
        if step_back {
            self.step_frames(-1);
        }
        if step_forward {
            self.step_frames(1);
        }
        let zoom_by = match (zoom_out, zoom_in) {
            (true, _) => 1.0 / 1.6,
            (_, true) => 1.6,
            _ => 1.0_f64,
        };
        if (zoom_by - 1.0).abs() > 0.001 {
            self.zoom_timeline(zoom_by, self.position, duration);
            (view_start, view_span) = self.timeline_view(duration);
        }

        let x_for = |time: f64| {
            strip.left() + (((time - view_start) / view_span).clamp(0.0, 1.0) as f32) * strip_width
        };
        let time_at = |x: f32| {
            view_start + f64::from(((x - strip.left()) / strip_width).clamp(0.0, 1.0)) * view_span
        };

        // --- ruler: one hierarchy of strokes. A labelled major tick drops a
        // long line into the band, four shorter minors sit between it and the
        // next. Only the majors run on into the filmstrip, faintly, so the tiles
        // stay readable.
        let step = tick_step(f64::from(strip_width) / view_span);
        let minor = step / 5.0;
        let mut index = (view_start / minor).ceil() as i64;
        while index as f64 * minor <= view_start + view_span + 1e-9 {
            let tick = index as f64 * minor;
            let x = x_for(tick);
            let major = index.rem_euclid(5) == 0;
            painter.line_segment(
                [
                    egui::pos2(x, ruler.bottom() - if major { 9.0 } else { 5.0 }),
                    egui::pos2(x, ruler.bottom()),
                ],
                Stroke::new(
                    1.0_f32,
                    palette
                        .muted
                        .gamma_multiply(if major { 0.95 } else { 0.42 }),
                ),
            );
            if major {
                let label = tick_label(tick, step);
                let ink = palette.text.gamma_multiply(0.88);
                let width = painter
                    .layout_no_wrap(label.clone(), FontId::proportional(10.0), ink)
                    .size()
                    .x;
                // Skip labels that would collide with the buttons or the zoom badge.
                let free = if self.zoom > 1.01 { 96.0 } else { 72.0 };
                if x + width + free < ruler.right() && x > ruler.left() + 46.0 {
                    painter.text(
                        egui::pos2(x + 3.0, ruler.top() + 3.0),
                        Align2::LEFT_TOP,
                        label,
                        FontId::proportional(10.0),
                        ink,
                    );
                }
                painter.line_segment(
                    [egui::pos2(x, strip.top()), egui::pos2(x, strip.bottom())],
                    Stroke::new(1.0_f32, Color32::from_white_alpha(20)),
                );
            }
            index += 1;
        }

        // --- filmstrip: base tiles from the scrub cache, replaced tile by tile
        // by sharp frames of exactly this span once the zoom settles.
        let ([cell_w, cell_h], cols) = self.scrub.atlas_layout();
        let atlas = self
            .scrub
            .atlas(ui.ctx())
            .map(|texture| (texture.id(), texture.size_vec2()));
        let aspect = self
            .video
            .as_ref()
            .map(|video| {
                let (width, height) = video.info.display_size();
                f64::from(width.max(1)) / f64::from(height.max(1))
            })
            .unwrap_or(16.0 / 9.0);
        // DaVinci-style slots: one frame is exactly as wide as the strip is
        // tall times the clip's shape, so frames touch edge to edge, never
        // overlap, and are drawn at their own proportions — never stretched.
        let slot_w = timeline_lod::slot_width(strip.height(), aspect as f32);
        let slots = timeline_lod::slot_count(strip_width, slot_w);
        let slot_rects: Vec<(Rect, f64)> = (0..slots)
            .map(|index| {
                let (left, width, time) =
                    timeline_lod::slot_at(view_start, view_span, strip_width, slot_w, index);
                let rect = Rect::from_min_max(
                    egui::pos2(strip.left() + left, strip.top()),
                    egui::pos2(strip.left() + left + width, strip.bottom()),
                );
                (rect, time)
            })
            .collect();
        // The base cache holds a handful of frames per second: while it is thin
        // for this span, each slot borrows the nearest decoded frame — and the
        // moment the view stands still, the sharp frame of exactly that slot is
        // decoded and dropped in its place.
        let cell_px = (slot_w * ui.ctx().pixels_per_point()).round() as usize;
        let times: Vec<f64> = slot_rects.iter().map(|(_, time)| *time).collect();
        let path = self.video.as_ref().map(|video| video.path.clone());
        let detail = self
            .detail
            .strip(ui.ctx(), path.as_deref(), aspect, &times, cell_px);
        let base_slice = view_span / slots.max(1) as f64;
        for (index, (cell, time)) in slot_rects.iter().enumerate() {
            if let Some((texture, _)) = detail.frame(*time) {
                painter.image(
                    texture,
                    *cell,
                    Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                    Color32::WHITE,
                );
                continue;
            }
            let Some((texture, atlas_size)) = atlas else {
                painter.rect_filled(*cell, 0, palette.raised.gamma_multiply(0.35));
                continue;
            };
            // A slot waits for the frame that belongs to it. Borrowing a distant
            // one made the strip shuffle itself while the clip was still loading.
            let center = view_start + (index as f64 + 0.5) * base_slice;
            let Some(frame) = self
                .scrub
                .nearest_index_within(center, self.scrub.interval * 1.2)
            else {
                painter.rect_filled(*cell, 0, palette.raised.gamma_multiply(0.35));
                continue;
            };
            let (col, row) = (frame % cols, frame / cols);
            let uv = Rect::from_min_max(
                egui::pos2(
                    (col * cell_w) as f32 / atlas_size.x,
                    (row * cell_h) as f32 / atlas_size.y,
                ),
                egui::pos2(
                    ((col + 1) * cell_w) as f32 / atlas_size.x,
                    ((row + 1) * cell_h) as f32 / atlas_size.y,
                ),
            );
            painter.image(texture, *cell, uv, Color32::WHITE);
        }
        // How far the decode pass has got; gone once it is done. The number
        // matters: tiles arriving one by one look like a bug otherwise.
        if !self.scrub.finished() {
            let fraction = self.scrub.fill_fraction().clamp(0.0, 1.0);
            if let Some(last) = self.scrub.last_time() {
                let x = x_for(last + self.scrub.interval);
                painter.line_segment(
                    [egui::pos2(x, strip.top()), egui::pos2(x, strip.bottom())],
                    Stroke::new(1.5_f32, palette.accent.gamma_multiply(0.45)),
                );
            }
            painter.rect_filled(
                Rect::from_min_size(
                    egui::pos2(strip.left(), strip.top()),
                    egui::vec2(strip_width * fraction, 2.0),
                ),
                0,
                palette.accent.gamma_multiply(0.5),
            );
            let text =
                t(self.lang, "loading_frames").replace("{}", &format!("{:.0}", fraction * 100.0));
            let galley = painter.layout_no_wrap(text, FontId::proportional(10.0), palette.text);
            let tag = Rect::from_min_size(
                egui::pos2(
                    strip.right() - galley.size().x - 14.0,
                    strip.bottom() - galley.size().y - 5.0,
                ),
                galley.size() + egui::vec2(8.0, 2.0),
            );
            painter.rect_filled(tag, 4, Color32::from_black_alpha(150));
            painter.galley(tag.min + egui::vec2(4.0, 1.0), galley, palette.text);
        }

        let x_in = x_for(self.in_s);
        let x_out = x_for(self.out_s);
        for (start, end) in [(strip.left(), x_in), (x_out, strip.right())] {
            painter.rect_filled(
                Rect::from_min_max(
                    egui::pos2(start, strip.top()),
                    egui::pos2(end, strip.bottom()),
                ),
                0,
                Color32::from_black_alpha(122),
            );
        }
        // Playhead: a thin accent line over a dark hairline, so it stays
        // visible on a white frame. Its marker sits in the empty band at the
        // bottom of the ruler, under the labels rather than over them.
        let x = x_for(self.position);
        let y_range = egui::Rangef::new(ruler.top(), strip.bottom());
        painter.vline(
            x,
            y_range,
            Stroke::new(3.0_f32, Color32::from_black_alpha(70)),
        );
        painter.vline(x, y_range, Stroke::new(PLAYHEAD_W, palette.accent));
        let tab = Rect::from_center_size(
            egui::pos2(x, ruler.bottom() - PLAYHEAD_TAB_H * 0.5),
            Vec2::new(7.0, PLAYHEAD_TAB_H),
        );
        painter.rect_filled(tab, 1, palette.accent);

        // Trim handles: the green IN and red OUT chips sitting in the bottom
        // corner of the filmstrip, each on its own full-height line.
        let handle = |x: f32, mode| {
            let bottom = strip.bottom()
                - if mode == DragMode::In && (x_out - x_in).abs() < 26.0 {
                    21.0
                } else {
                    1.0
                };
            let center = x.clamp(rect.left() + 12.0, rect.right() - 12.0);
            Rect::from_center_size(egui::pos2(center, bottom - 10.0), Vec2::new(22.0, 20.0))
        };
        let in_handle = handle(x_in, DragMode::In);
        let out_handle = handle(x_out, DragMode::Out);
        for (x, rect, color, icon) in [
            (x_in, in_handle, palette.good, Icon::MarkIn),
            (x_out, out_handle, palette.danger, Icon::MarkOut),
        ] {
            painter.vline(x, strip.y_range(), Stroke::new(1.7_f32, color));
            painter.rect_filled(rect.shrink2(egui::vec2(2.0, 1.0)), 4, color);
            icons::paint(
                &painter,
                icon,
                Rect::from_center_size(rect.center(), Vec2::splat(14.0)),
                if palette.dark {
                    Color32::from_rgb(18, 19, 20)
                } else {
                    Color32::WHITE
                },
                1.35,
            );
        }

        // Zoom badge; clicking it goes back to the whole clip.
        if self.zoom > 1.01 {
            let text = format!("×{:.1}", self.zoom);
            let galley = painter.layout_no_wrap(text, FontId::proportional(9.5), palette.muted);
            let badge = Rect::from_min_size(
                egui::pos2(ruler.right() - galley.size().x - 8.0, ruler.top()),
                galley.size() + egui::vec2(8.0, 2.0),
            );
            painter.rect_filled(badge, 3, palette.raised);
            painter.galley(badge.min + egui::vec2(4.0, 1.0), galley, palette.text);
            if ui
                .interact(badge, ui.id().with("zoom-reset"), Sense::click())
                .on_hover_text(t(self.lang, "zoom_reset"))
                .clicked()
            {
                self.zoom = 1.0;
                self.view_start = 0.0;
            }
        }

        let mode_at = |p| {
            if in_handle.contains(p) {
                DragMode::In
            } else if out_handle.contains(p) {
                DragMode::Out
            } else {
                DragMode::Playhead
            }
        };
        // Only the filmstrip scrubs: the ruler band belongs to the frame-step
        // and zoom buttons, and a full-rect interaction here would swallow their
        // clicks (they are registered first, so the drag area wins).
        let seek = ui.interact(strip, ui.id().with("seek"), Sense::click_and_drag());
        if seek.hovered() || seek.dragged() {
            let mode = if seek.dragged() {
                self.drag_mode
            } else {
                seek.hover_pos().map_or(DragMode::Playhead, mode_at)
            };
            ui.ctx()
                .set_cursor_icon(if matches!(mode, DragMode::In | DragMode::Out) {
                    egui::CursorIcon::ResizeHorizontal
                } else {
                    egui::CursorIcon::PointingHand
                });
        }

        let origin = ui.input(|input| input.pointer.press_origin());
        // A plain click jumps straight to the clicked moment and keeps playing
        // (one decoder restart). Dragging pauses so the scrubbed frames can be
        // inspected, and resumes on release.
        let mut clicked = false;
        if seek.clicked() {
            if let Some(pointer) = seek.interact_pointer_pos() {
                if mode_at(pointer) == DragMode::Playhead {
                    clicked = true;
                    self.drag_mode = DragMode::None;
                    self.seek_resume = None;
                    let time = self.snap(time_at(pointer.x));
                    self.position = time;
                    match self.playback {
                        Some(mode) => {
                            let (_, end) = mode.range(self.duration(), self.in_s, self.out_s);
                            self.start_playback(mode, time.min(end), end);
                        }
                        None => self.request_frame(true),
                    }
                }
            }
        }
        if !clicked && seek.drag_started() {
            self.drag_mode = origin.map_or(DragMode::Playhead, mode_at);
            self.marker_grab_offset = match self.drag_mode {
                DragMode::In => origin.map_or(0.0, |p| p.x - x_in),
                DragMode::Out => origin.map_or(0.0, |p| p.x - x_out),
                _ => 0.0,
            };
            if self.drag_mode == DragMode::Playhead {
                self.seek_resume = self.playback;
                self.pause_playback();
            }
        }
        if !clicked && (seek.dragged() || seek.drag_stopped()) {
            if let Some(pointer) = seek.interact_pointer_pos() {
                // Preserve the distance from the marker when grabbing an off-center handle.
                let grab_offset = match self.drag_mode {
                    DragMode::In | DragMode::Out => self.marker_grab_offset,
                    _ => 0.0,
                };
                let time = time_at(pointer.x - grab_offset);
                match self.drag_mode {
                    DragMode::Playhead => {
                        self.position = self.snap(time);
                        // Live scrub feedback: the frame is already in memory, so
                        // following the playhead costs nothing.
                        self.request_frame(seek.drag_stopped());
                    }
                    DragMode::In => {
                        let time = self.snap(time);
                        self.in_s = time.clamp(0.0, (self.out_s - 0.05).max(0.0));
                        self.trim_changed();
                    }
                    DragMode::Out => {
                        let time = self.snap(time);
                        self.out_s = time.clamp((self.in_s + 0.05).min(duration), duration);
                        self.trim_changed();
                    }
                    DragMode::None => {}
                }
            }
            if seek.drag_stopped() {
                self.drag_mode = DragMode::None;
                if let Some(mode) = self.seek_resume.take() {
                    let (_, end) = mode.range(self.duration(), self.in_s, self.out_s);
                    if self.position < end - 0.05 {
                        self.start_playback(mode, self.position, end);
                    }
                } else {
                    self.request_frame(true);
                }
            }
        }
    }

    fn controls_ui(&mut self, ui: &mut egui::Ui) {
        let lang = self.lang;
        let full = self.playback == Some(Playback::Full);
        let trim = self.playback == Some(Playback::Trim);
        let preview = t(lang, if trim { "pause_trim" } else { "play_trim" });
        let (row, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 34.0), Sense::hover());
        let compact = row.width() < 1120.0;
        let narrow = row.width() < 1000.0;
        let in_time = format_time(self.in_s);
        let out_time = format_time(self.out_s);
        // The trim group is measured first so it can sit at the exact centre
        // of the capsule, not merely somewhere in the middle of the row.
        let preview_width = if narrow {
            30.0
        } else {
            widgets::capsule_label_button_width(ui, preview)
        };
        let center_width = widgets::capsule_trim_point_width(ui, "IN", &in_time)
            + widgets::capsule_trim_point_width(ui, "OUT", &out_time)
            + preview_width;
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(row)
                .layout(Layout::left_to_right(Align::Center)),
            |ui| {
                // One continuous capsule across the whole editor width: the
                // playback group starts left, the trim group is pinned to the
                // centre and the frame controls end right.
                widgets::transport_capsule_full(ui, |ui, rect| {
                    if widgets::capsule_icon_button(
                        ui,
                        if full { Icon::Pause } else { Icon::Play },
                        t(lang, if full { "pause" } else { "play_full" }),
                        34.0,
                        full,
                    )
                    .clicked()
                    {
                        self.toggle_play(Playback::Full);
                    }
                    widgets::capsule_separator(ui);
                    widgets::playback_time(
                        ui,
                        format_time(self.position),
                        format_time(self.duration()),
                        Palette::get(ui).text,
                    );
                    widgets::capsule_separator(ui);
                    let mut rate = self.playback_rate;
                    if widgets::capsule_speed(ui, &mut rate, lang) {
                        self.change_preview_rate(rate);
                    }
                    widgets::capsule_separator(ui);
                    let slider = if compact { 44.0 } else { 78.0 };
                    if widgets::capsule_volume(ui, &mut self.volume, lang, slider, !narrow) {
                        let volume = self.volume.percent();
                        self.player.set_volume(volume);
                        self.save_volume(volume);
                    }

                    let target = rect.center().x - center_width * 0.5;
                    // The trim group is one flush strip: no item spacing and
                    // no dividers between IN, the preview action and OUT.
                    ui.spacing_mut().item_spacing.x = 0.0;
                    let gap = target - ui.cursor().left();
                    if gap > 0.0 {
                        ui.add_space(gap);
                    }
                    let left_cap = CornerRadius {
                        nw: 7,
                        sw: 7,
                        ne: 0,
                        se: 0,
                    };
                    let right_cap = CornerRadius {
                        nw: 0,
                        sw: 0,
                        ne: 7,
                        se: 7,
                    };
                    if widgets::capsule_trim_point(
                        ui,
                        Icon::MarkIn,
                        "IN",
                        &in_time,
                        t(lang, "mark_in"),
                        left_cap,
                    )
                    .clicked()
                    {
                        self.set_in_point();
                    }
                    let preview_clicked = if narrow {
                        widgets::capsule_icon_button(
                            ui,
                            if trim { Icon::Pause } else { Icon::Scissors },
                            preview,
                            34.0,
                            trim,
                        )
                        .clicked()
                    } else {
                        widgets::capsule_label_button(
                            ui,
                            if trim { Icon::Pause } else { Icon::Scissors },
                            preview,
                            trim,
                            CornerRadius::ZERO,
                            Color32::from_white_alpha(10),
                        )
                        .clicked()
                    };
                    if preview_clicked {
                        self.toggle_play(Playback::Trim);
                    }
                    if widgets::capsule_trim_point(
                        ui,
                        Icon::MarkOut,
                        "OUT",
                        &out_time,
                        t(lang, "mark_out"),
                        right_cap,
                    )
                    .clicked()
                    {
                        self.set_out_point();
                    }
                    ui.spacing_mut().item_spacing.x = 5.0;
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if widgets::capsule_icon_button(
                            ui,
                            Icon::Loop,
                            t(lang, "loop"),
                            34.0,
                            self.loop_play,
                        )
                        .clicked()
                        {
                            self.loop_play = !self.loop_play;
                        }
                        widgets::capsule_separator(ui);
                        let snapshot = t(lang, "snapshot");
                        let clicked = if narrow {
                            widgets::capsule_icon_button(ui, Icon::Camera, snapshot, 34.0, false)
                                .clicked()
                        } else {
                            widgets::capsule_label_button(
                                ui,
                                Icon::Camera,
                                "PNG",
                                false,
                                CornerRadius::same(7),
                                Color32::TRANSPARENT,
                            )
                            .on_hover_text(snapshot)
                            .clicked()
                        };
                        if clicked {
                            self.save_png();
                        }
                    });
                });
            },
        );
    }

    /// The export band: a flat sheet with the fields, size limit and audio
    /// controls on top, the quality line under them and the export actions
    /// across the bottom. No section titles.
    fn export_sheet(&mut self, ui: &mut egui::Ui, two_columns: bool) {
        widgets::borderless_controls(ui);
        ui.set_width(ui.available_width());
        let mut changed = false;
        if two_columns {
            let inner = ui.available_width();
            let gap = 12.0;
            let audio_width = (inner * 0.42).clamp(300.0, 520.0);
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                ui.allocate_ui_with_layout(
                    Vec2::new(inner - audio_width - gap, 0.0),
                    Layout::top_down(Align::Min),
                    |ui| {
                        changed |= self.export_fields(ui);
                    },
                );
                ui.allocate_ui_with_layout(
                    Vec2::new(audio_width, 0.0),
                    Layout::top_down(Align::Min),
                    |ui| {
                        self.audio_controls(ui);
                    },
                );
            });
        } else {
            changed |= self.export_fields(ui);
            ui.add_space(8.0);
            self.audio_controls(ui);
        }

        self.quality_summary(ui);
        self.export_actions(ui);
        if changed {
            self.queue_settings_save();
            self.request_plan();
        }
    }

    /// Framing, format, codec and engine in a 2x2 grid, the size limit
    /// under them.
    fn export_fields(&mut self, ui: &mut egui::Ui) -> bool {
        let mut changed = self.profile_field(ui);
        ui.add_space(5.0);
        let field_width = ((ui.available_width() - 5.0) / 2.0).max(95.0);
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.x = 5.0;
            ui.columns(2, |columns| {
                columns[0].vertical(|ui| {
                    changed |= self.crop_field(ui, field_width);
                    ui.add_space(5.0);
                    changed |= self.codec_field(ui, field_width);
                });
                columns[1].vertical(|ui| {
                    changed |= self.format_field(ui, field_width);
                    ui.add_space(5.0);
                    changed |= self.engine_field(ui, field_width);
                });
            });
        });
        ui.add_space(5.0);
        changed |= self.limit_field(ui);
        changed
    }
    /// Export, Export & copy, the output folder and the encoding progress.
    fn export_actions(&mut self, ui: &mut egui::Ui) {
        let palette = Palette::get(ui);
        let export_dir = self
            .video
            .as_ref()
            .map(|video| self.export_dir_for(std::path::Path::new(&video.path)))
            .unwrap_or_else(|| self.settings.output_dir.clone());
        let enabled = self.video.is_some()
            && self.encoding.is_none()
            && self.pending_video.is_none()
            && self.cleanup.is_none();
        let mut export_clicked = false;
        let mut export_copy_clicked = false;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.visuals_mut().widgets.inactive.corner_radius = egui::CornerRadius::ZERO;
            // Export, the output folder and Export & copy tile the row edge
            // to edge: square corners, one shared height, no seams. The
            // folder tile is wider than it is tall so it reads as a proper
            // button between the two labelled ones.
            let folder = 52.0;
            let button_width = ((ui.available_width() - folder) / 2.0).max(80.0);
            ui.add_enabled_ui(enabled, |ui| {
                if widgets::icon_button(
                    ui,
                    Icon::Scissors,
                    t(self.lang, "export_btn"),
                    BtnKind::GlassActionPrimary,
                    button_width,
                )
                .clicked()
                {
                    export_clicked = true;
                }
            });
            // The tile carries no label, so the hover text names the action
            // first and the path second.
            if widgets::glass_icon_tile(
                ui,
                Icon::Folder,
                &format!("{}\n{export_dir}", t(self.lang, "open_output")),
                folder,
                widgets::TOOLBAR_HEIGHT,
            )
            .clicked()
            {
                let _ = crate::shell::open_folder(std::path::Path::new(&export_dir));
            }
            ui.add_enabled_ui(enabled, |ui| {
                // One click export + clipboard: Discord pastes the
                // file from Ctrl+V straight off the CF_HDROP.
                if widgets::icon_button(
                    ui,
                    Icon::Copy,
                    t(self.lang, "export_copy"),
                    BtnKind::GlassActionSecondary,
                    button_width,
                )
                .clicked()
                {
                    export_copy_clicked = true;
                }
            });
        });
        if export_clicked {
            self.start_export();
        } else if export_copy_clicked {
            self.start_export_with(true);
        }
        if let Some(output) = self.last_output.clone() {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                if widgets::icon_button(
                    ui,
                    Icon::Folder,
                    t(self.lang, "open_output"),
                    BtnKind::Secondary,
                    170.0,
                )
                .clicked()
                {
                    if let Some(parent) = output.parent() {
                        let _ = crate::shell::open_folder(parent);
                    }
                }
                if widgets::icon_button(
                    ui,
                    Icon::Copy,
                    t(self.lang, "copy_file"),
                    BtnKind::Secondary,
                    170.0,
                )
                .clicked()
                {
                    if crate::drag_out::copy_file_to_clipboard(&output) {
                        self.show_toast_kind(
                            ToastKind::Success,
                            t(self.lang, "copied_ready_paste"),
                        );
                    } else {
                        self.show_toast_kind(ToastKind::Error, t(self.lang, "copy_failed"));
                    }
                }
            });
        }

        if let Some(state) = &self.encoding {
            ui.add_space(5.0);
            let progress = (self.progress / 100.0).clamp(0.0, 1.0);
            let bar = ui.add(
                egui::ProgressBar::new(progress)
                    .fill(EXPORT_PROGRESS_FILL)
                    .desired_width(ui.available_width())
                    .desired_height(22.0),
            );
            // egui's built-in percentage is left-aligned and can touch the
            // edge. Paint it in the centre instead, with the bar providing
            // the padding on both sides.
            ui.painter().text(
                bar.rect.center(),
                Align2::CENTER_CENTER,
                format!("{}%", (progress * 100.0) as usize),
                FontId::proportional(11.0),
                Color32::WHITE,
            );
            let mut cancel = false;
            ui.horizontal(|ui| {
                ui.label(RichText::new(&self.stage).size(10.5).color(palette.muted));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if widgets::icon_button(
                        ui,
                        Icon::Close,
                        t(self.lang, "cancel"),
                        BtnKind::DangerStrong,
                        96.0,
                    )
                    .clicked()
                    {
                        cancel = true;
                    }
                });
            });
            if cancel {
                state.cancel.cancel();
            }
        }
    }

    /// The profile is a view over the saved export preferences. Selecting
    /// Discord only changes the profile index; `ExportSettings::effective()`
    /// supplies its 20 MB / MP4 / original-frame parameters without touching
    /// the user's global MB/MiB choice. Manual edits leave the preset and
    /// apply only the field the user touched as a Custom profile.
    fn profile_field(&mut self, ui: &mut egui::Ui) -> bool {
        let current_profile = self.settings.export.profile;
        let current = if current_profile == EXPORT_PROFILE_DISCORD {
            "Discord"
        } else {
            t(self.lang, "custom")
        };
        let width = ui.available_width();
        let mut value = current_profile;
        let mut changed = false;
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            field_label(ui, t(self.lang, "profile"));
            widgets::combo(ui, "profile_combo", current, width, 30.0, |ui| {
                changed |= select_value(ui, &mut value, EXPORT_PROFILE_DISCORD, "Discord");
                changed |= select_value(
                    ui,
                    &mut value,
                    EXPORT_PROFILE_CUSTOM,
                    t(self.lang, "custom"),
                );
            });
        });
        if value != current_profile {
            self.settings.export.select_profile(value);
            changed = true;
        }
        changed
    }

    /// Commits only the fields changed by a manual edit. While Discord is
    /// active the widgets show its effective values, but those overrides are
    /// not copied wholesale into the saved global preferences. Leaving the
    /// preset therefore changes just the field the user touched and marks the
    /// profile Custom. A limit edit is converted back to the saved unit so it
    /// keeps the same byte target without changing the global MB/MiB choice.
    pub(super) fn commit_export_edit(
        &mut self,
        before: ExportSettings,
        mut after: ExportSettings,
        changed: bool,
    ) -> bool {
        if !changed {
            return false;
        }
        if after.custom_mb != before.custom_mb && after.limit != 4 && after.limit != 5 {
            after.limit = 4;
        }
        let target = Self::target_for_export(&after);
        self.settings
            .export
            .apply_manual_edit(&before, &after, target);
        true
    }

    fn crop_field(&mut self, ui: &mut egui::Ui, width: f32) -> bool {
        let options = [
            t(self.lang, "original"),
            t(self.lang, "portrait"),
            t(self.lang, "square"),
            t(self.lang, "landscape"),
        ];
        let before = self.settings.export.effective();
        let mut export = before;
        let mut changed = false;
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            field_label(ui, t(self.lang, "framing"));
            widgets::combo(ui, "crop_combo", options[export.crop], width, 30.0, |ui| {
                for (index, label) in options.iter().enumerate() {
                    changed |= select_value(ui, &mut export.crop, index, label);
                }
            });
        });
        self.commit_export_edit(before, export, changed)
    }

    /// Row height shared by the presets and the typed field beside them.
    const LIMIT_ROW_HEIGHT: f32 = 34.0;

    fn limit_field(&mut self, ui: &mut egui::Ui) -> bool {
        let before = self.settings.export.effective();
        let mut export = before;
        let mut changed = false;
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            // Quick-pick bar in the segmented style: the three everyday
            // caps plus no limit at all (settings index 5, resolved to
            // an infinite target by `target_mb`). A typed custom value
            // (index 4) deselects every preset and lights its own field.
            let selected = match export.limit {
                0 => Some(0),
                1 => Some(1),
                2 => Some(2),
                5 => Some(3),
                _ => None,
            };
            let active = export.limit == 4;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                // The presets take the row, the typed value rides at its
                // end instead of stretching under it.
                let mb_width = 104.0;
                let bar_width = (ui.available_width() - mb_width - 5.0).max(160.0);
                ui.allocate_ui_with_layout(
                    Vec2::new(bar_width, Self::LIMIT_ROW_HEIGHT),
                    Layout::top_down(Align::Min),
                    |ui| {
                        let preset_labels = match export.size_unit {
                            plan::SizeUnit::Megabyte => {
                                ["10 MB", "20 MB", "50 MB", t(self.lang, "no_limit")]
                            }
                            plan::SizeUnit::Mebibyte => {
                                ["10 MiB", "20 MiB", "50 MiB", t(self.lang, "no_limit")]
                            }
                        };
                        let (picked, _response) = widgets::segmented_sized(
                            ui,
                            &preset_labels,
                            selected,
                            Self::LIMIT_ROW_HEIGHT,
                        );
                        if let Some(index) = picked {
                            let value = [0, 1, 2, 5][index];
                            if value != export.limit {
                                export.limit = value;
                                changed = true;
                            }
                        }
                    },
                );
                changed |= self.mb_field(ui, mb_width, active, &mut export);
            });
        });
        self.commit_export_edit(before, export, changed)
    }

    /// The typed size cap in the selected unit: the unit is a suffix, the number
    /// is a clipped text edit, so a long entry can never widen the row.
    /// Focusing it selects everything for an instant overwrite, and only
    /// digits get through.
    fn mb_field(
        &mut self,
        ui: &mut egui::Ui,
        width: f32,
        active: bool,
        export: &mut ExportSettings,
    ) -> bool {
        let palette = Palette::get(ui);
        let ink = if active { palette.accent } else { palette.text };
        let id = ui.make_persistent_id("mb_limit_edit");
        let value = export.custom_mb.round() as i64;
        let unit_label = export.size_unit.suffix();
        let mut text = ui
            .data(|data| data.get_temp::<String>(id))
            .unwrap_or_else(|| value.to_string());
        let mut changed = false;
        egui::Frame::new()
            .fill(if active {
                palette.accent_tint
            } else {
                palette.raised.gamma_multiply(0.45)
            })
            // Square: the number + suffix is a bare field, not a pill.
            .corner_radius(0)
            .inner_margin(egui::Margin::symmetric(8, 4))
            .show(ui, |ui| {
                ui.set_width(width - 16.0);
                ui.set_height(Self::LIMIT_ROW_HEIGHT - 8.0);
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    // Reads as `20 MB` or `20 MiB`: no brackets, just the number
                    // and its unit, centred in the field.
                    let unit = if active {
                        palette.accent
                    } else {
                        palette.muted
                    };
                    let suffix_font = FontId::proportional(11.0);
                    let mono = ui
                        .style()
                        .text_styles
                        .get(&egui::TextStyle::Monospace)
                        .cloned()
                        .unwrap_or_else(|| FontId::monospace(12.0));
                    let number_width = ui
                        .painter()
                        .layout_no_wrap(text.clone(), mono, ink)
                        .size()
                        .x;
                    let suffix_width = ui
                        .painter()
                        .layout_no_wrap(unit_label.to_owned(), suffix_font.clone(), unit)
                        .size()
                        .x;
                    let group = number_width + 4.0 + suffix_width + 12.0;
                    let lead = ((ui.available_width() - group) / 2.0).max(0.0);
                    ui.add_space(lead);
                    let response = ui.add(
                        egui::TextEdit::singleline(&mut text)
                            .id(id)
                            .frame(false)
                            .clip_text(true)
                            .char_limit(4)
                            .margin(egui::Margin::ZERO)
                            .text_color(ink)
                            .font(egui::TextStyle::Monospace)
                            .desired_width(number_width + 2.0),
                    );
                    ui.label(RichText::new(unit_label).size(11.0).color(unit));
                    if response.gained_focus() {
                        let mut state =
                            egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
                        state
                            .cursor
                            .set_char_range(Some(egui::text::CCursorRange::two(
                                egui::text::CCursor::default(),
                                egui::text::CCursor::new(text.chars().count()),
                            )));
                        state.store(ui.ctx(), response.id);
                    }
                    if response.changed() {
                        text.retain(|c| c.is_ascii_digit());
                        if let Ok(parsed) = text.parse::<u32>() {
                            let clamped = f64::from(parsed.clamp(1, 2000));
                            if (export.custom_mb - clamped).abs() > 0.01 {
                                export.custom_mb = clamped;
                                changed = true;
                            }
                            // Any typed value is the custom cap, even when it
                            // repeats the number that was already stored.
                            if export.limit != 4 {
                                export.limit = 4;
                                changed = true;
                            }
                        }
                    }
                    // Unfocused, the field mirrors the stored value again.
                    if !response.has_focus() {
                        text = value.to_string();
                    }
                });
            });
        ui.data_mut(|data| data.insert_temp(id, text));
        changed
    }

    fn codec_field(&mut self, ui: &mut egui::Ui, width: f32) -> bool {
        let options = ["H.264", "HEVC", "AV1"];
        let descriptions = [
            t(self.lang, "codec_desc_h264"),
            t(self.lang, "codec_desc_hevc"),
            t(self.lang, "codec_desc_av1"),
        ];
        let before = self.settings.export.effective();
        let mut export = before;
        let mut changed = false;
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            field_label(ui, t(self.lang, "codec"));
            let selected = match export.codec {
                VideoCodec::H264 => 0,
                VideoCodec::Hevc => 1,
                VideoCodec::Av1 => 2,
            };
            let mut value = selected;
            let palette = Palette::get(ui);
            widgets::combo(ui, "codec_combo", options[selected], width, 30.0, |ui| {
                // Codec descriptions live only in this popup, never in the
                // main export panel. A little extra width keeps the Polish
                // descriptions readable instead of crushing them into the
                // narrow two-column button.
                ui.set_min_width(300.0);
                for (index, label) in options.iter().enumerate() {
                    let response = widgets::choice(ui, label, value == index);
                    let description = ui.add(
                        egui::Label::new(
                            RichText::new(descriptions[index])
                                .size(10.0)
                                .color(palette.muted),
                        )
                        .sense(egui::Sense::click()),
                    );
                    if response.clicked() || description.clicked() {
                        value = index;
                        ui.close();
                    }
                }
            });
            if value != selected {
                export.codec = match value {
                    1 => VideoCodec::Hevc,
                    2 => VideoCodec::Av1,
                    _ => VideoCodec::H264,
                };
                changed = true;
            }
        });
        self.commit_export_edit(before, export, changed)
    }

    fn engine_field(&mut self, ui: &mut egui::Ui, width: f32) -> bool {
        let options = [
            t(self.lang, "gpu_hq"),
            t(self.lang, "gpu_fast"),
            t(self.lang, "cpu_hq"),
            t(self.lang, "cpu_fast"),
        ];
        let before = self.settings.export.effective();
        let mut export = before;
        let mut changed = false;
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            field_label(ui, t(self.lang, "engine"));
            widgets::combo(
                ui,
                "engine_combo",
                options[export.engine],
                width,
                30.0,
                |ui| {
                    for (index, label) in options.iter().enumerate() {
                        changed |= select_value(ui, &mut export.engine, index, label);
                    }
                },
            );
        });
        self.commit_export_edit(before, export, changed)
    }

    fn format_field(&mut self, ui: &mut egui::Ui, width: f32) -> bool {
        let labels = [
            "MP4 (universal)",
            "MKV (low overhead)",
            "M4A (AAC)",
            "Opus (smallest)",
            "MP3",
        ];
        let before = self.settings.export.effective();
        let mut export = before;
        let mut changed = false;
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            field_label(ui, t(self.lang, "format"));
            widgets::combo(
                ui,
                "format_combo",
                labels[export.format],
                width,
                30.0,
                |ui| {
                    for (index, label) in labels.iter().enumerate() {
                        changed |= select_value(ui, &mut export.format, index, label);
                    }
                },
            );
        });
        self.commit_export_edit(before, export, changed)
    }

    /// Track ordinals the user picked for the export. `None` keeps the
    /// engine defaults (first track on re-encode, everything on a remux).
    /// A single track stays on those defaults while it is checked at
    /// 100%, so the 5.1 downmix and the plain copy are untouched; muting
    /// it or moving its level is passed through explicitly.
    pub(super) fn selected_audio_streams(&self) -> Option<Vec<u32>> {
        let video = self.video.as_ref()?;
        let selection = self.audio_track_selection.as_ref()?;
        let streams = &video.info.audio_streams;
        if selection.len() != streams.len() {
            return None;
        }
        let selected: Vec<u32> = streams
            .iter()
            .zip(selection.iter())
            .filter(|(_, on)| **on)
            .map(|(stream, _)| stream.ordinal)
            .collect();
        if streams.len() < 2 && selected.len() == streams.len() {
            let gain = self
                .audio_track_gains
                .as_deref()
                .and_then(|gains| gains.first())
                .copied()
                .unwrap_or(100.0);
            if (gain - 100.0).abs() <= 0.01 {
                return None;
            }
        }
        Some(selected)
    }

    /// Volume percents aligned with `selected_audio_streams` (checked
    /// tracks only, in stream order). `None` when no selection applies
    /// or no gains are kept â€” the export then leaves levels untouched.
    pub(super) fn selected_audio_gains(&self) -> Option<Vec<f32>> {
        let video = self.video.as_ref()?;
        let selection = self.audio_track_selection.as_ref()?;
        let gains = self.audio_track_gains.as_ref()?;
        let streams = &video.info.audio_streams;
        if selection.len() != streams.len() || gains.len() != streams.len() {
            return None;
        }
        Some(
            selection
                .iter()
                .zip(gains.iter())
                .filter(|(on, _)| **on)
                .map(|(_, gain)| *gain)
                .collect(),
        )
    }

    /// The layout the checked tracks will actually get. Audio-only
    /// containers (M4A/Opus/MP3) hold a single stream, so they always mix;
    /// the toggle the user picked applies to video exports and is kept
    /// untouched for when the format switches back.
    pub(super) fn effective_audio_mode(&self) -> AudioTrackMode {
        if self.is_audio_export() {
            AudioTrackMode::Mix
        } else {
            self.audio_track_mode
        }
    }

    /// Total audio bitrate budget (kbps) behind the bitrate indicator in
    /// the audio card. Zero when nothing re-encodes audio yet â€” a remux
    /// copy keeps the source bitrates, which the plan does not budget, so
    /// only a mix (which re-encodes over a copied video) reports one.
    fn audio_bitrate_total_kbps(&self) -> i32 {
        if self.is_audio_export() {
            return self.audio_plan.as_ref().map_or(0, |plan| plan.audio_kbps);
        }
        let Some(plan) = &self.plan else {
            return 0;
        };
        if plan.is_remux {
            let selected = self
                .selected_audio_streams()
                .map_or(1, |streams| streams.len());
            if self.effective_audio_mode() == AudioTrackMode::Mix && selected > 1 {
                plan.audio_kbps
            } else {
                0
            }
        } else {
            plan.audio_kbps
        }
    }

    /// The audio controls beside the export fields: a compact info line
    /// (selection, bitrate, layout) with a row per track - one track gets
    /// the same toggle and level slider as many - and clips without
    /// audio a single muted note, so the band never shouts about
    /// controls that do not apply.
    fn audio_controls(&mut self, ui: &mut egui::Ui) {
        let palette = Palette::get(ui);
        let lang = self.lang;
        theme::surface(ui)
            .fill(egui::Color32::TRANSPARENT)
            .corner_radius(0)
            .stroke(egui::Stroke::NONE)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let streams = self
                    .video
                    .as_ref()
                    .map(|video| video.info.audio_streams.clone())
                    .unwrap_or_default();
                let multi = streams.len() >= 2;
                // One track keeps the same row as many: it can be muted
                // and levelled like any other, so the state is kept for
                // every clip that has audio.
                if !streams.is_empty()
                    && self
                        .audio_track_selection
                        .as_ref()
                        .map(|selection| selection.len())
                        != Some(streams.len())
                {
                    self.audio_track_selection =
                        Some(crate::gallery::default_track_selection(&streams));
                }
                if !streams.is_empty()
                    && self.audio_track_gains.as_ref().map(|gains| gains.len())
                        != Some(streams.len())
                {
                    self.audio_track_gains = Some(vec![100.0; streams.len()]);
                }

                // The bitrate budget rides in the header now (`Audio
                // tracks · 96 kbps`), keeping the card one line shorter.
                let selected_count = self
                    .audio_track_selection
                    .as_ref()
                    .map_or(1, |selection| selection.iter().filter(|on| **on).count());
                let bitrate_text = audio_bitrate_split(
                    self.audio_bitrate_total_kbps(),
                    selected_count,
                    self.effective_audio_mode(),
                )
                .map(|(total, per_track)| match per_track {
                    Some(per) => {
                        format!("{total} kbps \u{00b7} {selected_count}\u{00d7}{per} kbps")
                    }
                    None => t(lang, "audio_bitrate_mix").replace("{kbps}", &total.to_string()),
                });
                let gains_reset_needed = self
                    .audio_track_gains
                    .as_ref()
                    .is_some_and(|gains| gains.iter().any(|gain| (gain - 100.0).abs() > 0.01));
                let mut select_all = false;
                let mut select_none = false;
                let mut reset_gains = false;
                if streams.is_empty() {
                    ui.label(
                        RichText::new(t(lang, "audio_no_track"))
                            .size(11.5)
                            .color(palette.muted),
                    );
                    return;
                }

                // No title: the line states what the export will carry, so
                // the band stays flat like the fields beside it.
                let mode_text = match self.effective_audio_mode() {
                    AudioTrackMode::Mix => t(lang, "audio_mix_one"),
                    AudioTrackMode::Separate => t(lang, "audio_keep_separate"),
                };
                let mut info = String::new();
                info.push_str(&format!("{}/{} \u{00b7} ", selected_count, streams.len()));
                if let Some(bitrate) = &bitrate_text {
                    info.push_str(&format!("{bitrate} \u{00b7} "));
                }
                info.push_str(mode_text);
                ui.horizontal(|ui| {
                    ui.add(
                        egui::Label::new(RichText::new(info).size(11.5).color(palette.text))
                            .truncate(),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        // Right-to-left: `None` lands on the right edge,
                        // then `All`, then `Reset levels` (only while
                        // some gain is off 100%). All/None only make
                        // sense with several tracks.
                        if multi {
                            if widgets::bar_text_button(ui, t(lang, "audio_none"), 22.0)
                                .on_hover_text(t(lang, "audio_select_none_hint"))
                                .clicked()
                            {
                                select_none = true;
                            }
                            if widgets::bar_text_button(ui, t(lang, "all"), 22.0)
                                .on_hover_text(t(lang, "audio_select_all_hint"))
                                .clicked()
                            {
                                select_all = true;
                            }
                        }
                        if gains_reset_needed
                            && widgets::bar_text_button(ui, t(lang, "preview_reset_levels"), 22.0)
                                .clicked()
                        {
                            reset_gains = true;
                        }
                    });
                });
                ui.add_space(4.0);

                let mut changed = false;
                let mut selection_changed = false;
                if select_all {
                    // The same defaults a fresh clip opens with: every
                    // track on, except the System output mix when
                    // separate app tracks exist (it would double them).
                    self.audio_track_selection =
                        Some(crate::gallery::default_track_selection(&streams));
                    changed = true;
                    selection_changed = true;
                }
                if select_none {
                    self.audio_track_selection = Some(vec![false; streams.len()]);
                    changed = true;
                    selection_changed = true;
                }
                let mut gains_changed = false;
                if reset_gains {
                    if let Some(gains) = self.audio_track_gains.as_mut() {
                        gains.iter_mut().for_each(|gain| *gain = 100.0);
                    }
                    changed = true;
                    gains_changed = true;
                }
                // Percent column width, sized on the widest value so
                // the slider never jumps while dragging (the gallery
                // popover measures the same way).
                let pct_font = egui::FontId::monospace(11.5);
                let pct_width = ui
                    .painter()
                    .layout_no_wrap("200%".to_owned(), pct_font.clone(), palette.text)
                    .size()
                    .x;
                for (index, stream) in streams.iter().enumerate() {
                    let mut checked = self.audio_track_selection.as_ref().unwrap()[index];
                    let mut gain = self.audio_track_gains.as_ref().unwrap()[index];
                    let label_text = audio_track_label(stream);
                    let dominant = self.gallery.track_dominant_color(stream);
                    let mut toggled = false;
                    let mut released = false;
                    let mut gain_reset = false;
                    // Borderless row like the gallery mixer: the whole
                    // left zone (coloured checkbox, icon, name) toggles
                    // the track; the volume slider zone stays separate,
                    // so dragging a volume never toggles. Icon and name
                    // fade while the track is off; the slider greys out.
                    let (row_rect, row_response) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), 26.0),
                        egui::Sense::hover(),
                    );
                    if row_response.hovered() {
                        ui.painter().rect_filled(
                            row_rect,
                            egui::CornerRadius::same(6),
                            egui::Color32::from_white_alpha(12),
                        );
                    }
                    ui.scope_builder(
                        egui::UiBuilder::new()
                            .max_rect(row_rect)
                            .layout(egui::Layout::left_to_right(egui::Align::Center)),
                        |ui| {
                            ui.spacing_mut().item_spacing.x = 7.0;
                            let label_galley = ui.painter().layout_no_wrap(
                                label_text.clone(),
                                egui::FontId::proportional(13.0),
                                palette.text,
                            );
                            let zone_w = 18.0 + 7.0 + 20.0 + 7.0 + label_galley.size().x;
                            let (zone_rect, zone_response) = ui.allocate_exact_size(
                                egui::vec2(zone_w, 26.0),
                                egui::Sense::click(),
                            );
                            if zone_response.clicked() {
                                checked = !checked;
                                toggled = true;
                            }
                            if zone_response.hovered() {
                                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                            }
                            ui.set_opacity(if checked { 1.0 } else { 0.45 });
                            let painter = ui.painter();
                            let center_y = zone_rect.center().y;
                            let box_rect = egui::Rect::from_center_size(
                                egui::pos2(zone_rect.min.x + 9.0, center_y),
                                egui::Vec2::splat(18.0),
                            );
                            widgets::paint_colored_check(
                                painter,
                                box_rect,
                                checked,
                                dominant,
                                zone_response.hovered(),
                                &palette,
                            );
                            let icon_rect = egui::Rect::from_center_size(
                                egui::pos2(zone_rect.min.x + 18.0 + 7.0 + 10.0, center_y),
                                egui::Vec2::splat(20.0),
                            );
                            self.gallery.paint_track_icon_styled(
                                painter,
                                stream,
                                icon_rect,
                                palette.text,
                            );
                            painter.galley(
                                egui::pos2(
                                    zone_rect.min.x + 18.0 + 7.0 + 20.0 + 7.0,
                                    center_y - label_galley.size().y * 0.5,
                                ),
                                label_galley,
                                palette.text,
                            );
                            ui.set_opacity(1.0);
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    let pct_color =
                                        if checked { palette.text } else { palette.muted };
                                    let galley = ui.painter().layout_no_wrap(
                                        format!("{gain:.0}%"),
                                        pct_font.clone(),
                                        pct_color,
                                    );
                                    let (pct_rect, _) = ui.allocate_exact_size(
                                        egui::vec2(pct_width, galley.size().y),
                                        egui::Sense::hover(),
                                    );
                                    ui.painter().galley(pct_rect.min, galley, pct_color);
                                    ui.add_enabled_ui(checked, |ui| {
                                        let slider = widgets::track_slider(
                                            ui, &mut gain, 0.0, 200.0, 104.0, dominant, !checked,
                                        );
                                        if slider.drag_stopped() {
                                            released = true;
                                        }
                                        if slider.double_clicked() {
                                            gain = 100.0;
                                            gain_reset = true;
                                        }
                                        slider.on_hover_text(t(lang, "preview_gain_reset_hint"));
                                    });
                                },
                            );
                        },
                    );
                    self.audio_track_selection.as_mut().unwrap()[index] = checked;
                    self.audio_track_gains.as_mut().unwrap()[index] = gain;
                    if toggled {
                        selection_changed = true;
                        changed = true;
                    }
                    if released || gain_reset {
                        gains_changed = true;
                        changed = true;
                    }
                }
                if crate::gallery::selection_doubles_system(
                    &streams,
                    self.audio_track_selection.as_ref().unwrap(),
                ) {
                    ui.label(
                        RichText::new(t(lang, "tracks_system_double"))
                            .size(11.0)
                            .color(palette.muted),
                    );
                }

                let selected = self
                    .audio_track_selection
                    .as_ref()
                    .unwrap()
                    .iter()
                    .filter(|on| **on)
                    .count();
                if selected > 1 {
                    ui.add_space(6.0);
                    if self.is_audio_export() {
                        // One stream is all the format can hold; say so
                        // instead of offering a toggle it cannot honour.
                        ui.label(
                            RichText::new(t(lang, "audio_mix_hint"))
                                .size(10.5)
                                .color(palette.muted),
                        );
                    } else {
                        field_label(ui, t(lang, "audio_mode"));
                        let selected = match self.audio_track_mode {
                            AudioTrackMode::Mix => 0,
                            AudioTrackMode::Separate => 1,
                        };
                        let (picked, mode_response) = widgets::segmented(
                            ui,
                            &[t(lang, "audio_mix_one"), t(lang, "audio_keep_separate")],
                            Some(selected),
                        );
                        // The mode description rides in the tooltip now,
                        // keeping the card a line shorter.
                        let hint_key = match self.audio_track_mode {
                            AudioTrackMode::Mix => "audio_mix_hint",
                            AudioTrackMode::Separate => "audio_separate_hint",
                        };
                        mode_response.on_hover_text(t(lang, hint_key));
                        if let Some(index) = picked {
                            let mode = if index == 0 {
                                AudioTrackMode::Mix
                            } else {
                                AudioTrackMode::Separate
                            };
                            if mode != self.audio_track_mode {
                                self.audio_track_mode = mode;
                                changed = true;
                            }
                        }
                    }
                }
                if changed {
                    self.plan_dirty = true;
                }
                if selection_changed || gains_changed {
                    // Hear the new selection/gains at once: an unchecked
                    // track goes silent mid-playback (and a fully
                    // unchecked clip runs mute) instead of the preview
                    // playing everything until the export, and a slider
                    // release lands at its new level. No session while
                    // paused â€” the next play starts with this mix anyway.
                    let tracks = preview_track_mix(
                        &streams,
                        self.audio_track_selection.as_deref(),
                        self.audio_track_gains.as_deref(),
                    );
                    self.player.set_audio_tracks(tracks);
                }
            });
    }

    /// Compact quality line inside the Export card, directly above
    /// the Export button: resolution, fps, codec bitrate and bppf,
    /// the plan's verdict beside it, and at most one hint line under
    /// it (fallback reason first, then HDR, codec hint, tip, cap).
    fn quality_summary(&mut self, ui: &mut egui::Ui) {
        let palette = Palette::get(ui);
        ui.spacing_mut().item_spacing.y = 3.0;
        if self.video.is_none() {
            ui.label(
                RichText::new(t(self.lang, "select_video"))
                    .size(11.0)
                    .color(palette.muted),
            );
            return;
        }
        if self.is_audio_export() {
            if let Some(audio) = &self.audio_plan {
                ui.label(
                    RichText::new(format!(
                        "{} · {} kb/s · {:.1} s",
                        audio.format.to_uppercase(),
                        audio.audio_kbps,
                        audio.duration_s
                    ))
                    .size(11.0)
                    .color(palette.muted),
                );
            } else {
                ui.label(
                    RichText::new(t(self.lang, "analyzing"))
                        .size(11.0)
                        .color(palette.muted),
                );
            }
            return;
        }
        if let Some(error) = &self.plan_error {
            ui.label(RichText::new(error).size(11.0).color(palette.danger));
            return;
        }
        let Some(plan) = &self.plan else {
            ui.label(
                RichText::new(t(self.lang, "analyzing"))
                    .size(11.0)
                    .color(palette.muted),
            );
            return;
        };
        let raw = parse_hex_color(&plan.quality.color);
        let verdict_color = if palette.dark {
            raw
        } else {
            icons::lerp_color(raw, palette.text, 0.63)
        };
        // The numbers a normal user never needs: they live behind the (i)
        // toggle, so the front of the bar stays two short phrases.
        let details = if plan.is_remux {
            format!(
                "{}×{} · {:.0} FPS · Remux",
                plan.out_width, plan.out_height, plan.out_fps
            )
        } else {
            format!(
                "{}×{} · {:.0} FPS · {} · {} kb/s · {:.4} bppf",
                plan.out_width,
                plan.out_height,
                plan.out_fps,
                plan.codec.upper(),
                plan.video_kbps,
                plan.quality.bppf
            )
        };
        // One hint line at most, most important first.
        let hint: Option<(String, Color32)> =
            if let Some(reason) = plan.fallback_reason.as_ref().filter(|_| plan.is_fallback) {
                Some((reason.clone(), palette.accent))
            } else if plan.hdr_tonemapped || plan.hdr_untouched {
                let key = if plan.hdr_tonemapped {
                    "hdr_tonemapped"
                } else {
                    "hdr_untouched"
                };
                let color = if plan.hdr_untouched {
                    palette.danger
                } else {
                    palette.accent
                };
                Some((t(self.lang, key).to_owned(), color))
            } else if let Some(key) = codec_hint(plan.codec, plan.quality.bppf, plan.is_remux) {
                Some((
                    t(self.lang, key).to_owned(),
                    palette.accent.gamma_multiply(0.9),
                ))
            } else if !plan.is_remux && !plan.quality.tip.is_empty() {
                Some((plan.quality.tip.clone(), palette.accent.gamma_multiply(0.9)))
            } else if plan.bitrate_capped && !plan.is_remux {
                Some((t(self.lang, "limit_capped").to_owned(), palette.muted))
            } else if plan.is_remux && !plan.quality.description.is_empty() {
                Some((plan.quality.description.clone(), palette.muted))
            } else {
                None
            };
        // The bar wears its own verdict as a wash: a pale tint of the state
        // colour across the whole width, so a glance reads "green = fine",
        // "yellow = good enough", "orange = slow down" before any word is
        // read. The 3 px band on the outer left edge repeats it at full
        // strength.
        let band_color = if palette.dark { verdict_color } else { raw };
        let wash = if palette.dark { 0.16 } else { 0.14 };
        let glass_tint = if palette.dark {
            let ink = Color32::from_rgb(24, 26, 33);
            let tinted = icons::lerp_color(ink, band_color, wash);
            Color32::from_rgba_unmultiplied(tinted.r(), tinted.g(), tinted.b(), 216)
        } else {
            let paper = Color32::from_rgb(250, 250, 253);
            let tinted = icons::lerp_color(paper, band_color, wash);
            Color32::from_rgba_unmultiplied(tinted.r(), tinted.g(), tinted.b(), 236)
        };
        // The advice is body copy, not a link: it borrows the text colour
        // with a little of the state colour, so it reads as prose under the
        // verdict instead of a blue hyperlink.
        let advice_color = icons::lerp_color(palette.text, band_color, 0.18);
        let details_open = ui
            .data(|data| data.get_temp::<bool>(egui::Id::new("quality_details_open")))
            .unwrap_or(false);
        let mut toggle_details = false;
        ui.add_space(4.0);
        // The bar keeps no margin under it: the actions sit right against it.
        ui.spacing_mut().item_spacing.y = 0.0;
        let bar = egui::Frame::new()
            .fill(glass_tint)
            .corner_radius(0)
            .inner_margin(egui::Margin {
                left: 10,
                right: 8,
                top: 4,
                bottom: 3,
            })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                // The row is exactly the badge's height: no tall invisible
                // control pushing the text off centre.
                ui.spacing_mut().interact_size.y = 17.0;
                ui.spacing_mut().item_spacing = Vec2::new(6.0, 2.0);
                // Everything hangs off the left edge in one line: verdict,
                // the (i) that hides the numbers, then the advice.
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    verdict_badge(ui, &plan.quality.label, verdict_color);
                    if self.plan_rx.is_some() {
                        ui.spinner();
                    }
                    if info_dot(ui, verdict_color, details_open, &details) {
                        toggle_details = true;
                    }
                    if let Some((text, _color)) = hint {
                        ui.add(
                            egui::Label::new(RichText::new(text).size(11.0).color(advice_color))
                                .truncate(),
                        );
                    }
                });
                if details_open {
                    ui.add(
                        egui::Label::new(RichText::new(details).size(10.5).color(palette.muted))
                            .truncate(),
                    );
                }
            });
        if toggle_details {
            ui.data_mut(|data| {
                data.insert_temp(egui::Id::new("quality_details_open"), !details_open)
            });
        }
        // Painted outside the frame, against the sheet's own left edge, so the
        // band reaches the bar's first pixel instead of sitting in its padding.
        let rect = bar.response.rect;
        ui.painter().rect_filled(
            Rect::from_min_max(
                rect.left_top(),
                egui::pos2(rect.left() + 3.0, rect.bottom()),
            ),
            0,
            band_color,
        );
    }

    pub(super) fn error_window(&mut self, ctx: &egui::Context) {
        let Some((error, report)) = self.export_error.clone() else {
            return;
        };
        let lang = self.lang;
        let mut close = false;
        let mut copy = false;
        let mut open_logs = false;
        let palette = Palette::for_context(ctx, ctx.style().visuals.dark_mode);
        let modal = widgets::modal("export_error", palette).show(ctx, |ui| {
            ui.set_width(560.0);
            ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
            widgets::modal_header(ui, Icon::Warning, t(lang, "export_failed"), None);
            widgets::modal_body(ui, |ui| {
                let text = RichText::new(t(lang, "export_failed_hint"))
                    .size(11.5)
                    .color(palette.muted);
                ui.label(text);
                ui.add_space(6.0);
                egui::ScrollArea::vertical()
                    .max_height(300.0)
                    .auto_shrink([true, true])
                    .show(ui, |ui| {
                        let combined = format!(
                            "{error}

{report}"
                        );
                        let mut shown = combined.as_str();
                        ui.scope(|ui| {
                            let visuals = ui.visuals_mut();
                            visuals.extreme_bg_color = theme::modal::field(palette);
                            visuals.text_edit_bg_color = Some(theme::modal::field(palette));
                            visuals.override_text_color = Some(palette.text);
                            for widget in [
                                &mut visuals.widgets.inactive,
                                &mut visuals.widgets.hovered,
                                &mut visuals.widgets.active,
                                &mut visuals.widgets.open,
                            ] {
                                widget.bg_stroke = Stroke::NONE;
                                widget.corner_radius = CornerRadius::ZERO;
                            }
                            ui.add(
                                egui::TextEdit::multiline(&mut shown)
                                    .font(egui::TextStyle::Monospace)
                                    .desired_width(f32::INFINITY)
                                    .desired_rows(12)
                                    .code_editor(),
                            );
                        });
                    });
                ui.add_space(6.0);
                ui.label(
                    RichText::new(crate::log::directory().display().to_string())
                        .size(10.5)
                        .color(palette.muted),
                );
            });
            let clicked = widgets::modal_actions(
                ui,
                &[
                    widgets::ModalAction::new(Icon::Close, t(lang, "close"), BtnKind::Secondary),
                    widgets::ModalAction::new(
                        Icon::Copy,
                        t(lang, "copy_report"),
                        BtnKind::Secondary,
                    ),
                    widgets::ModalAction::new(
                        Icon::Folder,
                        t(lang, "open_logs"),
                        BtnKind::Secondary,
                    ),
                ],
            );
            close = clicked == Some(0);
            copy = clicked == Some(1);
            open_logs = clicked == Some(2);
        });
        if copy {
            ui_copy(
                ctx,
                &format!(
                    "{error}

{report}"
                ),
            );
            self.show_toast_kind(ToastKind::Success, t(lang, "report_copied"));
        }
        if open_logs {
            let _ = crate::shell::open_folder(&crate::log::directory());
        }
        if close || modal.should_close() {
            self.export_error = None;
        }
    }

    pub(super) fn cleanup_window(&mut self, ctx: &egui::Context) {
        let Some(Cleanup::Ask(request)) = &self.cleanup else {
            return;
        };
        let filename = Path::new(&request.original.path)
            .file_name()
            .unwrap_or_default()
            .to_string_lossy();
        let lang = self.lang;
        let mut keep = false;
        let mut recycle = false;
        let palette = Palette::for_context(ctx, ctx.style().visuals.dark_mode);
        let modal = widgets::modal("original_cleanup", palette).show(ctx, |ui| {
            ui.set_width(365.0);
            ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
            widgets::modal_header(ui, Icon::Trash, t(lang, "original_cleanup_title"), None);
            widgets::modal_body(ui, |ui| {
                egui::Frame::new()
                    .fill(theme::modal::field(palette))
                    .corner_radius(CornerRadius::same(theme::modal::RADIUS))
                    .inner_margin(egui::Margin::symmetric(10, 8))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.add(
                            egui::Label::new(RichText::new(filename.as_ref()).strong()).truncate(),
                        );
                    });
                ui.add_space(8.0);
                ui.label(t(lang, "original_cleanup_prompt"));
            });
            let clicked = widgets::modal_actions(
                ui,
                &[
                    widgets::ModalAction::new(
                        Icon::Trash,
                        t(lang, "recycle_original"),
                        BtnKind::DangerStrong,
                    ),
                    widgets::ModalAction::new(
                        Icon::Check,
                        t(lang, "keep_original"),
                        BtnKind::Secondary,
                    ),
                ],
            );
            recycle = clicked == Some(0);
            keep = clicked == Some(1);
        });
        if recycle {
            if let Some(Cleanup::Ask(request)) = self.cleanup.take() {
                self.recycle_original(request);
            }
        } else if keep || modal.should_close() {
            self.cleanup = None;
        }
    }

    pub(super) fn toast_window(&mut self, ctx: &egui::Context) {
        let Some((message, created, kind)) = &self.toast else {
            return;
        };
        if created.elapsed() > Duration::from_secs(4) {
            self.toast = None;
            return;
        }
        let kind = *kind;
        // Long paths give up their middle directories, not the ends.
        let text = widgets::elide_middle(message, 58);
        // Bottom-right, floating just above the bottom bar: the top of
        // the window carries the navigation and toolbars in both views,
        // while the corner above the transport bar stays free.
        egui::Area::new(egui::Id::new("toast"))
            .anchor(Align2::RIGHT_BOTTOM, Vec2::new(-16.0, -62.0))
            .order(egui::Order::Tooltip)
            .show(ctx, |ui| {
                let palette = Palette::get(ui);
                // Dark translucent card with no outline: the shadow and
                // the coloured status disc carry the separation.
                let fill = Color32::from_rgb(26, 26, 31).gamma_multiply(0.94);
                egui::Frame::new()
                    .fill(fill)
                    .stroke(Stroke::NONE)
                    .corner_radius(theme::modal::RADIUS)
                    .inner_margin(egui::Margin::symmetric(14, 11))
                    .shadow(egui::epaint::Shadow {
                        offset: [0, 8],
                        blur: 22,
                        spread: 1,
                        color: Color32::from_black_alpha(140),
                    })
                    .show(ui, |ui| {
                        ui.set_max_width(360.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing = Vec2::new(10.0, 4.0);
                            // Status disc: red for an error, green for a
                            // success, blue for plain information.
                            let (disc_color, glyph) = match kind {
                                ToastKind::Error => (palette.danger, "!"),
                                ToastKind::Success => (palette.good, ""),
                                ToastKind::Info => (palette.accent, "i"),
                            };
                            let (badge, _) =
                                ui.allocate_exact_size(Vec2::splat(22.0), Sense::hover());
                            let painter = ui.painter();
                            painter.circle_filled(badge.center(), 11.0, disc_color);
                            if kind == ToastKind::Success {
                                let c = badge.center();
                                painter.add(egui::Shape::line(
                                    vec![
                                        egui::pos2(c.x - 4.5, c.y + 0.5),
                                        egui::pos2(c.x - 1.5, c.y + 3.2),
                                        egui::pos2(c.x + 4.5, c.y - 3.2),
                                    ],
                                    Stroke::new(2.0_f32, Color32::WHITE),
                                ));
                            } else {
                                painter.text(
                                    badge.center(),
                                    Align2::CENTER_CENTER,
                                    glyph,
                                    FontId::proportional(13.0),
                                    Color32::WHITE,
                                );
                            }
                            ui.label(
                                RichText::new(text)
                                    .size(13.0)
                                    .color(Color32::from_rgb(238, 238, 242)),
                            );
                        });
                    });
            });
        ctx.request_repaint_after(Duration::from_millis(200));
    }
}

/// Display name of one audio stream: its title, or the codec and channel
/// count when the recorder left the title empty.
fn audio_track_label(stream: &cutgut::plan::AudioStreamInfo) -> String {
    if stream.title.trim().is_empty() {
        format!("{} · {}ch", stream.codec.to_uppercase(), stream.channels)
    } else {
        stream.title.clone()
    }
}

/// How the base audio rate lands on `selected` checked tracks. Separate
/// tracks each keep that full rate, so the displayed total is their sum;
/// a mix has one stream and keeps the base rate. `None` when there is no
/// budget or nothing is selected.
pub(super) fn audio_bitrate_split(
    base_kbps: i32,
    selected: usize,
    mode: AudioTrackMode,
) -> Option<(i32, Option<i32>)> {
    if base_kbps <= 0 || selected == 0 {
        return None;
    }
    let per_track = (mode == AudioTrackMode::Separate && selected > 1).then_some(base_kbps);
    let total = per_track.map_or(base_kbps, |rate| rate.saturating_mul(selected as i32));
    Some((total, per_track))
}

/// Tracks the editor preview should actually sound: the checked ones,
/// each at its card gain (100% when no gains are kept), summed by the
/// player. `None` (no selection yet, or a single track left at its
/// default) keeps the plain stream; an empty list means every track is
/// unchecked, and
/// the player runs the preview silent â€” what is not checked must not
/// be heard.
pub(super) fn preview_track_mix(
    streams: &[cutgut::plan::AudioStreamInfo],
    selection: Option<&[bool]>,
    gains: Option<&[f32]>,
) -> Option<crate::player::TrackMix> {
    let selection = selection?;
    if selection.len() != streams.len() {
        return None;
    }
    let mix: crate::player::TrackMix = streams
        .iter()
        .zip(selection.iter())
        .enumerate()
        .filter(|(_, (_, on))| **on)
        .map(|(index, (stream, _))| {
            (
                stream.ordinal,
                gains
                    .and_then(|gains| gains.get(index))
                    .copied()
                    .unwrap_or(100.0),
            )
        })
        .collect();
    // One track keeps the plain preview stream while it is checked at 100%:
    // only a mute or a level change needs the explicit mix.
    if streams.len() < 2
        && mix.len() == streams.len()
        && mix.iter().all(|(_, gain)| (gain - 100.0).abs() <= 0.01)
    {
        return None;
    }
    Some(mix)
}

/// Field caption: uppercase, a size up from the old tick label, with a
/// little air before the control.
fn field_label(ui: &mut egui::Ui, text: &str) {
    let palette = Palette::get(ui);
    ui.horizontal(|ui| {
        // A small inset keeps the label from hugging the control's edge.
        ui.add_space(7.0);
        ui.label(
            RichText::new(text.to_uppercase())
                .size(11.0)
                .strong()
                .color(palette.text),
        );
    });
    // The control sits directly under its label: no seam of empty space.
    ui.spacing_mut().item_spacing.y = 0.0;
}

/// The little `(i)` beside the verdict: a bare glyph, not a button, that
/// opens the technical line and shows it on hover as well.
fn info_dot(ui: &mut egui::Ui, tone: Color32, open: bool, details: &str) -> bool {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(15.0), Sense::click());
    let t = ui
        .ctx()
        .animate_bool(response.id.with("hover"), response.hovered() || open);
    let base = if open {
        tone
    } else {
        tone.gamma_multiply(0.72)
    };
    icons::paint(
        ui.painter(),
        Icon::Info,
        rect.shrink(1.0),
        icons::lerp_color(base, Color32::WHITE, t * 0.15),
        1.3,
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, details));
    response.clone().on_hover_text(details);
    response.clicked()
}

/// The quality verdict as a small chip filled with a wash of its own
/// colour, so it reads as a state badge and never touches the summary.
fn verdict_badge(ui: &mut egui::Ui, label: &str, tone: Color32) {
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), FontId::proportional(10.5), tone);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(galley.size().x + 14.0, 17.0), Sense::hover());
    ui.painter().rect_filled(
        rect,
        egui::CornerRadius::same(9),
        Color32::from_rgba_unmultiplied(tone.r(), tone.g(), tone.b(), 48),
    );
    ui.painter()
        .galley(rect.center() - galley.size() * 0.5, galley, tone);
}

/// Puts text on the system clipboard (egui keeps no state for this).
fn ui_copy(ctx: &egui::Context, text: &str) {
    ctx.copy_text(text.to_owned());
}

fn format_time(seconds: f64) -> String {
    let total = seconds.max(0.0);
    let minutes = (total / 60.0).floor() as u64;
    let secs = total - minutes as f64 * 60.0;
    format!("{minutes:02}:{secs:05.2}")
}

fn parse_hex_color(text: &str) -> Color32 {
    let hex = text.trim().trim_start_matches('#');
    if hex.len() == 6 {
        let r = u8::from_str_radix(&hex[0..2], 16).unwrap_or(160);
        let g = u8::from_str_radix(&hex[2..4], 16).unwrap_or(160);
        let b = u8::from_str_radix(&hex[4..6], 16).unwrap_or(160);
        Color32::from_rgb(r, g, b)
    } else {
        Color32::from_rgb(160, 160, 170)
    }
}

/// Decodes (once) the small preview of a background theme for the settings picker.
pub(super) fn preset_thumb(
    ctx: &egui::Context,
    cache: &mut std::collections::HashMap<&'static str, egui::TextureHandle>,
    preset: &theme::BackgroundPreset,
) -> Option<egui::TextureHandle> {
    if let Some(texture) = cache.get(preset.id) {
        return Some(texture.clone());
    }
    let bytes = preset.thumbnail()?;
    let image = image::load_from_memory_with_format(&bytes, image::ImageFormat::Jpeg).ok()?;
    let image = image.into_rgba8();
    let pixels = egui::ColorImage::from_rgba_unmultiplied(
        [image.width() as usize, image.height() as usize],
        image.as_raw(),
    );
    let texture = ctx.load_texture(preset.id, pixels, egui::TextureOptions::LINEAR);
    cache.insert(preset.id, texture.clone());
    Some(texture)
}

/// What the storage card asked for this frame.
#[derive(Default)]
pub(super) struct StorageActions {
    pub open_folder: bool,
    pub clean_up: bool,
}

pub(super) fn storage_usage_ui(
    ui: &mut egui::Ui,
    gallery: &Gallery,
    lang: Lang,
    pie: &mut bool,
    limit_gb: u32,
    folder: &str,
    heading: impl FnOnce(&mut egui::Ui),
) -> StorageActions {
    let palette = Palette::get(ui);
    let usage = gallery.usage(lang);
    let total: u64 = usage.iter().map(|item| item.size).sum();
    // The header carries the figures and the actions; the title block on the
    // left is the caller's, since only it knows what the card is about.
    let mut actions = StorageActions::default();
    ui.horizontal(|ui| {
        heading(ui);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if total > 0 {
                widgets::chart_toggle(ui, pie, lang);
                ui.add_space(6.0);
            }
            actions.clean_up =
                widgets::bar_text_button(ui, t(lang, "storage_clean_up"), 22.0).clicked();
            ui.add_space(2.0);
            storage_figures(ui, lang, total, limit_gb);
            ui.add_space(8.0);
            let (rect, response) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::click());
            let lit = response.hovered();
            icons::paint(
                ui.painter(),
                Icon::Folder,
                rect.shrink(3.0),
                if lit { palette.text } else { palette.muted },
                1.4,
            );
            actions.open_folder = response
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(format!("{}\n{folder}", t(lang, "storage_folder")))
                .clicked();
        });
    });

    if total == 0 {
        return actions;
    }

    // Hairline categories would be unreadable and unclickable on the strip, so
    // everything under a few percent is folded into one honest `Other` slice.
    const MIN_SHARE: f64 = 0.035;
    let other_label = t(lang, "other").to_owned();
    let mut shown = Vec::with_capacity(usage.len());
    let mut other_size = 0_u64;
    let mut other_count = 0_usize;
    for item in usage {
        if item.size > 0 && !shown.is_empty() && item.size as f64 / (total as f64) < MIN_SHARE {
            other_size += item.size;
            other_count += item.count;
        } else if item.size > 0 {
            shown.push(item);
        }
    }
    if other_size > 0 {
        shown.push(crate::gallery::CategoryUsage {
            name: other_label.clone(),
            size: other_size,
            count: other_count,
            color: egui::Color32::from_gray(132),
            game: None,
        });
    }

    let state_id = ui.make_persistent_id("storage_category");
    let previous = ui.data(|data| data.get_temp::<String>(state_id));
    let mut selected = shown
        .iter()
        .position(|item| Some(&item.name) == previous.as_ref())
        .unwrap_or(0);
    if *pie {
        if let Some(picked) = storage_pie_ui(ui, &shown, total, selected, state_id, gallery, lang) {
            ui.data_mut(|data| data.insert_temp(state_id, shown[picked].name.clone()));
        }
    } else {
        const ICON: f32 = 16.0;
        const ICON_INSET: f32 = 4.0;
        let (track, _) = ui.allocate_exact_size(
            Vec2::new(ui.available_width(), ICON + 2.0 * ICON_INSET),
            Sense::hover(),
        );
        let mut cumulative = 0_u64;
        let mut left = track.left();
        let mut hovered = None;
        let mut segments = Vec::with_capacity(shown.len());
        for (index, item) in shown.iter().enumerate() {
            cumulative += item.size;
            let right = track.left() + track.width() * (cumulative as f64 / total as f64) as f32;
            let rect = Rect::from_min_max(
                egui::pos2(left, track.top()),
                egui::pos2(right, track.bottom()),
            );
            left = right;
            let response = ui
                .interact(rect, state_id.with(("segment", &item.name)), Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            if response.clicked() {
                selected = index;
                ui.data_mut(|data| data.insert_temp(state_id, item.name.clone()));
            }
            if response.hovered() {
                hovered = Some(index);
            }
            segments.push((rect, response));
        }

        let active = hovered.unwrap_or(selected);
        let painter = ui.painter();
        // One seamless strip: no trough, no seams, and only the outer ends are
        // rounded, so it reads as a single measure rather than a row of pills.
        for (index, (item, (segment, response))) in shown.iter().zip(segments).enumerate() {
            let emphasis =
                ui.ctx()
                    .animate_bool_with_time(state_id.with(&item.name), active == index, 0.15);
            let last = index + 1 == shown.len();
            let corner = if shown.len() == 1 {
                egui::CornerRadius::same(4)
            } else if index == 0 {
                egui::CornerRadius {
                    nw: 4,
                    sw: 4,
                    ..egui::CornerRadius::ZERO
                }
            } else if last {
                egui::CornerRadius {
                    ne: 4,
                    se: 4,
                    ..egui::CornerRadius::ZERO
                }
            } else {
                egui::CornerRadius::ZERO
            };
            let fill = icons::lerp_color(muted_share(item.color), palette.text, 0.10 * emphasis);
            painter.rect_filled(segment, corner, fill);

            let share = item.size as f64 / total as f64 * 100.0;
            let details = format!(
                "{} · {:.1}% · {} {}",
                format_size(item.size),
                share,
                item.count,
                t(lang, "clips_short")
            );
            response.widget_info(|| {
                egui::WidgetInfo::selected(
                    egui::WidgetType::SelectableLabel,
                    response.enabled(),
                    selected == index,
                    format!("{} · {details}", item.name),
                )
            });
            response
                .clone()
                .on_hover_text(format!("{}\n{details}", item.name));
            if response.has_focus() {
                painter.rect_stroke(
                    segment,
                    corner,
                    Stroke::new(1.0_f32, palette.text),
                    egui::StrokeKind::Inside,
                );
            }
            if segment.width() >= ICON + 4.0 {
                let icon = Rect::from_center_size(segment.center(), Vec2::splat(ICON));
                if item.name == other_label {
                    icons::paint(painter, Icon::Merge, icon, Color32::from_gray(24), 1.4);
                } else {
                    match &item.game {
                        Some(game) => gallery.paint_game_icon(painter, game, icon),
                        None => {
                            icons::paint(painter, Icon::Upload, icon, Color32::from_gray(24), 1.4)
                        }
                    }
                }
            }
        }
    }

    actions
}

/// The pill beside the title: what the chart adds up to against the storage
/// budget kept in the recorder settings.
fn storage_figures(ui: &mut egui::Ui, lang: Lang, used: u64, limit_gb: u32) {
    let palette = Palette::get(ui);
    let limit = u64::from(limit_gb) * 1_000_000_000;
    let free = limit.saturating_sub(used);
    let label = format!(
        "{} {} / {} {}",
        format_size(used),
        t(lang, "storage_used"),
        format_size(free),
        t(lang, "storage_available")
    );
    let font = FontId::proportional(11.0);
    let width = ui
        .painter()
        .layout_no_wrap(label.clone(), font.clone(), palette.muted)
        .size()
        .x;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width + 20.0, 19.0), Sense::hover());
    ui.painter().rect_filled(rect, 9, palette.raised);
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        font,
        palette.text,
    );
}

/// Pulls a game's brand colour towards its own grey.
///
/// Six saturated brand hues side by side fight the dark surface; at a fifth of
/// the way to grey they still identify the game but read as one chart.
fn muted_share(color: Color32) -> Color32 {
    let luma =
        0.299 * f32::from(color.r()) + 0.587 * f32::from(color.g()) + 0.114 * f32::from(color.b());
    icons::lerp_color(color, Color32::from_gray(luma.round() as u8), 0.18)
}

/// Donut chart of the categories; returns the slice the user just clicked.
fn storage_pie_ui(
    ui: &mut egui::Ui,
    usage: &[crate::gallery::CategoryUsage],
    total: u64,
    selected: usize,
    state_id: egui::Id,
    gallery: &Gallery,
    lang: Lang,
) -> Option<usize> {
    const SIZE: f32 = 132.0;
    let palette = Palette::get(ui);
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), SIZE + 14.0), Sense::click());
    let center = rect.center();
    let radius = SIZE * 0.5;
    // Slices start at twelve o'clock and run clockwise.
    let start = -std::f32::consts::FRAC_PI_2;
    let mut bounds = Vec::with_capacity(usage.len());
    let mut angle = start;
    for item in usage {
        let sweep = (item.size as f64 / total as f64) as f32 * std::f32::consts::TAU;
        bounds.push((angle, sweep));
        angle += sweep;
    }

    let pointer = response.hover_pos();
    let hovered = pointer.and_then(|pos| {
        let offset = pos - center;
        if offset.length() > radius + 3.0 {
            return None;
        }
        let mut turn = offset.y.atan2(offset.x) - start;
        while turn < 0.0 {
            turn += std::f32::consts::TAU;
        }
        let mut reach = 0.0;
        for (index, (_, sweep)) in bounds.iter().enumerate() {
            reach += sweep;
            if turn < reach {
                return Some(index);
            }
        }
        None
    });

    let picked = if response.clicked() { hovered } else { None };
    let active = hovered.unwrap_or(selected);
    let painter = ui.painter().with_clip_rect(rect.union(response.rect));

    for (index, (item, (from, sweep))) in usage.iter().zip(&bounds).enumerate() {
        let emphasis =
            ui.ctx()
                .animate_bool_with_time(state_id.with(&item.name), active == index, 0.15);
        if *sweep <= 0.0 {
            continue;
        }
        let fill = icons::lerp_color(item.color, palette.text, 0.12 * emphasis);
        // The hovered slice lifts out of the pie by a couple of pixels.
        let mid = from + sweep * 0.5;
        let lift = Vec2::new(mid.cos(), mid.sin()) * (3.0 * emphasis) - Vec2::splat(1.0);
        let steps = ((sweep / 0.05).ceil() as usize).max(3);
        let mut mesh = egui::Mesh::default();
        mesh.colored_vertex(center + lift, fill);
        for step in 0..=steps {
            let a = from + sweep * (step as f32 / steps as f32);
            let (sin, cos) = a.sin_cos();
            mesh.colored_vertex(center + lift + Vec2::new(cos, sin) * radius, fill);
        }
        for step in 0..steps {
            let first = 1 + step as u32;
            mesh.add_triangle(0, first, first + 1);
        }
        painter.add(egui::Shape::mesh(mesh));

        // Every slice carries its game's own icon, as long as it is wide enough
        // to hold one without touching the edges.
        let icon_size = (sweep * radius * 0.46).min(28.0) + 2.0 * emphasis;
        if icon_size >= 13.0 {
            if let Some(game) = &item.game {
                let slot = Rect::from_center_size(
                    center + Vec2::new(mid.cos(), mid.sin()) * (radius * 0.64),
                    Vec2::splat(icon_size),
                );
                gallery.paint_game_icon(&painter, game, slot);
            }
        }
    }

    // Thin seams between the slices, like a printed pie chart.
    for (from, sweep) in &bounds {
        let a = from + sweep;
        painter.line_segment(
            [
                center + Vec2::new(a.cos(), a.sin()) * 2.0,
                center + Vec2::new(a.cos(), a.sin()) * radius,
            ],
            Stroke::new(1.4_f32, palette.panel),
        );
    }

    // Hovering a slice slides out a callout: a leader line and a small card with
    // the name on top and its share, clip count and size underneath.
    if let Some(index) = hovered {
        let (from, sweep) = bounds[index];
        let mid = from + sweep * 0.5;
        let (sin, cos) = mid.sin_cos();
        let dir = Vec2::new(cos, sin);
        let edge = center + dir * (radius + 1.0);
        let right = dir.x >= 0.0;
        let item = &usage[index];
        let slide =
            ui.ctx()
                .animate_bool_with_time(state_id.with(("pie_callout", &item.name)), true, 0.16);
        let name = item.name.clone();
        let details = format!(
            "{:.1}%  ·  {} {}  ·  {}",
            item.size as f64 / total as f64 * 100.0,
            item.count,
            t(lang, "clips_short"),
            format_size(item.size)
        );
        let name_galley = painter.layout_no_wrap(name, FontId::proportional(12.0), palette.text);
        let info_galley =
            painter.layout_no_wrap(details, FontId::proportional(10.5), palette.muted);
        let width = name_galley.size().x.max(info_galley.size().x) + 20.0;
        let height = name_galley.size().y + info_galley.size().y + 13.0;
        let gap = 22.0;
        let origin_x = if right {
            center.x + radius + gap
        } else {
            center.x - radius - gap - width
        };
        let origin_y =
            (edge.y - height * 0.5).clamp(rect.top() + 2.0, rect.bottom() - height - 2.0);
        let card = Rect::from_min_size(
            egui::pos2(
                origin_x + if right { -1.0 } else { 1.0 } * (1.0 - slide) * 10.0,
                origin_y,
            ),
            Vec2::new(width, height),
        );
        let layer = egui::LayerId::new(egui::Order::Tooltip, state_id.with("pie_callout_layer"));
        let painter = ui.ctx().layer_painter(layer);
        // The leader line grows out of the slice.
        let anchor = egui::pos2(
            if right { card.left() } else { card.right() },
            card.center().y,
        );
        let elbow = egui::pos2(
            anchor.x + if right { -10.0 } else { 10.0 } * slide,
            anchor.y,
        );
        painter.line_segment(
            [edge, elbow],
            Stroke::new(1.0_f32, palette.line.gamma_multiply(slide)),
        );
        painter.line_segment(
            [elbow, anchor],
            Stroke::new(1.0_f32, palette.line.gamma_multiply(slide)),
        );
        painter.circle_filled(edge, 2.5, item.color);
        painter.rect_filled(card, 6, palette.raised.gamma_multiply(slide));
        painter.rect_stroke(
            card,
            8,
            Stroke::new(1.0_f32, palette.line.gamma_multiply(slide)),
            egui::StrokeKind::Inside,
        );
        painter.galley(
            card.min + Vec2::new(10.0, 6.0),
            name_galley.clone(),
            palette.text.gamma_multiply(slide),
        );
        painter.galley(
            card.min + Vec2::new(10.0, 6.0 + name_galley.size().y + 0.5),
            info_galley,
            palette.muted.gamma_multiply(slide),
        );
    }

    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::SelectableLabel,
            response.enabled(),
            true,
            format!(
                "{} · {}",
                usage[active].name,
                format_size(usage[active].size)
            ),
        )
    });
    picked
}

fn format_size(size: u64) -> String {
    let mb = size as f64 / 1_000_000.0;
    if mb >= 1_000.0 {
        format!("{:.2} GB", mb / 1_000.0)
    } else {
        format!("{mb:.1} MB")
    }
}

/// Discord-style shortcut row: label on the left, key caps on the right.
/// Below this many bits per pixel an export is visibly starved, and the codec
/// choice starts to matter more than anything else in the plan.
const STARVED_BPPF: f64 = 0.055;

/// Height of the whole timeline: the ruler band plus the filmstrip.
const TIMELINE_HEIGHT: f32 = 108.0;
/// Height of the ruler band above the filmstrip, in a 108 px timeline.
pub(super) const RULER_HEIGHT: f32 = 23.0;
/// Accent line of the playhead, thin enough to read as a hairline and thick
/// enough to find on a bright frame.
const PLAYHEAD_W: f32 = 1.8;
/// Height of the playhead marker in the empty band under the ruler labels.
const PLAYHEAD_TAB_H: f32 = 5.0;
/// Which codec hint (if any) a plan deserves.
///
/// Measured on a 1080p60 game clip at the same ~20 MB budget, through CutGut's
/// own pipeline: AV1 95.2 VMAF, HEVC 94.4, H.264 93.3 on CPU and 88.9 on the
/// hardware encoder. A starved H.264 export is exactly the case worth flagging.
pub(super) fn codec_hint(
    codec: cutgut::plan::VideoCodec,
    bppf: f64,
    is_remux: bool,
) -> Option<&'static str> {
    use cutgut::plan::VideoCodec;
    if is_remux || bppf >= STARVED_BPPF {
        return None;
    }
    match codec {
        VideoCodec::H264 => Some("codec_hint_h264"),
        VideoCodec::Hevc => Some("codec_hint_hevc"),
        VideoCodec::Av1 => None,
    }
}

/// Visible part of the clip: a zoomed span and its left edge.
pub(super) fn timeline_window(zoom: f64, view_start: f64, duration: f64) -> (f64, f64) {
    let duration = duration.max(0.001);
    let span = (duration / zoom.max(1.0)).clamp(0.05, duration);
    let start = view_start.clamp(0.0, (duration - span).max(0.0));
    (start, span)
}

/// Zoom factor and left edge after zooming, keeping `anchor` under the same
/// point on screen.
pub(super) fn zoomed_window(
    zoom: f64,
    view_start: f64,
    duration: f64,
    factor: f64,
    anchor: f64,
) -> (f64, f64) {
    let (start, span) = timeline_window(zoom, view_start, duration);
    let zoomed = (zoom * factor).clamp(1.0, 240.0);
    let duration = duration.max(0.001);
    let spanned = (duration / zoomed).clamp(0.05, duration);
    let fraction = if span > 0.0 {
        ((anchor - start) / span).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let start = (anchor - fraction * spanned).clamp(0.0, (duration - spanned).max(0.0));
    (zoomed, start)
}

/// Smallest ruler step that still fits a label, in seconds.
pub(super) fn tick_step(px_per_second: f64) -> f64 {
    const STEPS: [f64; 15] = [
        0.05, 0.1, 0.2, 0.25, 0.5, 1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0, 600.0,
    ];
    for step in STEPS {
        if step * px_per_second >= 72.0 {
            return step;
        }
    }
    STEPS[STEPS.len() - 1]
}

/// `m:ss` for whole seconds, `m:ss.d` when the ruler is finer than that.
pub(super) fn tick_label(time: f64, step: f64) -> String {
    let minutes = (time / 60.0).floor();
    let seconds = time - minutes * 60.0;
    let minutes = minutes as i64;
    // More decimals the closer the ruler is zoomed in, so two ticks never read
    // the same.
    if step >= 1.0 {
        format!("{minutes}:{seconds:02.0}")
    } else if step >= 0.1 {
        format!("{minutes}:{seconds:04.1}")
    } else {
        format!("{minutes}:{seconds:05.2}")
    }
}

fn select_value<T: PartialEq>(ui: &mut egui::Ui, value: &mut T, item: T, label: &str) -> bool {
    let selected = *value == item;
    if widgets::choice(ui, label, selected).clicked() {
        *value = item;
        ui.close();
        !selected
    } else {
        false
    }
}

/// A soft wash of the dialog colour, used to fade changelog text into the
/// panel where the scroll area clips it.
#[allow(dead_code)] // dormant chrome helpers, kept for the planned redesign
fn paint_scroll_fade(painter: &egui::Painter, view: Rect, fill: Color32, from_top: bool) {
    let height = 42.0_f32.min(view.height() * 0.5);
    let rect = if from_top {
        Rect::from_min_size(view.min, Vec2::new(view.width(), height))
    } else {
        Rect::from_min_size(
            egui::pos2(view.left(), view.bottom() - height),
            Vec2::new(view.width(), height),
        )
    };
    let shade = |alpha: u8| Color32::from_rgba_unmultiplied(fill.r(), fill.g(), fill.b(), alpha);
    // Three rows keep the edge nearly solid before falling away, which reads
    // stronger than a plain linear ramp of the same height.
    let rows = [shade(252), shade(170), shade(0)];
    let rows = if from_top {
        rows
    } else {
        [rows[2], rows[1], rows[0]]
    };
    let heights = [0.0, 0.45, 1.0];
    let mut mesh = egui::Mesh::default();
    for (row, color) in rows.iter().enumerate() {
        let y = rect.top() + rect.height() * heights[row];
        mesh.colored_vertex(egui::pos2(rect.left(), y), *color);
        mesh.colored_vertex(egui::pos2(rect.right(), y), *color);
    }
    for row in 0..2 {
        let base = (row * 2) as u32;
        mesh.add_triangle(base, base + 1, base + 2);
        mesh.add_triangle(base + 2, base + 1, base + 3);
    }
    painter.add(egui::Shape::mesh(mesh));
}

/// Width of the compact checkbox row, so callers can centre it.
#[allow(dead_code)] // dormant chrome helpers, kept for the planned redesign
fn square_check_width(ui: &egui::Ui, label: &str) -> f32 {
    let galley = ui.painter().layout_no_wrap(
        label.to_owned(),
        FontId::proportional(10.5),
        Color32::PLACEHOLDER,
    );
    11.0 + 6.0 + galley.size().x
}

/// A compact square checkbox. The themed one is round and tall enough to nudge
/// the dialog taller, and this line has to stay quiet under the buttons.
/// Returns true when the value changed.
#[allow(dead_code)] // dormant chrome helpers, kept for the planned redesign
fn square_check(
    ui: &mut egui::Ui,
    pos: egui::Pos2,
    checked: &mut bool,
    label: &str,
    palette: Palette,
) -> bool {
    let font = FontId::proportional(10.5);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font, palette.muted);
    let box_size = 11.0;
    let gap = 6.0;
    let rect = Rect::from_min_size(pos, Vec2::new(box_size + gap + galley.size().x, box_size));
    let response = ui.interact(
        rect.expand2(Vec2::new(0.0, 3.0)),
        ui.id().with("dont_show_again"),
        Sense::click(),
    );
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let box_rect = Rect::from_min_size(pos, Vec2::splat(box_size));
    let hover = response.hovered();
    if *checked {
        ui.painter().rect_filled(box_rect, 2.0, palette.accent);
        let center = box_rect.center();
        ui.painter().add(egui::Shape::line(
            vec![
                egui::pos2(center.x - 2.6, center.y + 0.2),
                egui::pos2(center.x - 0.7, center.y + 2.0),
                egui::pos2(center.x + 2.8, center.y - 2.2),
            ],
            Stroke::new(1.5_f32, palette.panel),
        ));
    } else {
        ui.painter().rect_stroke(
            box_rect,
            2.0,
            Stroke::new(
                1.0_f32,
                if hover {
                    palette.accent
                } else {
                    icons::lerp_color(palette.line, palette.muted, 0.55)
                },
            ),
            egui::StrokeKind::Inside,
        );
    }
    ui.painter().galley(
        egui::pos2(
            box_rect.right() + gap,
            pos.y + (box_size - galley.size().y) * 0.5,
        ),
        galley,
        palette.muted,
    );
    if response.clicked() {
        *checked = !*checked;
        true
    } else {
        false
    }
}
