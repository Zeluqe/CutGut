//! Clip recorder (`--recorder` mode): pure planning for the capture engine.
//!
//! The engine itself lives in the GUI binary (`recorder_engine`), because it
//! needs the Windows audio/GDI APIs; everything that decides *what* ffmpeg
//! should do — encoder choice, segment-ring bookkeeping, the exact command
//! lines — lives here so it stays unit-testable without a display or a GPU.
//!
//! Safety stance shared with the engine: capture goes through the OS
//! (Desktop Duplication via ffmpeg's `ddagrab`) and hardware encoding only.
//! Nothing here injects into, hooks, or reads the memory of a game process.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

fn default_video_format() -> String {
    "h264".to_string()
}

fn default_true() -> bool {
    true
}

fn default_audio_threshold_db() -> f32 {
    -45.0
}

/// Container used for saved recorder clips. The capture ring keeps its own
/// intermediate format; this only selects the final mux and file extension.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RecordingContainer {
    #[default]
    Mkv,
    Mp4,
}

impl RecordingContainer {
    pub const ALL: [Self; 2] = [Self::Mkv, Self::Mp4];

    pub fn code(self) -> &'static str {
        match self {
            Self::Mkv => "mkv",
            Self::Mp4 => "mp4",
        }
    }

    pub fn from_code(value: &str) -> Self {
        if value.trim().eq_ignore_ascii_case("mp4") {
            Self::Mp4
        } else {
            Self::Mkv
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Mkv => "MKV",
            Self::Mp4 => "MP4",
        }
    }

    pub fn extension(self) -> &'static str {
        self.code()
    }

    pub fn ffmpeg_format(self) -> &'static str {
        match self {
            Self::Mkv => "matroska",
            Self::Mp4 => "mp4",
        }
    }
}

/// Snapshot of the recorder settings handed to the recorder process, written
/// by the GUI to a small JSON file on every (re)start.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RecorderConfig {
    pub clip_seconds: u32,
    /// 30, 60 or 120.
    pub fps: u32,
    /// DXGI output index for `ddagrab`; the engine resolves "auto" (-1)
    /// against the monitor of the foreground window before launch.
    pub monitor_idx: u32,
    /// In auto-monitor mode, follow the focused window's monitor while
    /// recording only when explicitly enabled. Off (default): auto
    /// resolves once at recorder start and stays there.
    #[serde(default)]
    pub monitor_follow_focus: bool,
    /// Games-only mode: the engine does not start the capture session
    /// while the desktop (or no window) is in the foreground; it waits
    /// and begins capturing automatically once a game/app window is
    /// focused. Off (default): capture runs from recorder start.
    #[serde(default)]
    pub only_in_games: bool,
    /// Smart Idle Pause (default on): after 15 s without input,
    /// foreground-app activity or audible audio/mic signal above
    /// -50 dBFS (or when the session is locked), the capture FFmpeg
    /// process stops so the GPU can idle — the RAM buffer is kept
    /// and capture resumes the instant activity returns.
    #[serde(default = "default_true")]
    pub pause_on_idle: bool,
    /// "auto" | "nvenc" | "amf" | "qsv" | "cpu"
    pub encoder: String,
    /// "av1" | "h264" — AV1 roughly halves clip size at equal quality.
    #[serde(default = "default_video_format")]
    pub video_format: String,
    /// Final saved-clip container. Older recorder config files have no key
    /// and therefore keep the original MKV behavior.
    #[serde(default)]
    pub container: RecordingContainer,
    /// 0 = auto (depends on fps, 1080p: 12/20/35 Mb/s for 30/60/120).
    pub bitrate_mbps: u32,
    /// Fresh CutGut settings default to `dxgi_hw`; older snapshots retain `ddagrab`.
    #[serde(default = "default_capture_backend")]
    pub capture_backend: String,
    /// "both" (per-app tracks plus the system safety track) | "apps"
    /// (per-app tracks only) | "system" (output-device loopback only).
    pub audio_mode: String,
    /// Auto-detect applications that are actually playing sound (peak
    /// level at or above `audio_threshold_db`) and give each its own
    /// track, even in the background.
    #[serde(default = "default_true")]
    pub audio_auto_detect: bool,
    /// Minimum peak level (dBFS) for an app to count as sounding;
    /// quieter apps are treated as silent and get no track.
    #[serde(default = "default_audio_threshold_db")]
    pub audio_threshold_db: f32,
    /// Exe stems (no `.exe`, lowercase) always captured as their own
    /// track whenever they hold an audio session.
    #[serde(default)]
    pub audio_include_apps: Vec<String>,
    /// Exe stems never given their own track. (In "both"/"system"
    /// modes their sound is still inside the system safety track.)
    #[serde(default)]
    pub audio_exclude_apps: Vec<String>,
    pub include_mic: bool,
    /// WASAPI capture endpoint id of the chosen microphone; empty = the
    /// system default input device.
    #[serde(default)]
    pub microphone_id: String,
    /// Friendly name of `microphone_id`, kept for the track title and logs
    /// (the engine resolves the id against the live device list first).
    #[serde(default)]
    pub microphone_label: String,
    pub include_discord: bool,
    /// Optional audio processing performed only while assembling a clip.
    /// Capture-time PCM and video paths are never normalized.
    #[serde(default)]
    pub assembly_loudnorm: bool,
    pub clips_dir: String,
    /// Save clips into a per-game/app subfolder of `clips_dir`
    /// (`<clips_dir>\<Game>\…`), like NVIDIA's replay buffer.
    #[serde(default = "default_true")]
    pub organize_by_app: bool,
    pub ring_dir: String,
    pub ffmpeg_path: String,
    /// Binding in `keybinds::Binding` text form, e.g. "ctrl+alt+f9".
    pub hotkey: String,
    /// Pinned audio roots resolved by the engine at start: foreground process
    /// (the game) and Discord. Labels are display names, PIDs may be 0 when
    /// the application is not running.
    pub game_pid: u32,
    pub discord_pid: u32,
}

pub fn default_capture_backend() -> String {
    "ddagrab".to_owned()
}

impl RecorderConfig {
    pub fn effective_fps(&self) -> u32 {
        match self.fps {
            30 => 30,
            120 => 120,
            _ => 60,
        }
    }

    pub fn effective_clip_seconds(&self) -> u32 {
        self.clip_seconds.clamp(5, 600)
    }

    /// 1080p defaults; the user's clip is the common case, and the engine
    /// could scale this by capture size later without changing the shape.
    pub fn effective_bitrate_mbps(&self) -> u32 {
        Self::effective_bitrate_for(&self.video_format, self.fps, self.bitrate_mbps)
    }

    /// The video bitrate a settings row resolves to: an explicit choice
    /// clamps to 2–80 Mb/s, zero follows the auto table (AV1 reaches
    /// H.264 quality at roughly half the bitrate, so its rows sit well
    /// below the H.264 ones).
    pub fn effective_bitrate_for(video_format: &str, fps: u32, bitrate_mbps: u32) -> u32 {
        if bitrate_mbps > 0 {
            return bitrate_mbps.clamp(2, 80);
        }
        let fps = match fps {
            30 => 30,
            120 => 120,
            _ => 60,
        };
        if video_format == "av1" {
            return match fps {
                30 => 7,
                120 => 20,
                _ => 11,
            };
        }
        match fps {
            30 => 12,
            120 => 35,
            _ => 20,
        }
    }

    /// Rough on-disk size of one clip at the given settings: video at
    /// `video_mbps`, every audio track conservatively budgeted at 160 kb/s,
    /// plus 2% container overhead. Assembly now uses 64 kb/s for detected
    /// mono and 128 kb/s for stereo/multichannel tracks, so this remains a
    /// conservative estimate rather than an exact prediction. The settings
    /// page shows it live before recording.
    pub fn estimated_clip_bytes(video_mbps: u32, seconds: u32, audio_tracks: usize) -> u64 {
        let video_bits = video_mbps as u128 * 1_000_000 * seconds as u128;
        let audio_bits = 160_000u128 * seconds as u128 * audio_tracks as u128;
        ((video_bits + audio_bits) * 102 / 100 / 8) as u64
    }
}

/// One audio track taking part in a quick merge: its ordinal among the
/// file's audio streams (`0:a:N`) and the gain the user picked in the
/// preview, as a percentage (100 = unchanged, 200 = twice as loud).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MergeTrack {
    pub ordinal: u32,
    pub gain_percent: f32,
}

/// Filter graph that sums the chosen tracks into one stereo `[aout]`.
/// Every input is resampled to 48 kHz stereo first (a mono microphone
/// track upmixes cleanly), then scaled by its own gain. The mix is not
/// auto-normalized — the user's gains are the balance — but a limiter
/// keeps a hot sum from clipping when the gains add up past unity.
/// `None` when nothing audible is selected.
pub fn merge_filter(tracks: &[MergeTrack]) -> Option<String> {
    let audible: Vec<MergeTrack> = tracks
        .iter()
        .copied()
        .filter(|track| track.gain_percent > 0.01)
        .collect();
    let gain = |track: &MergeTrack| (track.gain_percent.clamp(0.0, 200.0) / 100.0) as f64;
    let resample =
        "aresample=48000:async=1:first_pts=0,aformat=sample_fmts=fltp:channel_layouts=stereo";
    match audible.len() {
        0 => None,
        1 => Some(format!(
            "[0:a:{}]{resample},volume={:.3}[aout]",
            audible[0].ordinal,
            gain(&audible[0])
        )),
        count => {
            let mut graph = String::new();
            for (index, track) in audible.iter().enumerate() {
                graph.push_str(&format!(
                    "[0:a:{}]{resample},volume={:.3}[a{index}];",
                    track.ordinal,
                    gain(track)
                ));
            }
            let labels: String = (0..count).map(|index| format!("[a{index}]")).collect();
            let total: f64 = audible.iter().map(gain).sum();
            let limiter = if total > 1.0 {
                ",alimiter=limit=0.95"
            } else {
                ""
            };
            graph.push_str(&format!(
                "{labels}amix=inputs={count}:duration=longest:dropout_transition=0:normalize=0{limiter}[aout]"
            ));
            Some(graph)
        }
    }
}

/// Full ffmpeg command for a quick merge: the picture stream-copies
/// untouched and the selected tracks land as one 128 kb/s AAC stereo
/// track — replacing N×160 kb/s audio with a single track is the whole
/// size saving. Returns `None` for an empty/audibly-empty selection.
pub fn merge_audio_args(input: &Path, output: &Path, tracks: &[MergeTrack]) -> Option<Vec<String>> {
    let graph = merge_filter(tracks)?;
    Some(vec![
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-y".into(),
        "-i".into(),
        input.to_string_lossy().into_owned(),
        "-filter_complex".into(),
        graph,
        "-map".into(),
        "0:v:0".into(),
        "-map".into(),
        "[aout]".into(),
        "-c:v".into(),
        "copy".into(),
        "-c:a".into(),
        "aac".into(),
        "-b:a".into(),
        "128k".into(),
        "-ac".into(),
        "2".into(),
        "-ar".into(),
        "48000".into(),
        "-metadata:s:a:0".into(),
        "title=Mixed".into(),
        "-f".into(),
        "matroska".into(),
        output.to_string_lossy().into_owned(),
    ])
}

/// Where a merged sibling of `input` should live: same folder,
/// `<stem>_merged.mkv`, numbered up when that name is already taken so a
/// merge never overwrites the file it came from (or an earlier merge).
pub fn merged_output_path(input: &Path) -> PathBuf {
    let stem = input
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .filter(|stem| !stem.is_empty())
        .unwrap_or_else(|| "clip".to_string());
    let parent = input.parent().map(Path::to_path_buf).unwrap_or_default();
    let mut candidate = parent.join(format!("{stem}_merged.mkv"));
    let mut suffix = 2;
    while candidate.exists() {
        candidate = parent.join(format!("{stem}_merged-{suffix}.mkv"));
        suffix += 1;
    }
    candidate
}

