//! Linux instant-replay engine.
//!
//! The Windows engine grabs the screen through DXGI, keeps its own ring of
//! half-second segments and stitches them with FFmpeg. None of that exists on
//! Linux, and neither does a compositor API a client may capture from, so here
//! `gpu-screen-recorder` (GSR) owns capture, hardware encoding and the replay
//! buffer: it grabs the screen on the GPU (KMS on Wayland, X11 on an X
//! session), keeps the last N seconds in memory and writes a finished file when
//! asked over its IPC socket.
//!
//! This module owns that process, maps the recorder settings onto its options
//! and speaks the same line-delimited JSON protocol as the Windows engine, so
//! `recorder_service` and the settings UI stay exactly as they are. For MKV,
//! `gpu-screen-recorder` saves the replay straight into a hidden staging folder
//! inside `clips_dir` (same filesystem, zero extra copy) and CutGut moves it
//! into place atomically with a `.cutgut.json` sidecar holding the game label
//! and per-track audio titles (no second `ffmpeg -c copy` remux). MP4 keeps the
//! remux path so video stays stream-copied while audio is transcoded to AAC
//! with `+faststart` for player compatibility.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::FileTypeExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use cutgut::clipcap::{self, ClipManifest, ClipTrack, RecorderConfig, RecordingContainer};
use serde_json::{json, Value};

use crate::game_detect;
use crate::recorder_hotkey as hotkey;

const GSR: &str = "gpu-screen-recorder";
/// Gap between the `buffering` heartbeats the GUI shows.
const HEARTBEAT: Duration = Duration::from_secs(5);
/// How long a fresh capture process may take to open its IPC socket.
const START_TIMEOUT: Duration = Duration::from_secs(30);
/// App name that matches nothing, used to ask for every application's audio.
const ANY_APP: &str = "__cutgut_none__";
/// Lines of capture-process stderr kept for the error messages.
const TAIL_LINES: usize = 40;
/// How long a game sighting counts as "a game is in front".
const GAME_SIGHTING_WINDOW: Duration = Duration::from_secs(3);
/// A session younger than this is never restarted for a new game: the watcher
/// needs a moment to see what is in front of the session that just started.
const GAME_TRACK_GRACE: Duration = Duration::from_secs(5);
/// Smart Idle Pause: how long the session may sit idle before capture stops.
const IDLE_PAUSE_AFTER: Duration = Duration::from_secs(15);
/// How often idleness is re-checked; every check may spawn a helper process.
const IDLE_POLL: Duration = Duration::from_secs(2);

/// One microphone the user can pick in the Clips settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CaptureDevice {
    pub id: String,
    pub label: String,
}

/// One application holding an active audio stream.
#[derive(Clone, Debug)]
pub struct AudioSessionApp {
    pub stem: String,
    pub label: String,
    pub peak: f32,
}

/// Microphones offered by the capture process.
pub fn list_capture_devices() -> Vec<CaptureDevice> {
    gsr_lines(&["--list-audio-devices"])
        .into_iter()
        .filter_map(|line| {
            let (id, label) = line.split_once('|')?;
            let id = id.trim().to_owned();
            // Output monitors are playback endpoints, not microphones.
            if id.ends_with(".monitor") {
                return None;
            }
            Some(CaptureDevice {
                id,
                label: label.trim().to_owned(),
            })
        })
        .collect()
}

