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
    /// recording (a clip ends on the monitor active at the press). Off:
    /// auto resolves once at recorder start and stays there.
    #[serde(default = "default_true")]
    pub monitor_follow_focus: bool,
    /// "auto" | "nvenc" | "amf" | "qsv" | "cpu"
    pub encoder: String,
    /// "av1" | "h264" — AV1 roughly halves clip size at equal quality.
    #[serde(default = "default_video_format")]
    pub video_format: String,
    /// 0 = auto (depends on fps, 1080p: 12/20/35 Mb/s for 30/60/120).
    pub bitrate_mbps: u32,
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
    /// `video_mbps`, every audio track as 160 kb/s AAC (what assembly
    /// writes), plus 2% container overhead. The settings page shows it
    /// live so a custom bitrate/length choice is priced before recording.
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
/// hardware-encoded into half-second segments in the ring directory. Audio
/// is not part of this process at all (see `PcmChunk`): a stalled audio
/// input here would stall the video frame delivery with it. Segment timestamps are deliberately *not* reset:
/// TS segments form one continuous stream, so clip assembly byte-concatenates
/// whole segments and stream-copies the result — no per-segment offset math
/// anywhere (see the muxer note below).
pub fn capture_args(config: &RecorderConfig, codec: &str, segment_start: u64) -> Vec<String> {
    let fps = config.effective_fps();
    let mut args = vec![
        "-hide_banner".into(),
        "-loglevel".into(),
        "warning".into(),
        "-y".into(),
        "-thread_queue_size".into(),
        "1024".into(),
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
    let video_filter = if codec == "libx264" {
        "[0:v]hwdownload,format=bgra,format=nv12[v]"
    } else {
        "[0:v]format=d3d11[v]"
    };
    args.extend([
        "-filter_complex".into(),
        video_filter.into(),
        "-map".into(),
        "[v]".into(),
    ]);
    args.extend(encoder_args(codec, config.effective_bitrate_mbps(), fps));
    // MPEG-TS segments with *continuous* timestamps (no reset): the ring
    // is then one logical TS stream chopped at keyframes, and assembly is
    // a byte-level concatenation remuxed with stream copy. This matters:
    // the previous MKV design reset timestamps per segment, and every
    // stream's small start offset (AAC priming ≈21 ms on audio, the first
    // captured frame's offset on video) was counted again by the concat
    // demuxer at every boundary — a 60 s clip came out 61.8 s long, with
    // a two-to-three-frame judder every second. Byte-concatenated TS has
    // no per-file offsets to get wrong; the only offsets are global
    // constants from session start.
    // Deep muxing queue for the same reason as the input queues: the
    // segment muxer must never stall the encoder because one audio
    // track is momentarily behind the others.
    args.extend(["-max_muxing_queue_size".into(), "2048".into()]);
    if is_av1_codec(codec) {
        // MPEG-TS cannot carry AV1 (ffmpeg's muxer writes it as opaque
        // bin_data), so the AV1 ring is HLS-style fragmented MP4: one
        // init segment plus media segments with continuous tfdt
        // timestamps. Assembly plays a generated playlist back through
        // the HLS demuxer — also a pure stream copy (verified: exact
        // frame grid, no per-segment offsets).
        let dir = Path::new(&config.ring_dir);
        // Forward slashes only: with mixed separators ("C:/.../ring\seg…")
        // ffmpeg's HLS muxer misplaces init.mp4 one directory up, and
        // assembly then cannot find it. All-forward paths are proven.
        let pattern = dir.join("seg%06d.mp4").to_string_lossy().replace('\\', "/");
        let playlist = dir.join("ring.m3u8").to_string_lossy().replace('\\', "/");
        // Numbering continues where the previous session stopped, so the
        // ring (and with it the buffered footage) survives respawns. Each
        // session writes its own init segment, named by its first index;
        // assembly groups picked segments by init (see hls_playlist_text).
        let init_name = format!("init-{segment_start}.mp4");
        args.extend([
            "-f".into(),
            "hls".into(),
            "-hls_time".into(),
            "0.5".into(),
            "-hls_list_size".into(),
            "0".into(),
            "-start_number".into(),
            segment_start.to_string(),
            "-hls_segment_type".into(),
            "fmp4".into(),
            "-hls_fmp4_init_filename".into(),
            init_name,
            "-hls_segment_filename".into(),
            pattern,
            playlist,
        ]);
        return args;
    }
    let pattern = Path::new(&config.ring_dir).join("seg%06d.ts");
    args.extend([
        "-f".into(),
        "segment".into(),
        "-segment_time".into(),
        "0.5".into(),
        "-segment_start_number".into(),
        segment_start.to_string(),
        "-segment_format".into(),
        "mpegts".into(),
        pattern.to_string_lossy().into_owned(),
    ]);
    args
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

/// Keeps only picked segments whose owning init segment file exists.
/// A capture session can die before writing its init (or an orphaned
/// writer can leave segments the registry never owned); feeding the
/// demuxer a playlist that names a missing init fails the whole clip
/// with a bare "No such file or directory". Dropping the orphaned
/// groups degrades to a shorter clip instead.
pub fn drop_segments_missing_inits(
    picked: Vec<PathBuf>,
    inits: &[(u64, String)],
    mut init_exists: impl FnMut(&str) -> bool,
) -> Vec<PathBuf> {
    let mut cache: std::collections::HashMap<String, bool> = std::collections::HashMap::new();
    picked
        .into_iter()
        .filter(|path| {
            let Some(index) = segment_index(path) else {
                return false;
            };
            let init = init_name_for_index(inits, index);
            *cache
                .entry(init.clone())
                .or_insert_with(|| init_exists(&init))
        })
        .collect()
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

/// Parses `seg000123.ts` into its ring index.
pub fn segment_index(path: &Path) -> Option<u64> {
    let stem = path.file_stem()?.to_str()?;
    let digits = stem.strip_prefix("seg")?;
    if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

/// All segment files in the ring dir, ascending by index.
pub fn list_segment_files(dir: &Path) -> Vec<(u64, PathBuf)> {
    // (kept ascending by index; see capture_args sessions)
    let _ = ();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut segments: Vec<(u64, PathBuf)> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            segment_index(&path).map(|index| (index, path))
        })
        .collect();
    segments.sort_by_key(|(index, _)| *index);
    segments
}

/// The segments that make up a clip ending "now": every closed segment except
/// the newest (still being written), taking the most recent `seconds` of
/// footage (at `SEGMENTS_PER_SECOND` half-second segments each). Pure
/// selection over the ring listing, so it is easy to test.
pub fn select_clip_segments(segments: &[(u64, PathBuf)], seconds: u32) -> Vec<PathBuf> {
    if segments.len() < 2 {
        return Vec::new();
    }
    let closed = &segments[..segments.len() - 1];
    let take = (seconds as usize * SEGMENTS_PER_SECOND as usize).min(closed.len());
    closed[closed.len() - take..]
        .iter()
        .map(|(_, path)| path.clone())
        .collect()
}

/// Drops the final segment of every finished capture session: the
/// segment right before a later session's first index. A session killed by
/// Desktop Duplication loss can leave a truncated/unreadable tail segment;
/// excluding it keeps the clip playlist stream-copyable. The dropped
/// half-second is spliced over by the playlist timeline, so the clip stays
/// continuous. The live session's segments are never dropped (no later
/// start follows them), and an empty `session_starts` leaves the list
/// untouched.
pub fn drop_session_final_segments(
    segments: &[(u64, PathBuf)],
    session_starts: &[u64],
) -> Vec<(u64, PathBuf)> {
    segments
        .iter()
        .filter(|(index, _)| !session_starts.contains(&(*index + 1)))
        .cloned()
        .collect()
}

/// Length of one PCM chunk file in the ring, in microseconds. Audio threads
/// start a new file every second.
pub const PCM_CHUNK_US: i64 = 1_000_000;

/// Length of one ring segment in microseconds.
pub const SEGMENT_US: i64 = 500_000;

/// Wall-clock span of one closed ring segment, microseconds since the
/// Unix epoch — the same clock PCM chunk names carry. Sealed when the
/// segment muxer finishes the segment (its file mtime is the last frame
/// written), so clip assembly can cut each track's audio segment by
/// segment and skip real time the ring does not cover (a capture
/// restart after `DXGI_ERROR_ACCESS_LOST`, a monitor switch) instead
/// of anchoring one continuous window to the last segment's mtime —
/// which shifted every clip's audio forward by the length of any gap
/// inside it.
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

/// One 1-second chunk of raw s16le audio written by an audio thread.
/// `start_us` is the wall-clock time of its first sample (microseconds since
/// the Unix epoch), which is what lets the clip be aligned with the video.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PcmChunk {
    /// "game" | "discord" | "system" | "microphone"
    pub role: String,
    pub sample_rate: u32,
    pub channels: u16,
    pub start_us: i64,
    pub path: PathBuf,
}

pub fn pcm_chunk_name(role: &str, sample_rate: u32, channels: u16, start_us: i64) -> String {
    format!("pcm-{role}-{sample_rate}-{channels}-{start_us}.raw")
}

/// Parses `pcm-<role>-<rate>-<channels>-<start_us>.raw` into its fields.
pub fn parse_pcm_chunk_name(name: &str) -> Option<(String, u32, u16, i64)> {
    let body = name.strip_prefix("pcm-")?.strip_suffix(".raw")?;
    let mut parts = body.rsplitn(4, '-');
    let start_us = parts.next()?.parse().ok()?;
    let channels = parts.next()?.parse().ok()?;
    let sample_rate = parts.next()?.parse().ok()?;
    let role = parts.next().filter(|role| !role.is_empty())?;
    Some((role.to_string(), sample_rate, channels, start_us))
}

/// Every PCM chunk in the ring directory, ascending by start time.
pub fn list_pcm_chunks(dir: &Path) -> Vec<PcmChunk> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut chunks: Vec<PcmChunk> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let name = path.file_name()?.to_str()?;
            let (role, sample_rate, channels, start_us) = parse_pcm_chunk_name(name)?;
            Some(PcmChunk {
                role,
                sample_rate,
                channels,
                start_us,
                path,
            })
        })
        .collect();
    chunks.sort_by_key(|chunk| chunk.start_us);
    chunks
}