/// Encoder codec names to try, in order. An explicit choice still falls back
/// to software encoding (with a warning from the engine) rather than failing
/// the whole recorder on a machine without that GPU encoder.
pub fn encoder_candidates(setting: &str, av1: bool) -> Vec<&'static str> {
    if av1 {
        // Prefer the requested vendor's AV1 encoder, then its H.264 one,
        // then the other vendors, and software last. A CPU AV1 encode
        // cannot keep up with realtime capture, so "cpu" stays H.264.
        return match setting {
            "nvenc" => vec!["av1_nvenc", "h264_nvenc", "libx264"],
            "amf" => vec!["av1_amf", "h264_amf", "libx264"],
            "qsv" => vec!["av1_qsv", "h264_qsv", "libx264"],
            "cpu" => vec!["libx264"],
            _ => vec![
                "av1_nvenc",
                "h264_nvenc",
                "av1_amf",
                "h264_amf",
                "av1_qsv",
                "h264_qsv",
                "libx264",
            ],
        };
    }
    match setting {
        "nvenc" => vec!["h264_nvenc", "libx264"],
        "amf" => vec!["h264_amf", "libx264"],
        "qsv" => vec!["h264_qsv", "libx264"],
        "cpu" => vec!["libx264"],
        _ => vec!["h264_nvenc", "h264_amf", "h264_qsv", "libx264"],
    }
}

pub fn is_hardware_encoder(codec: &str) -> bool {
    codec != "libx264"
}

/// Encoder arguments for one resolved codec at a target bitrate.
pub fn encoder_args(codec: &str, bitrate_mbps: u32, fps: u32) -> Vec<String> {
    let br = format!("{}M", bitrate_mbps.max(1));
    // One keyframe every half second, aligned with the ring segment
    // boundaries so the segment muxer cuts on a predictable grid.
    let gop = (fps / 2).max(1).to_string();
    let mut args = vec!["-c:v".into(), codec.into()];
    match codec {
        // p3 (not p1) keeps small-motion fidelity noticeably better while
        // staying far below realtime limits on any modern GPU; ull keeps
        // encode latency near zero so the ring never builds a backlog.
        "h264_nvenc" => args.extend([
            "-preset".into(),
            "p3".into(),
            "-tune".into(),
            "ull".into(),
            "-rc".into(),
            "vbr".into(),
            "-profile:v".into(),
            "high".into(),
        ]),
        // No -profile: ffmpeg's av1_nvenc rejects the "main" name, and
        // the default profile already is Main for 4:2:0 8-bit.
        "av1_nvenc" => args.extend([
            "-preset".into(),
            "p2".into(),
            "-tune".into(),
            "ull".into(),
            "-rc".into(),
            "vbr".into(),
        ]),
        "h264_amf" => args.extend([
            "-quality".into(),
            "speed".into(),
            "-rc".into(),
            "cbr".into(),
        ]),
        "av1_amf" => args.extend([
            "-quality".into(),
            "speed".into(),
            "-rc".into(),
            "cbr".into(),
        ]),
        "h264_qsv" | "av1_qsv" => args.extend(["-preset".into(), "veryfast".into()]),
        _ => args.extend([
            "-preset".into(),
            "veryfast".into(),
            "-pix_fmt".into(),
            "yuv420p".into(),
        ]),
    }
    args.extend([
        "-b:v".into(),
        br.clone(),
        "-maxrate".into(),
        br.clone(),
        "-bufsize".into(),
        format!("{}M", bitrate_mbps.saturating_mul(2).max(2)),
        "-g".into(),
        gop.clone(),
        "-keyint_min".into(),
        gop,
    ]);
    args
}

/// Length of one ring segment in seconds. Half-second segments keep the
/// clip window tight around the hotkey press (the segment containing the
/// press closes at most this long after it) at the cost of more, smaller
/// files in the ring.
pub const SEGMENT_SECONDS: f64 = 0.5;

/// Ring segments per second of footage (`1 / SEGMENT_SECONDS`).
pub const SEGMENTS_PER_SECOND: u32 = 2;

/// One-frame probe encode used to select a working encoder at recorder start.
/// Returns `true` when ffmpeg exits cleanly.
pub fn encoder_probe_args(codec: &str) -> Vec<String> {
    let mut args = vec![
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-y".into(),
        "-f".into(),
        "lavfi".into(),
        "-i".into(),
        "color=c=black:s=256x256:r=5".into(),
        "-frames:v".into(),
        "2".into(),
    ];
    args.extend(encoder_args(codec, 2, 5));
    args.extend(["-f".into(), "null".into(), "-".into()]);
    args
}

/// The long-running capture command: Desktop Duplication video only,
/// hardware-encoded and streamed to stdout (`pipe:1`). Audio is not part
/// of this process at all (see `PcmBlock`): a stalled audio input here
/// would stall the video frame delivery with it. The engine's reader
/// thread seals the stdout stream into in-RAM bundles — nothing lands on
/// disk while recording, so a background replay buffer costs zero SSD
/// writes. Segment timestamps are deliberately *not* reset: TS bundles
/// form one continuous stream, so clip assembly multi-writes whole
/// bundles and stream-copies the result — no per-bundle offset math
/// anywhere (see the muxer note below).
pub fn capture_args(config: &RecorderConfig, codec: &str) -> Vec<String> {
    capture_args_scaled(config, codec, None)
}

/// Shared tail of every capture command: encoder arguments were already
/// appended by the caller, now add the deep muxing queue and the output
/// container/pipe description (MPEG-TS for H.264, fragmented MP4 for AV1).
fn finish_capture_args(mut args: Vec<String>, config: &RecorderConfig, codec: &str) -> Vec<String> {
    // Keep a deep muxing queue so the muxer does not stall the encoder
    // when the reader thread is momentarily behind. This is an output
    // option, not an input queue option rejected by FFmpeg 9.1 for ddagrab.
    args.extend(["-max_muxing_queue_size".into(), "2048".into()]);
    // The ring dir travels as global metadata purely as an ownership
    // marker: the orphan sweep recognises (and reaps) a capture ffmpeg
    // left behind by a crashed recorder by matching it on the command
    // line. Forward slashes only, like every ffmpeg path we pass.
    let ring_marker = format!("recorder_ring_dir={}", config.ring_dir.replace('\\', "/"));
    if is_av1_codec(codec) {
        // MPEG-TS cannot carry AV1 (ffmpeg's muxer writes it as opaque
        // bin_data), so AV1 streams fragmented MP4: one session header
        // (`ftyp` + `moov`) followed by `moof`+`mdat` fragments with
        // continuous tfdt timestamps, one keyframe per fragment. The
        // engine's reader pairs every fragment with the header and
        // buffers the pairs in RAM; assembly materialises real files
        // (header + fragments + an HLS playlist) only for the mux at
        // clip time — still a pure stream copy (verified: exact frame
        // grid, no per-segment offsets).
        args.extend([
            "-metadata".into(),
            ring_marker,
            "-f".into(),
            "mp4".into(),
            "-movflags".into(),
            "frag_keyframe+empty_moov+default_base_moof".into(),
            "pipe:1".into(),
        ]);
        return args;
    }
    // MPEG-TS with *continuous* timestamps (no reset): the buffered
    // bundles form one logical TS stream chopped at keyframes, and
    // assembly rewrites them back-to-back into one temp stream for a
    // stream-copy remux. This matters: the long-ago MKV design reset
    // timestamps per segment, and every stream's small start offset
    // (AAC priming ≈21 ms on audio, the first captured frame's offset
    // on video) was counted again by the concat demuxer at every
    // boundary — a 60 s clip came out 61.8 s long, with a
    // two-to-three-frame judder every second. Concatenated TS has no
    // per-file offsets to get wrong; the only offsets are global
    // constants from session start.
    args.extend([
        "-metadata".into(),
        ring_marker,
        "-f".into(),
        "mpegts".into(),
        "pipe:1".into(),
    ]);
    args
}

/// `capture_args` with an optional coded-size normalization: when the
/// session's monitor differs from the replay buffer's target
/// resolution (see `capture_resolution_plan`), frames scale to the
/// target before encoding so every bundle in the buffer carries the
/// same coded size and assembly can always stream-copy. Scaling runs
/// on the CPU (`hwdownload` + `scale`) — it only happens on sessions
/// captured from a non-target monitor, and it works with every
/// encoder ffmpeg build, unlike the GPU `scale_d3d11` filter.
pub fn capture_args_scaled(
    config: &RecorderConfig,
    codec: &str,
    scale_to: Option<(u32, u32)>,
) -> Vec<String> {
    let fps = config.effective_fps();
    let mut args = vec![
        "-hide_banner".into(),
        "-loglevel".into(),
        "warning".into(),
        "-y".into(),
        "-f".into(),
        "lavfi".into(),
        "-i".into(),
        format!(
            "ddagrab=output_idx={}:framerate={}:draw_mouse=1:dup_frames=1",
            config.monitor_idx, fps
        ),
    ];
    // Hardware encoders consume the d3d11 frames straight from Desktop
    // Duplication (zero copies). The CPU fallback has to download first;
    // hwdownload can only produce the surface format (bgra for ddagrab
    // frames), so it downloads to bgra and converts on the CPU.
    let video_filter = match scale_to {
        Some((width, height)) => format!(
            "[0:v]hwdownload,format=bgra,scale={width}:{height}:flags=bilinear,format=nv12[v]"
        ),
        None if codec == "libx264" => "[0:v]hwdownload,format=bgra,format=nv12[v]".to_string(),
        None => "[0:v]format=d3d11[v]".to_string(),
    };
    args.extend([
        "-filter_complex".into(),
        video_filter,
        "-map".into(),
        "[v]".into(),
    ]);
    args.extend(encoder_args(codec, config.effective_bitrate_mbps(), fps));
    finish_capture_args(args, config, codec)
}

/// Experimental native DXGI capture path: `dxgi_capture` writes raw frames
/// to this process's stdin (`pipe:0`) — `nv12` when the GPU video processor
/// conversion succeeded, otherwise the original `bgra` fallback. FFmpeg then
/// encodes exactly like the `ddagrab` path. Keeping the raw input on a pipe
/// means an Alt-Tab `DXGI_ERROR_ACCESS_LOST` is recovered inside the capture
/// thread without restarting FFmpeg — no session gap in the ring.
pub fn capture_args_rawvideo_scaled(
    config: &RecorderConfig,
    codec: &str,
    width: u32,
    height: u32,
    scale_to: Option<(u32, u32)>,
    pixel_format: &str,
) -> Vec<String> {
    let fps = config.effective_fps();
    let mut args = vec![
        "-hide_banner".into(),
        "-loglevel".into(),
        "warning".into(),
        "-y".into(),
        "-f".into(),
        "rawvideo".into(),
        "-pixel_format".into(),
        pixel_format.into(),
        "-video_size".into(),
        format!("{width}x{height}"),
        "-framerate".into(),
        fps.to_string(),
        "-i".into(),
        "pipe:0".into(),
    ];
    let video_filter = match scale_to {
        Some((width, height)) => {
            format!("[0:v]scale={width}:{height}:flags=bilinear,format=nv12[v]")
        }
        None => "[0:v]format=nv12[v]".to_string(),
    };
    args.extend([
        "-filter_complex".into(),
        video_filter,
        "-map".into(),
        "[v]".into(),
    ]);
    args.extend(encoder_args(codec, config.effective_bitrate_mbps(), fps));
    finish_capture_args(args, config, codec)
}

/// Optional dxgi_hw path: the recorder feeds timestamped NUT packets to an
/// already running ffmpeg process. Video is stream-copied into the existing
/// fragmented-MP4 ring for AV1 (MPEG-TS would make AV1 opaque private data)
/// or the MPEG-TS ring for H.264. No pixels enter RAM; PTS/DTS comes from NUT.
pub fn capture_args_nut_remux(config: &RecorderConfig, codec: &str) -> Vec<String> {
    let args = vec![
        "-hide_banner".into(),
        "-loglevel".into(),
        "warning".into(),
        "-y".into(),
        "-f".into(),
        "nut".into(),
        "-i".into(),
        "pipe:0".into(),
        "-map".into(),
        "0:v:0".into(),
        "-c:v".into(),
        "copy".into(),
    ];
    finish_capture_args(args, config, codec)
}

