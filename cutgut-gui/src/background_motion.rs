use std::{
    io::{self, Read},
    path::Path,
    process::{Command, Stdio},
    sync::mpsc::{self, Receiver, TryRecvError},
    time::{Duration, Instant},
};

use cutgut::ffmpeg;
use eframe::egui;

use crate::process::Process;

const WIDTH: usize = 960;
const HEIGHT: usize = 540;
/// Built-in loops are encoded at 960x540. They used to ship at 1920x1080, which
/// cost 8.3 MB per RGBA frame and 136 MB of embedded assets; 540p is
/// indistinguishable behind the background veil and keeps the executable small.
const FULL_WIDTH: usize = WIDTH;
const FULL_HEIGHT: usize = HEIGHT;
const FIT: &str = "scale=960:540:force_original_aspect_ratio=increase,crop=960:540,setsar=1";
// The bundled WebMs contain full-range pixels but are tagged as limited range.
// Override that tag before scaling, otherwise the first decoded frame is
// visibly darker than the matching JPEG poster when a preset is selected.
const BUILT_IN_FIT: &str =
    "setparams=range=pc,scale=960:540:force_original_aspect_ratio=increase,crop=960:540,setsar=1";
const CUSTOM_FPS: u32 = 30;
const FRAME_BUFFER: usize = 8;

/// Cached custom backgrounds are stored with a `.motion` extension, so the file
/// name cannot be trusted to tell a GIF apart from a video. Sniff the GIF magic
/// bytes instead, otherwise `-ignore_loop 1` would silently be skipped.
fn is_gif(path: &Path) -> bool {
    if path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("gif"))
    {
        return true;
    }
    let mut header = [0u8; 3];
    std::fs::File::open(path)
        .and_then(|mut file| file.read_exact(&mut header))
        .is_ok_and(|()| &header == b"GIF")
}

fn input_command(path: &Path) -> Command {
    let mut command = ffmpeg::command(&ffmpeg::ffmpeg_path());
    command.args([
        "-hide_banner",
        "-loglevel",
        "error",
        "-nostdin",
        "-threads",
        "4",
        "-filter_threads",
        "2",
    ]);
    if is_gif(path) {
        command.args(["-ignore_loop", "1"]);
    }
    command
}

pub fn poster(path: &Path) -> io::Result<Vec<u8>> {
    let output = input_command(path)
        .arg("-i")
        .arg(path)
        .args([
            "-map",
            "0:v:0",
            "-an",
            "-vf",
            FIT,
            "-frames:v",
            "1",
            "-c:v",
            "mjpeg",
            "-q:v",
            "2",
            "-f",
            "image2pipe",
            "pipe:1",
        ])
        .output()?;
    if output.status.success() && !output.stdout.is_empty() {
        Ok(output.stdout)
    } else {
        Err(io::Error::other(
            String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        ))
    }
}

pub struct MotionBackground {
    process: Process,
    frames: Option<Receiver<egui::ColorImage>>,
    thread: Option<std::thread::JoinHandle<()>>,
    frame_period: Duration,
    next_frame: Option<Instant>,
}

impl MotionBackground {
    pub fn start(ctx: &egui::Context, path: &Path) -> Self {
        Self::start_filtered(
            ctx,
            path,
            [WIDTH, HEIGHT],
            Some(&format!("{FIT},fps={CUSTOM_FPS}")),
            CUSTOM_FPS,
        )
    }

    pub fn start_built_in(ctx: &egui::Context, path: &Path) -> Self {
        Self::start_filtered(ctx, path, [FULL_WIDTH, FULL_HEIGHT], Some(BUILT_IN_FIT), 24)
    }

