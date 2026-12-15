//! Playback transport for the editor: play/pause state machine,
//! frame requests and stepping, trim in/out points with snapping, the
//! preview rate, PNG frame capture, and the volume persistence that
//! belongs to playback.
//!
//! Extracted from `app/mod.rs` as a pure-logic slice: the timeline and
//! preview *drawing* stays in `mod.rs` and calls into this module
//! (`pub(super)`), so rendering and the player state machine do not
//! mix in one file.

use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Playback {
    Full,
    Trim,
}

impl Playback {
    pub(super) fn range(self, duration: f64, in_s: f64, out_s: f64) -> (f64, f64) {
        match self {
            Self::Full => (0.0, duration),
            Self::Trim => (in_s, out_s),
        }
    }

    pub(super) fn start_at(self, position: f64, bounds: (f64, f64)) -> f64 {
        let (start, end) = bounds;
        if self == Self::Trim || position >= end - 0.015 {
            start
        } else {
            position
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum DragMode {
    None,
    In,
    Out,
    Playhead,
}

/// Playhead position `count` frames away from `position`, clamped to the clip.
pub(super) fn frame_step_position(position: f64, fps: f64, count: i32, duration: f64) -> f64 {
    let fps = fps.max(1.0);
    let index = (position * fps).round() as i64 + i64::from(count);
    (index as f64 / fps).clamp(0.0, duration.max(0.0))
}

impl CutGutApp {
    /// Shows the exact frame for the current position.
    ///
    /// `request_frame` prefers the memory cache, which is what makes dragging
    /// instant — but a cached frame can be up to half a cache interval (a fifth
    /// of a second) away, and on a one-frame step that reads as "the wrong
    /// picture loads first, then the right one". Stepping therefore asks the
    /// still decoder straight away and leaves the current picture up until it
    /// lands, exactly like the gallery preview does.
    fn request_exact_frame(&mut self) {
        let Some(video) = &self.video else { return };
        let last_frame = (video.info.duration - 1.0 / video.info.fps.max(1.0)).max(0.0);
        let time = self.position.min(last_frame).max(0.0);
        self.last_frame_request = Some((Instant::now(), time));
        self.preview_cached = None;
        self.still
            .request(&video.path, time, PreviewSize::still(&video.info));
    }

    pub(super) fn request_frame(&mut self, immediate: bool) {
        let Some(video) = &self.video else { return };
        let last_frame = (video.info.duration - 1.0 / video.info.fps.max(1.0)).max(0.0);
        let time = self.position.min(last_frame).max(0.0);

        // The cached frame is what makes a drag feel instant: it is already
        // decoded, so the picture follows the playhead at screen rate. Only the
        // moment the user actually stops on is worth a fresh decoder, and even
        // then the cached frame stays up until the sharp one arrives.
        if let Some((index, image)) = self.scrub.frame_at(time) {
            if self.preview_cached != Some(index) {
                player::upload_arc(&self.ctx, &mut self.preview_tex, "preview", &image);
                self.preview_cached = Some(index);
            }
            if !immediate {
                return;
            }
        }

        let debounce = if immediate {
            Duration::ZERO
        } else {
            Duration::from_millis(120)
        };
        if let Some((when, previous)) = self.last_frame_request {
            if (previous - time).abs() < 0.005 || when.elapsed() < debounce {
                return;
            }
        }
        self.last_frame_request = Some((Instant::now(), time));
        self.preview_cached = None;
        self.still
            .request(&video.path, time, PreviewSize::still(&video.info));
    }

    pub(super) fn toggle_play(&mut self, mode: Playback) {
        if self.playback == Some(mode) {
            self.pause_playback();
            self.overlay = Some((true, Instant::now()));
            return;
        }
        let bounds = mode.range(self.duration(), self.in_s, self.out_s);
        self.start_playback(mode, mode.start_at(self.position, bounds), bounds.1);
        if self.playback.is_some() {
            self.overlay = Some((false, Instant::now()));
        }
    }

    /// Volume picked by the user in the editor or the gallery becomes the shared
    /// default for every clip (and survives restarts).
    pub(super) fn save_volume(&mut self, percent: f32) {
        let percent = percent.clamp(0.0, 100.0);
        if (self.settings.volume - percent).abs() < 0.5 {
            return;
        }
        self.settings.volume = percent;
        self.volume.set_percent(percent);
        self.player.set_volume(percent);
        self.gallery.set_volume(percent);
        self.queue_settings_save();
    }

    pub(super) fn start_playback(&mut self, mode: Playback, start: f64, end: f64) {
        let Some(video) = &self.video else { return };
        self.still.clear();
        self.last_frame_request = None;
        self.player.set_volume(self.volume.percent());
        // Only the checked tracks may be heard, each at its card gain:
        // None for single-track clips, an empty mix when every track is
        // unchecked (silent preview). Mid-playback changes go through
        // Player::set_audio_tracks from the audio card.
        let tracks = preview_track_mix(
            &video.info.audio_streams,
            self.audio_track_selection.as_deref(),
            self.audio_track_gains.as_deref(),
        );
        self.player.start(
            &video.path,
            &video.info,
            start,
            end,
            self.playback_rate,
            tracks,
        );
        self.position = start;
        self.playback_end = end;
        self.playback = Some(mode);
    }

    pub(super) fn pause_playback(&mut self) {
        if self.playback.take().is_some() {
            self.player.stop();
        }
    }

    pub(super) fn poll_playback(&mut self, ctx: &egui::Context) {
        let Some(mode) = self.playback else { return };
        if let Some(frame) = self.player.poll() {
            self.position = frame.time;
            self.preview_cached = None;
            player::upload(ctx, &mut self.preview_tex, "preview", frame.image);
        }
        if !self.player.is_active() {
            self.playback = None;
            // EOF at the selected end. A decoder failure must not restart the loop.
            if self.playback_end - self.position <= 0.12 {
                self.position = self.playback_end;
                if self.loop_play {
                    let (start, end) = mode.range(self.duration(), self.in_s, self.out_s);
                    self.start_playback(mode, start, end);
                }
            }
        }
    }

    pub(super) fn set_in_point(&mut self) {
        if self.video.is_some() {
            let time = self.snap(self.position);
            self.in_s = time.clamp(0.0, (self.out_s - 0.05).max(0.0));
            self.trim_changed();
        }
    }

    pub(super) fn set_out_point(&mut self) {
        if self.video.is_some() {
            let duration = self.duration();
            let time = self.snap(self.position);
            self.out_s = time.clamp((self.in_s + 0.05).min(duration), duration);
            self.trim_changed();
        }
    }

    /// The nearest frame boundary: a cut can only happen there, so the trim
    /// points should not sit a fraction of a frame off and then be rounded by
    /// the encoder anyway.
    pub(super) fn snap(&self, time: f64) -> f64 {
        let fps = self
            .video
            .as_ref()
            .map_or(30.0, |video| video.info.fps.max(1.0));
        let snapped = (time * fps).round() / fps;
        snapped.clamp(0.0, self.duration())
    }

    pub(super) fn trim_changed(&mut self) {
        if self.playback == Some(Playback::Trim) {
            self.pause_playback();
        }
        self.request_plan();
    }

    pub(super) fn duration(&self) -> f64 {
        self.video
            .as_ref()
            .map(|v| v.info.duration.max(0.001))
            .unwrap_or(0.0)
    }

    pub(super) fn save_png(&mut self) {
        let Some(video) = &self.video else { return };
        if self.snapshot.is_some() {
            return;
        }
        let path = video.path.clone();
        let last_frame = (video.info.duration - 1.0 / video.info.fps.max(1.0)).max(0.0);
        let time = self.position.min(last_frame);
        let base = Path::new(&video.name)
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy();
        let name = format!("{base} - {time:.2}s");
        let output_dir = self.export_dir_for(std::path::Path::new(&path));
        let ctx = self.ctx.clone();
        let (tx, rx) = mpsc::channel();
        self.snapshot = Some(rx);
        std::thread::spawn(move || {
            let out = media::generate_output_filepath(&output_dir, &name, ".png");
            let result =
                media::extract_frame_png(&path, time, &out.to_string_lossy(), None).map(|path| {
                    let image = image::open(&path).ok().map(|image| {
                        let rgba = image.to_rgba8();
                        egui::ColorImage::from_rgba_unmultiplied(
                            [rgba.width() as usize, rgba.height() as usize],
                            rgba.as_raw(),
                        )
                    });
                    (path, image)
                });
            let _ = tx.send(result);
            ctx.request_repaint();
        });
    }

    pub(super) fn poll_snapshot(&mut self) {
        let Some(rx) = &self.snapshot else { return };
        match rx.try_recv() {
            Ok(result) => {
                self.snapshot = None;
                match result {
                    Ok((path, image)) => {
                        self.gallery.reload();
                        let copied = image.is_some();
                        if let Some(image) = image {
                            self.ctx.copy_image(image);
                        }
                        self.show_toast_kind(
                            ToastKind::Success,
                            format!(
                                "{} · {}",
                                t(
                                    self.lang,
                                    if copied {
                                        "snapshot_clipboard"
                                    } else {
                                        "snapshot"
                                    }
                                ),
                                path.file_name().unwrap_or_default().to_string_lossy()
                            ),
                        );
                    }
                    Err(error) => self.show_toast_kind(ToastKind::Error, error),
                }
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
            Err(std::sync::mpsc::TryRecvError::Disconnected) => self.snapshot = None,
        }
    }

    /// Moves the playhead by whole frames, so repeated presses cannot drift.
    pub(super) fn step_frames(&mut self, count: i32) {
        self.pause_playback();
        let fps = self
            .video
            .as_ref()
            .map_or(30.0, |video| video.info.fps.max(1.0));
        let time = frame_step_position(self.position, fps, count, self.duration());
        if (time - self.position).abs() < 1e-9 {
            return;
        }
        self.position = time;
        self.request_exact_frame();
    }

    pub(super) fn change_preview_rate(&mut self, rate: PlaybackRate) {
        if std::mem::replace(&mut self.playback_rate, rate) == rate {
            return;
        }
        // Whatever changed the speed, say it out loud: 2x is invisible otherwise.
        if rate == PlaybackRate::Normal {
            if !self.rate_osd_held {
                self.rate_osd = None;
            }
        } else {
            self.rate_osd = Some((rate, Instant::now()));
        }
        // A running preview is only re-paced: restarting the decoders here is
        // what used to freeze the picture (and the sound) for half a second.
        if self.playback.is_some() {
            self.player.set_rate(rate);
        }
    }
}
