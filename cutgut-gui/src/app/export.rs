//! The export queue: quality-plan calculations, the FFmpeg encode
//! worker hand-off, progress polling and post-encode cleanup of the
//! original file.
//!
//! Extracted from `app/mod.rs` as the first `app/` slice because it
//! depends the least on `egui::Context`. The export/quality UI cards
//! stay in `mod.rs` for now and call into this module; everything here
//! is `pub(super)` for the parent module (and its other children).

use super::*;

enum EncodeMsg {
    Progress(ProgressUpdate),
    Done(PathBuf, u64, plan::SizeUnit),
    Error(String),
}

pub(super) struct EncodeState {
    rx: Receiver<EncodeMsg>,
    pub(super) cancel: CancellationToken,
    game: Option<String>,
    original: Option<OriginalFile>,
    /// Copy the finished file to the clipboard as CF_HDROP (paste with
    /// Ctrl+V), set by the "Export & copy" buttons.
    copy_after: bool,
}

#[derive(PartialEq, Eq)]
pub(super) struct OriginalFile {
    pub(super) path: String,
    size: u64,
    modified: std::time::SystemTime,
    created: Option<std::time::SystemTime>,
}

impl OriginalFile {
    pub(super) fn read(path: &str) -> Option<Self> {
        let metadata = std::fs::symlink_metadata(path).ok()?;
        metadata.is_file().then_some(Self {
            path: path.to_owned(),
            size: metadata.len(),
            modified: metadata.modified().ok()?,
            created: metadata.created().ok(),
        })
    }
}

pub(super) struct CleanupRequest {
    pub(super) original: OriginalFile,
    pub(super) output: PathBuf,
    pub(super) output_size: u64,
}

impl CleanupRequest {
    pub(super) fn files_match(&self) -> bool {
        OriginalFile::read(&self.original.path).as_ref() == Some(&self.original)
            && std::fs::metadata(&self.output).is_ok_and(|file| {
                file.is_file() && file.len() == self.output_size && file.len() > 0
            })
    }
}

pub(super) enum Cleanup {
    Ask(CleanupRequest),
    Running(Receiver<(String, bool)>),
}

impl CutGutApp {
    /// Numeric target in the selected size unit (legacy method name).
    pub(super) fn target_mb(&self) -> f64 {
        Self::target_for_export(&self.settings.export.effective())
    }

    pub(super) fn target_for_export(export: &ExportSettings) -> f64 {
        // Index 5 is the quick-bar's `No limit`: an infinite target,
        // which the plan caps at the source's own quality ceiling.
        if export.limit == 5 {
            return f64::INFINITY;
        }
        if export.limit >= LIMIT_VALUES.len() || export.limit == 4 {
            export.custom_mb
        } else {
            LIMIT_VALUES[export.limit]
        }
    }

    pub(super) fn crop_box(&self) -> Option<CropBox> {
        let video = self.video.as_ref()?;
        let crop = self.settings.export.effective().crop;
        if crop == 0 {
            return None;
        }
        let ratio = match crop {
            1 => "9:16",
            2 => "1:1",
            _ => "16:9",
        };
        // FFmpeg applies rotation metadata before any filter, so the crop box
        // has to be computed in the picture's real (displayed) size.
        let (width, height) = video.info.display_size();
        Some(CropBox::calculate_default(
            width as i32,
            height as i32,
            ratio,
            "center",
        ))
    }

    fn speed_hw(&self) -> (&'static str, bool) {
        match self.settings.export.effective().engine {
            0 => ("hq", true),
            1 => ("fast", true),
            2 => ("hq", false),
            _ => ("fast", false),
        }
    }

    pub(super) fn is_audio_export(&self) -> bool {
        self.settings.export.effective().format >= 2
    }

    pub(super) fn request_plan(&mut self) {
        self.plan_dirty = true;
    }