/// Whether a resolved encoder produces AV1 (ring container differs: TS
/// cannot carry AV1, so AV1 uses fragmented-MP4 HLS segments).
pub fn is_av1_codec(codec: &str) -> bool {
    codec.starts_with("av1")
}

/// The playlist text assembly feeds to the HLS demuxer for an AV1 clip.
/// `segments` are `(ring index, file name)` pairs in playback order;
/// `inits` maps each capture session's first segment index to its init
/// segment file name. Whenever the owning init changes mid-playlist
/// (the ring survived a respawn), emit a fresh `EXT-X-MAP` plus a
/// discontinuity tag — the demuxer then offsets the new session's
/// timeline after the previous one (verified: exact frame grid across
/// the splice). Durations are the steady 0.5 s grid.
/// The init segment file owning ring `index`: the newest session whose
/// first segment is at or before it. Falls back to the earliest known
/// init (segments predating the registry), then `init.mp4`.
pub fn init_name_for_index(inits: &[(u64, String)], index: u64) -> String {
    let mut best: Option<&(u64, String)> = None;
    let mut earliest: Option<&(u64, String)> = None;
    for entry in inits {
        if earliest.is_none_or(|current| entry.0 < current.0) {
            earliest = Some(entry);
        }
        if entry.0 <= index && best.is_none_or(|current| entry.0 > current.0) {
            best = Some(entry);
        }
    }
    best.or(earliest)
        .map(|(_, name)| name.as_str())
        .unwrap_or("init.mp4")
        .to_string()
}

/// HLS playlist over session-length chunks instead of half-second
/// segments: each entry is `(first_index, uri, duration_secs)` for one
/// continuous fMP4 run (header written once, fragments appended).
/// Long clips then need a handful of playlist entries — and a handful
/// of feeders/temp files — instead of one entry (and file) per bundle.
/// `#EXT-X-TARGETDURATION` covers the longest chunk, as HLS requires.
pub fn hls_playlist_chunk_text(chunks: &[(u64, String, f64)], inits: &[(u64, String)]) -> String {
    let init_for = |index: u64| init_name_for_index(inits, index);
    let first_index = chunks.first().map(|(index, _, _)| *index).unwrap_or(0);
    let target = chunks
        .iter()
        .map(|(_, _, duration)| duration.ceil() as u64)
        .max()
        .unwrap_or(1)
        .max(1);
    let mut text = format!(
        "#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-TARGETDURATION:{target}\n#EXT-X-MEDIA-SEQUENCE:{first_index}\n"
    );
    let mut current: Option<String> = None;
    for (index, uri, duration) in chunks {
        let init = init_for(*index);
        if current.as_deref() != Some(init.as_str()) {
            if current.is_some() {
                text.push_str("#EXT-X-DISCONTINUITY\n");
            }
            text.push_str(&format!("#EXT-X-MAP:URI=\"{init}\"\n"));
            current = Some(init);
        }
        text.push_str(&format!("#EXTINF:{duration:.6},\n{uri}\n"));
    }
    text.push_str("#EXT-X-ENDLIST\n");
    text
}

pub fn hls_playlist_text(segments: &[(u64, String)], inits: &[(u64, String)]) -> String {
    let init_for = |index: u64| init_name_for_index(inits, index);
    let first_index = segments.first().map(|(index, _)| *index).unwrap_or(0);
    let mut text = format!(
        "#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-TARGETDURATION:1\n#EXT-X-MEDIA-SEQUENCE:{first_index}\n"
    );
    let mut current: Option<String> = None;
    for (index, name) in segments {
        let init = init_for(*index);
        if current.as_deref() != Some(init.as_str()) {
            if current.is_some() {
                text.push_str("#EXT-X-DISCONTINUITY\n");
            }
            text.push_str(&format!("#EXT-X-MAP:URI=\"{init}\"\n"));
            current = Some(init);
        }
        text.push_str(&format!("#EXTINF:{SEGMENT_SECONDS:.6},\n{name}\n"));
    }
    text.push_str("#EXT-X-ENDLIST\n");
    text
}

/// The ring indices that make up a clip ending "now": the most recent
/// `seconds` of buffered footage (at `SEGMENTS_PER_SECOND` half-second
/// bundles each). Every bundle in the RAM buffer is sealed (complete)
/// by construction, unlike the old file ring whose newest segment was
/// still being written — so no tail exclusion is needed here; assembly
/// waits briefly for the bundle containing the press moment to seal,
/// then takes the newest `seconds` worth. Pure selection over the
/// buffered indices, so it is easy to test.
pub fn select_clip_indices(indices: &[u64], seconds: u32) -> Vec<u64> {
    let take = (seconds as usize * SEGMENTS_PER_SECOND as usize).min(indices.len());
    indices[indices.len() - take..].to_vec()
}

/// Drops the final bundle index of every capture session that ended
/// in error (Desktop Duplication access lost, unexpected ffmpeg exit —
/// the engine records those session starts in `failed_starts`). Such
/// a session can leave a truncated tail fragment on the pipe, and
/// excluding its last sealed bundle keeps the clip stream-copyable;
/// the half-second is spliced over by the clip timeline.
///
/// Sessions that ended cleanly (monitor switch, Smart Idle Pause,
/// recorder stop) keep their final bundle: everything they sealed is
/// complete, and dropping it would visibly truncate the last half
/// second before every alt-tab. A failed session with no successor
/// yet loses the newest bundle instead — unless it never sealed one
/// (its start is past every buffered index), which drops nothing.
pub fn drop_failed_session_final_indices(
    indices: &[u64],
    session_starts: &[u64],
    failed_starts: &[u64],
) -> Vec<u64> {
    let mut dropped: Vec<u64> = Vec::new();
    for &start in failed_starts {
        let final_index = session_starts
            .iter()
            .copied()
            .filter(|next| *next > start)
            .min()
            .map(|next| next - 1)
            .or_else(|| indices.iter().max().copied().filter(|max| *max >= start));
        if let Some(final_index) = final_index {
            if final_index >= start && !dropped.contains(&final_index) {
                dropped.push(final_index);
            }
        }
    }
    indices
        .iter()
        .copied()
        .filter(|index| !dropped.contains(index))
        .collect()
}

/// Even-dimension version of a capture size: hardware encoders and
/// 4:2:0 chroma subsampling need both axes even. Zero or absurd axes
/// (a failed DXGI query) yield `None`.
pub fn even_resolution(width: u32, height: u32) -> Option<(u32, u32)> {
    let width = width & !1;
    let height = height & !1;
    ((16..=16384).contains(&width) && (16..=16384).contains(&height)).then_some((width, height))
}

/// The resolution every session of one replay buffer is coded at, and
/// the scale this session needs to get there. The buffer target is
/// sticky — the first capturing session's (even-ified) monitor
/// resolution — so bundles from a later session on a differently
/// sized monitor (auto-follow) scale to it instead of splicing a
/// second coded size into the same buffer (a mid-stream SPS/resolution
/// change breaks Discord playback and the editor preview). The
/// recorder process clears the target when the ring is cleared
/// (codec-family switch, stop), so the next ring re-anchors.
/// Outcome of `capture_resolution_plan`: the buffer target to keep
/// sticky, and the size this session must scale to (if any). Either
/// is `None` when the native size could not be read and no target
/// exists yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResolutionPlan {
    pub target: Option<(u32, u32)>,
    pub scale_to: Option<(u32, u32)>,
}

pub fn capture_resolution_plan(
    native: Option<(u32, u32)>,
    existing_target: Option<(u32, u32)>,
) -> ResolutionPlan {
    let native = native.and_then(|(width, height)| even_resolution(width, height));
    let target = existing_target.or(native);
    let scale_to = match (native, target) {
        (Some(native), Some(target)) if native != target => Some(target),
        _ => None,
    };
    ResolutionPlan { target, scale_to }
}

/// The target size for assembly-time normalization when `picked`
/// bundles disagree on their coded dimensions: the first bundle's
/// size (the resolution the clip started at). `None` when every
/// known size matches — the normal case, where assembly stays a
/// pure stream copy. Zero-sized entries (unknown) never trigger it.
pub fn mixed_resolution_target(dims: &[(u32, u32)]) -> Option<(u32, u32)> {
    let mut target: Option<(u32, u32)> = None;
    for &(width, height) in dims {
        if width == 0 || height == 0 {
            continue;
        }
        match target {
            None => target = Some((width, height)),
            Some(found) if found != (width, height) => return Some(found),
            _ => {}
        }
    }
    None
}

/// Length of one in-RAM PCM block, in microseconds. Audio threads seal a
/// new block every second of samples.
pub const PCM_CHUNK_US: i64 = 1_000_000;

/// Length of one ring segment in microseconds.
pub const SEGMENT_US: i64 = 500_000;

/// Wall-clock span of one sealed ring bundle, microseconds since the
/// Unix epoch — the same clock PCM block start stamps carry. Sealed by
/// the engine's reader thread the moment a bundle completes on the
/// capture pipe (its end is then the last frame written), so clip
/// assembly can cut each track's audio segment by segment and skip
/// real time the buffer does not cover (a capture restart after
/// `DXGI_ERROR_ACCESS_LOST`, a monitor switch) instead of anchoring
/// one continuous window to the newest bundle — which shifted every
/// clip's audio forward by the length of any gap inside it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SegmentTiming {
    pub index: u64,
    pub start_us: i64,
    pub end_us: i64,
}

impl SegmentTiming {
    /// The timing of a segment known to have closed at `end_us`.
    pub fn from_end_us(index: u64, end_us: i64) -> Self {
        Self {
            index,
            start_us: end_us - SEGMENT_US,
            end_us,
        }
    }
}

/// Wall-clock windows for `picked` ring indices, in playback order,
/// resolved from their sealed `timings`. A segment without a sealed
/// timing stays contiguous with its predecessor (the pre-sealing
/// behaviour); `fallback_start_us` anchors the chain when even the
/// first picked segment is unsealed. Windows never overlap: a segment
/// that closed faster than realtime (encoder backlog flushing after a
/// stall) is shifted forward whole, not doubled over its neighbour.
pub fn segment_windows(
    picked: &[u64],
    timings: &[SegmentTiming],
    fallback_start_us: i64,
) -> Vec<(i64, i64)> {
    let mut windows = Vec::with_capacity(picked.len());
    let mut prev_end: Option<i64> = None;
    for index in picked {
        let (mut start, mut end) = match timings.iter().find(|t| t.index == *index) {
            Some(t) => (t.start_us, t.end_us),
            None => {
                let start = prev_end.unwrap_or(fallback_start_us);
                (start, start + SEGMENT_US)
            }
        };
        if let Some(prev) = prev_end {
            if start < prev {
                start = prev;
                end = start + SEGMENT_US;
            }
        }
        prev_end = Some(end);
        windows.push((start, end));
    }
    windows
}

/// EBU R128 target for one audio role, used only by post-assembly analysis
/// and filtering. Per-app game tracks and the system fallback are game audio.
pub fn loudnorm_target(role: &str) -> i32 {
    match role {
        "microphone" => -16,
        "discord" => -18,
        _ => -20,
    }
}

/// Measurements printed by an isolated `loudnorm` analysis pass. A quiet,
/// corrupt or unquantifiable input is deliberately not normalized.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LoudnormMeasurement {
    pub input_i: f64,
    pub input_tp: f64,
    pub input_lra: f64,
    pub input_thresh: f64,
    pub offset: f64,
}

const QUIET_TRACK_LUFS: f64 = -60.0;