/// Applications with an audio stream. GSR reports names only, so there is no
/// pid or level to carry: the pickers use the stem and the label.
pub fn list_audio_session_apps() -> Vec<AudioSessionApp> {
    gsr_lines(&["--list-application-audio"])
        .into_iter()
        .map(|name| AudioSessionApp {
            stem: name.to_lowercase(),
            label: clipcap::sanitize_label(&name),
            peak: 0.0,
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Protocol
// ---------------------------------------------------------------------------

static STDOUT: Mutex<()> = Mutex::new(());

fn emit(value: Value) {
    let _guard = STDOUT.lock().unwrap_or_else(|e| e.into_inner());
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{value}");
    let _ = out.flush();
}

fn engine_log(text: &str) {
    crate::log::write("recorder", text);
}

fn warn(message: impl Into<String>) {
    let message = message.into();
    engine_log(&format!("warning: {message}"));
    emit(json!({ "event": "warning", "message": message }));
}

fn fail(message: impl Into<String>) {
    let message = message.into();
    engine_log(&format!("error: {message}"));
    emit(json!({ "event": "error", "message": message }));
}

// ---------------------------------------------------------------------------
// Capture process
// ---------------------------------------------------------------------------

const GSR_CMD_TIMEOUT: Duration = Duration::from_secs(10);
const IPC_WRITE_TIMEOUT: Duration = Duration::from_secs(5);
const IPC_STOP_TIMEOUT: Duration = Duration::from_secs(2);
const IPC_SAVE_TIMEOUT: Duration = Duration::from_secs(30);

fn gsr_text(args: &[&str]) -> Option<String> {
    let owned: Vec<String> = args.iter().map(|s| (*s).to_owned()).collect();
    let output = cutgut::ffmpeg::run_process_timeout(GSR, &owned, GSR_CMD_TIMEOUT).ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn gsr_lines(args: &[&str]) -> Vec<String> {
    gsr_text(args)
        .map(|text| {
            text.lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn monitors() -> Vec<String> {
    gsr_lines(&["--list-monitors"])
        .into_iter()
        .filter_map(|line| line.split('|').next().map(|name| name.trim().to_owned()))
        .filter(|name| !name.is_empty())
        .collect()
}

fn wayland_session() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some()
}

fn command_text(program: &str, args: &[&str]) -> Option<String> {
    let output = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Smart Idle Pause. The session counts as idle when it is locked, when the
/// desktop reports it idle, or when X11 has seen no input for
/// `IDLE_PAUSE_AFTER`. An application that still holds an audio stream keeps
/// the capture awake: a video playing on the desktop must stay clippable
/// without touching the mouse. A missing helper only means "not idle", so an
/// unusual desktop never stops a capture by accident.
fn session_idle() -> bool {
    if !gsr_lines(&["--list-application-audio"]).is_empty() {
        return false;
    }
    if let Some(session) = std::env::var("XDG_SESSION_ID")
        .ok()
        .filter(|id| !id.is_empty())
    {
        for property in ["LockedHint", "IdleHint"] {
            if command_text(
                "loginctl",
                &["show-session", &session, "-p", property, "--value"],
            )
            .is_some_and(|text| text.trim().eq_ignore_ascii_case("yes"))
            {
                return true;
            }
        }
    }
    command_text("xprintidle", &[])
        .and_then(|text| text.trim().parse::<u64>().ok())
        .is_some_and(|millis| millis >= IDLE_PAUSE_AFTER.as_millis() as u64)
}

/// Throttles the idleness check, so the helper processes it spawns run at
/// `IDLE_POLL` cadence however often the supervisor loops.
struct IdleWatch {
    checked_at: Instant,
    idle: bool,
}

impl IdleWatch {
    fn new() -> Self {
        Self {
            checked_at: Instant::now() - IDLE_POLL,
            idle: false,
        }
    }

    fn idle(&mut self) -> bool {
        if self.checked_at.elapsed() >= IDLE_POLL {
            self.checked_at = Instant::now();
            self.idle = session_idle();
        }
        self.idle
    }
}

/// One audio track the capture process records, and how CutGut names it.
#[derive(Clone, Debug)]
struct AudioTrack {
    /// Value of a single `-a` argument. GSR refuses an argument that mixes
    /// `app:` with `app-inverse:`, so every track is one kind or the other;
    /// several sources of one kind in the same argument are recorded into
    /// that one track, and each argument becomes a track of its own.
    source: String,
    role: &'static str,
    label: String,
}

/// The tracks to record: one per application that is playing, and a catch-all
/// that leaves every one of them out.
fn audio_tracks(
    config: &RecorderConfig,
    apps: &[String],
    devices: &[CaptureDevice],
    game: Option<&game_detect::Game>,
) -> (Vec<AudioTrack>, Vec<String>) {
    let mut warnings = Vec::new();
    let excluded = never_capture(config, apps);
    let pinned = pinned_apps(config, apps, &excluded, &mut warnings);
    let mut tracks = split_tracks(config, apps, &excluded, &pinned, game, &mut warnings);
    if config.include_mic {
        let wanted = config.microphone_id.trim();
        let source = if wanted.is_empty() || wanted == "default_input" {
            "default_input".to_owned()
        } else if devices.iter().any(|device| device.id == wanted) {
            format!("device:{wanted}")
        } else {
            warnings
                .push("the chosen microphone is unavailable; using the default input".to_owned());
            "default_input".to_owned()
        };
        tracks.push(AudioTrack {
            source,
            role: "microphone",
            label: "Microphone".to_owned(),
        });
    }
    (tracks, warnings)
}

/// The applications the user never wants recorded, spelled the way the
/// audio server spells them.
fn never_capture(config: &RecorderConfig, apps: &[String]) -> Vec<String> {
    let mut excluded: Vec<String> = Vec::new();
    for stem in &config.audio_exclude_apps {
        let stem = stem.trim();
        if stem.is_empty() {
            continue;
        }
        let name = resolve_app(stem, apps).unwrap_or_else(|| stem.to_owned());
        if !excluded
            .iter()
            .any(|known| known.eq_ignore_ascii_case(&name))
        {
            excluded.push(name);
        }
    }
    excluded
}

/// The applications the user pinned to a track of their own, Discord
/// included. An application that is silent right now keeps its name: GSR
/// leaves the track silent and picks the stream up once it starts playing.
fn pinned_apps(
    config: &RecorderConfig,
    apps: &[String],
    excluded: &[String],
    warnings: &mut Vec<String>,
) -> Vec<String> {
    if config.audio_mode == "system" {
        return Vec::new();
    }
    let mut wanted: Vec<String> = Vec::new();
    let mut push = |stem: &str| {
        let stem = stem.trim();
        if stem.is_empty() || wanted.iter().any(|name| name.eq_ignore_ascii_case(stem)) {
            return;
        }
        wanted.push(stem.to_owned());
    };
    for stem in &config.audio_include_apps {
        push(stem);
    }
    if config.include_discord {
        push("discord");
    }
    let mut pinned: Vec<String> = Vec::new();
    for stem in &wanted {
        let name = resolve_app(stem, apps).unwrap_or_else(|| {
            warnings.push(format!(
                "\"{stem}\" is not playing audio right now; its track stays silent until it does"
            ));
            stem.clone()
        });
        // Never-capture wins over a pinned app.
        if excluded
            .iter()
            .any(|known| known.eq_ignore_ascii_case(&name))
            || pinned.iter().any(|known| known.eq_ignore_ascii_case(&name))
        {
            continue;
        }
        pinned.push(name);
    }
    pinned
}

/// Claims an application name for a track of its own, and remembers it so the
/// catch-all track can leave it out.
fn claim(left_out: &mut Vec<String>, excluded: &[String], name: &str) -> bool {
    if excluded
        .iter()
        .any(|known| known.eq_ignore_ascii_case(name))
        || left_out
            .iter()
            .any(|known| known.eq_ignore_ascii_case(name))
    {
        return false;
    }
    left_out.push(name.to_owned());
    true
}

/// One track per application, the game first, and a catch-all track that
/// leaves every one of them out. GSR adds up the `app-inverse:` sources of a
/// track, so nothing is recorded twice and an application that starts playing
/// after the capture does still lands on the catch-all.
fn split_tracks(
    config: &RecorderConfig,
    apps: &[String],
    excluded: &[String],
    pinned: &[String],
    game: Option<&game_detect::Game>,
    warnings: &mut Vec<String>,
) -> Vec<AudioTrack> {
    let system_track = config.audio_mode != "apps";
    let mut tracks = Vec::new();
    let mut left_out: Vec<String> = Vec::new();

    if config.audio_mode != "system" {
        // The game's audio streams may carry the binary name, the window class
        // or the display name, and GSR picks a name up once the game starts
        // playing.
        if let Some(game) = game {
            let aliases: Vec<String> = game
                .aliases
                .iter()
                .filter(|alias| claim(&mut left_out, excluded, alias))
                .cloned()
                .collect();
            if !aliases.is_empty() {
                tracks.push(AudioTrack {
                    source: aliases
                        .iter()
                        .map(|alias| format!("app:{alias}"))
                        .collect::<Vec<_>>()
                        .join("|"),
                    role: "game",
                    label: game.name.clone(),
                });
            }
        }

        for name in pinned {
            if claim(&mut left_out, excluded, name) {
                tracks.push(AudioTrack {
                    source: format!("app:{name}"),
                    role: if name.eq_ignore_ascii_case("discord") {
                        "discord"
                    } else {
                        "game"
                    },
                    label: name.clone(),
                });
            }
        }

        // Everything else that is playing audio right now.
        for name in apps {
            if claim(&mut left_out, excluded, name) {
                tracks.push(AudioTrack {
                    source: format!("app:{name}"),
                    role: "game",
                    label: name.clone(),
                });
            }
        }
    }

    // An application the user never wants recorded is left out of the
    // catch-all too, so it is not recorded at all.
    for name in excluded {
        if !left_out
            .iter()
            .any(|known| known.eq_ignore_ascii_case(name))
        {
            left_out.push(name.clone());
        }
    }

    let (source, label) = if left_out.is_empty() {
        if system_track {
            ("default_output".to_owned(), "System audio".to_owned())
        } else {
            // Nothing to name: the Windows engine measures which apps are
            // sounding and gives each its own track. There is no per-app
            // level meter here, so every application's audio is captured.
            if !config.audio_auto_detect {
                warnings.push(
                    "automatic app detection is not available on Linux; recording all application audio"
                        .to_owned(),
                );
            }
            (
                format!("app-inverse:{ANY_APP}"),
                "All applications".to_owned(),
            )
        }
    } else {
        (
            left_out
                .iter()
                .map(|name| format!("app-inverse:{name}"))
                .collect::<Vec<_>>()
                .join("|"),
            "Other audio".to_owned(),
        )
    };
    tracks.push(AudioTrack {
        source,
        role: if system_track { "system" } else { "game" },
        label,
    });
    tracks
}

fn resolve_app(stem: &str, apps: &[String]) -> Option<String> {
    apps.iter()
        .find(|name| name.eq_ignore_ascii_case(stem))
        .cloned()
}

fn codec(config: &RecorderConfig) -> &'static str {
    // GSR's software encoder only speaks H.264.
    if config.video_format == "av1" && config.encoder != "cpu" {
        "av1"
    } else {
        "h264"
    }
}

fn encoder_label(config: &RecorderConfig) -> String {
    format!("{} ({GSR})", codec(config))
}

fn gsr_args(
    config: &RecorderConfig,
    source: &str,
    portal: bool,
    audio: &[AudioTrack],
    staging: &Path,
    socket: &Path,
    token_file: &Path,
) -> Vec<String> {
    let mut args = vec![
        "-w".to_owned(),
        source.to_owned(),
        "-f".to_owned(),
        config.effective_fps().to_string(),
        "-r".to_owned(),
        config.effective_clip_seconds().to_string(),
        "-c".to_owned(),
        "mkv".to_owned(),
        "-k".to_owned(),
        codec(config).to_owned(),
    ];
    if config.encoder == "cpu" {
        args.extend(["-encoder".to_owned(), "cpu".to_owned()]);
    } else {
        // GSR picks the encoder the GPU vendor provides, so a Windows choice
        // like "nvenc" on an AMD card cannot be honoured literally; falling
        // back to the CPU keeps capture alive instead of failing to start.
        args.extend(["-fallback-cpu-encoding".to_owned(), "yes".to_owned()]);
    }
    args.extend([
        "-bm".to_owned(),
        "cbr".to_owned(),
        "-q".to_owned(),
        (config.effective_bitrate_mbps() * 1000).to_string(),
        "-cursor".to_owned(),
        "yes".to_owned(),
        "-v".to_owned(),
        "no".to_owned(),
        // The replay buffer lives in memory: nothing is written to disk
        // until a clip is saved.
        "-replay-storage".to_owned(),
        "ram".to_owned(),
        "-restart-replay-on-save".to_owned(),
        "no".to_owned(),
    ]);
    if portal {
        args.extend([
            "-restore-portal-session".to_owned(),
            "yes".to_owned(),
            "-portal-session-token-filepath".to_owned(),
            token_file.to_string_lossy().into_owned(),
        ]);
    }
    for track in audio {
        args.extend(["-a".to_owned(), track.source.clone()]);
    }
    args.extend([
        "-o".to_owned(),
        staging.to_string_lossy().into_owned(),
        "-ipc".to_owned(),
        socket.to_string_lossy().into_owned(),
    ]);
    args
}

type LogTail = Arc<Mutex<Vec<String>>>;

fn spawn_gsr(args: &[String], log_path: &Path) -> Result<(Child, LogTail), String> {
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path)
        .map_err(|e| format!("recorder log: {e}"))?;
    let mut child = Command::new(GSR)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("start {GSR}: {e}"))?;
    let tail = Arc::new(Mutex::new(Vec::new()));
    if let Some(stderr) = child.stderr.take() {
        let tail = tail.clone();
        std::thread::spawn(move || {
            let mut log = std::io::BufWriter::new(log);
            for line in BufReader::new(stderr).lines() {
                let Ok(line) = line else { break };
                let _ = writeln!(log, "{line}");
                let mut tail = tail.lock().unwrap_or_else(|e| e.into_inner());
                tail.push(line);
                if tail.len() > TAIL_LINES {
                    tail.remove(0);
                }
            }
        });
    }
    Ok((child, tail))
}

fn tail_text(tail: &LogTail) -> String {
    let tail = tail.lock().unwrap_or_else(|e| e.into_inner());
    if tail.is_empty() {
        "no output".to_owned()
    } else {
        tail.join(" | ")
    }
}

fn socket_ready(socket: &Path) -> bool {
    std::fs::metadata(socket)
        .map(|meta| meta.file_type().is_socket())
        .unwrap_or(false)
}

/// Asks GSR to stop without saving, then makes sure it is really gone.
fn stop_child(child: &mut Child, socket: &Path) {
    let _ = ipc_request(socket, json!({ "name": "stop" }), IPC_STOP_TIMEOUT);
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return,
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(100));
            }
            _ => break,
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

static REQUEST_ID: AtomicU64 = AtomicU64::new(1);

fn ipc_request(socket: &Path, mut request: Value, read_timeout: Duration) -> Result<Value, String> {
    let id = REQUEST_ID.fetch_add(1, Ordering::Relaxed);
    if let Some(object) = request.as_object_mut() {
        object.insert("id".to_owned(), json!(id));
    }
    let mut stream = UnixStream::connect(socket).map_err(|e| format!("recorder socket: {e}"))?;
    let _ = stream.set_write_timeout(Some(IPC_WRITE_TIMEOUT));
    let _ = stream.set_read_timeout(Some(read_timeout));
    stream
        .write_all(format!("{request}\n").as_bytes())
        .map_err(|e| format!("recorder socket: {e}"))?;
    stream
        .flush()
        .map_err(|e| format!("recorder socket: {e}"))?;
    let mut line = String::new();
    BufReader::new(stream)
        .read_line(&mut line)
        .map_err(|e| format!("recorder socket: {e}"))?;
    serde_json::from_str(line.trim()).map_err(|e| format!("recorder reply: {e}"))
}

// ---------------------------------------------------------------------------
// Engine state
// ---------------------------------------------------------------------------

enum Action {
    Clip,
    Status,
    SetHotkey(String),
    Shutdown,
}

/// What the clip path needs to know about the running capture.
#[derive(Clone)]
struct SessionInfo {
    socket: PathBuf,
    ready_at: Instant,
    encoder: String,
    monitor_idx: u32,
    tracks: Vec<AudioTrack>,
    /// The game this session gave a track of its own, if any.
    game: Option<String>,
}

struct Shared {
    config: RecorderConfig,
    hotkey: Mutex<String>,
    staging: PathBuf,
    socket: PathBuf,
    token_file: PathBuf,
    log_path: PathBuf,
    stop: AtomicBool,
    force_restart: AtomicBool,
    saving: AtomicBool,
    session: Mutex<Option<SessionInfo>>,
    /// Why capture is not running right now (games-only gate, idle pause),
    /// so a clip pressed in that window says what happened.
    paused: Mutex<Option<String>>,
    /// The last game seen in front of the user, watched by its own thread so
    /// a clip can be labelled with what was on screen when it was saved.
    game: Mutex<Option<game_detect::Sighting>>,
}

impl Shared {
    fn buffered_seconds(&self, info: &SessionInfo) -> u32 {
        (info.ready_at.elapsed().as_secs() as u32).min(self.config.effective_clip_seconds())
    }

    /// Whether a game is in front right now. The watcher refreshes the
    /// sighting about once a second, so an older one means the user is back
    /// on the desktop.
    fn game_in_front(&self) -> bool {
        let last = self.game.lock().unwrap_or_else(|e| e.into_inner());
        last.as_ref()
            .is_some_and(|sighting| sighting.at.elapsed() <= GAME_SIGHTING_WINDOW)
    }

    /// The game in front right now, with the names its audio streams may
    /// carry. A sighting older than the watcher's own refresh is the
    /// desktop.
    fn current_game(&self) -> Option<game_detect::Game> {
        let last = self.game.lock().unwrap_or_else(|e| e.into_inner());
        last.as_ref()
            .filter(|sighting| sighting.at.elapsed() <= GAME_SIGHTING_WINDOW)
            .map(|sighting| game_detect::Game {
                name: sighting.name.clone(),
                aliases: sighting.aliases.clone(),
            })
    }

    fn set_paused(&self, reason: Option<&str>) {
        *self.paused.lock().unwrap_or_else(|e| e.into_inner()) = reason.map(str::to_owned);
    }

    fn paused_reason(&self) -> Option<String> {
        self.paused
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

fn resolve_monitor(config: &RecorderConfig, portal: bool) -> (String, u32) {
    if portal {
        return ("portal".to_owned(), 0);
    }
    let monitors = monitors();
    if monitors.is_empty() {
        // GSR falls back to the whole screen when the name is unknown.
        return ("screen".to_owned(), 0);
    }
    let index = if config.monitor_idx == u32::MAX {
        0
    } else {
        (config.monitor_idx as usize).min(monitors.len() - 1)
    };
    (monitors[index].clone(), index as u32)
}

fn start_session(shared: &Shared, portal: bool) -> Result<(Child, SessionInfo), String> {
    let (source, monitor_idx) = resolve_monitor(&shared.config, portal);
    let apps = gsr_lines(&["--list-application-audio"]);
    let devices = list_capture_devices();
    let game = shared.current_game();
    let (audio, warnings) = audio_tracks(&shared.config, &apps, &devices, game.as_ref());
    for warning in warnings {
        warn(warning);
    }
    let args = gsr_args(
        &shared.config,
        &source,
        portal,
        &audio,
        &shared.staging,
        &shared.socket,
        &shared.token_file,
    );
    let _ = std::fs::remove_file(&shared.socket);
    engine_log(&format!("capture: {GSR} {}", args.join(" ")));
    let (mut child, tail) = spawn_gsr(&args, &shared.log_path)?;
    let deadline = Instant::now() + START_TIMEOUT;
    loop {
        if shared.stop.load(Ordering::Relaxed) {
            stop_child(&mut child, &shared.socket);
            return Err("stopped".to_owned());
        }
        if let Ok(Some(status)) = child.try_wait() {
            return Err(format!("{GSR} exited ({status}): {}", tail_text(&tail)));
        }
        if socket_ready(&shared.socket) {
            let info = SessionInfo {
                socket: shared.socket.clone(),
                ready_at: Instant::now(),
                encoder: encoder_label(&shared.config),
                monitor_idx,
                tracks: audio.clone(),
                game: game.map(|game| game.name),
            };
            return Ok((child, info));
        }
        if Instant::now() >= deadline {
            stop_child(&mut child, &shared.socket);
            return Err(format!("{GSR} did not start: {}", tail_text(&tail)));
        }
        std::thread::sleep(Duration::from_millis(150));
    }
}

/// Keeps a capture process alive: restarts it after an unexpected exit and
/// reports how much of the buffer is filled.
fn supervise(shared: Arc<Shared>, actions: Sender<Action>) {
    let mut portal = false;
    let mut ever_ready = false;
    let mut streak = 0u32;
    let mut idle_watch = IdleWatch::new();
    loop {
        if shared.stop.load(Ordering::Relaxed) {
            return;
        }
        if shared.config.only_in_games && !shared.game_in_front() {
            // Nothing worth capturing while the desktop is up, and a buffer
            // full of it would only push the game out of the next clip.
            shared.set_paused(Some("no game is in front"));
            while !shared.stop.load(Ordering::Relaxed) && !shared.game_in_front() {
                std::thread::sleep(Duration::from_millis(250));
            }
            continue;
        }
        if shared.config.pause_on_idle && !shared.game_in_front() && idle_watch.idle() {
            // Smart Idle Pause: a locked or untouched session has nothing to
            // capture, and GSR cannot pause, so the capture process stops and
            // a fresh buffer starts when activity returns.
            shared.set_paused(Some("the session is idle"));
            while !shared.stop.load(Ordering::Relaxed)
                && !shared.game_in_front()
                && idle_watch.idle()
            {
                std::thread::sleep(Duration::from_millis(250));
            }
            continue;
        }
        match start_session(&shared, portal) {
            Ok((mut child, info)) => {
                ever_ready = true;
                shared.set_paused(None);
                emit(json!({
                    "event": "ready",
                    "encoder": info.encoder,
                    "monitor": info.monitor_idx,
                }));
                *shared.session.lock().unwrap_or_else(|e| e.into_inner()) = Some(info.clone());
                let mut heartbeat = Instant::now();
                let mut died = false;
                let mut gated = false;
                let mut idled = false;
                let mut stale_game = None;
                while !shared.stop.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(250));
                    if matches!(child.try_wait(), Ok(Some(_))) {
                        died = true;
                        break;
                    }
                    if shared.force_restart.swap(false, Ordering::Relaxed) {
                        engine_log("capture restarted: IPC request failed or timed out");
                        break;
                    }
                    if shared.config.only_in_games && !shared.game_in_front() {
                        gated = true;
                        break;
                    }
                    if shared.config.pause_on_idle && !shared.game_in_front() && idle_watch.idle() {
                        idled = true;
                        break;
                    }
                    // A game launched after the capture started is not on any
                    // track of this session, and only a new session can give
                    // it one. This reads what the watcher already saw, so it
                    // costs nothing to ask on every tick: a clip saved right
                    // after the game came up would otherwise keep the
                    // catch-all track for seconds.
                    if shared.config.audio_mode != "system"
                        && info.ready_at.elapsed() >= GAME_TRACK_GRACE
                    {
                        if let Some(current) = shared.current_game() {
                            if info.game.as_deref() != Some(current.name.as_str()) {
                                stale_game = Some(current.name);
                                break;
                            }
                        }
                    }
                    if heartbeat.elapsed() >= HEARTBEAT {
                        heartbeat = Instant::now();
                        // A capture that stayed up long enough to fill its
                        // buffer is not a restart loop; start over on the
                        // back-off.
                        if info.ready_at.elapsed() >= Duration::from_secs(30) {
                            streak = 0;
                        }
                        emit(json!({
                            "event": "buffering",
                            "seconds": shared.buffered_seconds(&info),
                        }));
                    }
                }
                *shared.session.lock().unwrap_or_else(|e| e.into_inner()) = None;
                stop_child(&mut child, &shared.socket);
                if shared.stop.load(Ordering::Relaxed) {
                    return;
                }
                if let Some(name) = stale_game {
                    // A deliberate restart, not a failure: no back-off, and
                    // the buffer it loses is the price of the new track.
                    engine_log(&format!(
                        "capture restarted: {name} is in front and gets a track of its own"
                    ));
                    continue;
                }
                if gated {
                    engine_log("capture paused: no game in front");
                    continue;
                }
                if idled {
                    engine_log("capture paused: session idle");
                    continue;
                }
                if died {
                    warn("the capture process exited unexpectedly; restarting it");
                }
            }
            Err(error) => {
                if shared.stop.load(Ordering::Relaxed) {
                    return;
                }
                if !ever_ready && !portal && wayland_session() {
                    // Direct monitor capture can be refused (no KMS access, a
                    // compositor that hides the outputs); the screen-cast
                    // portal is the sanctioned fallback and keeps its session
                    // across restarts through the restore token.
                    warn(format!("{error}; retrying through the screen-cast portal"));
                    portal = true;
                    continue;
                }
                fail(error);
                let _ = actions.send(Action::Shutdown);
                return;
            }
        }
        streak += 1;
        let delay = match streak {
            1 => 3,
            2 => 10,
            _ => 30,
        };
        for _ in 0..(delay * 4) {
            if shared.stop.load(Ordering::Relaxed) {
                return;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }
}

// ---------------------------------------------------------------------------
// Clips
// ---------------------------------------------------------------------------

struct Probe {
    width: u32,
    height: u32,
    audio_streams: usize,
}

fn next_candidate(fallback: &Path, attempt: u32) -> PathBuf {
    let stem = fallback
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("clip");
    let extension = fallback
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or("mkv");
    fallback
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(format!("{stem}-{attempt}.{extension}"))
}

fn move_without_overwrite(
    part: &Path,
    preferred: &Path,
    fallback: &Path,
) -> std::io::Result<PathBuf> {
    // First try an atomic `hard_link` (never overwrites). If the filesystem
    // disallows hard links, reserve the destination atomically with
    // `create_new(true)` before renaming `part` into it.
    let mut candidate = preferred.to_path_buf();
    let mut attempt = 0u32;
    let mut use_create_new = false;
    loop {
        if !use_create_new {
            match std::fs::hard_link(part, &candidate) {
                Ok(()) => {
                    let _ = std::fs::remove_file(part);
                    return Ok(candidate);
                }
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(_) => {
                    use_create_new = true;
                    continue;
                }
            }
        } else {
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&candidate)
            {
                Ok(file) => {
                    drop(file);
                    if let Err(err) = std::fs::rename(part, &candidate) {
                        let _ = std::fs::remove_file(&candidate);
                        return Err(err);
                    }
                    return Ok(candidate);
                }
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(err) => return Err(err),
            }
        }
        candidate = if attempt == 0 {
            fallback.to_path_buf()
        } else {
            next_candidate(fallback, attempt)
        };
        attempt += 1;
    }
}

fn probe_clip(path: &Path) -> Option<Probe> {
    let mut args: Vec<String> = [
        "-v",
        "error",
        "-show_entries",
        "stream=codec_type,width,height",
        "-of",
        "json",
    ]
    .iter()
    .map(|arg| (*arg).to_owned())
    .collect();
    args.push(path.to_string_lossy().into_owned());
    let text = cutgut::ffmpeg::run_ffprobe(&args).ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    let mut probe = Probe {
        width: 0,
        height: 0,
        audio_streams: 0,
    };
    for stream in value.get("streams")?.as_array()? {
        match stream.get("codec_type").and_then(Value::as_str) {
            Some("video") => {
                probe.width = stream.get("width").and_then(Value::as_u64).unwrap_or(0) as u32;
                probe.height = stream.get("height").and_then(Value::as_u64).unwrap_or(0) as u32;
            }
            Some("audio") => probe.audio_streams += 1,
            _ => {}
        }
    }
    Some(probe)
}

/// Asks GSR for the buffered window, then renames the file into CutGut's
/// layout: `<clips_dir>[/<label>]/<label>_<stamp>_<n>s.<mkv|mp4>` plus a sidecar.
fn clip(shared: &Shared) {
    let info = {
        let session = shared.session.lock().unwrap_or_else(|e| e.into_inner());
        match session.clone() {
            Some(info) => info,
            None => {
                match shared.paused_reason() {
                    Some(reason) => warn(format!(
                        "capture is paused ({reason}); it resumes automatically"
                    )),
                    None => warn("clip requested before the recorder was ready"),
                }
                return;
            }
        }
    };
    if info.ready_at.elapsed() < Duration::from_secs(2) {
        warn("the replay buffer is still filling; try again in a moment");
        return;
    }
    let reply = match ipc_request(
        &info.socket,
        json!({
            "name": "save-replay",
            "data": { "seconds": shared.config.effective_clip_seconds() },
        }),
        IPC_SAVE_TIMEOUT,
    ) {
        Ok(reply) => reply,
        Err(error) => {
            shared.force_restart.store(true, Ordering::Relaxed);
            fail(error);
            return;
        }
    };
    if reply.get("result").and_then(Value::as_str) != Some("ok") {
        fail(
            reply
                .get("data")
                .and_then(Value::as_str)
                .unwrap_or("the capture process refused to save the replay")
                .to_owned(),
        );
        return;
    }
    let Some(saved) = reply.get("data").and_then(Value::as_str).map(PathBuf::from) else {
        fail("the capture process reported no clip path".to_owned());
        return;
    };
    match finalize_clip(shared, &saved, &info) {
        Ok((path, seconds)) => {
            // The cue is played here because a window hidden in the tray gets
            // no frames, so nothing in the GUI would run to confirm the clip.
            crate::notify_sound::clip_saved();
            emit(json!({
                "event": "clip_ready",
                "path": path.to_string_lossy(),
                "seconds": seconds,
            }))
        }
        Err(error) => fail(error),
    }
}

fn finalize_clip(
    shared: &Shared,
    saved: &Path,
    info: &SessionInfo,
) -> Result<(PathBuf, u32), String> {
    let config = &shared.config;
    // A game that was in front while the buffer was filling is what the clip
    // shows, even when the hotkey is pressed after alt-tabbing away.
    let label = {
        let last = shared.game.lock().unwrap_or_else(|e| e.into_inner());
        clipcap::sanitize_label(&game_detect::label_for(
            last.as_ref(),
            Duration::from_secs(config.effective_clip_seconds() as u64),
        ))
    };
    let probe = probe_clip(saved);
    let seconds = cutgut::media::probe_duration(saved)
        .map(|duration| duration.round().max(1.0) as u32)
        .unwrap_or_else(|| config.effective_clip_seconds());
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
    let dir = if config.organize_by_app {
        Path::new(&config.clips_dir).join(&label)
    } else {
        PathBuf::from(&config.clips_dir)
    };
    std::fs::create_dir_all(&dir).map_err(|e| format!("clips dir: {e}"))?;
    let container = config.container;
    let extension = container.extension();
    let final_base = dir.join(format!("{label}_{stamp}_{seconds}s.{extension}"));
    // Two presses inside the same second must not race on one temp file or
    // overwrite the first clip on rename.
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let part_path = dir.join(format!(
        "{label}_{stamp}_{seconds}s-{unique}.{extension}.part"
    ));
    let unique_final_path = dir.join(format!("{label}_{stamp}_{seconds}s-{unique}.{extension}"));
    let audio_streams = probe.as_ref().map(|p| p.audio_streams).unwrap_or(0);
    let final_path = if container == RecordingContainer::Mp4 {
        // MP4 players expect H.264/AV1 video and AAC audio with faststart.
        // Keep the video stream copy, and transcode audio to AAC.
        let mut args = vec![
            "-hide_banner".to_owned(),
            "-loglevel".to_owned(),
            "warning".to_owned(),
            "-y".to_owned(),
            "-i".to_owned(),
            saved.to_string_lossy().into_owned(),
            "-map".to_owned(),
            "0".to_owned(),
            "-metadata".to_owned(),
            format!("cutgut_game={label}"),
            "-c:v".to_owned(),
            "copy".to_owned(),
            "-c:a".to_owned(),
            "aac".to_owned(),
        ];
        for (index, track) in info.tracks.iter().enumerate().take(audio_streams) {
            args.push(format!("-metadata:s:a:{index}"));
            args.push(format!("title={}", track.label));
        }
        args.extend([
            "-f".to_owned(),
            container.ffmpeg_format().to_owned(),
            "-movflags".to_owned(),
            "+faststart".to_owned(),
            part_path.to_string_lossy().into_owned(),
        ]);
        let output = cutgut::ffmpeg::command(&config.ffmpeg_path)
            .args(&args)
            .output()
            .map_err(|e| format!("clip assembly: {e}"))?;
        if !output.status.success() || !part_path.is_file() {
            let _ = std::fs::remove_file(&part_path);
            let last = String::from_utf8_lossy(&output.stderr)
                .lines()
                .last()
                .unwrap_or_default()
                .to_owned();
            return Err(format!("clip assembly failed: {last}"));
        }
        let path = match move_without_overwrite(&part_path, &final_base, &unique_final_path) {
            Ok(path) => path,
            Err(error) => {
                let _ = std::fs::remove_file(&part_path);
                return Err(format!("finalize clip: {error}"));
            }
        };
        let _ = std::fs::remove_file(saved);
        path
    } else {
        // MKV: move the GSR output straight into place on the same filesystem
        // (no second `ffmpeg -c copy` remux). Game label and audio track
        // titles live in the `.cutgut.json` sidecar written below.
        match move_without_overwrite(saved, &final_base, &unique_final_path) {
            Ok(path) => path,
            Err(error) => {
                // Cross-device fallback (only if staging could not live inside
                // `clips_dir`): copy to a temp file in `dir`, move atomically,
                // and only remove `saved` once the destination is safe.
                if error.raw_os_error() == Some(18) {
                    std::fs::copy(saved, &part_path).map_err(|e| {
                        let _ = std::fs::remove_file(&part_path);
                        format!("copy clip: {e}")
                    })?;
                    let path =
                        match move_without_overwrite(&part_path, &final_base, &unique_final_path) {
                            Ok(path) => path,
                            Err(e) => {
                                let _ = std::fs::remove_file(&part_path);
                                return Err(format!("finalize clip: {e}"));
                            }
                        };
                    let _ = std::fs::remove_file(saved);
                    path
                } else {
                    return Err(format!("finalize clip: {error}"));
                }
            }
        }
    };
    let ended = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let role = if config.audio_mode == "apps" {
        "game"
    } else {
        "system"
    };
    let manifest = ClipManifest {
        label: label.clone(),
        source_kind: "desktop".to_owned(),
        monitor_idx: info.monitor_idx,
        width: probe.as_ref().map(|p| p.width).unwrap_or(0),
        height: probe.as_ref().map(|p| p.height).unwrap_or(0),
        fps: config.effective_fps(),
        encoder: info.encoder.clone(),
        seconds,
        started_unix: ended - seconds as i64,
        ended_unix: ended,
        tracks: (0..audio_streams)
            .map(|index| {
                let track = info.tracks.get(index);
                ClipTrack {
                    role: track.map_or(role, |track| track.role).to_owned(),
                    label: track.map_or_else(|| "Audio".to_owned(), |track| track.label.clone()),
                    stream_index: index,
                }
            })
            .collect(),
    };
    if let Ok(text) = serde_json::to_string_pretty(&manifest) {
        let _ = std::fs::write(final_path.with_extension("cutgut.json"), text);
    }
    Ok((final_path, seconds))
}

// ---------------------------------------------------------------------------
// Entry point
// ---------------------------------------------------------------------------

fn clear_dir(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let _ = std::fs::remove_file(entry.path());
    }
}

pub fn run(config_path: &Path) -> i32 {
    let text = match std::fs::read_to_string(config_path) {
        Ok(text) => text,
        Err(error) => {
            eprintln!("cutgut: recorder config: {error}");
            return 2;
        }
    };
    let config: RecorderConfig = match serde_json::from_str(&text) {
        Ok(config) => config,
        Err(error) => {
            eprintln!("cutgut: recorder config: {error}");
            return 2;
        }
    };
    if gsr_text(&["--version"]).is_none() {
        fail(format!(
            "{GSR} is not installed; the Linux recorder captures through it (https://github.com/dec05eba/gpu-screen-recorder)"
        ));
        return 0;
    }
    if config.monitor_follow_focus && config.monitor_idx == u32::MAX {
        warn(
            "following the focused monitor is not available on Linux; recording the first monitor",
        );
    }
    if config.encoder == "cpu" && config.video_format == "av1" {
        warn("software encoding only supports H.264; recording H.264 instead of AV1");
    } else if config.encoder != "auto" && config.encoder != "cpu" {
        warn("the encoder choice is resolved by gpu-screen-recorder on Linux");
    }

    let ring_dir = PathBuf::from(&config.ring_dir);
    if let Err(error) = std::fs::create_dir_all(&ring_dir) {
        fail(format!("ring dir: {error}"));
        return 0;
    }
    // Stage GSR saves inside `clips_dir` (dot-folder ignored by the gallery
    // scanner) so finalizing is an instant same-filesystem rename with zero
    // extra disk writes, even when `ring_dir` is on a different drive (e.g.
    // NVMe `/home` vs HDD clips folder).
    let preferred_staging = Path::new(&config.clips_dir).join(".cutgut-staging");
    let staging = if std::fs::create_dir_all(&preferred_staging).is_ok() {
        preferred_staging
    } else {
        let fallback = ring_dir.join("gsr");
        if let Err(error) = std::fs::create_dir_all(&fallback) {
            fail(format!("ring dir: {error}"));
            return 0;
        }
        fallback
    };
    clear_dir(&staging);

    let (actions, inbox) = mpsc::channel::<Action>();
    let shared = Arc::new(Shared {
        hotkey: Mutex::new(config.hotkey.clone()),
        staging,
        socket: ring_dir.join("gsr.sock"),
        token_file: ring_dir.join("gsr-portal-token"),
        log_path: ring_dir.join("gsr.log"),
        stop: AtomicBool::new(false),
        force_restart: AtomicBool::new(false),
        saving: AtomicBool::new(false),
        session: Mutex::new(None),
        paused: Mutex::new(None),
        game: Mutex::new(None),
        config,
    });

    let reader_actions = actions.clone();
    std::thread::spawn(move || {
        let stdin = std::io::stdin();
        for line in stdin.lock().lines() {
            let Ok(line) = line else { break };
            let Ok(value) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            let action = match value.get("cmd").and_then(Value::as_str) {
                Some("clip") => Action::Clip,
                Some("status") => Action::Status,
                Some("set_hotkey") => Action::SetHotkey(
                    value
                        .get("binding")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                ),
                Some("shutdown") => Action::Shutdown,
                _ => continue,
            };
            let shutdown = matches!(action, Action::Shutdown);
            if reader_actions.send(action).is_err() || shutdown {
                break;
            }
        }
        let _ = reader_actions.send(Action::Shutdown);
    });

    // The first session plans its audio tracks from what is in front right
    // now, so the game is looked up before capture starts.
    if let Some(game) = game_detect::current_game() {
        *shared.game.lock().unwrap_or_else(|e| e.into_inner()) = Some(game_detect::Sighting {
            name: game.name,
            aliases: game.aliases,
            at: Instant::now(),
        });
    }

    // Watching the focused window is what labels a clip with its game. It
    // runs on its own thread so a slow desktop tool can never delay a save.
    {
        let shared = shared.clone();
        let _ = std::thread::Builder::new()
            .name("cutgut-game-watch".to_owned())
            .spawn(move || {
                while !shared.stop.load(Ordering::Relaxed) {
                    if let Some(game) = game_detect::current_game() {
                        let mut last = shared.game.lock().unwrap_or_else(|e| e.into_inner());
                        *last = Some(game_detect::Sighting {
                            name: game.name,
                            aliases: game.aliases,
                            at: Instant::now(),
                        });
                    }
                    for _ in 0..2 {
                        if shared.stop.load(Ordering::Relaxed) {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(250));
                    }
                }
            });
    }

    let supervisor = {
        let shared = shared.clone();
        let actions = actions.clone();
        std::thread::Builder::new()
            .name("cutgut-recorder".to_owned())
            .spawn(move || supervise(shared, actions))
            .ok()
    };

    let clip_actions = actions.clone();
    let hotkey_control = {
        let binding = shared
            .hotkey
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        hotkey::spawn(
            binding,
            move || {
                let _ = clip_actions.send(Action::Clip);
            },
            warn,
            // The desktop may have bound something else than what was asked
            // for (the shortcut editor is the user's to change), so the
            // settings page is told what is really in effect.
            |trigger| emit(json!({ "event": "hotkey", "trigger": trigger })),
        )
    };

    for action in inbox {
        match action {
            Action::Clip => {
                if shared
                    .saving
                    .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                    .is_err()
                {
                    warn("a clip is already being saved; try again in a moment");
                    continue;
                }
                let shared = shared.clone();
                std::thread::spawn(move || {
                    struct SavingGuard(Arc<Shared>);
                    impl Drop for SavingGuard {
                        fn drop(&mut self) {
                            self.0.saving.store(false, Ordering::Release);
                        }
                    }
                    let _guard = SavingGuard(shared.clone());
                    clip(&shared);
                });
            }
            Action::Status => {
                let session = shared.session.lock().unwrap_or_else(|e| e.into_inner());
                let (ready, seconds) = match session.as_ref() {
                    Some(info) => (true, shared.buffered_seconds(info)),
                    None => (false, 0),
                };
                emit(json!({ "event": "status", "ready": ready, "seconds": seconds }));
            }
            Action::SetHotkey(binding) => {
                *shared.hotkey.lock().unwrap_or_else(|e| e.into_inner()) = binding.clone();
                if let Some(control) = hotkey_control.as_ref() {
                    control.rebind(binding);
                }
            }
            Action::Shutdown => break,
        }
    }

    shared.stop.store(true, Ordering::Relaxed);
    if let Some(control) = hotkey_control.as_ref() {
        control.stop();
    }
    if let Some(handle) = supervisor {
        // The supervisor owns the capture process; give it the moment it needs
        // to stop that child before the engine exits.
        let deadline = Instant::now() + Duration::from_secs(5);
        while !handle.is_finished() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(100));
        }
        if handle.is_finished() {
            let _ = handle.join();
        }
    }
    clear_dir(&shared.staging);
    let _ = std::fs::remove_file(&shared.socket);
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(overrides: Value) -> RecorderConfig {
        let mut value = json!({
            "clip_seconds": 30,
            "fps": 60,
            "monitor_idx": 0,
            "encoder": "auto",
            "bitrate_mbps": 0,
            "audio_mode": "both",
            "include_mic": false,
            "include_discord": false,
            "clips_dir": "/tmp/clips",
            "ring_dir": "/tmp/ring",
            "ffmpeg_path": "ffmpeg",
            "hotkey": "f8",
            "game_pid": 0,
            "discord_pid": 0,
        });
        let object = value.as_object_mut().expect("object");
        for (key, item) in overrides.as_object().expect("overrides").clone() {
            object.insert(key, item);
        }
        serde_json::from_value(value).expect("config")
    }

    #[test]
    fn recorder_container_defaults_to_mkv_and_accepts_mp4() {
        let old = config(json!({}));
        assert_eq!(old.container, RecordingContainer::Mkv);
        let mp4 = config(json!({ "container": "mp4" }));
        assert_eq!(mp4.container, RecordingContainer::Mp4);
    }

    fn sources(tracks: &[AudioTrack]) -> Vec<&str> {
        tracks.iter().map(|track| track.source.as_str()).collect()
    }

    fn game(name: &str, aliases: &[&str]) -> game_detect::Game {
        game_detect::Game {
            name: name.to_owned(),
            aliases: aliases.iter().map(|alias| (*alias).to_owned()).collect(),
        }
    }

    #[test]
    fn an_excluded_app_and_a_pinned_app_each_land_on_one_track() {
        let config = config(json!({
            "audio_exclude_apps": ["spotify"],
            "include_discord": true,
        }));
        let apps = vec!["Spotify".to_owned(), "Discord".to_owned()];
        let (tracks, warnings) = audio_tracks(&config, &apps, &[], None);
        assert_eq!(
            sources(&tracks),
            ["app:Discord", "app-inverse:Discord|app-inverse:Spotify"]
        );
        assert!(warnings.is_empty());
    }

    #[test]
    fn a_lone_pinned_app_is_left_out_of_the_system_track() {
        let config = config(json!({ "include_discord": true }));
        let apps = vec!["Discord".to_owned()];
        let (tracks, warnings) = audio_tracks(&config, &apps, &[], None);
        assert_eq!(sources(&tracks), ["app:Discord", "app-inverse:Discord"]);
        assert_eq!(tracks[0].role, "discord");
        assert!(warnings.is_empty());
    }

    #[test]
    fn an_unconfigured_recorder_records_the_mixer_once() {
        let (tracks, warnings) = audio_tracks(&config(json!({})), &[], &[], None);
        assert_eq!(sources(&tracks), ["default_output"]);
        assert!(warnings.is_empty());
    }

    #[test]
    fn apps_mode_without_pins_captures_every_application() {
        let config = config(json!({ "audio_mode": "apps" }));
        let (tracks, _) = audio_tracks(&config, &[], &[], None);
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].source, format!("app-inverse:{ANY_APP}"));
        assert_eq!(tracks[0].role, "game");
    }

    #[test]
    fn every_excluded_application_is_left_out() {
        let config = config(json!({ "audio_exclude_apps": ["spotify", "steam"] }));
        let apps = vec!["Spotify".to_owned(), "Steam".to_owned()];
        let (tracks, warnings) = audio_tracks(&config, &apps, &[], None);
        assert_eq!(sources(&tracks), ["app-inverse:Spotify|app-inverse:Steam"]);
        assert!(warnings.is_empty());
    }

    #[test]
    fn the_microphone_stays_a_track_of_its_own() {
        let config = config(json!({
            "include_mic": true,
            "audio_exclude_apps": ["spotify"],
        }));
        let apps = vec!["Spotify".to_owned()];
        let (tracks, _) = audio_tracks(&config, &apps, &[], None);
        assert_eq!(sources(&tracks), ["app-inverse:Spotify", "default_input"]);
        assert_eq!(tracks[1].role, "microphone");
    }

    #[test]
    fn a_game_in_front_gets_a_track_of_its_own() {
        let config = config(json!({
            "audio_exclude_apps": ["spotify"],
            "include_discord": true,
            "include_mic": true,
        }));
        let apps = vec![
            "java".to_owned(),
            "Discord".to_owned(),
            "Spotify".to_owned(),
        ];
        let game = game("Minecraft", &["java", "Minecraft"]);
        let (tracks, warnings) = audio_tracks(&config, &apps, &[], Some(&game));
        assert_eq!(
            sources(&tracks),
            [
                "app:java|app:Minecraft",
                "app:Discord",
                "app-inverse:java|app-inverse:Minecraft|app-inverse:Discord|app-inverse:Spotify",
                "default_input"
            ]
        );
        assert_eq!(tracks[0].role, "game");
        assert_eq!(tracks[0].label, "Minecraft");
        assert_eq!(tracks[1].role, "discord");
        assert_eq!(tracks[2].label, "Other audio");
        assert!(warnings.is_empty());
    }

    #[test]
    fn every_application_is_named_once_and_left_out_once() {
        let config = config(json!({
            "audio_exclude_apps": ["spotify"],
            "include_discord": true,
        }));
        let apps = vec![
            "java".to_owned(),
            "Discord".to_owned(),
            "Firefox".to_owned(),
        ];
        let game = game("Minecraft", &["java", "Minecraft"]);
        let (tracks, _) = audio_tracks(&config, &apps, &[], Some(&game));
        let mut named: Vec<&str> = Vec::new();
        let mut left_out: Vec<&str> = Vec::new();
        for track in &tracks {
            for source in track.source.split('|') {
                let (kind, name) = source.split_once(':').expect("a source kind");
                match kind {
                    "app" => named.push(name),
                    "app-inverse" => left_out.push(name),
                    other => panic!("unexpected source kind {other}"),
                }
            }
        }
        let mut unique = named.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), named.len(), "an application is named twice");
        for name in &named {
            assert!(
                left_out.contains(name),
                "{name} is still on the catch-all track"
            );
        }
        assert!(named.contains(&"java"));
        assert!(named.contains(&"Discord"));
        assert!(named.contains(&"Firefox"));
        assert!(!named.contains(&"Spotify"));
        assert!(left_out
            .iter()
            .any(|name| name.eq_ignore_ascii_case("spotify")));
    }

    #[test]
    fn the_system_mode_keeps_its_catch_all() {
        let config = config(json!({ "audio_mode": "system", "include_discord": true }));
        let apps = vec!["java".to_owned(), "Discord".to_owned()];
        let game = game("Minecraft", &["java", "Minecraft"]);
        let (tracks, _) = audio_tracks(&config, &apps, &[], Some(&game));
        assert_eq!(sources(&tracks), ["default_output"]);
    }

    #[test]
    fn a_game_with_nothing_to_name_falls_back_to_the_mixer() {
        let game = game("Minecraft", &[]);
        let (tracks, _) = audio_tracks(&config(json!({})), &[], &[], Some(&game));
        assert_eq!(sources(&tracks), ["default_output"]);
    }
}