    fn start_filtered(
        ctx: &egui::Context,
        path: &Path,
        size: [usize; 2],
        filter: Option<&str>,
        fps: u32,
    ) -> Self {
        let process = Process::default();
        let decoder = process.clone();
        let (tx, frames) = mpsc::sync_channel(FRAME_BUFFER);
        let ctx = ctx.clone();
        let path = path.to_path_buf();
        let filter = filter.map(str::to_owned);
        let thread = std::thread::spawn(move || {
            let mut command = input_command(&path);
            command
                .args(["-stream_loop", "-1", "-i"])
                .arg(path)
                .args(["-map", "0:v:0", "-an"]);
            if let Some(filter) = filter {
                command.arg("-vf").arg(filter);
            }
            command
                .args([
                    "-fps_mode",
                    "passthrough",
                    "-pix_fmt",
                    "rgba",
                    "-f",
                    "rawvideo",
                    "pipe:1",
                ])
                .stdout(Stdio::piped())
                .stderr(Stdio::null());
            if decoder.spawn(&mut command).is_ok() {
                if let Some(mut pipe) = decoder.stdout() {
                    let mut pixels = vec![0; size[0] * size[1] * 4];
                    let mut first = true;
                    while pipe.read_exact(&mut pixels).is_ok() {
                        let frame = egui::ColorImage::from_rgba_premultiplied(size, &pixels);
                        if tx.send(frame).is_err() {
                            break;
                        }
                        if std::mem::take(&mut first) {
                            ctx.request_repaint();
                        }
                    }
                }
                decoder.finish();
            }
        });
        Self {
            process,
            frames: Some(frames),
            thread: Some(thread),
            frame_period: Duration::from_secs_f64(1.0 / f64::from(fps)),
            next_frame: None,
        }
    }

    pub fn poll(&mut self, ctx: &egui::Context) -> Option<egui::ColorImage> {
        let now = Instant::now();
        let deadline = self.next_frame.unwrap_or(now);
        if deadline > now {
            repaint_at(ctx, deadline - now);
            return None;
        }
        let frames = self.frames.as_ref()?;
        let mut frame = match frames.try_recv() {
            Ok(frame) => frame,
            Err(TryRecvError::Empty) => {
                repaint_at(ctx, Duration::from_millis(5));
                return None;
            }
            Err(TryRecvError::Disconnected) => return None,
        };
        let behind = (now - deadline).as_nanos() / self.frame_period.as_nanos();
        for _ in 0..behind.min(2) {
            if let Ok(next) = frames.try_recv() {
                frame = next;
            } else {
                break;
            }
        }
        // Start a full frame period from the frame we actually received. If
        // the decoder was late, keeping the old deadline would leave only a
        // fraction of the crossfade before the next texture swap.
        let next = now + self.frame_period;
        self.next_frame = Some(next);
        repaint_at(ctx, next.saturating_duration_since(now));
        Some(frame)
    }

    pub fn interpolate(&self, ctx: &egui::Context, frame_changed: bool) -> f32 {
        let Some(deadline) = self.next_frame else {
            return 0.0;
        };
        let remaining = deadline.saturating_duration_since(Instant::now());
        if !remaining.is_zero() {
            repaint_at(ctx, remaining.min(Duration::from_secs_f64(1.0 / 30.0)));
        }
        crossfade_mix(frame_changed, remaining, self.frame_period)
    }

    /// Whether the decoder thread has ended without producing another frame.
    /// The UI uses this to fall back to the poster instead of waiting forever.
    pub fn is_finished(&self) -> bool {
        self.thread
            .as_ref()
            .is_none_or(|thread| thread.is_finished())
    }
}

/// Start every crossfade at the newly displayed frame. Without this reset a
/// late decoder poll can leave `mix` near one exactly when the textures swap,
/// which makes the previous frame flash for one UI frame.
fn crossfade_mix(frame_changed: bool, remaining: Duration, frame_period: Duration) -> f32 {
    if frame_changed {
        return 0.0;
    }
    (1.0 - remaining.as_secs_f32() / frame_period.as_secs_f32()).clamp(0.0, 1.0)
}

fn repaint_at(ctx: &egui::Context, delay: Duration) {
    // Polling is deadline based; padding the request by a whole predicted frame
    // made every wake-up land after the deadline and pushed the frame pacing off.
    ctx.request_repaint_after(delay);
}