pub fn parse_loudnorm_output(stderr: &str) -> Option<LoudnormMeasurement> {
    let start = stderr.rfind('{')?;
    let end = stderr.rfind('}')?;
    if end < start {
        return None;
    }
    let root: serde_json::Value = serde_json::from_str(&stderr[start..=end]).ok()?;
    let number = |key: &str| {
        let value = root.get(key)?;
        if value.is_f64() || value.is_i64() || value.is_u64() {
            value.as_f64()
        } else {
            value.as_str()?.parse::<f64>().ok()
        }
    };
    let measured = LoudnormMeasurement {
        input_i: number("input_i")?,
        input_tp: number("input_tp")?,
        input_lra: number("input_lra")?,
        input_thresh: number("input_thresh")?,
        offset: number("target_offset")?,
    };
    // `-inf` means no useful signal or a digital-silence track. Keeping the
    // original is safer than using an invalid/infinite gain on noise.
    (measured.input_i > QUIET_TRACK_LUFS
        && measured.input_i.is_finite()
        && measured.input_tp.is_finite()
        && measured.input_lra.is_finite()
        && measured.input_thresh.is_finite()
        && measured.offset.is_finite())
    .then_some(measured)
}

/// One measurement-only FFmpeg invocation, run at below-normal priority by
/// the assembly caller. Metrics go to stderr as JSON; no file is created.
pub fn loudnorm_probe_args(
    input: &Path,
    sample_rate: u32,
    channels: u16,
    role: &str,
) -> Vec<String> {
    vec![
        "-hide_banner".into(),
        "-nostats".into(),
        "-loglevel".into(),
        "info".into(),
        "-f".into(),
        "s16le".into(),
        "-ar".into(),
        sample_rate.to_string(),
        "-ac".into(),
        channels.to_string(),
        "-i".into(),
        input.to_string_lossy().into_owned(),
        "-map".into(),
        "0:a:0".into(),
        "-vn".into(),
        "-af".into(),
        format!(
            "loudnorm=I={}:TP=-1.5:LRA=11:print_format=json",
            loudnorm_target(role)
        ),
        "-f".into(),
        "null".into(),
        "-".into(),
    ]
}

/// Apply the same per-role target in linear two-pass mode, limiting dynamics
/// only as an additional safeguard rather than doing it for every track.
/// FFmpeg may automatically fall back to dynamic normalization when the
/// requested linear conditions cannot be met (for example LRA > 11 or the
/// linear true-peak constraint). The resampler restores the original source rate after loudnorm's true-peak oversampling.
pub fn loudnorm_filter(role: &str, measurement: &LoudnormMeasurement, sample_rate: u32) -> String {
    format!(
        "loudnorm=I={}:TP=-1.5:LRA=11:measured_I={:.2}:measured_TP={:.2}:measured_LRA={:.2}:measured_thresh={:.2}:offset={:.2}:linear=true,aresample={}",
        loudnorm_target(role),
        measurement.input_i,
        measurement.input_tp,
        measurement.input_lra,
        measurement.input_thresh,
        measurement.offset,
        sample_rate.max(1)
    )
}

/// Insert one labelled `filter_complex` chain per selected raw audio input.
/// Indices use the audio-input order established by `clip_assemble_args`.
/// Intermediate labels make role-to-track mapping unambiguous: FFmpeg must
/// not let two per-stream `-af` options collapse into the same output.
/// With no filters this leaves the old command byte-for-byte unchanged.
pub fn append_loudnorm_args(args: &mut Vec<String>, filters: &[(usize, String)]) {
    if filters.is_empty() {
        return;
    }
    let Some(output) = args.pop() else {
        return;
    };
    let mut graph = String::new();
    for (index, filter) in filters {
        let raw_input = index + 1; // input 0 is video, followed by raw PCM
        let original_map = format!("{raw_input}:a:0");
        let output_label = format!("[cg_norm_{index}]");
        if let Some(map) = args
            .iter_mut()
            .find(|arg| arg.as_str() == original_map.as_str())
        {
            *map = output_label.clone();
        }
        if !graph.is_empty() {
            graph.push(';');
        }
        graph.push_str(&format!("[{raw_input}:a:0]{filter}{output_label}"));
    }
    args.extend(["-filter_complex".into(), graph]);
    args.push(output);
}

/// One rendered audio track on disk: headerless s16le samples that the
/// assembly ffmpeg reads as its own raw input.
#[derive(Clone, Debug)]
pub struct RawAudioTrack {
    pub path: PathBuf,
    pub sample_rate: u32,
    pub channels: u16,
    /// Editor-visible title, e.g. "Game" or "Microphone".
    pub title: String,
}

/// Output layout for one encoded AAC track. A mono device stays mono at a
/// voice-appropriate 64 kb/s; stereo and multichannel devices become stereo
/// at 128 kb/s. In particular, do not force a microphone to mono when the
/// operating system delivered it as stereo: `channels` is the detected PCM
/// layout, not a claim about the device's capabilities. This is still lossy
/// AAC, just matched to the actual track instead of forcing every track to
/// the same stereo/160 kb/s setting.
fn audio_output_format(channels: u16) -> (u16, &'static str) {
    if channels == 1 {
        (1, "64k")
    } else {
        (2, "128k")
    }
}

/// One in-RAM block of raw s16le audio for a single track. Audio threads
/// append samples live (the newest block is the still-growing tail);
/// `start_us` is the wall-clock time of its first sample (microseconds
/// since the Unix epoch), which is what lets the clip be aligned with
/// the video. Blocks were one-second chunk *files* before the RAM
/// buffer redesign; the cadence (one block per second of samples) and
/// the stamping are unchanged.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PcmBlock {
    pub start_us: i64,
    pub sample_rate: u32,
    pub channels: u16,
    /// Headerless s16le samples, interleaved by channel.
    pub data: Vec<u8>,
}

impl PcmBlock {
    /// Sample frames currently held (a partial tail block included).
    pub fn frames(&self) -> u64 {
        let bytes_per_frame = self.channels.max(1) as usize * 2;
        (self.data.len() / bytes_per_frame) as u64
    }

    /// Wall-clock time just past the last sample held.
    pub fn end_us(&self) -> i64 {
        let rate = self.sample_rate.max(1) as i128;
        self.start_us + (self.frames() as i128 * 1_000_000 / rate) as i64
    }
}

/// The blocks of one track overlapping `[start_us, end_us)`, ascending.
/// The caller passes only that track's blocks (the engine keeps one
/// deque per track). When a device switch changed the format
/// mid-window, the newest format wins and older-format blocks are
/// dropped rather than mixed into one track.
pub fn pcm_track_blocks<B: std::borrow::Borrow<PcmBlock>>(
    blocks: &[B],
    start_us: i64,
    end_us: i64,
) -> Vec<PcmBlock> {
    let overlapping: Vec<&PcmBlock> = blocks
        .iter()
        .map(B::borrow)
        .filter(|block| block.start_us < end_us && block.end_us() > start_us)
        .collect();
    let Some(newest) = overlapping.iter().max_by_key(|block| block.start_us) else {
        return Vec::new();
    };
    let (rate, channels) = (newest.sample_rate, newest.channels);
    let mut picked: Vec<PcmBlock> = overlapping
        .into_iter()
        .filter(|block| block.sample_rate == rate && block.channels == channels)
        .cloned()
        .collect();
    picked.sort_by_key(|block| block.start_us);
    picked
}

fn write_silence(
    out: &mut impl std::io::Write,
    mut frames: u64,
    bytes_per_frame: usize,
) -> std::io::Result<()> {
    let block = vec![0u8; bytes_per_frame * 4096];
    while frames > 0 {
        let n = frames.min(4096);
        out.write_all(&block[..n as usize * bytes_per_frame])?;
        frames -= n;
    }
    Ok(())
}

/// Writes exactly `frames` frames of one track onto a timeline starting at
/// `window_start_us`. Each block lands at the frame offset of its own start
/// time; gaps (a stopped device, a late writer) and the tail are silence, so
/// the track always has the length of the video it accompanies. `blocks`
/// must be one track and format, as returned by `pcm_track_blocks`.
pub fn render_pcm_blocks(
    blocks: &[PcmBlock],
    window_start_us: i64,
    frames: u64,
    sample_rate: u32,
    channels: u16,
    out: &mut impl std::io::Write,
) -> std::io::Result<()> {
    let bytes_per_frame = channels as usize * 2;
    let rate = sample_rate.max(1) as i128;
    let mut written: u64 = 0;
    for (index, block) in blocks.iter().enumerate() {
        if written >= frames {
            break;
        }
        let data = &block.data;
        let chunk_frames = (data.len() / bytes_per_frame) as u64;
        // Frame index of this block on the output timeline (negative when
        // the block starts before the window). A following block wins any
        // overlap: stale audio from a previous device session must not push
        // the new stream late.
        let at = (block.start_us as i128 - window_start_us as i128) * rate / 1_000_000;
        let end = at + chunk_frames as i128;
        let next_at = blocks
            .get(index + 1)
            .map(|next| (next.start_us as i128 - window_start_us as i128) * rate / 1_000_000);
        let stop = next_at.map_or(end, |next| next.min(end));
        let from_frame = at.max(0);
        if stop <= from_frame {
            continue;
        }
        let mut skip = (from_frame - at) as u64;
        let dst = from_frame as u64;
        if dst > written {
            write_silence(out, dst - written, bytes_per_frame)?;
            written = dst;
        } else if dst < written {
            // Defensive: blocks are sorted and trimmed above, so only an
            // unexpected overlap lands here.
            skip += written - dst;
        }
        let n = ((stop - from_frame) as u64)
            .min(frames - written)
            .min(chunk_frames.saturating_sub(skip));
        if n == 0 {
            continue;
        }
        let from = skip as usize * bytes_per_frame;
        let to = (skip + n) as usize * bytes_per_frame;
        out.write_all(&data[from..to])?;
        written += n;
    }
    if written < frames {
        write_silence(out, frames - written, bytes_per_frame)?;
    }
    Ok(())
}

/// Writes one track as the concatenation of its slices of `windows`
/// (see `segment_windows`), in order. Each window renders through
/// `render_pcm_blocks`, so a window with no surviving blocks is silence
/// and the output is exactly the summed window lengths — real time
/// between windows (a capture-session restart inside the clip) is
/// skipped, never played, which is what keeps the audio glued to the
/// video segment it was cut for. `blocks` must be one track and format
/// (the caller picks them over the union of the windows).
pub fn render_pcm_blocks_windows(
    blocks: &[PcmBlock],
    windows: &[(i64, i64)],
    sample_rate: u32,
    channels: u16,
    out: &mut impl std::io::Write,
) -> std::io::Result<()> {
    let rate = sample_rate.max(1) as i128;
    for &(start_us, end_us) in windows {
        let frames = ((end_us - start_us).max(0) as i128 * rate / 1_000_000) as u64;
        let overlapping: Vec<PcmBlock> = blocks
            .iter()
            .filter(|block| block.start_us < end_us && block.end_us() > start_us)
            .cloned()
            .collect();
        render_pcm_blocks(&overlapping, start_us, frames, sample_rate, channels, out)?;
    }
    Ok(())
}

/// The one-shot command that assembles the selected segments into the final
/// clip: the video is a pure stream copy (no re-encode) of the byte-
/// concatenated segments at `input`; each audio track is a rendered raw PCM
/// file encoded to AAC. Game metadata goes in for the gallery and per-track
/// titles so the editor can label the audio tracks.
pub fn clip_assemble_args(
    input: &Path,
    output: &Path,
    label: &str,
    tracks: &[RawAudioTrack],
) -> Vec<String> {
    clip_assemble_args_inner(input, output, label, tracks, None, RecordingContainer::Mkv)
}

/// Container-aware assembly variant used by the recorder setting. The
/// original helper above remains MKV-compatible for existing callers.
pub fn clip_assemble_args_with_container(
    input: &Path,
    output: &Path,
    label: &str,
    tracks: &[RawAudioTrack],
    container: RecordingContainer,
) -> Vec<String> {
    clip_assemble_args_inner(input, output, label, tracks, None, container)
}

/// Assembly variant for the rare clip whose picked bundles carry
/// different coded sizes (the capture-time normalization in
/// `capture_args_scaled` normally prevents this; it is the safety
/// net for sessions whose monitor size could not be read). Video is
/// decoded and re-encoded at the clip's first bundle size with the
/// session codec instead of stream-copied — a mid-stream resolution
/// change cannot land in one output stream. Homogeneous clips never take
/// this path and stay pure `-c:v copy`.
/// Re-encode parameters for `clip_assemble_args_scaled`: the
/// session codec at its configured bitrate/FPS, output scaled to
/// `width` x `height`.
#[derive(Clone, Debug)]
pub struct ClipReencode {
    pub codec: String,
    pub bitrate_mbps: u32,
    pub fps: u32,
    pub width: u32,
    pub height: u32,
}

