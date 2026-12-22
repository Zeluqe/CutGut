//! The fullscreen clip preview: modal playback surface, transport
//! controls, seek bar, track picker and rate/frame stepping.
//!
//! Extracted from `gallery/mod.rs` as another `impl Gallery` block; the
//! state and playback lifecycle stay in the parent module. `modal` is
//! `pub(super)` because `grid.rs` opens it; everything else here is only
//! called from within this cluster. Parent-private helpers remain
//! callable from this child module without widening.

use super::*;

/// The glass transport capsule at the preview's bottom-left: a
/// translucent dark fill with a hairline light border. The buttons
/// inside stay transparent at rest (a faint wash shows on hover or
/// press) and the sections are divided by hairline separators.
impl Gallery {
    pub(super) fn modal(
        &mut self,
        ctx: &egui::Context,
        lang: Lang,
        pause_overlay: bool,
        blocked: bool,
    ) {
        self.poll_frame_png(lang);
        let Some(clip) = self.selected.clone() else {
            return;
        };
        // Once the fly-back animation is over the panel can go.
        if let Some(at) = self.zoom.as_ref().and_then(|zoom| zoom.closing) {
            if self.ctx.input(|input| input.time) - at >= f64::from(ZOOM_BACK_TIME) {
                self.close_modal();
                return;
            }
        }
        let is_image = media::is_gallery_image(&clip.path);
        let is_audio = media::is_gallery_audio(&clip.path);
        let (mut previous, mut next) = self.neighbors(&clip.path, lang);
        let can_navigate = !blocked && self.rename.is_none() && self.delete.is_none();
        let mut navigate = None;
        let mut slide_dir = 0.0;
        if can_navigate && !ctx.wants_keyboard_input() && !egui::Popup::is_any_open(ctx) {
            let (left, right, play) = ctx.input_mut(|input| {
                (
                    self.keybinds.consume(input, Action::GalleryPrev),
                    self.keybinds.consume(input, Action::GalleryNext),
                    self.keybinds.consume(input, Action::PlayPause),
                )
            });
            if play {
                self.toggle_play();
            }
            if left {
                navigate = previous.take();
                slide_dir = -1.0;
            } else if right {
                navigate = next.take();
                slide_dir = 1.0;
            }
            // Frame stepping lives here too: a cut is easier to judge on the big
            // preview than by opening the editor for one frame.
            let (back, forward, to_start, to_end) = ctx.input_mut(|input| {
                (
                    self.keybinds.consume_with_extras(input, Action::FrameBack),
                    self.keybinds
                        .consume_with_extras(input, Action::FrameForward),
                    self.keybinds.consume(input, Action::JumpStart),
                    self.keybinds.consume(input, Action::JumpEnd),
                )
            });
            if back {
                self.step_frame(-1);
            } else if forward {
                self.step_frame(1);
            } else if to_start {
                self.step_frame(i32::MIN / 2);
            } else if to_end {
                self.step_frame(i32::MAX / 2);
            }
        }
        // Fullscreen: the window itself goes fullscreen and the preview uses all
        // of it; there is no top bar, no outer gap and no rounded panel.
        let fullscreen = ctx.input(|input| input.viewport().fullscreen.unwrap_or(false));
        if !fullscreen {
            // Leaving fullscreen forgets the idle timer, so coming back
            // always starts with the chrome visible.
            self.fullscreen_bar = None;
            self.fullscreen_bar_shown = None;
        }
        // The preview owns the whole work area directly under the top bar:
        // edge to edge (left/right/bottom included), with no central-panel
        // margin or backdrop showing around it. `content_rect()` spans the
        // whole viewport (it does not stop at panels), so the top is clamped
        // to just below the app's top bar, whose bottom edge `top_bar`
        // recorded this frame. In player fullscreen there is no top bar
        // and the preview owns the entire window.
        let screen = ctx.viewport_rect();
        let bar_bottom = if fullscreen {
            screen.top()
        } else {
            self.top_bar_bottom.max(screen.top())
        };
        let backdrop_rect = Rect::from_min_max(Pos2::new(screen.left(), bar_bottom), screen.max);
        // The panel starts 1 px below the top bar's bottom edge, flush
        // against it with no visible slit and no clipping of the tabs.
        let view = if fullscreen {
            screen
        } else {
            Rect::from_min_max(Pos2::new(screen.left(), bar_bottom + 1.0), screen.max)
        };
        // F / F11 toggle the window fullscreen, like in any video player.
        let hotkey = !ctx.wants_keyboard_input()
            && !egui::Popup::is_any_open(ctx)
            && ctx.input(|input| {
                input.key_pressed(egui::Key::F) || input.key_pressed(egui::Key::F11)
            });
        let key = clip.path.to_string_lossy().to_string();
        // The panel takes part in the zoom: it fades in while the thumbnail
        // grows out of its card, and fades away while the picture flies back.
        let now = ctx.input(|input| input.time);
        let zoom_fade = self.zoom.as_ref().map_or(1.0, |zoom| {
            match zoom.closing {
                // On the way out the panel holds its ground and only leaves at
                // the very end, when the thumbnail is already back in its card.
                Some(at) => {
                    // Everything except the returning picture gets out of the way
                    // in the first third of the animation.
                    let gone = (((now - at) as f32 / ZOOM_BACK_TIME) / 0.32).clamp(0.0, 1.0);
                    1.0 - gone * gone * (3.0 - 2.0 * gone)
                }
                None => {
                    let elapsed = ((now - zoom.opened_at) as f32 / ZOOM_TIME).clamp(0.0, 1.0);
                    1.0 - (1.0 - elapsed).powi(3)
                }
            }
        });
        let backdrop_alpha = ctx.animate_bool(
            egui::Id::new("backdrop_fade").with(&key),
            self.backdrop.is_some(),
        ) * zoom_fade;
        // The blur covers the gallery only, so the top bar stays sharp and usable.
        if let Some(texture) = &self.backdrop {
            egui::Area::new(egui::Id::new("preview_backdrop"))
                .order(egui::Order::Middle)
                .interactable(false)
                .fixed_pos(backdrop_rect.min)
                .show(ctx, |ui| {
                    ui.set_min_size(backdrop_rect.size());
                    ui.painter().image(
                        texture.id(),
                        backdrop_rect,
                        theme::cover_uv(texture.size_vec2(), backdrop_rect.size()),
                        Color32::WHITE.gamma_multiply(backdrop_alpha),
                    );
                });
        }
        // The header row's height is measured where it is drawn, so the
        // picture height always fits the exact remaining space.
        /// Width of the black bar the picture keeps free on each side for the
        /// previous/next arrows, so they never cover the video itself.
        const ARROW_RESERVE: f32 = 24.0;
        // The control panel below the picture (scrubber, transport and
        // actions) is measured each frame into `preview_reserve_below`,
        // so the picture shrinks to fit it instead of pushing the panel
        // off the bottom.
        let inner_height = view.height().max(240.0);
        let mut close = false;
        let style = ctx.style();
        let frame = theme::dialog(&style);
        // The preview panel must be solid: a translucent fill lets the blurred
        // gallery show through the header strip and its rounded corners.
        // Its shadow is dropped as well - the area clips it, which leaves a
        // translucent rectangle hanging off the rounded corners.
        // No window margin, border or rounded corners: the panel is flush
        // with the work area on every side (in windowed and fullscreen
        // previews alike).
        let frame = frame
            .fill(theme::opaque_window_fill(&style))
            .shadow(egui::epaint::Shadow::NONE)
            .inner_margin(0)
            .corner_radius(0)
            .stroke(Stroke::NONE);
        egui::Area::new(egui::Id::new("gallery_preview"))
            .order(egui::Order::Foreground)
            .fixed_pos(view.min)
            .show(ctx, |ui| {
                ui.set_min_size(view.size());
                ui.set_max_size(view.size());
                if zoom_fade < 1.0 {
                    ui.multiply_opacity(zoom_fade);
                }
                // 20% dim over the blurred screenshot behind the panel.
                ui.painter()
                    .rect_filled(view, 0, Color32::from_black_alpha(51));
                // Consumes clicks that would otherwise reach the gallery grid
                // underneath; whether they close the preview is decided below,
                // once the panel rect is known.
                let backdrop =
                    ui.interact(view, egui::Id::new("preview_backdrop_hit"), Sense::click());
                let panel = frame.show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.set_min_height(inner_height);
                    // Size everything from the real content width so the picture is
                    // never inset inside the panel.
                    let width = ui.available_width();
                    let palette = Palette::get(ui);
                    // The picture's target rect, fitted (aspect preserved)
                    // into the space between the header and the transport
                    // card - both measured last frame - with a slim gutter
                    // on each side for the navigation arrows. The header
                    // sticks just above this rect and the transport card
                    // just below it, instead of hugging the window edges
                    // and leaving empty black bars around the picture.
                    let gutter = if (previous.is_some() || next.is_some()) && !is_audio {
                        ARROW_RESERVE
                    } else {
                        0.0
                    };
                    let media_rect = if fullscreen {
                        Rect::from_min_size(view.min, Vec2::new(width, inner_height))
                    } else {
                        let avail_top = view.top() + self.preview_header_h + 4.0;
                        let avail_bottom = (view.bottom() - self.preview_reserve_below - 4.0)
                            .max(avail_top + 80.0);
                        let avail = Rect::from_min_max(
                            Pos2::new(view.left() + gutter, avail_top),
                            Pos2::new(view.right() - gutter, avail_bottom),
                        );
                        if is_audio {
                            Rect::from_center_size(avail.center(), Vec2::new(avail.width(), 90.0))
                        } else {
                            match self
                                .preview_tex
                                .as_ref()
                                .or_else(|| self.textures.get(&key))
                                .map(|texture| texture.size_vec2())
                            {
                                Some(size) => {
                                    let scale =
                                        (avail.width() / size.x).min(avail.height() / size.y);
                                    Rect::from_center_size(avail.center(), size * scale)
                                }
                                None => avail,
                            }
                        }
                    };
                    // Header and transport card align to the picture's
                    // left/right edges; narrow (e.g. 9:16) material keeps a
                    // safe minimum width, centered on the picture, so the
                    // buttons below never collide.
                    let bar_rect = |top: f32, height: f32, min_width: f32| -> Rect {
                        let w = media_rect.width().max(min_width);
                        let x = (media_rect.center().x - w / 2.0)
                            .clamp(view.left(), (view.right() - w).max(view.left()));
                        Rect::from_min_size(Pos2::new(x, top), Vec2::new(w, height))
                    };
                    if !fullscreen {
                        // Two tabs rest on the picture's top edge: rounded
                        // above, square where they meet the video, so the
                        // header reads as part of the frame instead of a
                        // full-width bar.
                        const TAB_BUTTON: f32 = 28.0;
                        const TAB_PAD: f32 = 11.0;
                        const TAB_HEIGHT: f32 = 46.0;
                        // A hairline of air between the action tabs: each one
                        // is its own pane instead of a button on a shared strip.
                        const TAB_GAP: f32 = 3.0;
                        let tab_width = TAB_BUTTON + TAB_PAD * 2.0;
                        let tab_top = media_rect.top() - TAB_HEIGHT;
                        let right_w = 3.0 * tab_width + 2.0 * TAB_GAP;
                        let left_max = (media_rect.width() - right_w - 8.0).max(0.0);
                        let name_galley = fit_line(
                            ui,
                            &clip.name(),
                            FontId::proportional(15.0),
                            palette.text,
                            (left_max - TAB_PAD * 2.0).max(1.0),
                        );
                        let date =
                            recording_date(&clip).unwrap_or_else(|| format_clip_date(clip.mtime));
                        let group = match clip.group.as_str() {
                            "" => t(lang, "imported"),
                            OUTPUT_GROUP => t(lang, "cutgut_output"),
                            game => game,
                        };
                        let has_game_icon = !matches!(clip.group.as_str(), "" | OUTPUT_GROUP);
                        let icon_w = if has_game_icon { 17.0 } else { 0.0 };
                        let meta_galley = fit_line(
                            ui,
                            &format!(
                                "{group}  ·  {date}  ·  {:.1} MB",
                                clip.size as f64 / 1_000_000.0
                            ),
                            FontId::monospace(10.5),
                            palette.muted,
                            (left_max - TAB_PAD * 2.0 - icon_w).max(1.0),
                        );
                        let left_w = (name_galley.size().x.max(meta_galley.size().x + icon_w)
                            + TAB_PAD * 2.0)
                            .min(left_max);
                        let left_rect = Rect::from_min_size(
                            egui::pos2(media_rect.left(), tab_top),
                            egui::vec2(left_w, TAB_HEIGHT),
                        );
                        let radius = CornerRadius {
                            nw: 7,
                            ne: 7,
                            sw: 0,
                            se: 0,
                        };
                        widgets::glass_tab(ui, left_rect, radius);
                        let painter = ui.painter();
                        let text_height = name_galley.size().y + 3.0 + meta_galley.size().y;
                        let name_pos = egui::pos2(
                            left_rect.left() + TAB_PAD,
                            left_rect.center().y - text_height * 0.5,
                        );
                        painter.galley(name_pos, name_galley.clone(), palette.text);
                        let meta_pos = egui::pos2(
                            left_rect.left() + TAB_PAD + icon_w,
                            name_pos.y + name_galley.size().y + 3.0,
                        );
                        if has_game_icon {
                            let icon_rect = Rect::from_min_size(
                                egui::pos2(left_rect.left() + TAB_PAD, meta_pos.y),
                                Vec2::splat(13.0),
                            );
                            self.game_icons.paint(painter, &clip.group, icon_rect);
                        }
                        painter.galley(meta_pos, meta_galley, palette.muted);
                        // The tab row is placed on the picture's top edge
                        // explicitly: a plain right-to-left child of the
                        // column would be laid out against the whole panel
                        // and end up centered, hidden behind the picture.
                        let row = Rect::from_min_size(
                            egui::pos2((media_rect.right() - right_w).max(view.left()), tab_top),
                            egui::vec2(right_w, TAB_HEIGHT),
                        );
                        ui.scope_builder(egui::UiBuilder::new().max_rect(row), |ui| {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.spacing_mut().item_spacing.x = TAB_GAP;
                                let tab = egui::vec2(tab_width, TAB_HEIGHT);
                                close = widgets::glass_tab_button(
                                    ui,
                                    Icon::Close,
                                    t(lang, "close"),
                                    BtnKind::GlassActionSecondary,
                                    tab,
                                    radius,
                                )
                                .clicked();
                                let label = t(
                                    lang,
                                    if fullscreen {
                                        "exit_fullscreen"
                                    } else {
                                        "fullscreen"
                                    },
                                );
                                let icon = if fullscreen {
                                    Icon::FullscreenExit
                                } else {
                                    Icon::Fullscreen
                                };
                                if widgets::glass_tab_button(
                                    ui,
                                    icon,
                                    label,
                                    BtnKind::GlassActionSecondary,
                                    tab,
                                    radius,
                                )
                                .clicked()
                                    || hotkey
                                {
                                    ui.ctx()
                                        .send_viewport_cmd(egui::ViewportCommand::Fullscreen(
                                            !fullscreen,
                                        ));
                                    self.preview_fullscreen = !fullscreen;
                                }
                                if widgets::glass_tab_favorite(
                                    ui,
                                    self.library.favorites.contains(&clip.path),
                                    lang,
                                    tab,
                                    radius,
                                )
                                .clicked()
                                {
                                    self.toggle_favorite(&clip.path, lang);
                                }
                            });
                        });
                        self.preview_header_h = TAB_HEIGHT;
                    }
                    let (preview_rect, preview_response) = ui
                        .scope_builder(egui::UiBuilder::new().max_rect(media_rect), |ui| {
                            ui.allocate_exact_size(media_rect.size(), Sense::click_and_drag())
                        })
                        .inner;
                    // Smooth "zoom in" of the picture: 0.90 -> 1.0 scale + fade.
                    let now = ctx.input(|input| input.time);
                    let opened = *self.modal_opened_at.get_or_insert(now);
                    let progress = (((now - opened) as f32) / 0.22).clamp(0.0, 1.0);
                    let eased = 1.0 - (1.0 - progress).powi(3);
                    if progress < 1.0 {
                        ctx.request_repaint();
                    }
                    let painter = ui.painter_at(preview_rect);
                    painter.rect_filled(preview_rect, 0, Color32::from_rgb(13, 15, 17));
                    // The fitted picture paints into `media_rect` exactly;
                    // the arrow gutters are already outside it.
                    let picture_area = preview_rect;
                    // The fitted picture, used to place the navigation arrows inside
                    // the black bars beside it.
                    let mut picture_rect: Option<Rect> = None;
                    self.touch_texture(&key);
                    let texture = self
                        .preview_tex
                        .as_ref()
                        .or_else(|| self.textures.get(&key));
                    if is_audio {
                        icons::paint(
                            &painter,
                            Icon::Audio,
                            Rect::from_center_size(preview_rect.center(), Vec2::splat(32.0)),
                            Palette::get(ui).accent,
                            2.0,
                        );
                    } else if let Some(texture) = texture {
                        // A neighbour rides in from its side, fading as it lands.
                        let slide = self.slide_at.map_or(1.0, |start| {
                            (((now - start) as f32) / SLIDE_TIME).clamp(0.0, 1.0)
                        });
                        let slide_eased = 1.0 - (1.0 - slide).powi(3);
                        if slide < 1.0 {
                            ctx.request_repaint();
                        }
                        let slide_dx =
                            (1.0 - slide_eased) * picture_area.width() * 0.5 * self.slide_dir;
                        let size = texture.size_vec2();
                        let fit =
                            (picture_area.width() / size.x).min(picture_area.height() / size.y);
                        let zoom = if slide < 1.0 {
                            1.0
                        } else {
                            0.90 + 0.10 * eased
                        };
                        let image_rect =
                            Rect::from_center_size(picture_area.center(), size * fit * zoom);
                        let fade = eased * slide_eased;
                        let tint = Color32::from_white_alpha((255.0 * (0.55 + 0.45 * fade)) as u8);
                        picture_rect = Some(image_rect);
                        let image_rect = image_rect.translate(Vec2::new(slide_dx, 0.0));
                        theme::rounded_image_tinted(
                            &painter,
                            image_rect,
                            CornerRadius::same(0),
                            texture.id(),
                            Rect::from_min_max(Pos2::ZERO, egui::pos2(1.0, 1.0)),
                            tint,
                        );
                        self.picture_rect = Some(image_rect);
                    } else {
                        painter.text(
                            preview_rect.center(),
                            Align2::CENTER_CENTER,
                            t(
                                lang,
                                if self.probe.is_some() || self.still.pending {
                                    "loading"
                                } else {
                                    "media_missing"
                                },
                            ),
                            FontId::proportional(13.0),
                            Color32::from_gray(177),
                        );
                    }

                    if pause_overlay && !is_audio {
                        self.flash_overlay(ctx, &painter, preview_rect);
                    }
                    let play_label = t(lang, if self.playing { "pause" } else { "play" });
                    preview_response.widget_info(|| {
                        egui::WidgetInfo::labeled(
                            egui::WidgetType::Button,
                            preview_response.enabled(),
                            play_label,
                        )
                    });
                    use widgets::PreviewAction;
                    // Big overlay arrows: the quickest way to flip through a gallery.
                    // They live in the letterbox bars when the aspect leaves any.
                    // The arrows live in the full-width strip beside the
                    // picture, so their clickable bars include the gutters.
                    let arrows_area = Rect::from_min_max(
                        Pos2::new(view.left(), media_rect.top()),
                        Pos2::new(view.right(), media_rect.bottom()),
                    );
                    let arrow = Self::preview_nav_arrows(
                        ui,
                        arrows_area,
                        picture_rect.unwrap_or(preview_rect),
                        (can_navigate && previous.is_some()).then(|| t(lang, "previous_clip")),
                        (can_navigate && next.is_some()).then(|| t(lang, "next_clip")),
                    );
                    if arrow < 0 {
                        navigate = previous.take();
                        slide_dir = -1.0;
                    } else if arrow > 0 {
                        navigate = next.take();
                        slide_dir = 1.0;
                    }
                    let image = (!is_image && !is_audio && self.selected_info.is_some())
                        .then_some(preview_rect);
                    if arrow == 0 {
                        match self
                            .preview_press
                            .update(&preview_response, image, can_navigate)
                        {
                            PreviewAction::Drag => crate::drag_out::drag_file_out(&clip.path),
                            PreviewAction::Click if !is_image => self.toggle_play(),
                            PreviewAction::Hold(rate) => {
                                self.change_preview_rate(rate);
                                self.rate_osd = Some((rate, Instant::now()));
                                self.rate_osd_held = true;
                                if !self.playing {
                                    self.toggle_play();
                                }
                            }
                            PreviewAction::Release => {
                                self.rate_osd_held = false;
                                let shown = self.rate_osd.map(|(rate, _)| rate);
                                self.change_preview_rate(PlaybackRate::Normal);
                                if let Some(rate) = shown {
                                    self.rate_osd = Some((rate, Instant::now()));
                                }
                            }
                            _ => {}
                        }
                    }
                    // The top buttons and the bottom bar share one idle
                    // timer in fullscreen, so they hide and return together.
                    let mut chrome_visible = true;
                    if fullscreen {
                        // In fullscreen the header row is gone, so its buttons float
                        // over the top right corner of the video instead.
                        // The three buttons fill a 38 px tall capsule in the corner.
                        const FLOAT_BUTTON: f32 = 38.0;
                        let gap = ui.spacing().item_spacing.x;
                        let width = 3.0 * FLOAT_BUTTON + 2.0 * gap;
                        let row = Rect::from_min_size(
                            Pos2::new(
                                preview_rect.right() - width - 12.0,
                                preview_rect.top() + 12.0,
                            ),
                            Vec2::new(width, FLOAT_BUTTON),
                        );
                        let bar = Rect::from_min_max(
                            Pos2::new(
                                preview_rect.left(),
                                preview_rect.bottom() - FULLSCREEN_BAR_HEIGHT,
                            ),
                            preview_rect.max,
                        );
                        let row_area = row.expand2(Vec2::new(6.0, 4.0));
                        chrome_visible = if is_image {
                            self.fullscreen_chrome_visible(ctx, &[row_area])
                        } else {
                            self.fullscreen_chrome_visible(ctx, &[row_area, bar])
                        };
                        // Set after the check: a first frame in fullscreen
                        // (no bar yet) always starts with the chrome shown.
                        self.fullscreen_bar = Some(bar);
                        if chrome_visible {
                            ui.painter().rect_filled(
                                row_area,
                                CornerRadius::same(10),
                                Color32::from_black_alpha(96),
                            );
                            ui.scope_builder(
                                egui::UiBuilder::new()
                                    .max_rect(row)
                                    .layout(Layout::right_to_left(Align::Center)),
                                |ui| {
                                    close |=
                                        self.preview_buttons(ui, lang, &clip, true, FLOAT_BUTTON);
                                },
                            );
                        }
                        // F / F11 leave fullscreen even while the buttons hide.
                        if hotkey {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
                            self.preview_fullscreen = false;
                        }
                    }
                    self.paint_rate_osd(ui, &painter, preview_rect);
                    self.paint_zoom(ctx, fullscreen);
                    // The pointer shares the chrome's idle timer: once the bar
                    // and the corner buttons fade out in fullscreen, the cursor
                    // goes with them and returns on the next movement.
                    preview_response.on_hover_cursor(if fullscreen && !chrome_visible {
                        egui::CursorIcon::None
                    } else {
                        egui::CursorIcon::PointingHand
                    });
                    if fullscreen {
                        self.fullscreen_controls(ui, lang, preview_rect, is_image, chrome_visible);
                    } else {
                        // The transport card sticks directly under the
                        // picture (4 px gap), not to the window's bottom.
                        let card_rect = bar_rect(
                            media_rect.bottom() + 4.0,
                            self.preview_reserve_below.max(1.0),
                            700.0,
                        );
                        let controls_h = ui
                            .scope_builder(egui::UiBuilder::new().max_rect(card_rect), |ui| {
                                self.control_panel(ui, lang, &key, is_image, is_audio)
                            })
                            .inner;
                        // Card + a few px slack, fed back into next frame's
                        // media fit above.
                        self.preview_reserve_below = controls_h + 1.0;
                    }
                });
                // Clicks on the panel belong to it (it fills the whole
                // work area now, so this only fires outside its rect).
                let pointer = ctx
                    .input(|input| input.pointer.interact_pos())
                    .unwrap_or(egui::Pos2::new(-1.0, -1.0));
                if backdrop.clicked()
                    && !panel.response.rect.contains(pointer)
                    && !self
                        .tracks_popover_rect
                        .is_some_and(|rect| rect.contains(pointer))
                {
                    close = true;
                }
            });
        // The audio-tracks popover floats above the transport bar. It is
        // drawn after the preview panel (same Foreground layer), and a
        // press outside both it and its button closes only the popover —
        // the click still lands on whatever is underneath.
        if self.tracks_popover_open {
            let pressed_at = ctx.input(|input| {
                input
                    .pointer
                    .primary_pressed()
                    .then(|| input.pointer.interact_pos())
                    .flatten()
            });
            let inside = |rect: Option<Rect>| {
                pressed_at.is_some_and(|pos| rect.is_some_and(|rect| rect.contains(pos)))
            };
            if pressed_at.is_some()
                && !inside(self.tracks_popover_rect)
                && !inside(self.tracks_button_rect)
            {
                self.tracks_popover_open = false;
            }
        }
        if self.tracks_popover_open {
            self.tracks_popover(ctx, lang, view);
        }
        let escape = ctx.input(|input| input.key_pressed(egui::Key::Escape));
        if escape && self.tracks_popover_open && self.rename.is_none() && self.delete.is_none() {
            // First Escape closes the popover, the next one the preview.
            self.tracks_popover_open = false;
        } else if escape && fullscreen && self.rename.is_none() && self.delete.is_none() {
            // First Escape gives the window frame back, the second closes the clip.
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
            self.preview_fullscreen = false;
        } else if self.rename.is_none() && self.delete.is_none() && (close || escape) {
            self.begin_close();
        } else if let Some(clip) = navigate {
            // The next clip rides in from the right, the previous one from the left.
            self.slide_at = Some(ctx.input(|input| input.time));
            self.slide_dir = slide_dir;
            // A neighbour slides in; there is no card to grow out of.
            self.zoom = None;
            self.open_clip(&clip);
            // Keep the grid behind the preview in sync: focus the new
            // clip's tile and scroll it into view (the highlight-scroll
            // jump runs over the next two frames, so even a clip from
            // days ago lands on screen). Without this the tile stays
            // off-screen and the closing fly-back has no home.
            self.focus_and_scroll_to(&clip.path);
            ctx.request_repaint();
        }
    }

    /// Whether the fullscreen chrome (top buttons and transport bar) is
    /// visible: both share one idle timer, so they hide together after
    /// `FULLSCREEN_BAR_IDLE` without pointer movement and come back on a
    /// move, a click or while the pointer rests over any of `areas`.
    ///
    /// While visible it asks for frames to keep the timer running; once
    /// hidden nothing is requested, so an idle preview stays at 0% CPU.
    fn fullscreen_chrome_visible(&mut self, ctx: &egui::Context, areas: &[Rect]) -> bool {
        let now = ctx.input(|input| input.time);
        let active =
            ctx.input(|input| input.pointer.delta() != Vec2::ZERO || input.pointer.any_click());
        if active || self.fullscreen_bar.is_none() {
            self.fullscreen_bar_shown = Some(now);
        }
        let last = *self.fullscreen_bar_shown.get_or_insert(now);
        let hovered = ctx
            .pointer_hover_pos()
            .is_some_and(|pos| areas.iter().any(|area| area.contains(pos)));
        let visible = now - last < FULLSCREEN_BAR_IDLE || hovered || self.seeking;
        if visible {
            ctx.request_repaint_after(std::time::Duration::from_millis(150));
        }
        visible
    }

    /// Transport controls floating over the bottom of a fullscreen preview.
    ///
    /// They fade away while the pointer rests so the video stays unobstructed, and
    /// come back on any mouse movement, on a click or while the bar is hovered.
    /// `visible` comes from `fullscreen_chrome_visible`, shared with the top
    /// buttons.
    fn fullscreen_controls(
        &mut self,
        ui: &mut egui::Ui,
        lang: Lang,
        area: Rect,
        is_image: bool,
        visible: bool,
    ) {
        if is_image {
            return;
        }
        let bar = Rect::from_min_max(
            Pos2::new(area.left(), area.bottom() - FULLSCREEN_BAR_HEIGHT),
            area.max,
        );
        if !visible {
            return;
        }
        // A scrim keeps the controls readable over bright frames.
        let painter = ui.painter_at(bar);
        painter.rect_filled(bar, 0, Color32::from_black_alpha(132));
        painter.rect_filled(
            Rect::from_min_size(
                Pos2::new(bar.left(), bar.top()),
                Vec2::new(bar.width(), 1.0),
            ),
            0,
            Color32::from_white_alpha(14),
        );
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(bar.shrink2(Vec2::new(14.0, 7.0)))
                .layout(Layout::left_to_right(Align::Center)),
            |ui| {
                self.controls_row(ui, lang, bar.width() - 60.0);
            },
        );
    }

    /// Close, fullscreen and favourite buttons of the preview header.
    ///
    /// In fullscreen they float over the top right corner of the video instead of
    /// sitting in a header row. Returns `true` when the close button was clicked.
    fn preview_buttons(
        &mut self,
        ui: &mut egui::Ui,
        lang: Lang,
        clip: &Clip,
        fullscreen: bool,
        size: f32,
    ) -> bool {
        let close = widgets::icon_square(ui, Icon::Close, t(lang, "close"), size).clicked();
        let label = t(
            lang,
            if fullscreen {
                "exit_fullscreen"
            } else {
                "fullscreen"
            },
        );
        let icon = if fullscreen {
            Icon::FullscreenExit
        } else {
            Icon::Fullscreen
        };
        if widgets::icon_square(ui, icon, label, size).clicked() {
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::Fullscreen(!fullscreen));
            self.preview_fullscreen = !fullscreen;
        }
        let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
        if widgets::favorite(
            ui,
            rect,
            response,
            self.library.favorites.contains(&clip.path),
            lang,
            false,
        )
        .clicked()
        {
            self.toggle_favorite(&clip.path, lang);
        }
        close
    }

    /// Draws the previous/next clip arrows over the preview.
    ///
    /// Each arrow sits in the middle of the black bar beside the picture; when the
    /// clip is full-bleed (no bars) it is inset over the picture instead. Hover grows
    /// and lightens the circle with a short animation rather than snapping.
    /// Returns `-1` for "previous", `1` for "next" and `0` when nothing was clicked.
    fn preview_nav_arrows(
        ui: &mut egui::Ui,
        area: Rect,
        picture: Rect,
        previous: Option<&str>,
        next: Option<&str>,
    ) -> i8 {
        // Each black bar beside the picture is one big button: the chevron is just
        // a hint in the middle of it, so clicking anywhere in the bar navigates.
        let bar = (picture.left() - area.left())
            .min(area.right() - picture.right())
            .max(0.0);
        const BAR_MIN: f32 = 18.0;
        if bar < BAR_MIN {
            return 0;
        }
        let chevron = (bar * 0.50).clamp(14.0, 34.0);
        let painter = ui.painter_at(area);

        let mut clicked = 0;
        for (strip, icon, hint, delta, id) in [
            (
                Rect::from_min_max(area.left_top(), Pos2::new(picture.left(), area.bottom())),
                Icon::Previous,
                previous,
                -1,
                "preview_previous",
            ),
            (
                Rect::from_min_max(Pos2::new(picture.right(), area.top()), area.right_bottom()),
                Icon::Next,
                next,
                1,
                "preview_next",
            ),
        ] {
            let response = ui.interact(strip, egui::Id::new(id), Sense::click());
            let enabled = hint.is_some();
            let hovered = enabled && response.hovered();
            let glow = ui
                .ctx()
                .animate_bool_with_time(response.id.with("hover"), hovered, 0.12);
            if glow > 0.0 {
                // A faint sheen across the whole bar, so the target is obvious.
                painter.rect_filled(strip, 0, Color32::from_white_alpha((16.0 * glow) as u8));
            }
            let alpha = if enabled { 182.0 + 73.0 * glow } else { 62.0 };
            let center = Pos2::new(strip.center().x, area.center().y);
            // The chevron grows a touch and brightens under the pointer.
            let size = chevron * (1.0 + 0.10 * glow);
            icons::paint(
                &painter,
                icon,
                Rect::from_center_size(center, Vec2::splat(size)),
                Color32::from_white_alpha(alpha as u8),
                2.2,
            );
            if let Some(hint) = hint {
                let hit = response.clicked();
                response
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(hint.to_owned());
                if hit {
                    clicked = delta;
                }
            }
        }
        clicked
    }

    /// Short feedback badge in the middle of the picture: (||) right after a
    /// pause, (>) right after a resume, nothing at all while it is playing.
    fn flash_overlay(&mut self, ctx: &egui::Context, painter: &egui::Painter, area: Rect) {
        let Some((paused, created)) = self.flash else {
            return;
        };
        const HOLD: f32 = 0.40;
        const FADE: f32 = 0.32;
        let elapsed = created.elapsed().as_secs_f32();
        if elapsed > HOLD + FADE {
            self.flash = None;
            return;
        }
        let alpha = if elapsed <= HOLD {
            1.0
        } else {
            1.0 - (elapsed - HOLD) / FADE
        };
        let center = area.center();
        let radius = (area.height() * 0.085).clamp(26.0, 36.0);
        painter.circle_filled(
            center,
            radius,
            Color32::from_black_alpha((150.0 * alpha) as u8),
        );
        painter.circle_stroke(
            center,
            radius,
            Stroke::new(1.2_f32, Color32::from_white_alpha((85.0 * alpha) as u8)),
        );
        icons::paint(
            painter,
            if paused { Icon::Pause } else { Icon::Play },
            Rect::from_center_size(center, Vec2::splat(radius * 0.72)),
            Color32::from_white_alpha((238.0 * alpha) as u8),
            2.0,
        );
        ctx.request_repaint();
    }

    fn change_preview_rate(&mut self, rate: PlaybackRate) {
        // A running preview is only re-paced: restarting the decoders here is
        // what used to freeze the picture (and the sound) for half a second.
        if std::mem::replace(&mut self.playback_rate, rate) == rate {
            return;
        }
        if self.playing {
            self.player.set_rate(rate);
        }
        if rate == PlaybackRate::Normal {
            if !self.rate_osd_held {
                self.rate_osd = None;
            }
        } else {
            self.rate_osd = Some((rate, Instant::now()));
        }
    }

    /// Frame-accurate step in the gallery preview, so a cut can be inspected
    /// without opening the editor.
    fn step_frame(&mut self, delta: i32) {
        let Some(info) = self.selected_info.clone() else {
            return;
        };
        let fps = info.fps;
        if fps <= 0.0 {
            return;
        }
        if self.playing {
            self.stop_playback();
        }
        let step = 1.0 / fps;
        let last = (self.duration.max(step) - step).max(0.0) / step;
        let frame = (self.position / step).round() + f64::from(delta);
        self.position = frame.clamp(0.0, last.round()).max(0.0) * step;
        self.flash = None;
        self.request_frame(true);
        self.ctx.request_repaint();
    }

    /// Speed badge: slides down from the top of the picture, stays while the
    /// picture is held down, then fades. Half transparent so footage reads.
    fn paint_rate_osd(&mut self, ui: &egui::Ui, painter: &egui::Painter, area: Rect) {
        let Some((rate, since)) = self.rate_osd else {
            return;
        };
        const SLIDE: f32 = 0.15;
        const HOLD: f32 = 0.85;
        const FADE: f32 = 0.35;
        let elapsed = since.elapsed().as_secs_f32();
        if !self.rate_osd_held && elapsed > HOLD + FADE {
            self.rate_osd = None;
            return;
        }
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
        let size = galley.size() + Vec2::new(34.0, 14.0);
        let center = egui::pos2(
            area.center().x,
            area.top() + 10.0 + size.y * 0.5 - (1.0 - slide) * (size.y + 14.0),
        );
        let pill = Rect::from_center_size(center, size);
        if Rect::intersect(pill, area).height() > 1.0 {
            painter.rect_filled(
                pill,
                theme::modal::RADIUS,
                Color32::from_black_alpha((165.0 * alpha) as u8),
            );
            painter.galley(pill.center() - galley.size() * 0.5, galley, Color32::WHITE);
        }
        ui.ctx().request_repaint();
    }
    /// The bottom of the preview, as one card: the scrubber spans the top, and the
    /// transport sits on the left with the clip actions on the right.
    fn control_panel(
        &mut self,
        ui: &mut egui::Ui,
        lang: Lang,
        key: &str,
        is_image: bool,
        is_audio: bool,
    ) -> f32 {
        let palette = Palette::get(ui);
        let frame = egui::Frame::new()
            .fill(palette.well)
            .corner_radius(0)
            .inner_margin(egui::Margin {
                left: 0,
                right: 0,
                top: 2,
                bottom: 5,
            })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                if !is_image {
                    let scrubber = ui.available_width();
                    self.seek_bar(ui, scrubber);
                    ui.add_space(3.0);
                }
                ui.horizontal(|ui| {
                    widgets::borderless_controls(ui);
                    ui.spacing_mut().item_spacing.x = 9.0;
                    if !is_image {
                        self.transport_capsule(ui, lang);
                        self.tracks_button(ui, lang);
                    }
                    // Right to left: the first button added sits furthest right.
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        // Icon-only buttons only when the labels would not
                        // fit beside the transport: a clipped label is worse
                        // than no label.
                        let compact = ui.available_width() < actions_width(ui, lang);
                        if action_button(
                            ui,
                            Icon::Trash,
                            t(lang, "delete"),
                            BtnKind::GlassActionDanger,
                            compact,
                        ) {
                            self.stop_playback();
                            self.delete = Some(vec![key.to_owned()]);
                        }
                        if action_button(
                            ui,
                            Icon::Folder,
                            t(lang, "open_folder"),
                            BtnKind::GlassActionSecondary,
                            compact,
                        ) {
                            reveal_path(key);
                        }
                        if action_button(
                            ui,
                            Icon::Pencil,
                            t(lang, "rename"),
                            BtnKind::GlassActionSecondary,
                            compact,
                        ) {
                            let stem = Path::new(key)
                                .file_stem()
                                .unwrap_or_default()
                                .to_string_lossy()
                                .into_owned();
                            // Renaming must not interrupt playback.
                            self.rename = Some((key.to_owned(), stem));
                        }
                        // A still image or audio clip has no "Edit" button.
                        if !is_image
                            && !is_audio
                            && action_button(
                                ui,
                                Icon::Scissors,
                                t(lang, "edit"),
                                BtnKind::GlassActionPrimary,
                                compact,
                            )
                        {
                            // Straight into the editor: the fly-back animation
                            // would delay the switch for no reason here.
                            // The editor opens on the frame the preview is on.
                            self.edit_position = self.current_position();
                            self.edit_request = Some(key.to_owned());
                            self.close_modal();
                        }
                        // Save the current frame as a PNG, sharing the
                        // editor's FFmpeg helper.
                        if !is_image
                            && !is_audio
                            && widgets::glass_action_square_hinted(
                                ui,
                                Icon::Camera,
                                t(lang, "snapshot"),
                                BtnKind::GlassActionSecondary,
                                widgets::TOOLBAR_HEIGHT,
                            )
                            .clicked()
                        {
                            self.save_frame_png(lang);
                        }
                        // File to the clipboard (CF_HDROP): paste it with
                        // Ctrl+V into Discord/chat without leaving the app.
                        if widgets::glass_action_square_hinted(
                            ui,
                            Icon::Copy,
                            t(lang, "copy_file"),
                            BtnKind::GlassActionSecondary,
                            widgets::TOOLBAR_HEIGHT,
                        )
                        .clicked()
                        {
                            self.notice = Some(
                                if crate::drag_out::copy_file_to_clipboard(Path::new(key)) {
                                    t(lang, "copied_ready_paste")
                                } else {
                                    t(lang, "copy_failed")
                                }
                                .to_owned(),
                            );
                        }
                    });
                });
            });
        frame.response.rect.height()
    }

    /// Lazily (re)initialise the preview track selection and gains for
    /// the opened clip: every track checked at the recorded level (the
    /// system-output track dropped when app tracks are present, see
    /// `default_track_selection`). Returns the track count; `None` until
    /// the probe lands or when the clip carries no audio at all. A single
    /// track gets the same pill and popover as a multi-track clip, so it
    /// can be muted and levelled from the preview too.
    fn ensure_preview_tracks(&mut self) -> Option<usize> {
        let streams = self
            .selected_info
            .as_ref()
            .map(|info| info.audio_streams.clone())?;
        if streams.is_empty() {
            return None;
        }
        if self
            .preview_tracks
            .as_ref()
            .map(|selection| selection.len())
            != Some(streams.len())
        {
            self.preview_tracks = Some(default_track_selection(&streams));
        }
        if self.preview_track_gains.as_ref().map(|gains| gains.len()) != Some(streams.len()) {
            self.preview_track_gains = Some(vec![100.0; streams.len()]);
        }
        Some(streams.len())
    }

    /// Pill button in the transport bar, right after the volume, that
    /// opens the audio-tracks popover. Clips with audio get one, a single
    /// track included; the label counts the checked (active) tracks,
    /// e.g. "2/3 tracks" or "1/1 track".
    /// Its live rect is remembered every frame so the popover can anchor
    /// above it in the same frame.
    fn tracks_button(&mut self, ui: &mut egui::Ui, lang: Lang) {
        let Some(count) = self.ensure_preview_tracks() else {
            self.tracks_button_rect = None;
            return;
        };
        let on = self
            .preview_tracks
            .as_ref()
            .map(|selection| selection.iter().filter(|checked| **checked).count())
            .unwrap_or(count);
        let palette = Palette::get(ui);
        let label = t(
            lang,
            if count == 1 {
                "preview_tracks_count_one"
            } else {
                "preview_tracks_count"
            },
        )
        .replace("{on}", &on.to_string())
        .replace("{total}", &count.to_string());
        let galley =
            ui.painter()
                .layout_no_wrap(label.clone(), FontId::proportional(12.0), palette.text);
        let (icon_w, gap, pad_x, height) = (16.0, 6.0, 10.0, 28.0);
        let width = pad_x * 2.0 + icon_w + gap + galley.size().x;
        let (rect, response) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click());
        self.tracks_button_rect = Some(rect);
        if response.clicked() {
            self.tracks_popover_open = !self.tracks_popover_open;
        }
        let open = self.tracks_popover_open;
        let hover = ui
            .ctx()
            .animate_bool(response.id.with("tracks_hover"), response.hovered());
        let alpha_of = |color: Color32, alpha: f32| {
            Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), (alpha * 255.0) as u8)
        };
        let base = if open {
            palette.accent_tint
        } else {
            alpha_of(palette.panel, 0.86)
        };
        let painter = ui.painter();
        painter.rect_filled(
            rect,
            CornerRadius::same(14),
            icons::lerp_color(base, palette.text, hover * 0.08),
        );
        painter.rect_stroke(
            rect,
            CornerRadius::same(14),
            Stroke::new(
                1.0_f32,
                if open {
                    palette.control_accent
                } else {
                    alpha_of(palette.line, 0.55)
                },
            ),
            egui::StrokeKind::Inside,
        );
        let icon_rect = Rect::from_min_size(
            egui::pos2(rect.min.x + pad_x, rect.center().y - icon_w * 0.5),
            Vec2::splat(icon_w),
        );
        let icon_color = if open {
            icons::lerp_color(palette.control_accent, Color32::WHITE, 0.45)
        } else {
            palette.text
        };
        icons::paint(painter, Icon::Audio, icon_rect, icon_color, 1.5);
        painter.galley(
            egui::pos2(
                rect.min.x + pad_x + icon_w + gap,
                rect.center().y - galley.size().y * 0.5,
            ),
            galley,
            palette.text,
        );
        response.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::WidgetType::Button,
                response.enabled(),
                open,
                label.clone(),
            )
        });
        response
            .on_hover_text(t(lang, "preview_tracks_hint"))
            .on_hover_cursor(egui::CursorIcon::PointingHand);
    }

    /// Floating popover with the opened clip's audio tracks, anchored
    /// above the transport's tracks pill: its right edge aligns with
    /// the pill's right edge (clamped inside the preview view). One
    /// vertical row per track — checkbox in the track's dominant
    /// colour, source icon, name, gain slider — with the title and the
    /// Merge tracks button in the header.
    fn tracks_popover(&mut self, ctx: &egui::Context, lang: Lang, view: Rect) {
        // No anchor yet (the probe is still running, or the fullscreen
        // transport bar is faded out): stay open and draw next frame.
        let Some(anchor) = self.tracks_button_rect else {
            return;
        };
        let Some(streams) = self
            .selected_info
            .as_ref()
            .map(|info| info.audio_streams.clone())
        else {
            return;
        };
        if streams.is_empty() || self.ensure_preview_tracks().is_none() {
            self.tracks_popover_open = false;
            return;
        }
        let merge_tracks = self.preview_merge_tracks();
        let audible = merge_tracks
            .iter()
            .filter(|track| track.gain_percent > 0.01)
            .count();
        let can_merge = streams.len() > 1 && audible > 0;
        // Size the merged sibling would land at: dropped tracks leave
        // entirely and the kept ones collapse into one 128 kb/s stereo
        // track. Newly recorded tracks use 64 kb/s mono or 128 kb/s stereo.
        let estimate = (|| {
            if audible == 0 || streams.len() < 2 {
                return None;
            }
            let current = self.selected.as_ref()?.size;
            if current == 0 || self.duration <= 0.0 {
                return None;
            }
            let current_audio_mbps = streams
                .iter()
                .map(|stream| if stream.channels == 1 { 0.064 } else { 0.128 })
                .sum::<f64>();
            let saving_mbps = (current_audio_mbps - 0.128).max(0.0);
            let saving = (saving_mbps * 1_000_000.0 * self.duration / 8.0) as u64;
            let merged = current.saturating_sub(saving);
            let template = if self.replace_original_after_merge {
                t(lang, "preview_merge_estimate_replace")
            } else {
                t(lang, "preview_merge_estimate")
            };
            Some(
                template
                    .replace("{new}", &format_bytes(merged))
                    .replace("{old}", &format_bytes(current)),
            )
        })();
        let gains_reset_needed = self
            .preview_track_gains
            .as_ref()
            .is_some_and(|gains| gains.iter().any(|gain| (gain - 100.0).abs() > 0.01));
        let warning = selection_doubles_system(&streams, self.preview_tracks.as_ref().unwrap());
        // The popover is positioned before its first layout. After the
        // first frame the measured rect from the previous frame gives
        // the exact height; before that, estimate from the rows.
        const POP_W: f32 = 440.0;
        let outer_w = POP_W + 24.0;
        let est_h = if let Some(rect) = self.tracks_popover_rect {
            rect.height()
        } else {
            let mut h =
                20.0 + 30.0 + 6.0 + streams.len() as f32 * 26.0 + (streams.len() - 1) as f32 * 6.0;
            if estimate.is_some() {
                h += 22.0;
            }
            if can_merge {
                // Checkbox plus the replacement warning, which may wrap to
                // a second line at the popover's fixed width.
                h += 58.0;
            }
            if warning {
                h += 52.0;
            }
            h
        };
        let mut x = anchor.right() - outer_w;
        x = x.clamp(
            view.min.x + 8.0,
            (view.max.x - outer_w - 8.0).max(view.min.x + 8.0),
        );
        let y = (anchor.top() - est_h - 8.0).max(view.min.y + 8.0);
        let mut merge_clicked = false;
        let mut reset_clicked = false;
        let mut changed = false;
        let response = egui::Area::new(egui::Id::new("preview_tracks_popover"))
            .order(egui::Order::Foreground)
            .fixed_pos(egui::pos2(x, y))
            .show(ctx, |ui| {
                let palette = Palette::get(ui);
                let alpha_of = |color: Color32, alpha: f32| {
                    Color32::from_rgba_unmultiplied(
                        color.r(),
                        color.g(),
                        color.b(),
                        (alpha * 255.0) as u8,
                    )
                };
                let _frame = egui::Frame::new()
                    .fill(alpha_of(palette.panel, 0.92))
                    .stroke(Stroke::NONE)
                    .corner_radius(8)
                    .shadow(egui::epaint::Shadow {
                        offset: [0, 4],
                        blur: 14,
                        spread: 2,
                        color: Color32::from_black_alpha(110),
                    })
                    .inner_margin(egui::Margin {
                        left: 12,
                        right: 12,
                        top: 10,
                        bottom: 16,
                    })
                    .show(ui, |ui| {
                        ui.set_width(POP_W);
                        ui.horizontal(|ui| {
                            let (rect, _) =
                                ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
                            icons::paint(
                                ui.painter(),
                                Icon::Audio,
                                rect,
                                palette.control_accent,
                                1.6,
                            );
                            ui.label(
                                RichText::new(t(lang, "preview_audio_tracks"))
                                    .size(12.0)
                                    .strong()
                                    .color(palette.text),
                            )
                            .on_hover_text(t(lang, "preview_tracks_hint_long"));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let merge_label = if self.audio_merging {
                                    t(lang, "preview_merging")
                                } else {
                                    t(lang, "preview_merge_tracks")
                                };
                                if streams.len() > 1 {
                                    ui.add_enabled_ui(!self.audio_merging && audible > 0, |ui| {
                                        if action_button(
                                            ui,
                                            Icon::Merge,
                                            merge_label,
                                            BtnKind::Glass,
                                            false,
                                        ) {
                                            merge_clicked = true;
                                        }
                                    });
                                }
                                if gains_reset_needed
                                    && action_button(
                                        ui,
                                        Icon::Refresh,
                                        t(lang, "preview_reset_levels"),
                                        BtnKind::Glass,
                                        false,
                                    )
                                {
                                    reset_clicked = true;
                                }
                            });
                        });
                        ui.add_space(6.0);
                        // The "%" readout reserves its widest form ("200%")
                        // so the slider never shifts while dragging.
                        let pct_font = FontId::monospace(11.5);
                        let pct_width = ui
                            .painter()
                            .layout_no_wrap("200%".to_owned(), pct_font.clone(), palette.text)
                            .size()
                            .x;
                        for (index, stream) in streams.iter().enumerate() {
                            if index > 0 {
                                ui.add_space(4.0);
                            }
                            let label = if stream.title.trim().is_empty() {
                                format!("{} · {}ch", stream.codec.to_uppercase(), stream.channels)
                            } else {
                                stream.title.clone()
                            };
                            let mut checked = self.preview_tracks.as_ref().unwrap()[index];
                            let mut gain = self.preview_track_gains.as_ref().unwrap()[index];
                            let mut toggled = false;
                            let mut released = false;
                            let mut reset_gain = false;
                            let mut moved = false;
                            let dominant = self.track_dominant_color(stream);
                            let opacity = if checked { 1.0 } else { 0.45 };
                            // Borderless row: at rest there is no
                            // outline at all; hover only lightens the
                            // row's background. The track's dominant
                            // colour lives in the checkbox.
                            let (row_rect, row_response) = ui.allocate_exact_size(
                                egui::vec2(ui.available_width(), 28.0),
                                Sense::hover(),
                            );
                            if row_response.hovered() {
                                ui.painter().rect_filled(
                                    row_rect,
                                    CornerRadius::same(6),
                                    Color32::from_white_alpha(12),
                                );
                            }
                            ui.scope_builder(
                                egui::UiBuilder::new()
                                    .max_rect(row_rect)
                                    .layout(Layout::left_to_right(Align::Center)),
                                |ui| {
                                    ui.spacing_mut().item_spacing.x = 7.0;
                                    // The whole left section — checkbox,
                                    // source icon and name — is one click
                                    // target toggling the track; the
                                    // slider zone stays separate, so
                                    // dragging a volume never toggles.
                                    // Cap the label so even a long track name
                                    // never collides with the volume slider.
                                    let reserved_right = pct_width + 7.0 + 104.0 + 10.0;
                                    let max_label_w = (row_rect.width()
                                        - (18.0 + 7.0 + 20.0 + 7.0)
                                        - reserved_right)
                                        .max(40.0);
                                    let mut job = egui::text::LayoutJob::single_section(
                                        label.clone(),
                                        egui::TextFormat::simple(
                                            FontId::proportional(13.0),
                                            palette.text,
                                        ),
                                    );
                                    job.wrap = egui::text::TextWrapping {
                                        max_width: max_label_w,
                                        max_rows: 1,
                                        break_anywhere: true,
                                        overflow_character: Some('…'),
                                    };
                                    let label_galley = ui.painter().layout_job(job);
                                    let zone_w = (18.0 + 7.0 + 20.0 + 7.0 + label_galley.size().x)
                                        .min(row_rect.width() - reserved_right);
                                    let (zone_rect, zone_response) = ui.allocate_exact_size(
                                        egui::vec2(zone_w, 28.0),
                                        Sense::click(),
                                    );
                                    if zone_response.clicked() {
                                        checked = !checked;
                                        toggled = true;
                                    }
                                    let zone_hovered = zone_response.hovered();
                                    if zone_hovered {
                                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                    }
                                    let label_truncated =
                                        label_galley.elided || label_galley.size().x >= max_label_w;
                                    if label_truncated {
                                        zone_response.on_hover_text(&label);
                                    }
                                    // Only the icon and the name fade for
                                    // a muted track; the slider keeps
                                    // fully opaque greys (see
                                    // `widgets::track_slider`).
                                    ui.set_opacity(opacity);
                                    let painter = ui.painter();
                                    let center_y = zone_rect.center().y;
                                    let box_rect = Rect::from_center_size(
                                        egui::pos2(zone_rect.min.x + 9.0, center_y),
                                        Vec2::splat(18.0),
                                    );
                                    widgets::paint_colored_check(
                                        painter,
                                        box_rect,
                                        checked,
                                        dominant,
                                        zone_hovered,
                                        &palette,
                                    );
                                    let icon_rect = Rect::from_center_size(
                                        egui::pos2(zone_rect.min.x + 18.0 + 7.0 + 10.0, center_y),
                                        Vec2::splat(20.0),
                                    );
                                    self.paint_track_icon_styled(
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
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        let pct_color =
                                            if checked { palette.text } else { palette.muted };
                                        let galley = ui.painter().layout_no_wrap(
                                            format!("{gain:.0}%"),
                                            pct_font.clone(),
                                            pct_color,
                                        );
                                        let (pct_rect, _) = ui.allocate_exact_size(
                                            egui::vec2(pct_width, galley.size().y),
                                            Sense::hover(),
                                        );
                                        ui.painter().galley(pct_rect.min, galley, pct_color);
                                        ui.add_enabled_ui(checked, |ui| {
                                            let slider = widgets::track_slider(
                                                ui, &mut gain, 0.0, 200.0, 104.0, dominant,
                                                !checked,
                                            );
                                            if slider.changed() {
                                                moved = true;
                                            }
                                            if slider.drag_stopped() {
                                                released = true;
                                            }
                                            if slider.double_clicked() {
                                                gain = 100.0;
                                                reset_gain = true;
                                            }
                                            slider
                                                .on_hover_text(t(lang, "preview_gain_reset_hint"));
                                        });
                                    });
                                },
                            );
                            self.preview_tracks.as_mut().unwrap()[index] = checked;
                            self.preview_track_gains.as_mut().unwrap()[index] = gain;
                            if toggled || released || reset_gain || moved {
                                changed = true;
                            }
                        }
                        if let Some(text) = &estimate {
                            ui.add_space(6.0);
                            ui.label(RichText::new(text.clone()).size(11.0).color(palette.muted));
                        }
                        if warning {
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new(t(lang, "tracks_system_double"))
                                    .size(11.0)
                                    .color(palette.muted),
                            );
                        }
                        if can_merge {
                            ui.add_space(6.0);
                            ui.add_enabled_ui(!self.audio_merging, |ui| {
                                ui.checkbox(
                                    &mut self.replace_original_after_merge,
                                    t(lang, "preview_replace_original"),
                                );
                            });
                            ui.label(
                                RichText::new(t(lang, "preview_replace_original_warning"))
                                    .size(11.0)
                                    .color(palette.muted),
                            );
                        }
                    });
            });
        self.tracks_popover_rect = Some(response.response.rect);
        if reset_clicked {
            if let Some(gains) = self.preview_track_gains.as_mut() {
                gains.iter_mut().for_each(|gain| *gain = 100.0);
            }
            changed = true;
        }
        if changed {
            let tracks = self.preview_track_ordinals();
            self.player.set_audio_tracks(tracks);
        }
        if merge_clicked {
            self.start_audio_merge();
        }
    }

    fn play_button(&mut self, ui: &mut egui::Ui, lang: Lang) {
        let label = t(lang, if self.playing { "pause" } else { "play" });
        let icon = if self.playing {
            Icon::Pause
        } else {
            Icon::Play
        };
        if widgets::capsule_icon_button(ui, icon, label, 30.0, false).clicked() {
            self.toggle_play();
        }
    }

    /// The playback-rate selector inside the capsule, sharing the exact
    /// widget with the editor transport.
    fn capsule_speed(&mut self, ui: &mut egui::Ui, lang: Lang) {
        let mut rate = self.playback_rate;
        if widgets::capsule_speed(ui, &mut rate, lang) {
            self.change_preview_rate(rate);
        }
    }

    /// The volume section inside the capsule: the speaker toggle (its
    /// glyph follows the muted / 1-25 / 26-65 / 66-100 stages), the
    /// slider and the percent readout.
    fn capsule_volume(&mut self, ui: &mut egui::Ui, lang: Lang) {
        if widgets::capsule_volume(ui, &mut self.volume, lang, 78.0, true) {
            let volume = self.volume.percent();
            self.player.set_volume(volume);
            self.volume_change = Some(volume);
        }
    }

    /// Play/pause, elapsed/total time, speed and volume as one glass
    /// capsule - the shared left block of both transport layouts.
    /// Sections are split by hairline separators; every button inside
    /// is transparent at rest.
    fn transport_capsule(&mut self, ui: &mut egui::Ui, lang: Lang) {
        let palette = Palette::get(ui);
        widgets::transport_capsule(ui, |ui| {
            self.play_button(ui, lang);
            widgets::capsule_separator(ui);
            widgets::playback_time(
                ui,
                format_time(self.position),
                format_time(self.duration),
                palette.muted,
            );
            widgets::capsule_separator(ui);
            self.capsule_speed(ui, lang);
            widgets::capsule_separator(ui);
            self.capsule_volume(ui, lang);
        });
    }

    fn controls_row(&mut self, ui: &mut egui::Ui, lang: Lang, _width: f32) {
        ui.add_space(3.0);
        ui.horizontal(|ui| {
            widgets::borderless_controls(ui);
            ui.spacing_mut().item_spacing.x = 9.0;
            self.transport_capsule(ui, lang);
            // The scrubber takes whatever the capsule and (when the clip
            // has audio tracks to pick between) the track picker leave.
            let tracks = if self.ensure_preview_tracks().is_some() {
                124.0
            } else {
                0.0
            };
            let seek = (ui.available_width() - tracks - 9.0).max(70.0);
            self.seek_bar(ui, seek);
            self.tracks_button(ui, lang);
        });
        ui.add_space(3.0);
    }

    fn seek_bar(&mut self, ui: &mut egui::Ui, width: f32) {
        let palette = Palette::get(ui);
        let (rect, response) =
            ui.allocate_exact_size(Vec2::new(width, 20.0), Sense::click_and_drag());
        let hover = ui.ctx().animate_bool(
            response.id.with("seek_hover"),
            response.hovered() || self.seeking,
        );

        let duration = self.duration.max(0.1);
        let track = Rect::from_center_size(rect.center(), Vec2::new(rect.width(), 4.0));
        let time_at = |x: f32| -> f64 {
            ((x - track.left()) / track.width().max(1.0)).clamp(0.0, 1.0) as f64 * duration
        };

        if response.clicked() || response.drag_started() {
            if let Some(pointer) = response.interact_pointer_pos() {
                self.seeking = true;
                self.seek_resume = self.playing;
                if self.playing {
                    self.position = self.current_position();
                    self.player.stop();
                    self.playing = false;
                }
                self.position = time_at(pointer.x);
                // Show the frame under the cursor while the user is still dragging.
                self.request_frame(true);
            }
        }
        if response.dragged() {
            // Every drag movement shows the frame at the pointer: with the
            // scrub cache the picture is already in memory, so following the
            // cursor costs nothing (the editor behaves the same way). Holding
            // Shift moves the playhead a fourth as fast for exact cuts.
            if let Some(seconds) =
                widgets::dragged_value(ui, &response, track, 0.0, duration as f32)
            {
                self.position = f64::from(seconds);
                self.request_frame(false);
            }
        }
        if (response.drag_stopped() || response.clicked()) && self.seeking {
            self.seeking = false;
            let target = self.position;
            if self.seek_resume && target < self.duration - 0.015 {
                self.start_playback(target);
            } else {
                self.request_frame(true);
            }
            self.seek_resume = false;
        }

        // Paint after the drag handling, so the marker and the value bubble
        // show the position the pointer is on right now.
        let fraction = (self.position / duration).clamp(0.0, 1.0) as f32;
        // The shared thin-slider look (`widgets::thin_track`): 4 px
        // track, accent fill, 12-to-14 px white knob - replaced by a slim
        // marker while dragging so it never covers the exact position.
        let groove = if palette.dark {
            Color32::from_gray(96)
        } else {
            Color32::from_gray(175)
        };
        let dragging = response.dragged();
        widgets::thin_track(
            ui.painter(),
            track,
            fraction,
            palette.control_accent,
            groove,
            hover,
            dragging.then_some(palette.text),
        );
        if dragging {
            widgets::drag_value_bubble(ui, rect, fraction, &format_time_precise(self.position));
        }

        if response.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
    }
}
/// One line of text, elided with an ellipsis at `max` width: the tabs shrink
/// with the picture, so a long file name must never bleed over the video.
fn fit_line(
    ui: &egui::Ui,
    text: &str,
    font: FontId,
    color: Color32,
    max: f32,
) -> Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::single_section(
        text.to_owned(),
        egui::TextFormat {
            font_id: font,
            color,
            ..Default::default()
        },
    );
    job.wrap = egui::text::TextWrapping {
        max_width: max.max(1.0),
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    ui.painter().layout_job(job)
}
