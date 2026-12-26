//! GUI-side owner of the recorder process.
//!
//! The recorder is this same executable launched with `--recorder`: a
//! separate process with a hidden window, so closing the editor (or it
//! crashing) never takes a capture session down with it, and disabling clips
//! really terminates capture — the service sends `shutdown`, and if the
//! process does not exit promptly it is killed. What remains after that is
//! checked by [`RecorderService::poll`]: an exited child drops the service
//! back to `Disabled` with no pipes, threads or GPU sessions left behind.
//!
//! The channel is line-delimited JSON on the child's stdin/stdout. The reader
//! thread blocks on `read_line` (no polling), forwards events, and asks egui
//! to repaint so a finished clip appears in the gallery without a timer.

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use cutgut::clipcap::RecorderConfig;
use eframe::egui;

use crate::settings::Settings;

#[derive(Clone, Debug, PartialEq)]
pub enum RecorderState {
    Disabled,
    Starting,
    Running { encoder: String, buffered_s: u32 },
    Stopping,
    Failed(String),
}

#[derive(Clone, Debug)]
pub enum RecorderEvent {
    Ready {
        encoder: String,
    },
    Buffering {
        seconds: u32,
    },
    // The path rides along for listeners that want it; the app currently
    // rescans the gallery on any clip instead of trusting it.
    ClipReady {
        #[allow(dead_code)]
        path: PathBuf,
    },
    /// Trigger the desktop really bound for the clip hotkey; empty when no
    /// global shortcut could be registered.
    Hotkey {
        trigger: String,
    },
    Warning(String),
    Error(String),
    Exited,
}

pub struct RecorderService {
    state: RecorderState,
    child: Option<Child>,
    stdin: Option<ChildStdin>,
    events: Receiver<RecorderEvent>,
    desired: bool,
    stop_requested_at: Option<Instant>,
}

impl Default for RecorderService {
    fn default() -> Self {
        Self::new()
    }
}

impl RecorderService {
    pub fn new() -> Self {
        let (_, rx) = mpsc::channel();
        Self {
            state: RecorderState::Disabled,
            child: None,
            stdin: None,
            events: rx,
            desired: false,
            stop_requested_at: None,
        }
    }

    pub fn state(&self) -> &RecorderState {
        &self.state
    }

    pub fn is_active(&self) -> bool {
        matches!(
            self.state,
            RecorderState::Starting | RecorderState::Running { .. }
        )
    }

    /// Snapshot sent to the recorder process at launch.
    pub fn recorder_config(settings: &Settings) -> RecorderConfig {
        let recorder = &settings.recorder;
        RecorderConfig {
            clip_seconds: recorder.clip_seconds,
            fps: recorder.fps,
            // u32::MAX is the "auto" sentinel the engine resolves against
            // the foreground window's monitor.
            monitor_idx: if recorder.monitor < 0 {
                u32::MAX
            } else {
                recorder.monitor as u32
            },
            monitor_follow_focus: recorder.monitor_follow_focus,
            only_in_games: recorder.only_in_games,
            pause_on_idle: recorder.pause_on_idle,
            encoder: recorder.encoder_name().to_string(),
            video_format: recorder.format_name().to_string(),
            container: recorder.container,
            bitrate_mbps: recorder.bitrate_mbps,
            capture_backend: recorder.capture_backend.clone(),
            audio_mode: recorder.audio_mode_name().to_string(),
            audio_auto_detect: recorder.audio_auto_detect,
            audio_threshold_db: recorder.audio_threshold_db.clamp(-60.0, 0.0),
            audio_include_apps: recorder.audio_include_apps.clone(),
            audio_exclude_apps: recorder.audio_exclude_apps.clone(),
            include_mic: recorder.include_mic,
            microphone_id: recorder.microphone_id.clone(),
            microphone_label: recorder.microphone_label.clone(),
            include_discord: recorder.include_discord,
            // One-shot editing of a practically quiet recording is opt-in: the
            // current GUI leaves it off, with the explicit environment opt-in
            // intended for listening/evaluation before a UI setting is introduced.
            assembly_loudnorm: matches!(
                std::env::var("CUTGUT_ASSEMBLY_LOUDNORM")
                    .ok()
                    .as_deref()
                    .map(str::to_ascii_lowercase)
                    .as_deref(),
                Some("1" | "true" | "yes" | "on")
            ),
            clips_dir: recorder.clips_dir.clone(),
            organize_by_app: recorder.organize_by_app,
            ring_dir: crate::settings::config_dir()
                .join("recorder-ring")
                .to_string_lossy()
                .into_owned(),
            ffmpeg_path: cutgut::ffmpeg::ffmpeg_path(),
            hotkey: recorder.hotkey.clone(),
            game_pid: 0,
            discord_pid: 0,
        }
    }