pub fn clip_assemble_args_scaled(
    input: &Path,
    output: &Path,
    label: &str,
    tracks: &[RawAudioTrack],
    reencode: &ClipReencode,
) -> Vec<String> {
    clip_assemble_args_inner(
        input,
        output,
        label,
        tracks,
        Some(reencode),
        RecordingContainer::Mkv,
    )
}

pub fn clip_assemble_args_scaled_with_container(
    input: &Path,
    output: &Path,
    label: &str,
    tracks: &[RawAudioTrack],
    reencode: &ClipReencode,
    container: RecordingContainer,
) -> Vec<String> {
    clip_assemble_args_inner(input, output, label, tracks, Some(reencode), container)
}

fn clip_assemble_args_inner(
    input: &Path,
    output: &Path,
    label: &str,
    tracks: &[RawAudioTrack],
    reencode: Option<&ClipReencode>,
    container: RecordingContainer,
) -> Vec<String> {
    let mut args = vec![
        "-hide_banner".into(),
        "-loglevel".into(),
        "warning".into(),
        "-y".into(),
        "-i".into(),
        input.to_string_lossy().into_owned(),
    ];
    for track in tracks {
        args.extend([
            "-f".into(),
            "s16le".into(),
            "-ar".into(),
            track.sample_rate.to_string(),
            "-ac".into(),
            track.channels.to_string(),
            "-i".into(),
            track.path.to_string_lossy().into_owned(),
        ]);
    }
    args.extend(["-map".into(), "0:v:0".into()]);
    match reencode {
        Some(spec) => {
            args.extend([
                "-vf".into(),
                format!("scale={}:{}:flags=bilinear", spec.width, spec.height),
            ]);
            args.extend(encoder_args(&spec.codec, spec.bitrate_mbps, spec.fps));
        }
        None => args.extend(["-c:v".into(), "copy".into()]),
    }
    for index in 0..tracks.len() {
        args.extend(["-map".into(), format!("{}:a:0", index + 1)]);
    }
    if !tracks.is_empty() {
        args.extend(["-c:a".into(), "aac".into()]);
        // These are output-stream options, not input options: each raw input
        // keeps its detected channel count above, while its encoded output
        // gets its own channel count and bitrate. A stream specifier is
        // required here so one mono track cannot make the other tracks mono
        // (or force every track back to stereo).
        for (index, track) in tracks.iter().enumerate() {
            let (channels, bitrate) = audio_output_format(track.channels);
            args.extend([
                format!("-ac:a:{index}"),
                channels.to_string(),
                format!("-b:a:{index}"),
                bitrate.to_string(),
            ]);
        }
    }
    args.extend(["-metadata".into(), format!("cutgut_game={label}")]);
    for (index, track) in tracks.iter().enumerate() {
        args.extend([
            format!("-metadata:s:a:{index}"),
            format!("title={}", track.title),
        ]);
    }
    // The caller writes to a `.part` temp name first; state the format
    // explicitly instead of letting ffmpeg guess from the extension. MP4
    // also needs faststart so the moov atom is moved to the front for
    // browsers and other players that do not wait for the whole download.
    args.extend(["-f".into(), container.ffmpeg_format().into()]);
    if container == RecordingContainer::Mp4 {
        args.extend(["-movflags".into(), "+faststart".into()]);
    }
    args.push(output.to_string_lossy().into_owned());
    args
}

/// Sanitizes a process/window label into a safe folder + file component.
pub fn sanitize_label(raw: &str) -> String {
    let mut cleaned = String::new();
    for ch in raw.trim().chars() {
        if ch.is_control() || matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
            cleaned.push(' ');
        } else {
            cleaned.push(ch);
        }
    }
    let cleaned = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let cleaned = cleaned.trim_matches(['.', ' ']);
    let truncated: String = cleaned.chars().take(48).collect();
    let truncated = truncated.trim_end_matches(['.', ' ']).to_string();
    if truncated.is_empty() {
        "Desktop".to_string()
    } else {
        truncated
    }
}

/// Sidecar manifest written next to every captured clip; the editor reads the
/// track titles/roles from the container metadata first and falls back to
/// this file.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ClipManifest {
    pub label: String,
    pub source_kind: String,
    pub monitor_idx: u32,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub encoder: String,
    pub seconds: u32,
    pub started_unix: i64,
    pub ended_unix: i64,
    pub tracks: Vec<ClipTrack>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ClipTrack {
    /// "game" | "discord" | "system" | "microphone" | "mixed"
    pub role: String,
    pub label: String,
    /// Stream order inside the selected container (0-based among audio streams).
    pub stream_index: usize,
}