/// The chunks of one role overlapping `[start_us, end_us)`, ascending. When a
/// device switch changed the format mid-window, the newest format wins and
/// older-format chunks are dropped rather than mixed into one track.
pub fn pcm_track_chunks(
    chunks: &[PcmChunk],
    role: &str,
    start_us: i64,
    end_us: i64,
) -> Vec<PcmChunk> {
    let overlapping: Vec<&PcmChunk> = chunks
        .iter()
        .filter(|chunk| {
            chunk.role == role
                && chunk.start_us < end_us
                && chunk.start_us + PCM_CHUNK_US > start_us
        })
        .collect();
    let Some(newest) = overlapping.iter().max_by_key(|chunk| chunk.start_us) else {
        return Vec::new();
    };
    let (rate, channels) = (newest.sample_rate, newest.channels);
    let mut picked: Vec<PcmChunk> = overlapping
        .iter()
        .filter(|chunk| chunk.sample_rate == rate && chunk.channels == channels)
        .map(|chunk| (*chunk).clone())
        .collect();
    picked.sort_by_key(|chunk| chunk.start_us);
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
/// `window_start_us`. Each chunk lands at the frame offset of its own start
/// time; gaps (a stopped device, a late writer) and the tail are silence, so
/// the track always has the length of the video it accompanies. `chunks`
/// must be one role and format, as returned by `pcm_track_chunks`.
pub fn render_pcm_track(
    chunks: &[PcmChunk],
    window_start_us: i64,
    frames: u64,
    sample_rate: u32,
    channels: u16,
    out: &mut impl std::io::Write,
) -> std::io::Result<()> {
    let bytes_per_frame = channels as usize * 2;
    let rate = sample_rate.max(1) as i128;
    let mut written: u64 = 0;
    for (index, chunk) in chunks.iter().enumerate() {
        if written >= frames {
            break;
        }
        let data = std::fs::read(&chunk.path)?;
        let chunk_frames = (data.len() / bytes_per_frame) as u64;
        // Frame index of this chunk on the output timeline (negative when
        // the chunk starts before the window). A following chunk wins any
        // overlap: stale audio from a previous device session must not push
        // the new stream late.
        let at = (chunk.start_us as i128 - window_start_us as i128) * rate / 1_000_000;
        let end = at + chunk_frames as i128;
        let next_at = chunks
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
            // Defensive: chunks are sorted and trimmed above, so only an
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
/// `render_pcm_track`, so a window with no surviving chunks is silence
/// and the output is exactly the summed window lengths — real time
/// between windows (a capture-session restart inside the clip) is
/// skipped, never played, which is what keeps the audio glued to the
/// video segment it was cut for. `chunks` must be one role and format
/// (the caller picks them over the union of the windows).
pub fn render_pcm_track_windows(
    chunks: &[PcmChunk],
    windows: &[(i64, i64)],
    sample_rate: u32,
    channels: u16,
    out: &mut impl std::io::Write,
) -> std::io::Result<()> {
    let rate = sample_rate.max(1) as i128;
    for &(start_us, end_us) in windows {
        let frames = ((end_us - start_us).max(0) as i128 * rate / 1_000_000) as u64;
        let overlapping: Vec<PcmChunk> = chunks
            .iter()
            .filter(|chunk| chunk.start_us < end_us && chunk.start_us + PCM_CHUNK_US > start_us)
            .cloned()
            .collect();
        render_pcm_track(&overlapping, start_us, frames, sample_rate, channels, out)?;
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
    args.extend(["-map".into(), "0:v:0".into(), "-c:v".into(), "copy".into()]);
    for index in 0..tracks.len() {
        args.extend(["-map".into(), format!("{}:a:0", index + 1)]);
    }
    if !tracks.is_empty() {
        args.extend([
            "-c:a".into(),
            "aac".into(),
            "-b:a".into(),
            "160k".into(),
            "-ac".into(),
            "2".into(),
        ]);
    }
    args.extend(["-metadata".into(), format!("cutgut_game={label}")]);
    for (index, track) in tracks.iter().enumerate() {
        args.extend([
            format!("-metadata:s:a:{index}"),
            format!("title={}", track.title),
        ]);
    }
    // The caller writes to a `.part` temp name first; state the format
    // explicitly instead of letting ffmpeg guess from the extension.
    args.extend(["-f".into(), "matroska".into()]);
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
    /// "game" | "discord" | "system" | "microphone"
    pub role: String,
    pub label: String,
    /// Stream order inside the MKV (0-based among audio streams).
    pub stream_index: usize,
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
            encoder: "auto".into(),
            video_format: "h264".into(),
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
    fn segment_selection_excludes_the_open_segment() {
        let segments: Vec<(u64, PathBuf)> = (0..10)
            .map(|i| (i, PathBuf::from(format!("seg{:06}.mkv", i))))
            .collect();
        // 3 seconds at two half-second segments each; index 9 is the
        // still-open segment and is excluded.
        let picked = select_clip_segments(&segments, 3);
        assert_eq!(picked.len(), 6);
        assert!(picked[0].to_string_lossy().contains("000003"));
        assert!(picked[5].to_string_lossy().contains("000008"));
        assert_eq!(select_clip_segments(&segments[..1], 60).len(), 0);
        assert_eq!(select_clip_segments(&segments, 600).len(), 9);
    }

    #[test]
    fn session_final_segments_are_dropped() {
        let segments: Vec<(u64, PathBuf)> = (0..30)
            .map(|i| (i, PathBuf::from(format!("seg{:06}.mp4", i))))
            .collect();
        // Sessions started at 0, 10 and 25: segments 9 and 24 are the
        // finished sessions' final segments and are dropped; the live
        // session's last segment (29) stays.
        let kept = drop_session_final_segments(&segments, &[0, 10, 25]);
        let kept_idx: Vec<u64> = kept.iter().map(|(index, _)| *index).collect();
        assert_eq!(kept.len(), 28);
        assert!(!kept_idx.contains(&9));
        assert!(!kept_idx.contains(&24));
        assert!(kept_idx.contains(&8));
        assert!(kept_idx.contains(&29));
        // No recorded starts (or starts beyond the listing): untouched.
        assert_eq!(drop_session_final_segments(&segments, &[]).len(), 30);
        assert_eq!(drop_session_final_segments(&segments, &[99]).len(), 30);
        // A start at 30 would make 29 a final — only once a successor
        // session actually began there.
        assert_eq!(drop_session_final_segments(&segments, &[0, 30]).len(), 29);
    }

    #[test]
    fn segment_index_parses_only_ring_names() {
        assert_eq!(segment_index(Path::new("seg000042.mkv")), Some(42));
        assert_eq!(segment_index(Path::new("clip.mkv")), None);
        assert_eq!(segment_index(Path::new("segx.mkv")), None);
    }

    #[test]
    fn capture_args_are_video_only() {
        let cfg = config();
        let args = capture_args(&cfg, "h264_nvenc", 0);
        let joined = args.join(" ");
        assert!(
            joined.contains("ddagrab=output_idx=1:framerate=60"),
            "{joined}"
        );
        // CFR: duplicated frames keep the stream at the configured rate
        // even on a static desktop, so a segment's stream duration is
        // its wall-clock duration and per-segment audio windows line up.
        assert!(joined.contains("dup_frames=1"), "{joined}");
        assert!(joined.contains("h264_nvenc"), "{joined}");
        assert!(joined.contains("-f segment"), "{joined}");
        assert!(joined.contains("seg%06d.ts"), "{joined}");
        assert!(joined.contains("-b:v 20M"), "{joined}");
        // Half-second TS segments with a half-second GOP and continuous
        // timestamps (no reset): clean byte-concatenation at assembly.
        assert!(joined.contains("-segment_time 0.5"), "{joined}");
        assert!(joined.contains("-segment_format mpegts"), "{joined}");
        assert!(joined.contains("-g 30"), "{joined}");
        assert!(!joined.contains("reset_timestamps"), "{joined}");
        assert!(joined.contains("-thread_queue_size 1024"), "{joined}");
        assert!(joined.contains("-max_muxing_queue_size 2048"), "{joined}");
        // The video process must have no audio input: a stalled audio pipe
        // would backpressure ddagrab and cost the game FPS.
        assert!(!joined.contains("cutgutrec"), "{joined}");
        assert!(!joined.contains("-c:a"), "{joined}");
        assert!(!joined.contains(":a:0"), "{joined}");
    }

    #[test]
    fn drop_segments_missing_inits_keeps_only_owned_by_existing_files() {
        let dir = Path::new("ring");
        let picked: Vec<PathBuf> = [38u64, 39, 40, 41, 42]
            .iter()
            .map(|index| dir.join(format!("seg{index:06}.mp4")))
            .collect();
        let inits = vec![
            (40u64, "init-40.mp4".to_string()),
            (42u64, "init-42.mp4".to_string()),
        ];
        // init-42 never landed (its session died instantly): segments
        // 38-41 resolve to the existing init-40 and survive; segment 42
        // belongs to the missing init and is dropped.
        let kept =
            drop_segments_missing_inits(picked.clone(), &inits, |name| name == "init-40.mp4");
        let kept_idx: Vec<u64> = kept.iter().filter_map(|path| segment_index(path)).collect();
        assert_eq!(kept_idx, vec![38, 39, 40, 41]);
        // Nothing exists at all: everything drops.
        let none = drop_segments_missing_inits(picked, &inits, |_| false);
        assert!(none.is_empty());
    }

    #[test]
    fn av1_capture_uses_hls_fmp4_ring() {
        let cfg = config();
        let args = capture_args(&cfg, "av1_nvenc", 7);
        let joined = args.join(" ");
        assert!(joined.contains("-f hls"), "{joined}");
        assert!(joined.contains("-hls_segment_type fmp4"), "{joined}");
        assert!(joined.contains("seg%06d.mp4"), "{joined}");
        assert!(joined.contains("ring.m3u8"), "{joined}");
        assert!(joined.contains("-start_number 7"), "{joined}");
        assert!(joined.contains("init-7.mp4"), "{joined}");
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
    fn pcm_chunk_names_round_trip_and_tracks_render_on_wall_clock() {
        let name = pcm_chunk_name("microphone", 48000, 1, 1_234_567);
        assert_eq!(
            parse_pcm_chunk_name(&name),
            Some(("microphone".to_string(), 48000, 1, 1_234_567))
        );
        assert_eq!(parse_pcm_chunk_name("seg000001.ts"), None);
        assert_eq!(parse_pcm_chunk_name("pcm-game-x-2-3.raw"), None);

        let dir = std::env::temp_dir().join(format!(
            "cutgut-pcm-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let write_chunk =
            |role: &str, rate: u32, channels: u16, start_us: i64, value: i16, frames: usize| {
                let path = dir.join(pcm_chunk_name(role, rate, channels, start_us));
                let mut bytes = Vec::new();
                for _ in 0..frames * channels as usize {
                    bytes.extend_from_slice(&value.to_le_bytes());
                }
                std::fs::write(&path, bytes).unwrap();
                path
            };
        // Window: 1.0 .. 1.5 s at 1000 Hz mono. Chunks overlap; samples must
        // land at their wall-clock offsets and silence fills the rest.
        let a = write_chunk("game", 1000, 1, 1_000_000, 100, 200);
        let b = write_chunk("game", 1000, 1, 1_100_000, 200, 300);
        let mic = write_chunk("microphone", 1000, 1, 1_400_000, 300, 200);
        let chunks = vec![
            PcmChunk {
                role: "game".into(),
                sample_rate: 1000,
                channels: 1,
                start_us: 1_000_000,
                path: a,
            },
            PcmChunk {
                role: "game".into(),
                sample_rate: 1000,
                channels: 1,
                start_us: 1_100_000,
                path: b,
            },
            PcmChunk {
                role: "microphone".into(),
                sample_rate: 1000,
                channels: 1,
                start_us: 1_400_000,
                path: mic,
            },
        ];
        let picked = pcm_track_chunks(&chunks, "game", 1_000_000, 1_500_000);
        assert_eq!(picked.len(), 2);
        let mut out = Vec::new();
        render_pcm_track(&picked, 1_000_000, 500, 1000, 1, &mut out).unwrap();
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
                                     // Track selection never mixes formats.
        let mic_chunks = pcm_track_chunks(&chunks, "microphone", 1_000_000, 1_500_000);
        assert_eq!(mic_chunks.len(), 1);
        assert_eq!(mic_chunks[0].sample_rate, 1000);
        let _ = std::fs::remove_dir_all(&dir);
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

        // One chunk per wall-clock second, filled with its own second
        // number, at 10 frames/s mono: 4 s of windows = 40 frames.
        let dir = std::env::temp_dir().join(format!(
            "cutgut-pcm-gap-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let mut chunks = Vec::new();
        for second in 0..15_i64 {
            let path = dir.join(pcm_chunk_name("game", 10, 1, second * 1_000_000));
            let mut bytes = Vec::new();
            for _ in 0..10 {
                bytes.extend_from_slice(&(second as i16).to_le_bytes());
            }
            std::fs::write(&path, bytes).unwrap();
            chunks.push(PcmChunk {
                role: "game".into(),
                sample_rate: 10,
                channels: 1,
                start_us: second * 1_000_000,
                path,
            });
        }
        let mut out = Vec::new();
        render_pcm_track_windows(&chunks, &windows, 10, 1, &mut out).unwrap();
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
        let _ = std::fs::remove_dir_all(&dir);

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
    fn labels_are_sanitized() {
        assert_eq!(sanitize_label("Counter-Strike 2"), "Counter-Strike 2");
        assert_eq!(sanitize_label("a/b:c?"), "a b c");
        assert_eq!(sanitize_label("  "), "Desktop");
        assert_eq!(sanitize_label("explorer.exe"), "explorer.exe");
    }
}