    pub fn start(&mut self, settings: &Settings, ctx: &egui::Context) -> Result<(), String> {
        if self.is_active() || matches!(self.state, RecorderState::Stopping) {
            return Ok(());
        }
        self.desired = true;
        let config_dir = crate::settings::config_dir();
        std::fs::create_dir_all(&config_dir).map_err(|e| e.to_string())?;
        let config_path = config_dir.join("recorder-config.json");
        let config = Self::recorder_config(settings);
        let text = serde_json::to_string_pretty(&config).map_err(|e| e.to_string())?;
        std::fs::write(&config_path, text).map_err(|e| e.to_string())?;

        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let log_path = config_dir.join("recorder.log");
        crate::log::prepare_log(&log_path).map_err(|e| e.to_string())?;

        let mut command = Command::new(exe);
        command
            .arg("--recorder")
            .arg(&config_path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let mut child = command
            .spawn()
            .map_err(|e| format!("recorder start: {e}"))?;
        let stdin = child.stdin.take();
        let stdout = child.stdout.take();
        if let Some(stderr) = child.stderr.take() {
            crate::log::pipe_stderr_to_log(stderr, log_path);
        }
        let (tx, rx) = mpsc::channel();
        self.events = rx;
        if let Some(stdout) = stdout {
            let repaint = ctx.clone();
            std::thread::spawn(move || {
                let reader = BufReader::new(stdout);
                for line in reader.lines() {
                    let Ok(line) = line else { break };
                    let Ok(value) = serde_json::from_str::<serde_json::Value>(&line) else {
                        continue;
                    };
                    let event = match value.get("event").and_then(|v| v.as_str()) {
                        Some("ready") => Some(RecorderEvent::Ready {
                            encoder: value
                                .get("encoder")
                                .and_then(|v| v.as_str())
                                .unwrap_or("unknown")
                                .to_string(),
                        }),
                        Some("buffering") => Some(RecorderEvent::Buffering {
                            seconds: value.get("seconds").and_then(|v| v.as_u64()).unwrap_or(0)
                                as u32,
                        }),
                        Some("clip_ready") => {
                            value.get("path").and_then(|v| v.as_str()).map(|path| {
                                RecorderEvent::ClipReady {
                                    path: PathBuf::from(path),
                                }
                            })
                        }
                        Some("hotkey") => Some(RecorderEvent::Hotkey {
                            trigger: value
                                .get("trigger")
                                .and_then(|v| v.as_str())
                                .unwrap_or_default()
                                .to_string(),
                        }),
                        Some("warning") => Some(RecorderEvent::Warning(
                            value
                                .get("message")
                                .and_then(|v| v.as_str())
                                .unwrap_or_default()
                                .to_string(),
                        )),
                        Some("error") => Some(RecorderEvent::Error(
                            value
                                .get("message")
                                .and_then(|v| v.as_str())
                                .unwrap_or("recorder error")
                                .to_string(),
                        )),
                        _ => None,
                    };
                    if let Some(event) = event {
                        if tx.send(event).is_err() {
                            break;
                        }
                        repaint.request_repaint();
                    }
                }
                let _ = tx.send(RecorderEvent::Exited);
                repaint.request_repaint();
            });
        }
        self.child = Some(child);
        self.stdin = stdin;
        self.state = RecorderState::Starting;
        self.stop_requested_at = None;
        ctx.request_repaint_after(Duration::from_millis(200));
        Ok(())
    }

    fn send(&mut self, value: serde_json::Value) {
        if let Some(stdin) = self.stdin.as_mut() {
            let _ = writeln!(stdin, "{value}");
            let _ = stdin.flush();
        }
    }

    pub fn clip_now(&mut self) {
        if self.is_active() {
            self.send(serde_json::json!({ "cmd": "clip" }));
        }
    }

    pub fn set_hotkey(&mut self, binding: &str) {
        if self.is_active() {
            self.send(serde_json::json!({ "cmd": "set_hotkey", "binding": binding }));
        }
    }

    /// Asks the recorder to finish any in-flight clip, release every capture
    /// and audio session, and exit. The child handle is reaped in `poll`;
    /// a process that ignores shutdown is killed after a grace period.
    pub fn stop(&mut self, ctx: &egui::Context) {
        self.desired = false;
        if self.child.is_none() {
            self.state = RecorderState::Disabled;
            return;
        }
        self.state = RecorderState::Stopping;
        self.stop_requested_at = Some(Instant::now());
        self.send(serde_json::json!({ "cmd": "shutdown" }));
        ctx.request_repaint_after(Duration::from_millis(150));
    }

    fn reap_child(&mut self) {
        if let Some(mut child) = self.child.take() {
            match child.try_wait() {
                Ok(Some(_)) => {}
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                }
            }
        }
        self.stdin = None;
    }