impl Drop for MotionBackground {
    fn drop(&mut self) {
        drop(self.frames.take());
        self.process.cancel();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn built_in_filter_preserves_the_full_range_pixels() {
        assert!(BUILT_IN_FIT.starts_with("setparams=range=pc,"));
    }

    #[test]
    fn crossfade_restarts_when_the_decoder_advances() {
        let ctx = egui::Context::default();
        let playback = MotionBackground {
            process: crate::process::Process::default(),
            frames: None,
            thread: None,
            frame_period: Duration::from_millis(42),
            next_frame: Some(Instant::now()),
        };
        assert_eq!(playback.interpolate(&ctx, true), 0.0);
        assert_eq!(playback.interpolate(&ctx, false), 1.0);
    }

    #[test]
    fn crossfade_mix_runs_from_previous_to_next_frame() {
        let period = Duration::from_millis(40);
        assert_eq!(crossfade_mix(false, period, period), 0.0);
        assert_eq!(crossfade_mix(false, Duration::from_millis(20), period), 0.5);
        assert_eq!(crossfade_mix(false, Duration::ZERO, period), 1.0);
        assert_eq!(crossfade_mix(true, Duration::ZERO, period), 0.0);
    }

    #[test]
    fn late_poll_restarts_a_full_crossfade_period() {
        let ctx = egui::Context::default();
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        tx.send(egui::ColorImage::filled([1, 1], egui::Color32::WHITE))
            .unwrap();
        let period = Duration::from_millis(40);
        let mut playback = MotionBackground {
            process: crate::process::Process::default(),
            frames: Some(rx),
            thread: None,
            frame_period: period,
            next_frame: Some(Instant::now() - Duration::from_millis(30)),
        };
        let before = Instant::now();
        assert!(playback.poll(&ctx).is_some());
        let after = Instant::now();
        let deadline = playback.next_frame.expect("poll schedules the next frame");
        assert!(deadline >= before + period);
        assert!(deadline <= after + period);
    }

    #[test]
    fn built_in_loop_plays_from_the_disk_asset() {
        // Built-in loops ship as files next to the exe (not embedded);
        // in the source tree the manifest-relative fallback finds them.
        let path = crate::background_loops::preset_loop_path("orchid-dusk")
            .expect("built-in loop asset on disk");
        let playback = MotionBackground::start_built_in(&egui::Context::default(), &path);
        let first = playback
            .frames
            .as_ref()
            .unwrap()
            .recv_timeout(Duration::from_secs(5))
            .unwrap();
        assert_eq!(first.size, [FULL_WIDTH, FULL_HEIGHT]);
        for _ in 0..5 {
            let next = playback
                .frames
                .as_ref()
                .unwrap()
                .recv_timeout(Duration::from_secs(5))
                .unwrap();
            if next.pixels != first.pixels {
                return;
            }
        }
        panic!("the built-in background did not animate");
    }

    #[test]
    fn gifs_and_videos_produce_posters_and_loop_from_local_copies() {
        let directory = tempfile::tempdir().unwrap();
        for extension in ["gif", "mp4"] {
            let file = directory.path().join(format!("fixture.{extension}"));
            let output = ffmpeg::command(&ffmpeg::ffmpeg_path())
                .args([
                    "-v",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    "testsrc=size=96x54:rate=8",
                    "-t",
                    "0.5",
                    "-filter_threads",
                    "1",
                ])
                .arg(&file)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{extension}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(!poster(&file).unwrap().is_empty());
            let local = file.with_extension("motion");
            std::fs::rename(file, &local).unwrap();
            let playback = MotionBackground::start(&egui::Context::default(), &local);
            // Two dozen 30 fps frames span 0.8 s, so the half-second source repeats.
            for _ in 0..24 {
                let frame = playback
                    .frames
                    .as_ref()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(4))
                    .unwrap_or_else(|e| panic!("{extension}: {e}"));
                assert_eq!(frame.size, [WIDTH, HEIGHT]);
            }
            drop(playback);
            // The decoder may still hold the file open on Windows; the temp
            // directory cleans it up when the test ends.
        }
    }
}