    pub(super) fn update_plan(&mut self) {
        if !self.plan_dirty
            || self.plan_rx.is_some()
            || matches!(self.drag_mode, DragMode::In | DragMode::Out)
        {
            return;
        }
        let Some(video) = &self.video else {
            self.plan_dirty = false;
            return;
        };

        let export = self.settings.export.effective();
        let target = self.target_mb();
        let unit = export.size_unit;
        let crop = self.crop_box();
        let format = FORMATS[export.format];

        if self.is_audio_export() {
            self.plan_dirty = false;
            self.plan = None;
            let mut audio_plan = match plan::calculate_audio_plan(
                &video.info,
                self.in_s,
                self.out_s,
                Some(target),
                unit,
                format,
                None,
            ) {
                Ok(plan) => plan,
                Err(message) => {
                    self.plan = None;
                    self.audio_plan = None;
                    self.plan_error = Some(message);
                    return;
                }
            };
            audio_plan.include_audio = self.selected_audio_streams();
            audio_plan.include_audio_gains = self.selected_audio_gains();
            audio_plan.audio_mode = self.effective_audio_mode();
            self.audio_plan = Some(audio_plan);
            self.plan_error = None;
            return;
        }

        self.plan_dirty = false;
        let info = video.info.clone();
        let path = video.path.clone();
        let start = self.in_s;
        let end = self.out_s;
        let codec = export.codec;
        let discord = export.is_discord_profile();
        let (speed, hw) = self.speed_hw();
        let speed = speed.to_string();
        let include_audio = self.selected_audio_streams();
        let include_audio_gains = self.selected_audio_gains();
        let audio_mode = self.effective_audio_mode();
        let (tx, rx) = mpsc::channel();
        self.plan_rx = Some(rx);
        let ctx = self.ctx.clone();
        let lang_code = self.lang.code().to_string();
        std::thread::spawn(move || {
            let resolved = if discord {
                ffmpeg::resolve_discord_encoder(codec)
            } else {
                ffmpeg::resolve_encoder(codec, &speed, hw)
            };
            let result = plan::calculate_plan_with_audio_and_encoder(
                &info,
                start,
                end,
                target,
                unit,
                &path,
                &lang_code,
                crop.as_ref(),
                include_audio.as_deref(),
                audio_mode,
                &resolved,
            )
            .map(|mut plan| {
                plan.include_audio_gains = include_audio_gains.clone();
                plan
            });
            let _ = tx.send(result);
            ctx.request_repaint();
        });
    }