    /// Drains recorder events and advances the lifecycle state. Returns the
    /// events for the app to surface (toasts, gallery reload).
    pub fn poll(&mut self, ctx: &egui::Context) -> Vec<RecorderEvent> {
        let mut events = Vec::new();
        while let Ok(event) = self.events.try_recv() {
            events.push(event);
        }
        for event in &events {
            match event {
                RecorderEvent::Ready { encoder } => {
                    self.state = RecorderState::Running {
                        encoder: encoder.clone(),
                        buffered_s: 0,
                    };
                }
                RecorderEvent::Buffering { seconds } => {
                    if let RecorderState::Running { buffered_s, .. } = &mut self.state {
                        *buffered_s = *seconds;
                    }
                }
                RecorderEvent::Error(message) => {
                    if !matches!(self.state, RecorderState::Stopping) {
                        self.state = RecorderState::Failed(message.clone());
                    }
                }
                RecorderEvent::Exited => {
                    // Any exit while we still want the recorder running is a
                    // failure to report, not a silent "disabled".
                    let was_stopping = matches!(self.state, RecorderState::Stopping);
                    self.reap_child();
                    if was_stopping || !self.desired {
                        self.state = RecorderState::Disabled;
                    } else if matches!(self.state, RecorderState::Failed(_)) {
                        // Keep the failure message that preceded the exit.
                    } else {
                        self.state = RecorderState::Failed(
                            "Recorder process exited unexpectedly.".to_string(),
                        );
                    }
                }
                _ => {}
            }
        }
        if matches!(self.state, RecorderState::Stopping) {
            let overdue = self
                .stop_requested_at
                .map(|at| at.elapsed() > Duration::from_secs(3))
                .unwrap_or(false);
            if overdue {
                self.reap_child();
                self.state = RecorderState::Disabled;
                self.stop_requested_at = None;
            } else {
                ctx.request_repaint_after(Duration::from_millis(150));
            }
        }
        if matches!(self.state, RecorderState::Starting) {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
        events
    }
}
