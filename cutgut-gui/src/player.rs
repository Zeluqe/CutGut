use std::io::Read;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use cutgut::plan::VideoInfo;
use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions};

use crate::process::Process;

#[cfg(windows)]
#[link(name = "winmm")]
unsafe extern "system" {
    fn timeBeginPeriod(period: u32) -> u32;
    fn timeEndPeriod(period: u32) -> u32;
}

/// Switches the system timer to 1 ms for as long as it is alive.
///
/// Frames are paced with `park_timeout`, and Windows rounds those waits up to the
/// current timer tick — 15.6 ms by default, which is more than a whole frame at
/// 60 fps. Without this the preview judders no matter how fast the decoder is.
/// The resolution is restored when the guard is dropped.
pub struct TimerResolution(());

impl TimerResolution {
    pub fn raise() -> Self {
        #[cfg(windows)]
        unsafe {
            timeBeginPeriod(1);
        }
        Self(())
    }
}

impl Drop for TimerResolution {
    fn drop(&mut self) {
        #[cfg(windows)]
        unsafe {
            timeEndPeriod(1);
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PlaybackRate {
    Tenth,
    Quarter,
    Half,
    #[default]
    Normal,
    Double,
    Quadruple,
}

impl PlaybackRate {
    pub const OPTIONS: [Self; 6] = [
        Self::Tenth,
        Self::Quarter,
        Self::Half,
        Self::Normal,
        Self::Double,
        Self::Quadruple,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Tenth => "0.1×",
            Self::Quarter => "0.25×",
            Self::Half => "0.5×",
            Self::Normal => "1×",
            Self::Double => "2×",
            Self::Quadruple => "4×",
        }
    }

    fn scale(self) -> f64 {
        match self {
            Self::Tenth => 0.1,
            Self::Quarter => 0.25,
            Self::Half => 0.5,
            Self::Normal => 1.0,
            Self::Double => 2.0,
            Self::Quadruple => 4.0,
        }
    }

    pub fn audio_filter(self, duration: f64) -> String {
        let tempo = match self {
            Self::Tenth => ",atempo=0.5,atempo=0.5,atempo=0.5,atempo=0.8",
            Self::Quarter => ",atempo=0.5,atempo=0.5",
            Self::Half => ",atempo=0.5",
            Self::Normal => "",
            Self::Double => ",atempo=2",
            Self::Quadruple => ",atempo=2,atempo=2",
        };
        format!("atrim=duration={duration:.6}{tempo}")
    }
}

pub struct Frame {
    pub time: f64,
    pub image: ColorImage,
}

#[derive(Clone, Copy)]
pub struct PreviewSize {
    pub width: usize,
    pub height: usize,
}

impl PreviewSize {
    pub fn fit(info: &VideoInfo, max_w: f64, max_h: f64) -> Self {
        let w = info.width.max(1) as f64;
        let h = info.height.max(1) as f64;
        let scale = (max_w / w).min(max_h / h).min(1.0);
        let even = |value: f64| ((value * scale / 2.0).round() as usize).max(1) * 2;
        Self {
            width: even(w),
            height: even(h),
        }
    }

    pub fn playback(info: &VideoInfo) -> Self {
        Self::fit(info, 960.0, 640.0)
    }

    fn bytes(self) -> usize {
        self.width * self.height * 4
    }

    fn image(self, rgba: &[u8]) -> ColorImage {
        ColorImage::from_rgba_unmultiplied([self.width, self.height], rgba)
    }
}

struct Session {
    rx: Receiver<Frame>,
    stop: Arc<AtomicBool>,
    video: Process,
    audio: Process,
    thread: JoinHandle<()>,
    audio_thread: Option<JoinHandle<()>>,
    clock: Arc<OnceLock<Instant>>,
    audio_range: Option<(f64, f64, PlaybackRate)>,
}

pub struct Player {
    ctx: egui::Context,
    session: Option<Session>,
    retired: Vec<(JoinHandle<()>, Option<JoinHandle<()>>)>,
    position: Option<f64>,
    volume: Arc<AtomicU32>,
}

impl Player {
    pub fn new(ctx: egui::Context) -> Self {
        Self {
            ctx,
            session: None,
            retired: Vec::new(),
            position: None,
            volume: Arc::new(AtomicU32::new(1.0_f32.to_bits())),
        }
    }

    pub fn set_volume(&mut self, percent: f32) {
        self.volume.store(
            (percent / 100.0).clamp(0.0, 1.0).to_bits(),
            Ordering::Relaxed,
        );
    }

    pub fn position(&self) -> Option<f64> {
        self.position
    }

    pub fn is_active(&self) -> bool {
        self.session.is_some()
    }

    pub fn start(
        &mut self,
        path: &str,
        info: &VideoInfo,
        start: f64,
        end: f64,
        rate: PlaybackRate,
    ) {
        self.stop();
        let (tx, rx) = mpsc::sync_channel(2);
        let stop = Arc::new(AtomicBool::new(false));
        let video = Process::default();
        let audio = Process::default();
        let clock = Arc::new(OnceLock::new());
        let size = PreviewSize::playback(info);
        let scale = rate.scale();
        let fps = (info.fps.clamp(12.0, 30.0) / scale.max(1.0)).max(10.0);
        let duration = (end - start).max(0.001);
        let ctx = self.ctx.clone();
        let decoder = video.clone();
        let worker_stop = stop.clone();
        let worker_clock = clock.clone();
        let source = path.to_owned();

        let audio_thread = info.has_audio().then(|| {
            let path = source.clone();
            let clock = clock.clone();
            let stop = stop.clone();
            let decoder = audio.clone();
            #[cfg(windows)]
            let volume = self.volume.clone();
            std::thread::spawn(move || {
                #[cfg(windows)]
                crate::audio::run(path, start, end, rate, volume, clock, stop, decoder);
                #[cfg(not(windows))]
                play_audio(&path, start, end, rate, clock, stop, decoder);
            })
        });

        let thread = std::thread::spawn(move || {
            let mut command = decoder_command(&source, start, size);
            command.args([
                "-t",
                &format!("{duration:.6}"),
                "-r",
                &format!("{fps:.3}"),
                "-f",
                "rawvideo",
                "-pix_fmt",
                "rgba",
                "pipe:1",
            ]);
            if decoder.spawn(&mut command).is_ok() {
                if let Some(mut pipe) = decoder.stdout() {
                    let mut buffer = vec![0; size.bytes()];
                    let mut index = 0;
                    while !worker_stop.load(Ordering::Relaxed)
                        && pipe.read_exact(&mut buffer).is_ok()
                    {
                        let elapsed = index as f64 / fps;
                        let presentation = elapsed / scale;
                        if elapsed >= duration {
                            break;
                        }
                        if index > 0 {
                            if let Some(origin) = worker_clock.get() {
                                let delay = (*origin + Duration::from_secs_f64(presentation))
                                    .saturating_duration_since(Instant::now());
                                std::thread::park_timeout(delay);
                            }
                            if worker_stop.load(Ordering::Relaxed) {
                                break;
                            }
                        }
                        if index > 0
                            && presentation + 0.10
                                < worker_clock
                                    .get()
                                    .map_or(0.0, |origin| origin.elapsed().as_secs_f64())
                            && elapsed + 1.0 / fps < duration
                        {
                            index += 1;
                            continue;
                        }
                        let frame = Frame {
                            time: start + elapsed,
                            image: size.image(&buffer),
                        };
                        match tx.try_send(frame) {
                            Ok(()) => {
                                ctx.request_repaint();
                                if index == 0 {
                                    // Start audio and pacing only once the UI consumes frame one.
                                    while worker_clock.get().is_none()
                                        && !worker_stop.load(Ordering::Relaxed)
                                    {
                                        std::thread::park_timeout(Duration::from_millis(4));
                                    }
                                }
                            }
                            Err(mpsc::TrySendError::Full(_)) => {}
                            Err(mpsc::TrySendError::Disconnected(_)) => break,
                        }
                        index += 1;
                    }
                    if index > 0 && !worker_stop.load(Ordering::Relaxed) {
                        if let Some(origin) = worker_clock.get() {
                            let remainder = (index as f64 / fps).min(duration);
                            std::thread::park_timeout(
                                (*origin + Duration::from_secs_f64(remainder / scale))
                                    .saturating_duration_since(Instant::now()),
                            );
                        }
                    }
                }
                decoder.finish();
            }
            drop(tx);
            ctx.request_repaint();
        });

        self.session = Some(Session {
            rx,
            stop,
            video,
            audio,
            thread,
            audio_thread,
            clock,
            audio_range: None,
        });
    }

    pub fn start_audio(&mut self, path: &str, start: f64, end: f64, rate: PlaybackRate) {
        self.stop();
        let (done, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let audio = Process::default();
        let clock = Arc::new(OnceLock::from(Instant::now()));
        let worker_clock = clock.clone();
        let worker_stop = stop.clone();
        let decoder = audio.clone();
        let path = path.to_owned();
        let ctx = self.ctx.clone();
        #[cfg(windows)]
        let volume = self.volume.clone();
        let thread = std::thread::spawn(move || {
            #[cfg(windows)]
            crate::audio::run(
                path,
                start,
                end,
                rate,
                volume,
                worker_clock,
                worker_stop,
                decoder,
            );
            #[cfg(not(windows))]
            play_audio(&path, start, end, rate, worker_clock, worker_stop, decoder);
            drop(done);
            ctx.request_repaint();
        });
        self.position = Some(start);
        self.session = Some(Session {
            rx,
            stop,
            video: Process::default(),
            audio,
            thread,
            audio_thread: None,
            clock,
            audio_range: Some((start, end, rate)),
        });
    }

    pub fn stop(&mut self) {
        if let Some(session) = self.session.take() {
            session.stop.store(true, Ordering::Relaxed);
            session.thread.thread().unpark();
            session.video.cancel();
            session.audio.cancel();
            self.retired.push((session.thread, session.audio_thread));
        }
        self.position = None;
        self.retired.retain(|(video, audio)| {
            !video.is_finished() || audio.as_ref().is_some_and(|thread| !thread.is_finished())
        });
    }

    pub fn poll(&mut self) -> Option<Frame> {
        let session = self.session.as_ref()?;
        if let Some((start, end, rate)) = session.audio_range {
            let elapsed = session.clock.get().unwrap().elapsed().as_secs_f64();
            let position = (start + elapsed * rate.scale()).min(end);
            if session.thread.is_finished() {
                self.stop();
            } else {
                self.ctx.request_repaint_after(Duration::from_millis(33));
            }
            self.position = Some(position);
            return None;
        }
        let mut latest = None;
        let ended = loop {
            match session.rx.try_recv() {
                Ok(frame) => latest = Some(frame),
                Err(TryRecvError::Empty) => break false,
                Err(TryRecvError::Disconnected) => break true,
            }
        };
        if let Some(frame) = &latest {
            session.clock.get_or_init(Instant::now);
            self.position = Some(frame.time);
        }
        if ended {
            self.stop();
        }
        latest
    }
}

pub fn upload(
    ctx: &egui::Context,
    texture: &mut Option<TextureHandle>,
    name: &str,
    image: ColorImage,
) {
    if let Some(texture) = texture {
        texture.set(image, TextureOptions::LINEAR);
    } else {
        *texture = Some(ctx.load_texture(name, image, TextureOptions::LINEAR));
    }
}

fn decoder_command(path: &str, time: f64, size: PreviewSize) -> std::process::Command {
    let mut command = cutgut::ffmpeg::command(&cutgut::ffmpeg::ffmpeg_path());
    command
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-nostdin",
            "-threads",
            "2",
            "-ss",
            &format!("{time:.6}"),
            "-i",
            path,
            "-map",
            "0:v:0",
            "-an",
            "-sn",
            "-dn",
            "-filter_threads",
            "1",
            "-vf",
            &format!("scale={}:{}:flags=fast_bilinear", size.width, size.height),
            "-threads",
            "1",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    command
}

pub fn decode_still(
    path: &str,
    time: f64,
    size: PreviewSize,
    process: &Process,
) -> Option<ColorImage> {
    let mut command = decoder_command(path, time, size);
    command.args([
        "-frames:v",
        "1",
        "-f",
        "rawvideo",
        "-pix_fmt",
        "rgba",
        "pipe:1",
    ]);
    process.spawn(&mut command).ok()?;
    let mut buffer = vec![0; size.bytes()];
    let read = process
        .stdout()
        .is_some_and(|mut out| out.read_exact(&mut buffer).is_ok());
    process.finish();
    read.then(|| size.image(&buffer))
}

#[cfg(not(windows))]
fn play_audio(
    path: &str,
    start: f64,
    end: f64,
    rate: PlaybackRate,
    clock: Arc<OnceLock<Instant>>,
    stop: Arc<AtomicBool>,
    process: Process,
) {
    while clock.get().is_none() && !stop.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(5));
    }
    if stop.load(Ordering::Relaxed) {
        return;
    }
    let mut command = cutgut::ffmpeg::command(&cutgut::ffmpeg::ffplay_path());
    command
        .args([
            "-nodisp",
            "-vn",
            "-autoexit",
            "-loglevel",
            "quiet",
            "-ss",
            &format!("{start:.6}"),
            "-t",
            &format!("{:.6}", end - start),
            "-af",
            &rate.audio_filter(end - start),
            path,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if process.spawn(&mut command).is_ok() {
        while !stop.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(10));
        }
        process.finish();
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.stop();
        for (video, audio) in self.retired.drain(..) {
            let _ = video.join();
            if let Some(audio) = audio {
                let _ = audio.join();
            }
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn audio_tempo_matches_every_preview_speed() {
        let sample_rate = 16_000.0;
        let ffmpeg = cutgut::ffmpeg::ffmpeg_path();
        for rate in PlaybackRate::OPTIONS {
            let filter = rate.audio_filter(2.0);
            let args = [
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:sample_rate=16000:duration=3",
                "-af",
                &filter,
                "-f",
                "s16le",
                "pipe:1",
            ]
            .map(str::to_owned);
            let output = cutgut::ffmpeg::run_process(&ffmpeg, &args).unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            let duration = output.stdout.len() as f64 / (sample_rate * 2.0);
            let expected = 2.0 / rate.scale();
            assert!(
                (duration - expected).abs() < 0.06 * expected,
                "{}: {duration:.3}s vs {expected:.3}s",
                rate.label()
            );
        }
    }

    #[test]
    fn stop_cancels_both_decoders_without_waiting_on_the_ui() {
        let path = "../temp/rust_test/sample.mp4";
        if !Path::new(path).is_file() {
            eprintln!("sample clip missing, skipping process integration test");
            return;
        }
        let info = cutgut::media::probe_video(path).expect("sample information");
        let mut player = Player::new(egui::Context::default());
        player.set_volume(0.0);
        for start in [0.0, 2.0, 1.0] {
            player.start(path, &info, start, info.duration, PlaybackRate::Normal);
            let deadline = Instant::now() + Duration::from_secs(4);
            let frame = loop {
                if let Some(frame) = player.poll() {
                    break frame;
                }
                assert!(
                    player.is_active() && Instant::now() < deadline,
                    "first frame"
                );
                std::thread::sleep(Duration::from_millis(5));
            };
            assert_eq!(frame.time, start);
            let session = player.session.as_ref().unwrap();
            let video = session.video.clone();
            let audio = session.audio.clone();
            assert!(video.id().is_some());
            let deadline = Instant::now() + Duration::from_secs(2);
            while audio.id().is_none() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(audio.id().is_some(), "audio decoder started");
            let stop = Instant::now();
            player.stop();
            assert!(stop.elapsed() < Duration::from_millis(150));
            let deadline = Instant::now() + Duration::from_secs(2);
            while (video.id().is_some() || audio.id().is_some()) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(
                video.id().is_none() && audio.id().is_none(),
                "workers reaped the decoders"
            );
            assert!(!player.is_active());
        }
    }
}