    pub(super) fn poll_plan(&mut self) {
        let Some(rx) = &self.plan_rx else { return };
        match rx.try_recv() {
            Ok(result) => {
                self.plan_rx = None;
                if self.plan_dirty {
                    return;
                }
                match result {
                    Ok(plan) => {
                        self.plan = Some(plan);
                        self.plan_error = None;
                    }
                    Err(error) => {
                        self.plan = None;
                        self.plan_error = Some(error);
                    }
                }
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.plan_rx = None;
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
        }
    }

    /// Where an export/frame capture of `source` lands: next to the source
    /// clip when that option is on (an edited NVIDIA/Valorant clip stays in
    /// the NVIDIA/Valorant folder), otherwise the configured output folder.
    pub(super) fn export_dir_for(&self, source: &std::path::Path) -> String {
        if self.settings.output_same_as_source {
            if let Some(parent) = source.parent() {
                if !parent.as_os_str().is_empty() {
                    return parent.to_string_lossy().into_owned();
                }
            }
        }
        self.settings.output_dir.clone()
    }

    pub(super) fn start_export(&mut self) {
        self.start_export_with(false);
    }

    /// Starts an export at the configured size limit; with
    /// `copy_after` the finished file also lands on the clipboard.
    pub(super) fn start_export_with(&mut self, copy_after: bool) {
        if self.encoding.is_some() || self.cleanup.is_some() {
            return;
        }
        let Some(video) = &self.video else {
            self.show_toast(t(self.lang, "select_video"));
            return;
        };

        let export = self.settings.export.effective();
        let format = FORMATS[export.format];
        let extension = plan::get_export_extension(format);
        let base = Path::new(&video.name)
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "clip".into());
        // The export belongs to the original recording, so it keeps that date
        // instead of being stamped with the day it was cut.
        let date = self.gallery.recording_day(Path::new(&video.path));
        let export_dir = self.export_dir_for(std::path::Path::new(&video.path));
        let output = media::generate_output_filepath_dated(&export_dir, &base, &extension, &date);

        let path = video.path.clone();
        let game = self.gallery.source_game(Path::new(&path));
        let start = self.in_s;
        let end = self.out_s;
        let target = self.target_mb();
        let unit = export.size_unit;
        let codec = export.codec;
        let discord = export.is_discord_profile();
        let (speed, hw) = self.speed_hw();
        let speed = speed.to_string();
        let crop = self.crop_box();
        let audio_only = self.is_audio_export();
        // If the visible Discord plan is current, carry its exact encoder
        // choice into the encoder instead of resolving hardware a second time.
        let planned_encoder = if discord && !self.plan_dirty && self.plan_rx.is_none() {
            self.plan.as_ref().map(Plan::resolved_encoder)
        } else {
            None
        };
        let original = if !audio_only {
            OriginalFile::read(&path)
        } else {
            None
        };

        let crop_note = crop.as_ref().map_or(String::new(), |crop| {
            format!(
                " · crop {} {}x{}+{}+{}",
                crop.ratio_type, crop.w, crop.h, crop.x, crop.y
            )
        });
        let target_label = if target.is_infinite() {
            "\u{221e}".to_string()
        } else {
            format!("{target} {}", unit.suffix())
        };
        crate::log::write(
            "export",
            format!(
                "{path} -> {} · {start:.3}-{end:.3} s · limit {target_label} · codec {codec:?} · {speed}{} · {}{}{crop_note}",
                output.display(),
                if hw { "GPU" } else { "CPU" },
                if audio_only { "audio only" } else { "video" },
                if copy_after { " · copy to clipboard" } else { "" },
            ),
        );

        let (tx, rx) = mpsc::channel();
        let cancel = CancellationToken::new();
        let cancel_thread = cancel.clone();
        let output_for_thread = output.clone();
        let game_for_thread = game.clone();
        let include_audio_for_thread = self.selected_audio_streams();
        let include_audio_gains_for_thread = self.selected_audio_gains();
        let audio_mode_for_thread = self.effective_audio_mode();

        std::thread::spawn(move || {
            let mut progress = |update: &ProgressUpdate| {
                let _ = tx.send(EncodeMsg::Progress(update.clone()));
            };
            let result = if audio_only {
                ffmpeg::encode_audio_mode(
                    &path,
                    &output_for_thread.to_string_lossy(),
                    start,
                    end,
                    Some(target),
                    unit,
                    format,
                    None,
                    include_audio_for_thread.as_deref(),
                    include_audio_gains_for_thread.as_deref(),
                    audio_mode_for_thread,
                    &mut progress,
                    &cancel_thread,
                )
            } else {
                let game = media::read_cutgut_game(Path::new(&path)).or(game_for_thread);
                ffmpeg::encode_video_with_game_mode_and_encoder(
                    &path,
                    &output_for_thread.to_string_lossy(),
                    start,
                    end,
                    target,
                    unit,
                    if discord {
                        ffmpeg::DISCORD_PRESET_MODE
                    } else {
                        "auto"
                    },
                    Some(codec),
                    &speed,
                    Some(hw),
                    crop.as_ref(),
                    game.as_deref(),
                    include_audio_for_thread.as_deref(),
                    include_audio_gains_for_thread.as_deref(),
                    audio_mode_for_thread,
                    planned_encoder.as_ref(),
                    &mut progress,
                    &cancel_thread,
                )
            };

            match result {
                Ok(path) => {
                    let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                    let _ = tx.send(EncodeMsg::Done(path, size, unit));
                }
                Err(error) => {
                    let _ = tx.send(EncodeMsg::Error(error));
                }
            }
        });

        self.encoding = Some(EncodeState {
            rx,
            cancel,
            game,
            original,
            copy_after,
        });
        self.progress = 0.0;
        self.stage = t(self.lang, "exporting").to_string();
        self.status = self.stage.clone();
    }