/// Metadata for a quick-merge sibling: keep the recording information, but
/// describe the one mixed AAC stream instead of leaving the old per-track
/// roles and stream indices behind.
pub fn merged_manifest(manifest: &ClipManifest) -> ClipManifest {
    let mut merged = manifest.clone();
    merged.tracks = vec![ClipTrack {
        role: "mixed".into(),
        label: "Mixed".into(),
        stream_index: 0,
    }];
    merged
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> RecorderConfig {
        RecorderConfig {
            clip_seconds: 60,
            fps: 60,
            monitor_idx: 1,
            monitor_follow_focus: true,
            only_in_games: false,
            pause_on_idle: true,
            encoder: "auto".into(),
            video_format: "h264".into(),
            container: RecordingContainer::Mkv,
            bitrate_mbps: 0,
            audio_mode: "apps".into(),
            audio_auto_detect: true,
            audio_threshold_db: -45.0,
            audio_include_apps: Vec::new(),
            audio_exclude_apps: Vec::new(),
            include_mic: true,
            microphone_id: String::new(),
            microphone_label: String::new(),
            include_discord: true,
            assembly_loudnorm: false,
            capture_backend: "ddagrab".into(),
            clips_dir: "C:/clips".into(),
            organize_by_app: true,
            ring_dir: "C:/ring".into(),
            ffmpeg_path: "ffmpeg".into(),
            hotkey: "ctrl+alt+f9".into(),
            game_pid: 0,
            discord_pid: 0,
        }
    }

    #[test]
    fn bitrate_defaults_follow_fps() {
        let mut cfg = config();
        assert_eq!(cfg.effective_bitrate_mbps(), 20);
        cfg.fps = 120;
        assert_eq!(cfg.effective_bitrate_mbps(), 35);
        cfg.fps = 30;
        assert_eq!(cfg.effective_bitrate_mbps(), 12);
        cfg.bitrate_mbps = 500;
        assert_eq!(cfg.effective_bitrate_mbps(), 80);
        // AV1 auto bitrates sit at roughly half the H.264 table.
        cfg.bitrate_mbps = 0;
        cfg.video_format = "av1".into();
        cfg.fps = 60;
        assert_eq!(cfg.effective_bitrate_mbps(), 11);
        cfg.fps = 30;
        assert_eq!(cfg.effective_bitrate_mbps(), 7);
        cfg.fps = 120;
        assert_eq!(cfg.effective_bitrate_mbps(), 20);
    }

    #[test]
    fn clip_size_estimate_prices_bitrate_length_and_tracks() {
        // 11 Mb/s for 60 s is 82.5 MB of video; three 160 kb/s tracks add
        // 3.6 MB; 2% overhead lands near 88 MB.
        let bytes = RecorderConfig::estimated_clip_bytes(11, 60, 3);
        let mb = bytes as f64 / 1_000_000.0;
        assert!((86.0..90.0).contains(&mb), "estimate {mb} MB");
        // Doubling the length doubles the estimate; dropping a track
        // removes exactly its 160 kb/s share.
        let half = RecorderConfig::estimated_clip_bytes(11, 30, 3);
        assert!((half * 2).abs_diff(bytes) <= 2);
        let two_tracks = RecorderConfig::estimated_clip_bytes(11, 60, 2);
        assert_eq!(bytes - two_tracks, 160_000 * 60 / 8 * 102 / 100);
        assert_eq!(RecorderConfig::effective_bitrate_for("av1", 60, 0), 11);
        assert_eq!(RecorderConfig::effective_bitrate_for("h264", 60, 27), 27);
        assert_eq!(RecorderConfig::effective_bitrate_for("h264", 60, 500), 80);
    }

    #[test]
    fn merge_filter_gains_mix_and_limiter() {
        let tracks = [
            MergeTrack {
                ordinal: 0,
                gain_percent: 100.0,
            },
            MergeTrack {
                ordinal: 1,
                gain_percent: 50.0,
            },
            MergeTrack {
                ordinal: 2,
                gain_percent: 150.0,
            },
        ];
        let graph = merge_filter(&tracks).expect("audible selection");
        assert!(graph.contains("[0:a:0]"), "{graph}");
        assert!(graph.contains("[0:a:2]"), "{graph}");
        assert!(graph.contains("volume=0.500"), "{graph}");
        assert!(graph.contains("volume=1.500"), "{graph}");
        assert!(graph.contains("amix=inputs=3"), "{graph}");
        // Gains sum past unity (1.0 + 0.5 + 1.5), so the limiter guards it.
        assert!(graph.contains("alimiter=limit=0.95"), "{graph}");
        // A quiet selection needs no limiter.
        let quiet = [
            MergeTrack {
                ordinal: 0,
                gain_percent: 40.0,
            },
            MergeTrack {
                ordinal: 1,
                gain_percent: 40.0,
            },
        ];
        assert!(!merge_filter(&quiet).unwrap().contains("alimiter"));
        // One track is a plain gain (no amix), silent selections vanish.
        let single = merge_filter(&[MergeTrack {
            ordinal: 2,
            gain_percent: 80.0,
        }])
        .unwrap();
        assert!(single.contains("volume=0.800"), "{single}");
        assert!(!single.contains("amix"), "{single}");
        assert!(merge_filter(&[]).is_none());
        assert!(merge_filter(&[MergeTrack {
            ordinal: 0,
            gain_percent: 0.0
        }])
        .is_none());
        // Args copy the video and write one titled AAC track.
        let args =
            merge_audio_args(Path::new("in.mkv"), Path::new("out.mkv"), &tracks).expect("args");
        let joined = args.join(" ");
        assert!(joined.contains("0:v:0"), "{joined}");
        assert!(joined.contains("title=Mixed"), "{joined}");
        assert!(args.last().unwrap() == "out.mkv", "{joined}");
    }

    #[test]
    fn merged_manifest_replaces_old_track_roles() {
        let manifest = ClipManifest {
            label: "Overwatch".into(),
            source_kind: "desktop".into(),
            monitor_idx: 1,
            width: 1920,
            height: 1080,
            fps: 60,
            encoder: "h264_nvenc".into(),
            seconds: 60,
            started_unix: 100,
            ended_unix: 160,
            tracks: vec![
                ClipTrack {
                    role: "game".into(),
                    label: "Overwatch".into(),
                    stream_index: 0,
                },
                ClipTrack {
                    role: "microphone".into(),
                    label: "Microphone".into(),
                    stream_index: 1,
                },
            ],
        };
        let merged = merged_manifest(&manifest);
        assert_eq!(merged.label, "Overwatch");
        assert_eq!(merged.seconds, 60);
        assert_eq!(merged.tracks.len(), 1);
        assert_eq!(merged.tracks[0].role, "mixed");
        assert_eq!(merged.tracks[0].label, "Mixed");
        assert_eq!(merged.tracks[0].stream_index, 0);
        // The source manifest is not mutated while preparing the sibling.
        assert_eq!(manifest.tracks.len(), 2);
    }

    #[test]
    fn merged_output_path_never_clobbers() {
        let dir = std::env::temp_dir().join(format!("cutgut-merge-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let input = dir.join("Overwatch_20261212-204747_60s.mkv");
        let first = merged_output_path(&input);
        assert_eq!(
            first.file_name().unwrap(),
            "Overwatch_20261212-204747_60s_merged.mkv"
        );
        std::fs::write(&first, b"x").unwrap();
        let second = merged_output_path(&input);
        assert_eq!(
            second.file_name().unwrap(),
            "Overwatch_20261212-204747_60s_merged-2.mkv"
        );
        let _ = std::fs::remove_file(&first);
        let _ = std::fs::remove_dir(&dir);
    }

    #[test]
    fn encoder_candidates_fall_back_to_cpu() {
        assert_eq!(encoder_candidates("auto", false)[0], "h264_nvenc");
        assert_eq!(
            encoder_candidates("nvenc", false),
            vec!["h264_nvenc", "libx264"]
        );
        assert_eq!(encoder_candidates("cpu", false), vec!["libx264"]);
        assert!(is_hardware_encoder("h264_nvenc"));
        assert!(!is_hardware_encoder("libx264"));
        // AV1 prefers each vendor's AV1 encoder and keeps the CPU option
        // on H.264 (software AV1 cannot encode in realtime).
        assert_eq!(encoder_candidates("auto", true)[0], "av1_nvenc");
        assert_eq!(
            encoder_candidates("nvenc", true),
            vec!["av1_nvenc", "h264_nvenc", "libx264"]
        );
        assert_eq!(encoder_candidates("cpu", true), vec!["libx264"]);
        assert!(is_hardware_encoder("av1_nvenc"));
        assert!(encoder_args("av1_nvenc", 11, 60)
            .join(" ")
            .contains("-b:v 11M"));
    }

    #[test]
    fn segment_selection_takes_the_newest_sealed_bundles() {
        let indices: Vec<u64> = (0..10).collect();
        // 3 seconds at two half-second bundles each. Every RAM bundle is
        // sealed on completion, so the newest bundle (index 9) is part
        // of the clip when the user asks for 3 s.
        let picked = select_clip_indices(&indices, 3);
        assert_eq!(picked, vec![4, 5, 6, 7, 8, 9]);
        assert_eq!(select_clip_indices(&indices[..1], 60), vec![0]);
        assert_eq!(select_clip_indices(&indices, 600).len(), 10);
        assert!(select_clip_indices(&[], 60).is_empty());
    }

    #[test]
    fn sixty_second_clip_keeps_all_audio_windows() {
        // 60 s is 120 half-second bundles. Even when the source PCM ends
        // after one second, assembly must emit the full 60 s window and pad
        // the tail with silence rather than shortening it to 59 s.
        let indices: Vec<u64> = (0..120).collect();
        let picked = select_clip_indices(&indices, 60);
        assert_eq!(picked.len(), 120);
        let timings: Vec<SegmentTiming> = picked
            .iter()
            .map(|index| SegmentTiming {
                index: *index,
                start_us: *index as i64 * SEGMENT_US,
                end_us: (*index as i64 + 1) * SEGMENT_US,
            })
            .collect();
        let windows = segment_windows(&picked, &timings, 0);
        assert_eq!(
            windows.iter().map(|(start, end)| end - start).sum::<i64>(),
            60_000_000
        );

        let blocks = vec![PcmBlock {
            start_us: 0,
            sample_rate: 1000,
            channels: 1,
            data: 1000_i16.to_le_bytes().repeat(1000),
        }];
        let mut out = Vec::new();
        render_pcm_blocks_windows(&blocks, &windows, 1000, 1, &mut out).unwrap();
        assert_eq!(out.len(), 60_000 * 2);
    }

    #[test]
    fn failed_session_final_indices_are_dropped() {
        let indices: Vec<u64> = (0..30).collect();
        // Sessions started at 0, 10 and 25. Only error-ended sessions
        // lose their final bundle (9 for the session at 0, 24 for the
        // one at 10); a cleanly ended session keeps its last half
        // second, and the live session's bundles are never dropped.
        let kept = drop_failed_session_final_indices(&indices, &[0, 10, 25], &[0]);
        assert_eq!(kept.len(), 29);
        assert!(!kept.contains(&9));
        assert!(kept.contains(&24));
        assert!(kept.contains(&8));
        assert!(kept.contains(&29));
        let kept = drop_failed_session_final_indices(&indices, &[0, 10, 25], &[0, 10]);
        assert_eq!(kept.len(), 28);
        assert!(!kept.contains(&24));
        // No failed sessions (or starts beyond the buffer): untouched.
        assert_eq!(
            drop_failed_session_final_indices(&indices, &[0, 10, 25], &[]).len(),
            30
        );
        assert_eq!(
            drop_failed_session_final_indices(&indices, &[0, 10, 25], &[99]).len(),
            30
        );
        // A failed session with no successor yet loses the newest
        // bundle — but a failed session that sealed nothing (its
        // start is past every buffered index) drops nothing.
        let kept = drop_failed_session_final_indices(&indices, &[0, 10, 25], &[25]);
        assert_eq!(kept.len(), 29);
        assert!(!kept.contains(&29));
        let head: Vec<u64> = (0..10).collect();
        assert_eq!(
            drop_failed_session_final_indices(&head, &[0, 10], &[10]).len(),
            10
        );
    }

    #[test]
    fn capture_resolution_plan_anchors_on_the_first_session() {
        // First session sets the buffer target (odd axes even-ified);
        // it needs no scaling itself.
        let plan = capture_resolution_plan(Some((2558, 1438)), None);
        assert_eq!(plan.target, Some((2558, 1438)));
        assert_eq!(plan.scale_to, None);
        // A later session on a smaller monitor scales UP to the
        // target so its bundles splice into the same coded size.
        let plan = capture_resolution_plan(Some((1920, 1080)), Some((2560, 1440)));
        assert_eq!(plan.target, Some((2560, 1440)));
        assert_eq!(plan.scale_to, Some((2560, 1440)));
        // Same size: no scaling, zero-copy graph untouched.
        let plan = capture_resolution_plan(Some((2560, 1440)), Some((2560, 1440)));
        assert_eq!(plan.scale_to, None);
        // Unknown native size once a target exists: cannot scale, but
        // the target survives for the next session.
        let plan = capture_resolution_plan(None, Some((2560, 1440)));
        assert_eq!(plan.target, Some((2560, 1440)));
        assert_eq!(plan.scale_to, None);
        // Unknown everything: no plan (session codes at native size).
        assert_eq!(
            capture_resolution_plan(None, None),
            ResolutionPlan {
                target: None,
                scale_to: None
            }
        );
        assert_eq!(even_resolution(0, 1080), None);
        assert_eq!(even_resolution(1921, 1081), Some((1920, 1080)));
    }

    #[test]
    fn mixed_resolution_target_only_when_sizes_disagree() {
        assert_eq!(mixed_resolution_target(&[]), None);
        assert_eq!(mixed_resolution_target(&[(1920, 1080), (1920, 1080)]), None);
        assert_eq!(mixed_resolution_target(&[(0, 0), (1920, 1080)]), None);
        assert_eq!(
            mixed_resolution_target(&[(2560, 1440), (1920, 1080)]),
            Some((2560, 1440))
        );
        assert_eq!(
            mixed_resolution_target(&[(0, 0), (1920, 1080), (2560, 1440)]),
            Some((1920, 1080))
        );
    }

    #[test]
    fn capture_args_scale_to_the_buffer_target() {
        let cfg = config();
        let joined = capture_args_scaled(&cfg, "h264_nvenc", Some((1920, 1080))).join(" ");
        assert!(
            joined.contains("[0:v]hwdownload,format=bgra,scale=1920:1080:flags=bilinear"),
            "{joined}"
        );
        // The unscaled capture keeps the zero-copy d3d11 graph.
        let joined = capture_args(&cfg, "h264_nvenc").join(" ");
        assert!(joined.contains("[0:v]format=d3d11[v]"), "{joined}");
        assert!(!joined.contains("scale="), "{joined}");
    }

    #[test]
    fn assemble_args_scaled_reencodes_instead_of_copying() {
        let tracks = vec![RawAudioTrack {
            path: PathBuf::from("pipe/track.raw"),
            sample_rate: 48_000,
            channels: 2,
            title: "Game".to_string(),
        }];
        let args = clip_assemble_args_scaled(
            Path::new("in.ts"),
            Path::new("out.mkv"),
            "Game",
            &tracks,
            &ClipReencode {
                codec: "av1_nvenc".to_string(),
                bitrate_mbps: 11,
                fps: 60,
                width: 2560,
                height: 1440,
            },
        );
        let joined = args.join(" ");
        assert!(
            joined.contains("scale=2560:1440:flags=bilinear"),
            "{joined}"
        );
        assert!(joined.contains("-c:v av1_nvenc"), "{joined}");
        assert!(!joined.contains("copy"), "{joined}");
    }

    #[test]
    fn legacy_snapshot_keeps_ddagrab_fallback() {
        let mut parsed = serde_json::to_value(config()).unwrap();
        parsed.as_object_mut().unwrap().remove("capture_backend");
        let parsed: RecorderConfig = serde_json::from_value(parsed).unwrap();
        assert_eq!(parsed.capture_backend, "ddagrab");
    }

    #[test]
    fn capture_args_are_video_only() {
        let cfg = config();
        let args = capture_args(&cfg, "h264_nvenc");
        let joined = args.join(" ");
        assert!(
            joined.contains("ddagrab=output_idx=1:framerate=60"),
            "{joined}"
        );
        // CFR: duplicated frames keep the stream at the configured rate
        // even on a static desktop, so a bundle's stream duration is
        // its wall-clock duration and per-segment audio windows line up.
        assert!(joined.contains("dup_frames=1"), "{joined}");
        assert!(joined.contains("h264_nvenc"), "{joined}");
        // The stream goes to stdout for the engine's RAM reader; the
        // ring dir rides along as a global-metadata ownership marker
        // for the orphan sweep. Nothing is written to disk.
        assert!(joined.contains("-f mpegts"), "{joined}");
        assert!(joined.contains("pipe:1"), "{joined}");
        assert!(joined.contains("recorder_ring_dir=C:/ring"), "{joined}");
        assert!(!joined.contains("seg%06d"), "{joined}");
        assert!(joined.contains("-b:v 20M"), "{joined}");
        assert!(joined.contains("-g 30"), "{joined}");
        assert!(!joined.contains("reset_timestamps"), "{joined}");
        assert!(!joined.contains("-thread_queue_size"), "{joined}");
        assert!(joined.contains("-max_muxing_queue_size 2048"), "{joined}");
        // The video process must have no audio input: a stalled audio pipe
        // would backpressure ddagrab and cost the game FPS.
        assert!(!joined.contains("cutgutrec"), "{joined}");
        assert!(!joined.contains("-c:a"), "{joined}");
        assert!(!joined.contains(":a:0"), "{joined}");
    }

    #[test]
    fn capture_args_native_rawvideo_uses_pipe0_bgra() {
        let cfg = config();
        let joined =
            capture_args_rawvideo_scaled(&cfg, "h264_nvenc", 2560, 1440, None, "bgra").join(" ");
        assert!(joined.contains("-f rawvideo"), "{joined}");
        assert!(joined.contains("-pixel_format bgra"), "{joined}");
        assert!(joined.contains("-video_size 2560x1440"), "{joined}");
        assert!(joined.contains("-framerate 60"), "{joined}");
        assert!(joined.contains("-i pipe:0"), "{joined}");
        assert!(joined.contains("[0:v]format=nv12[v]"), "{joined}");
        assert!(joined.contains("h264_nvenc"), "{joined}");
        assert!(joined.contains("-f mpegts"), "{joined}");
        assert!(joined.contains("pipe:1"), "{joined}");
        assert!(joined.contains("recorder_ring_dir=C:/ring"), "{joined}");
        // The scaled variant brings back scale before NV12 conversion.
        let scaled = capture_args_rawvideo_scaled(
            &cfg,
            "h264_nvenc",
            1920,
            1080,
            Some((2560, 1440)),
            "bgra",
        )
        .join(" ");
        assert!(
            scaled.contains("[0:v]scale=2560:1440:flags=bilinear,format=nv12[v]"),
            "{scaled}"
        );
    }

    #[test]
    fn capture_args_native_rawvideo_uses_pipe0_nv12() {
        let cfg = config();
        let joined =
            capture_args_rawvideo_scaled(&cfg, "h264_nvenc", 2560, 1440, None, "nv12").join(" ");
        assert!(joined.contains("-f rawvideo"), "{joined}");
        assert!(joined.contains("-pixel_format nv12"), "{joined}");
        assert!(joined.contains("-video_size 2560x1440"), "{joined}");
        assert!(joined.contains("-framerate 60"), "{joined}");
        assert!(joined.contains("-i pipe:0"), "{joined}");
        assert!(joined.contains("[0:v]format=nv12[v]"), "{joined}");
        assert!(joined.contains("h264_nvenc"), "{joined}");
        assert!(joined.contains("-f mpegts"), "{joined}");
        assert!(joined.contains("pipe:1"), "{joined}");
        assert!(joined.contains("recorder_ring_dir=C:/ring"), "{joined}");
        // NV12 input still scales in FFmpeg when normalizing to a buffer target.
        let scaled = capture_args_rawvideo_scaled(
            &cfg,
            "h264_nvenc",
            1920,
            1080,
            Some((2560, 1440)),
            "nv12",
        )
        .join(" ");
        assert!(scaled.contains("-pixel_format nv12"), "{scaled}");
        assert!(
            scaled.contains("[0:v]scale=2560:1440:flags=bilinear,format=nv12[v]"),
            "{scaled}"
        );
    }

    #[test]
    fn capture_args_nut_remux_copies_timestamps_without_reencoding() {
        let joined = capture_args_nut_remux(&config(), "h264_nvenc").join(" ");
        assert!(joined.contains("-f nut"), "{joined}");
        assert!(joined.contains("-i pipe:0"), "{joined}");
        assert!(joined.contains("-c:v copy"), "{joined}");
        assert!(joined.contains("-f mpegts"), "{joined}");
        assert!(joined.contains("pipe:1"), "{joined}");
        assert!(joined.contains("recorder_ring_dir=C:/ring"), "{joined}");
        assert!(!joined.contains("rawvideo"), "{joined}");
        assert!(!joined.contains("-c:v h264_nvenc"), "{joined}");
    }

    #[test]
    fn capture_args_nut_av1_uses_fragmented_mp4_for_the_ring() {
        let joined = capture_args_nut_remux(&config(), "av1_nvenc").join(" ");
        assert!(joined.contains("-f nut"), "{joined}");
        assert!(joined.contains("-i pipe:0"), "{joined}");
        assert!(joined.contains("-c:v copy"), "{joined}");
        assert!(joined.contains("-f mp4"), "{joined}");
        assert!(
            joined.contains("-movflags frag_keyframe+empty_moov+default_base_moof"),
            "{joined}"
        );
        assert!(joined.contains("pipe:1"), "{joined}");
        assert!(!joined.contains("-f mpegts"), "{joined}");
        assert!(!joined.contains("rawvideo"), "{joined}");
    }

    #[test]
    fn capture_args_do_not_queue_the_ddagrab_input() {
        let args = capture_args(&config(), "h264_nvenc");
        let input = args
            .iter()
            .position(|arg| arg.starts_with("ddagrab="))
            .expect("capture input must be present");
        assert!(
            !args[..input].iter().any(|arg| arg == "-thread_queue_size"),
            "FFmpeg 9.1 rejects this option before ddagrab: {args:?}"
        );
        assert!(
            !args.iter().any(|arg| arg == "-thread_queue_size"),
            "capture args must not contain input queue options: {args:?}"
        );
    }

    #[test]
    fn av1_capture_streams_fragmented_mp4_to_stdout() {
        let cfg = config();
        let args = capture_args(&cfg, "av1_nvenc");
        let joined = args.join(" ");
        // Fragmented MP4 to the pipe: the reader pairs each
        // moof+mdat fragment with the ftyp+moov session header.
        assert!(joined.contains("-f mp4"), "{joined}");
        assert!(
            joined.contains("-movflags frag_keyframe+empty_moov+default_base_moof"),
            "{joined}"
        );
        assert!(joined.contains("pipe:1"), "{joined}");
        assert!(joined.contains("recorder_ring_dir=C:/ring"), "{joined}");
        assert!(!joined.contains("seg%06d"), "{joined}");
        assert!(!joined.contains("mpegts"), "{joined}");
        assert!(is_av1_codec("av1_nvenc"));
        assert!(!is_av1_codec("h264_nvenc"));
        // Two ring sessions spliced into one playlist: a fresh MAP plus a
        // discontinuity where the init segment changes.
        let text = hls_playlist_text(
            &[
                (42, "seg000042.mp4".to_string()),
                (43, "seg000043.mp4".to_string()),
                (50, "seg000050.mp4".to_string()),
            ],
            &[
                (40, "init-40.mp4".to_string()),
                (50, "init-50.mp4".to_string()),
            ],
        );
        assert!(text.contains("#EXT-X-MEDIA-SEQUENCE:42"), "{text}");
        assert!(text.contains("#EXT-X-MAP:URI=\"init-40.mp4\""), "{text}");
        assert!(text.contains("#EXTINF:0.500000,\nseg000042.mp4"), "{text}");
        assert!(
            text.contains("#EXT-X-DISCONTINUITY\n#EXT-X-MAP:URI=\"init-50.mp4\""),
            "{text}"
        );
        assert!(text.ends_with("#EXT-X-ENDLIST\n"), "{text}");
    }

    #[test]
    fn hls_chunk_playlist_covers_longest_chunk() {
        // Two session chunks (180 s + 2.5 s): the target duration must
        // cover the long chunk, each chunk carries its real duration,
        // and the init switch emits MAP + DISCONTINUITY exactly once.
        let text = hls_playlist_chunk_text(
            &[
                (0, "chunk-0.pipe".to_string(), 180.0),
                (360, "chunk-1.pipe".to_string(), 2.5),
            ],
            &[
                (0, "init-0.pipe".to_string()),
                (360, "init-1.pipe".to_string()),
            ],
        );
        assert!(text.contains("#EXT-X-TARGETDURATION:180"), "{text}");
        assert!(text.contains("#EXT-X-MEDIA-SEQUENCE:0"), "{text}");
        assert!(text.contains("#EXTINF:180.000000,\nchunk-0.pipe"), "{text}");
        assert!(text.contains("#EXTINF:2.500000,\nchunk-1.pipe"), "{text}");
        assert_eq!(text.matches("#EXT-X-MAP:").count(), 2, "{text}");
        assert_eq!(text.matches("#EXT-X-DISCONTINUITY").count(), 1, "{text}");
        assert!(text.ends_with("#EXT-X-ENDLIST\n"), "{text}");
    }

    #[test]
    fn clip_args_copy_video_and_encode_raw_audio_tracks() {
        let tracks = vec![
            RawAudioTrack {
                path: PathBuf::from("track-0-game.raw"),
                sample_rate: 48000,
                channels: 2,
                title: "Game".into(),
            },
            RawAudioTrack {
                path: PathBuf::from("track-1-microphone.raw"),
                sample_rate: 44100,
                channels: 1,
                title: "Microphone".into(),
            },
        ];
        let args = clip_assemble_args(
            Path::new("list.txt"),
            Path::new("out.mkv"),
            "Valorant",
            &tracks,
        );
        let joined = args.join(" ");
        assert!(joined.contains("cutgut_game=Valorant"), "{joined}");
        assert!(
            joined.contains("-f s16le -ar 48000 -ac 2 -i track-0-game.raw"),
            "{joined}"
        );
        assert!(
            joined.contains("-f s16le -ar 44100 -ac 1 -i track-1-microphone.raw"),
            "{joined}"
        );
        assert!(joined.contains("-map 0:v:0 -c:v copy"), "{joined}");
        assert!(joined.contains("-map 1:a:0"), "{joined}");
        assert!(joined.contains("-map 2:a:0"), "{joined}");
        assert!(joined.contains("title=Game"), "{joined}");
        assert!(joined.contains("title=Microphone"), "{joined}");
        assert!(joined.contains("-c:a aac"), "{joined}");
        assert!(!joined.contains("-c copy"), "{joined}");
    }

    #[test]
    fn clip_args_match_detected_audio_channels() {
        let tracks = vec![
            RawAudioTrack {
                path: PathBuf::from("microphone.raw"),
                sample_rate: 48_000,
                channels: 1,
                title: "Microphone".into(),
            },
            RawAudioTrack {
                path: PathBuf::from("game.raw"),
                sample_rate: 48_000,
                channels: 2,
                title: "Game".into(),
            },
            RawAudioTrack {
                path: PathBuf::from("surround.raw"),
                sample_rate: 48_000,
                channels: 6,
                title: "Surround".into(),
            },
        ];
        let args = clip_assemble_args(Path::new("list.txt"), Path::new("out.mkv"), "Game", &tracks);
        let has_pair = |key: &str, value: &str| {
            args.windows(2)
                .any(|pair| pair[0] == key && pair[1] == value)
        };

        // Mono remains mono at 64 kb/s; stereo and multichannel inputs are
        // downmixed to stereo at 128 kb/s, with options scoped to each output.
        assert!(has_pair("-ac:a:0", "1"), "{}", args.join(" "));
        assert!(has_pair("-b:a:0", "64k"), "{}", args.join(" "));
        assert!(has_pair("-ac:a:1", "2"), "{}", args.join(" "));
        assert!(has_pair("-b:a:1", "128k"), "{}", args.join(" "));
        assert!(has_pair("-ac:a:2", "2"), "{}", args.join(" "));
        assert!(has_pair("-b:a:2", "128k"), "{}", args.join(" "));
        // Only inspect output options: raw stereo inputs legitimately contain
        // their own `-ac 2` before the codec declaration.
        let codec = args.iter().position(|arg| arg == "-c:a").unwrap();
        let output_options = &args[codec..];
        assert!(!output_options
            .windows(2)
            .any(|pair| pair[0] == "-ac" && pair[1] == "2"));
        assert!(!output_options
            .windows(2)
            .any(|pair| pair[0] == "-b:a" && pair[1] == "160k"));
    }

    #[test]
    fn recorder_container_defaults_to_mkv_and_mp4_args_are_explicit() {
        assert_eq!(RecordingContainer::default(), RecordingContainer::Mkv);
        assert_eq!(
            RecordingContainer::from_code("MP4"),
            RecordingContainer::Mp4
        );
        assert_eq!(
            RecordingContainer::from_code("not-a-container"),
            RecordingContainer::Mkv
        );

        let tracks = vec![RawAudioTrack {
            path: PathBuf::from("track.raw"),
            sample_rate: 48_000,
            channels: 1,
            title: "Microphone".into(),
        }];
        let mkv =
            clip_assemble_args(Path::new("in.ts"), Path::new("out.mkv"), "Game", &tracks).join(" ");
        assert!(mkv.contains("-f matroska"), "{mkv}");
        assert!(!mkv.contains("+faststart"), "{mkv}");

        let mp4 = clip_assemble_args_with_container(
            Path::new("in.ts"),
            Path::new("out.mp4"),
            "Game",
            &tracks,
            RecordingContainer::Mp4,
        )
        .join(" ");
        assert!(mp4.contains("-f mp4"), "{mp4}");
        assert!(mp4.contains("-movflags +faststart"), "{mp4}");
        assert!(mp4.contains("-c:a aac"), "{mp4}");
        assert!(mp4.contains("-map 0:v:0 -c:v copy"), "{mp4}");
        assert!(mp4.contains("-map 1:a:0"), "{mp4}");
        assert!(!mp4.contains("-f matroska"), "{mp4}");
    }

    #[test]
    fn pcm_blocks_render_on_wall_clock() {
        // In-RAM blocks (the engine keeps one deque per track): window
        // 1.0 .. 1.5 s at 1000 Hz mono. Blocks overlap; samples must
        // land at their wall-clock offsets and silence fills the rest.
        let block = |start_us: i64, value: i16, frames: usize| PcmBlock {
            start_us,
            sample_rate: 1000,
            channels: 1,
            data: value.to_le_bytes().repeat(frames),
        };
        let game = vec![block(1_000_000, 100, 200), block(1_100_000, 200, 300)];
        let mic = vec![block(1_400_000, 300, 200)];
        let picked = pcm_track_blocks(&game, 1_000_000, 1_500_000);
        assert_eq!(picked.len(), 2);
        let mut out = Vec::new();
        render_pcm_blocks(&picked, 1_000_000, 500, 1000, 1, &mut out).unwrap();
        let samples: Vec<i16> = out
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| i16::from_le_bytes([b[0], b[1]]))
            .collect();
        assert_eq!(samples.len(), 500);
        assert_eq!(samples[0], 100);
        assert_eq!(samples[99], 100);
        assert_eq!(samples[100], 200);
        assert_eq!(samples[399], 200);
        assert_eq!(samples[400], 0); // gap after the last written frame
                                     // A partial tail block (still growing when the clip was pressed)
                                     // ends where its samples end; the rest is silence.
        let tail = PcmBlock {
            start_us: 1_400_000,
            sample_rate: 1000,
            channels: 1,
            data: 300_i16.to_le_bytes().repeat(50),
        };
        assert_eq!(tail.frames(), 50);
        assert_eq!(tail.end_us(), 1_450_000);
        let mic_picked = pcm_track_blocks(&[tail], 1_000_000, 1_500_000);
        let mut mic_out = Vec::new();
        render_pcm_blocks(&mic_picked, 1_400_000, 100, 1000, 1, &mut mic_out).unwrap();
        let mic_samples: Vec<i16> = mic_out
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| i16::from_le_bytes([b[0], b[1]]))
            .collect();
        assert_eq!(mic_samples[0], 300);
        assert_eq!(mic_samples[49], 300);
        assert_eq!(mic_samples[50], 0);
        // Track selection never mixes formats: a 2000 Hz block arriving
        // later in the window wins and the 1000 Hz ones drop.
        let mut mixed = game.clone();
        mixed.push(PcmBlock {
            start_us: 1_200_000,
            sample_rate: 2000,
            channels: 1,
            data: vec![0; 200],
        });
        let picked = pcm_track_blocks(&mixed, 1_000_000, 1_500_000);
        assert_eq!(picked.len(), 1);
        assert_eq!(picked[0].sample_rate, 2000);
        let _ = mic;
    }

    #[test]
    fn audio_windows_skip_the_gap_between_sessions() {
        // Two blocks of half-second segments separated by a 10 s wall-
        // clock gap (the capture session died and respawned): segments
        // 0-3 cover 0..2 s, segments 10-13 cover 12..14 s. Anchoring one
        // continuous window to the last segment would play the audio of
        // 10..14 s against video of 0..4 s — sound 10 s ahead of the
        // picture. Per-segment windows must cut 0..2 s + 12..14 s.
        let timings: Vec<SegmentTiming> = (0..4)
            .chain(10..14)
            .map(|index| {
                let base = if index < 10 { 0 } else { 12_000_000 };
                let offset = (index % 10) as i64 * SEGMENT_US;
                SegmentTiming {
                    index,
                    start_us: base + offset,
                    end_us: base + offset + SEGMENT_US,
                }
            })
            .collect();
        let picked: Vec<u64> = timings.iter().map(|t| t.index).collect();
        let windows = segment_windows(&picked, &timings, 9_500_000);
        assert_eq!(
            windows,
            vec![
                (0, 500_000),
                (500_000, 1_000_000),
                (1_000_000, 1_500_000),
                (1_500_000, 2_000_000),
                (12_000_000, 12_500_000),
                (12_500_000, 13_000_000),
                (13_000_000, 13_500_000),
                (13_500_000, 14_000_000),
            ]
        );

        // One RAM block per wall-clock second, filled with its own
        // second number, at 10 frames/s mono: 4 s of windows = 40
        // frames. This is the A/V sync contract for clips assembled
        // purely from the in-RAM buffers: per-segment windows skip the
        // restart gap, so no audio is shifted early or late.
        let blocks: Vec<PcmBlock> = (0..15_i64)
            .map(|second| PcmBlock {
                start_us: second * 1_000_000,
                sample_rate: 10,
                channels: 1,
                data: (second as i16).to_le_bytes().repeat(10),
            })
            .collect();
        let mut out = Vec::new();
        render_pcm_blocks_windows(&blocks, &windows, 10, 1, &mut out).unwrap();
        let samples: Vec<i16> = out
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| i16::from_le_bytes([b[0], b[1]]))
            .collect();
        assert_eq!(samples.len(), 40);
        // Seconds 0-1 from before the gap, then 12-13 from after it:
        // the 10 s of audio inside the restart gap never appears, and
        // nothing after the gap is shifted early.
        let mut expected = Vec::new();
        for second in [0_i16, 1, 12, 13] {
            expected.extend_from_slice(&[second; 10]);
        }
        assert_eq!(samples, expected);

        // An unsealed segment stays contiguous with its predecessor...
        let partial = segment_windows(&[7, 8], &timings[..1], 0);
        assert_eq!(partial, vec![(0, SEGMENT_US), (500_000, 1_000_000)]);
        // ...and overlapping seals (backlog flushing faster than
        // realtime) shift whole instead of repeating audio.
        let bunched = vec![
            SegmentTiming {
                index: 5,
                start_us: 0,
                end_us: SEGMENT_US,
            },
            SegmentTiming {
                index: 6,
                start_us: 250_000,
                end_us: 750_000,
            },
        ];
        assert_eq!(
            segment_windows(&[5, 6], &bunched, 0),
            vec![(0, SEGMENT_US), (SEGMENT_US, 2 * SEGMENT_US)]
        );
    }

    #[test]
    fn delayed_video_start_and_ring_gap_keep_pcm_aligned() {
        // The first picked video window starts at 1 s, not at the beginning
        // of the audio ring. The second window follows a capture gap. Each
        // window must select its own PCM samples; missing wall-clock time
        // must not turn into a shifted track or an artificial tail of zeros.
        let blocks: Vec<PcmBlock> = (0..15_i64)
            .map(|second| PcmBlock {
                start_us: second * 1_000_000,
                sample_rate: 10,
                channels: 1,
                data: (second as i16).to_le_bytes().repeat(10),
            })
            .collect();
        let windows = [(1_000_000, 1_500_000), (12_000_000, 12_500_000)];
        let mut out = Vec::new();
        render_pcm_blocks_windows(&blocks, &windows, 10, 1, &mut out).unwrap();
        let samples: Vec<i16> = out
            .as_chunks::<2>()
            .0
            .iter()
            .map(|bytes| i16::from_le_bytes([bytes[0], bytes[1]]))
            .collect();
        let mut expected = Vec::new();
        expected.extend(std::iter::repeat_n(1, 5));
        expected.extend(std::iter::repeat_n(12, 5));
        assert_eq!(samples, expected);
        assert!(!samples.contains(&0));
    }

    #[test]
    fn loudnorm_targets_follow_roles_and_quiet_inputs_are_skipped() {
        assert_eq!(loudnorm_target("microphone"), -16);
        assert_eq!(loudnorm_target("discord"), -18);
        for role in ["game", "system", "app-overwatch"] {
            assert_eq!(loudnorm_target(role), -20);
        }
        let audible = r#"[Parsed_loudnorm] {
            "input_i": "-38.20",
            "input_tp": "-20.30",
            "input_lra": "6.00",
            "input_thresh": "-47.20",
            "target_offset": "0.25"
        }"#;
        let measured = parse_loudnorm_output(audible).expect("finite audible measurement");
        assert!(loudnorm_filter("microphone", &measured, 48_000).contains("I=-16:TP=-1.5:LRA=11"));
        assert!(loudnorm_filter("discord", &measured, 48_000).contains("I=-18:TP=-1.5:LRA=11"));
        let filter = loudnorm_filter("system", &measured, 48_000);
        assert!(filter.contains("I=-20:TP=-1.5:LRA=11"));
        assert!(filter.contains("measured_I=-38.20"));
        assert!(filter.contains("linear=true,aresample=48000"));

        let silent = r#"{
            "input_i": "-inf", "input_tp": "-inf", "input_lra": "0.00",
            "input_thresh": "-70.00", "target_offset": "inf"
        }"#;
        assert!(parse_loudnorm_output(silent).is_none());
        let quiet = r#"{
            "input_i": -60.0, "input_tp": -55.0, "input_lra": 1.0,
            "input_thresh": -65.0, "target_offset": 0.0
        }"#;
        assert!(parse_loudnorm_output(quiet).is_none());
    }

    #[test]
    fn optional_loudnorm_does_not_change_the_default_mux_command() {
        assert!(!config().assembly_loudnorm);
        let mut args = clip_assemble_args(Path::new("input"), Path::new("output"), "Game", &[]);
        let original = args.clone();
        append_loudnorm_args(&mut args, &[]);
        assert_eq!(args, original);
        append_loudnorm_args(&mut args, &[(1, "loudnorm=I=-16:TP=-1.5:LRA=11".into())]);
        assert!(!args.iter().any(|arg| arg.starts_with("-af:a:")));
        assert!(args.iter().any(|arg| arg.contains("[cg_norm_1]")));
        assert_eq!(args.last().unwrap(), "output");
    }

    #[test]
    fn loudnorm_graph_keeps_one_raw_input_and_output_per_role() {
        let tracks = vec![
            RawAudioTrack {
                path: "mic.raw".into(),
                sample_rate: 48_000,
                channels: 1,
                title: "Mic".into(),
            },
            RawAudioTrack {
                path: "game.raw".into(),
                sample_rate: 48_000,
                channels: 2,
                title: "Game".into(),
            },
            RawAudioTrack {
                path: "discord.raw".into(),
                sample_rate: 48_000,
                channels: 2,
                title: "Discord".into(),
            },
        ];
        let mut args = clip_assemble_args(Path::new("input"), Path::new("output"), "Game", &tracks);
        let original_len = args.len();
        append_loudnorm_args(&mut args, &[(0, "L0".into()), (2, "L2".into())]);
        let graph_index = args
            .iter()
            .position(|arg| arg == "-filter_complex")
            .unwrap();
        let graph = &args[graph_index + 1];
        assert_eq!(graph, "[1:a:0]L0[cg_norm_0];[3:a:0]L2[cg_norm_2]");
        assert!(args.iter().any(|arg| arg == "[cg_norm_0]"));
        assert!(args.iter().any(|arg| arg == "[cg_norm_2]"));
        assert!(args.iter().any(|arg| arg == "2:a:0"));
        assert!(!args.iter().any(|arg| arg == "1:a:0"));
        assert!(!args.iter().any(|arg| arg == "3:a:0"));
        assert_eq!(args.last().unwrap(), "output");
        assert_eq!(args.len(), original_len + 2);
    }

    #[test]
    fn loudnorm_probe_is_a_separate_measurement_only_process() {
        let args = loudnorm_probe_args(Path::new("\\.\\pipe\\track"), 48_000, 1, "discord");
        let joined = args.join(" ");
        assert!(joined.contains("loudnorm=I=-18:TP=-1.5:LRA=11:print_format=json"));
        assert!(joined.contains("-f null -"));
        assert!(!joined.contains("aac"));
        let old_config = serde_json::to_value(config()).unwrap();
        let mut legacy = old_config.clone();
        legacy.as_object_mut().unwrap().remove("capture_backend");
        let restored: RecorderConfig = serde_json::from_value(legacy).unwrap();
        assert_eq!(restored.capture_backend, "ddagrab");
        assert_eq!(config().capture_backend, "ddagrab");
        let mut old_config = old_config;
        old_config
            .as_object_mut()
            .unwrap()
            .remove("assembly_loudnorm");
        let loaded: RecorderConfig = serde_json::from_value(old_config).unwrap();
        assert!(!loaded.assembly_loudnorm);
    }

    #[test]
    fn labels_are_sanitized() {
        assert_eq!(sanitize_label("Counter-Strike 2"), "Counter-Strike 2");
        assert_eq!(sanitize_label("a/b:c?"), "a b c");
        assert_eq!(sanitize_label("  "), "Desktop");
        assert_eq!(sanitize_label("explorer.exe"), "explorer.exe");
    }
}