    pub(super) fn poll_encoding(&mut self) {
        let mut messages = Vec::new();
        let mut disconnected = false;
        if let Some(state) = &self.encoding {
            loop {
                match state.rx.try_recv() {
                    Ok(message) => messages.push(message),
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                }
            }
        }
        if disconnected && messages.is_empty() {
            self.encoding = None;
        }
        for message in messages {
            match message {
                EncodeMsg::Progress(update) => {
                    self.progress = update.percent as f32;
                    self.stage = update.stage;
                }
                EncodeMsg::Done(path, size, unit) => {
                    crate::log::write(
                        "export",
                        format!(
                            "done: {} · {}",
                            path.display(),
                            plan::format_size_for_unit(size, unit)
                        ),
                    );
                    let state = self.encoding.take();
                    let (game, original, copy_after) = state.map_or((None, None, false), |state| {
                        (
                            state.game,
                            if state.cancel.is_cancelled() {
                                None
                            } else {
                                state.original
                            },
                            state.copy_after,
                        )
                    });
                    let exported = cutgut::media::is_video_file(&path.to_string_lossy());
                    if exported {
                        self.gallery.export_finished(path.clone(), game, self.lang);
                    }
                    self.progress = 100.0;
                    self.stage = t(self.lang, "done").to_string();
                    self.status = format!(
                        "{}: {} · {}",
                        t(self.lang, "done"),
                        path.file_name().unwrap_or_default().to_string_lossy(),
                        plan::format_size_for_unit(size, unit)
                    );
                    self.last_output = Some(path.clone());
                    self.show_toast_kind(ToastKind::Success, self.status.clone());
                    if copy_after {
                        // The editor's "Export & copy" flow: hand the fresh
                        // file to the clipboard so Ctrl+V pastes it (Discord
                        // and friends accept the CF_HDROP drop).
                        if crate::drag_out::copy_file_to_clipboard(&path) {
                            crate::log::write("export", "copied output to clipboard");
                            self.show_toast_kind(
                                ToastKind::Success,
                                t(self.lang, "copied_ready_paste"),
                            );
                        } else {
                            crate::log::write("export", "clipboard copy failed");
                            self.show_toast_kind(ToastKind::Error, t(self.lang, "copy_failed"));
                        }
                    }
                    if exported {
                        // Show the fresh export in the gallery, highlighted
                        // until the user opens it.
                        self.switch_view(true);
                    }
                    if let Some(original) = original {
                        let request = CleanupRequest {
                            original,
                            output: path,
                            output_size: size,
                        };
                        match self.settings.original_cleanup {
                            OriginalCleanup::Off => {}
                            OriginalCleanup::Ask => self.cleanup = Some(Cleanup::Ask(request)),
                            OriginalCleanup::Automatic => self.recycle_original(request),
                        }
                    }
                }
                EncodeMsg::Error(error) => {
                    crate::log::write("export", format!("failed: {error}"));
                    self.encoding = None;
                    self.progress = 0.0;
                    self.stage = t(self.lang, "error").to_string();
                    self.status = error.clone();
                    self.export_error = Some((error, crate::log::diagnostics()));
                }
            }
        }
    }

    pub(super) fn recycle_original(&mut self, request: CleanupRequest) {
        let source = &request.original.path;
        self.gallery.release_source(Path::new(source));
        if self
            .video
            .as_ref()
            .is_some_and(|video| video.path == *source)
        {
            self.pause_playback();
            self.still.clear();
            self.scrub.clear();
        }
        let (tx, rx) = mpsc::channel();
        let ctx = self.ctx.clone();
        self.cleanup = Some(Cleanup::Running(rx));
        std::thread::spawn(move || {
            let recycled = request.files_match()
                && ffmpeg::cleanup_source_file(
                    &request.original.path,
                    &request.output.to_string_lossy(),
                    "trash",
                )
                .is_ok();
            let _ = tx.send((request.original.path, recycled));
            ctx.request_repaint();
        });
    }

    pub(super) fn poll_cleanup(&mut self) {
        let Some(Cleanup::Running(rx)) = &self.cleanup else {
            return;
        };
        let (source, recycled) = match rx.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => (String::new(), false),
        };
        self.cleanup = None;
        if !recycled {
            if let Some(video) = self.video.as_ref().filter(|video| video.path == source) {
                self.scrub.open(&self.ctx, &video.path, &video.info);
            }
            self.show_toast_kind(ToastKind::Error, t(self.lang, "original_cleanup_failed"));
            return;
        }
        self.gallery.clip_removed(Path::new(&source), self.lang);
        if self
            .video
            .as_ref()
            .is_some_and(|video| video.path == source)
        {
            self.pause_playback();
            self.video = None;
            self.still.clear();
            self.scrub.clear();
            self.preview_tex = None;
            self.preview_cached = None;
            self.plan = None;
            self.audio_plan = None;
            self.plan_error = None;
            self.plan_rx = None;
        }
        self.show_toast_kind(ToastKind::Success, t(self.lang, "original_recycled"));
    }
}
