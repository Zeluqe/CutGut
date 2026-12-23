//! Planning layer: hard size limits, quality assessment, audio planning.
//!
//! This is a faithful port of the Python `calculate_plan`, `assess_quality`
//! and `calculate_audio_plan` functions so both editions produce identical
//! FFmpeg instructions.

use std::path::Path;

use crate::ffmpeg;
use crate::i18n;

pub const TARGET_MARGIN: f64 = 0.980;
pub const TARGET_MARGIN_AV1: f64 = 0.970;

/// Bits per pixel above which a bigger target stops buying quality and starts
/// asking hardware encoders for a bitrate they refuse to open: a 4 s 360p clip
/// under a 500 MB limit works out to ~1 Gb/s, and NVENC/AMF reject the job with
/// "invalid param". Half a bit per pixel is already visually lossless.
pub const MAX_BITS_PER_PIXEL: f64 = 0.5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VideoCodec {
    H264,
    Hevc,
    Av1,
}

impl VideoCodec {
    pub fn as_str(self) -> &'static str {
        match self {
            VideoCodec::H264 => "h264",
            VideoCodec::Hevc => "hevc",
            VideoCodec::Av1 => "av1",
        }
    }

    pub fn upper(self) -> &'static str {
        match self {
            VideoCodec::H264 => "H.264",
            VideoCodec::Hevc => "HEVC",
            VideoCodec::Av1 => "AV1",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "h264" | "avc" | "h.264" => Some(VideoCodec::H264),
            "hevc" | "h265" | "h.265" => Some(VideoCodec::Hevc),
            "av1" => Some(VideoCodec::Av1),
            _ => None,
        }
    }
}

/// Unit used by export targets. Legacy `target_mb` and `custom_mb` names are retained
/// at API and settings boundaries for compatibility.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum SizeUnit {
    #[default]
    Megabyte,
    Mebibyte,
}

impl SizeUnit {
    pub fn bytes_per_unit(self) -> f64 {
        match self {
            Self::Megabyte => 1_000_000.0,
            Self::Mebibyte => 1_048_576.0,
        }
    }

    pub fn suffix(self) -> &'static str {
        match self {
            Self::Megabyte => "MB",
            Self::Mebibyte => "MiB",
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Self::Megabyte => "mb",
            Self::Mebibyte => "mib",
        }
    }

    pub fn from_code(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "mb" | "1000" => Some(Self::Megabyte),
            "mib" | "1024" => Some(Self::Mebibyte),
            _ => None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct VideoInfo {
    pub duration: f64,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub bitrate: u64,
    pub codec: String,
    pub audio_codec: Option<String>,
    /// Degrees from the display matrix; phones write ±90 for portrait clips.
    pub rotation: i32,
    /// Pixel format reported by the probe, e.g. `yuv420p10le`.
    pub pix_fmt: String,
    /// Transfer characteristics, e.g. `bt709`, `smpte2084` (HDR10), `arib-std-b67`.
    pub color_transfer: String,
    /// Channels of the first audio stream (0 when the clip has no sound).
    pub audio_channels: u32,
    /// Every audio stream in the file, in order. Recorder clips carry one
    /// track per application (game, Discord, ...) plus the microphone.
    pub audio_streams: Vec<AudioStreamInfo>,
}

/// One audio stream of the source file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioStreamInfo {
    /// Index among the file's audio streams (`0:a:N`).
    pub ordinal: u32,
    pub codec: String,
    pub channels: u32,
    /// Stream title metadata, e.g. `ffplay` or `Microphone` on recorder clips.
    pub title: String,
}

impl VideoInfo {
    pub fn has_audio(&self) -> bool {
        match &self.audio_codec {
            Some(codec) => {
                let c = codec.trim().to_ascii_lowercase();
                !c.is_empty() && c != "none"
            }
            None => false,
        }
    }

    /// Size the picture is actually shown at.
    ///
    /// FFmpeg applies the rotation metadata before any filter runs, so cropping,
    /// scaling and preview maths all have to work on these numbers — using the
    /// coded size of a portrait phone clip cuts the wrong part of the frame.
    pub fn display_size(&self) -> (u32, u32) {
        if self.rotation % 180 != 0 {
            (self.height.max(1), self.width.max(1))
        } else {
            (self.width.max(1), self.height.max(1))
        }
    }

    pub fn is_deep_color(&self) -> bool {
        // Bare "12" would also match nv12, so look for the markers that only
        // deep-colour formats carry.
        let fmt = self.pix_fmt.to_ascii_lowercase();
        ["p10", "p12", "p16", "10le", "10be", "12le", "16le"]
            .iter()
            .any(|mark| fmt.contains(mark))
    }

    /// HDR (PQ or HLG) needs tonemapping; converting it with a plain 8-bit
    /// `yuv420p` conversion is what makes those clips look washed out.
    pub fn is_hdr(&self) -> bool {
        let transfer = self.color_transfer.as_str();
        // PQ (HDR10/HDR10+) and HLG; ffprobe has used a few spellings for HLG.
        transfer.contains("2084") || transfer.contains("std-b67") || transfer == "hlg"
    }
}

#[derive(Clone, Debug)]
pub struct CropBox {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub ratio_type: String,
}

impl CropBox {
    pub fn original(width: i32, height: i32) -> Self {
        Self {
            x: 0,
            y: 0,
            w: even(width),
            h: even(height),
            ratio_type: "original".into(),
        }
    }

    pub fn to_filter(&self) -> String {
        format!(
            "crop={}:{}:{}:{}",
            even(self.w),
            even(self.h),
            even(self.x).max(0),
            even(self.y).max(0)
        )
    }

    pub fn calculate_default(src_w: i32, src_h: i32, ratio_type: &str, alignment: &str) -> Self {
        if ratio_type == "original" || src_w <= 0 || src_h <= 0 {
            return Self::original(src_w, src_h);
        }

        let (mut w, mut h) = match ratio_type {
            "16:9" => {
                let target = 16.0 / 9.0;
                let src = src_w as f64 / src_h as f64;
                if (src - target).abs() < 0.02 {
                    (src_w, src_h)
                } else if src > target {
                    ((src_h as f64 * target) as i32, src_h)
                } else {
                    (src_w, (src_w as f64 / target) as i32)
                }
            }
            "9:16" => {
                let target = 9.0 / 16.0;
                let mut w = (src_h as f64 * target) as i32;
                let mut h = src_h;
                if w > src_w {
                    w = src_w;
                    h = (src_w as f64 / target) as i32;
                }
                (w, h)
            }
            "1:1" => {
                let side = src_w.min(src_h);
                (side, side)
            }
            _ => return Self::original(src_w, src_h),
        };

        w = even(w);
        h = even(h);

        let x = match alignment {
            "left" => 0,
            "right" => (src_w - w).max(0),
            _ => ((src_w - w) / 2).max(0),
        };
        let y = ((src_h - h) / 2).max(0);

        Self {
            x,
            y,
            w,
            h,
            ratio_type: ratio_type.to_string(),
        }
    }
}

fn even(value: i32) -> i32 {
    if value % 2 == 0 {
        value
    } else {
        value - 1
    }
}

#[derive(Clone, Debug)]
pub struct QualityAssessment {
    pub rating: String,
    pub label: String,
    pub color: String,
    pub bppf: f64,
    pub description: String,
    pub tip: String,
}

#[derive(Clone, Debug)]
pub struct Plan {
    pub duration_s: f64,
    pub source_duration_s: f64,
    pub target_bytes: i64,
    pub hard_limit_bytes: i64,
    pub video_kbps: i32,
    /// Bitrate of one output audio stream (the full rate for each separate track).
    pub audio_kbps: i32,
    /// Total audio bytes reserved across all output streams.
    pub audio_bytes: i64,
    pub overhead_bytes: i64,
    pub has_audio: bool,
    pub codec: VideoCodec,
    pub encoder_name: String,
    pub is_hardware: bool,
    pub is_fallback: bool,
    pub fallback_reason: Option<String>,
    pub filter_str: Option<String>,
    pub is_remux: bool,
    pub out_width: i32,
    pub out_height: i32,
    pub out_fps: f64,
    pub quality: QualityAssessment,
    pub crop_box: Option<CropBox>,
    /// Set when the source was HDR and the filter chain maps it to SDR.
    pub hdr_tonemapped: bool,
    /// Set when the source was HDR but the ffmpeg build cannot tonemap it.
    pub hdr_untouched: bool,
    /// Audio channels in the export (multichannel sources are downmixed).
    pub audio_channels: u32,
    /// Set when the size limit asked for more bitrate than the clip can use.
    pub bitrate_capped: bool,
    /// Audio stream ordinals (`0:a:N`) to include in the export.
    /// `None` keeps the historical behaviour (first track on re-encode,
    /// everything copied on a remux); `Some(vec![])` exports silently.
    pub include_audio: Option<Vec<u32>>,
    /// Per-track volume percents aligned with `include_audio` (100 =
    /// the recorded level). Set by the caller after planning;
    /// `None` (or all-100) keeps the plain mapping. Any track off 100
    /// forces that stream through a `volume` filter at export.
    pub include_audio_gains: Option<Vec<f32>>,
    /// How the selected tracks are laid out in the output. Supplied to
    /// `calculate_plan_with_audio` so the audio byte budget matches it.
    pub audio_mode: AudioTrackMode,
}

impl Plan {
    /// The exact encoder choice used to build this plan. Export can pass it
    /// back to FFmpeg so planning and encoding cannot make different choices
    /// when hardware support changes between the two operations.
    pub fn resolved_encoder(&self) -> ffmpeg::ResolvedEncoder {
        ffmpeg::ResolvedEncoder {
            encoder_name: self.encoder_name.clone(),
            codec: self.codec,
            is_hardware: self.is_hardware,
            is_fallback: self.is_fallback,
            fallback_reason: self.fallback_reason.clone(),
        }
    }
}

/// How several selected audio tracks land in the exported file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AudioTrackMode {
    /// Sum the selected tracks into one stereo stream. Plays everywhere
    /// (Discord, browsers), which often only play the first track of a
    /// multi-track file.
    #[default]
    Mix,
    /// Keep every selected track as its own stream in the output, if the
    /// container supports multiple audio tracks. Every track gets the full
    /// per-track bitrate; the plan reserves bytes for all of them.
    Separate,
}

pub fn get_hard_limit_bytes(target_mb: f64, unit: SizeUnit) -> i64 {
    (target_mb * unit.bytes_per_unit()) as i64
}

/// Formats a byte count using decimal MB and its binary MiB equivalent.
pub fn format_size_mb_and_mib(bytes: u64) -> String {
    let mb = bytes as f64 / 1_000_000.0;
    let mib = bytes as f64 / 1_048_576.0;
    format!("{mb:.2} MB ({mib:.2} MiB)")
}

pub fn format_size_for_unit(bytes: u64, unit: SizeUnit) -> String {
    let value = bytes as f64 / unit.bytes_per_unit();
    format!("{value:.2} {}", unit.suffix())
}

pub fn calculate_target_bytes(target_mb: f64, codec: VideoCodec, unit: SizeUnit) -> i64 {
    let margin = if codec == VideoCodec::Av1 {
        TARGET_MARGIN_AV1
    } else {
        TARGET_MARGIN
    };
    (target_mb * unit.bytes_per_unit() * margin) as i64
}

pub fn can_stream_copy(
    video_info: &VideoInfo,
    input_path: &str,
    start_s: f64,
    end_s: f64,
    target_mb: f64,
    unit: SizeUnit,
    target_codec: Option<VideoCodec>,
) -> bool {
    if input_path.is_empty() || !Path::new(input_path).exists() {
        return false;
    }

    if let Some(codec) = target_codec {
        let src = video_info.codec.to_ascii_lowercase();
        let matches = match codec {
            VideoCodec::Av1 => src.contains("av1"),
            VideoCodec::Hevc => src.contains("hevc") || src.contains("h265"),
            VideoCodec::H264 => src.contains("h264") || src.contains("avc"),
        };
        if !matches {
            return false;
        }
    }

    let hard_limit = get_hard_limit_bytes(target_mb, unit);
    let total_size = std::fs::metadata(input_path).map(|m| m.len()).unwrap_or(0) as i64;
    let dur_s = (end_s - start_s).max(0.1);

    if start_s <= 0.05 && end_s >= video_info.duration - 0.05 {
        return total_size <= hard_limit;
    }

    if video_info.duration > 0.0 && total_size > 0 {
        let est = ((dur_s / video_info.duration.max(0.1)) * total_size as f64 * 1.04) as i64;
        return est <= hard_limit;
    }
    if video_info.bitrate > 0 {
        let est = (dur_s * video_info.bitrate as f64 / 8.0 * 1.04) as i64;
        return est <= hard_limit;
    }
    false
}

#[allow(clippy::too_many_arguments)]
pub fn assess_quality(
    video_kbps: i32,
    width: i32,
    height: i32,
    fps: f64,
    is_remux: bool,
    dur_s: f64,
    codec: VideoCodec,
    lang: &str,
) -> QualityAssessment {
    let code = if lang.trim().is_empty() {
        i18n::lang_code()
    } else {
        lang
    };
    let t = |key: &str| i18n::t_for(code, key);

    if is_remux {
        return QualityAssessment {
            rating: "great".into(),
            label: t("q_remux_label").into(),
            color: "#22c55e".into(),
            bppf: 0.15,
            description: t("q_remux_desc").into(),
            tip: t("q_remux_tip").into(),
        };
    }

    let eff_w = width.max(320) as f64;
    let eff_h = height.max(240) as f64;
    let eff_fps = fps.max(1.0);
    let bppf = (video_kbps as f64 * 1000.0) / (eff_w * eff_h * eff_fps);

    let mut q = if bppf >= 0.075 {
        QualityAssessment {
            rating: "great".into(),
            label: t("q_great_label").into(),
            color: "#22c55e".into(),
            bppf,
            description: String::new(),
            tip: t("q_great_tip").into(),
        }
    } else if bppf >= 0.038 {
        QualityAssessment {
            rating: "good".into(),
            label: t("q_good_label").into(),
            color: "#84cc16".into(),
            bppf,
            description: String::new(),
            tip: t("q_good_tip").into(),
        }
    } else if bppf >= 0.018 {
        QualityAssessment {
            rating: "ok".into(),
            label: t("q_ok_label").into(),
            color: "#eab308".into(),
            bppf,
            description: String::new(),
            tip: if dur_s > 30.0 {
                i18n::fill(
                    t("q_ok_tip_long"),
                    &[&((dur_s * 0.3) as i32).max(5).to_string()],
                )
            } else {
                t("q_ok_tip_short").to_string()
            },
        }
    } else if bppf >= 0.009 {
        QualityAssessment {
            rating: "low".into(),
            label: t("q_low_label").into(),
            color: "#f97316".into(),
            bppf,
            description: String::new(),
            // The AV1 suggestion is dropped when AV1 is already selected.
            tip: i18n::fill(
                t(if codec == VideoCodec::Av1 {
                    "q_low_tip_av1"
                } else {
                    "q_low_tip"
                }),
                &[&((dur_s * 0.4) as i32).max(5).to_string()],
            ),
        }
    } else {
        QualityAssessment {
            rating: "very_low".into(),
            label: t("q_very_low_label").into(),
            color: "#ef4444".into(),
            bppf,
            description: String::new(),
            tip: i18n::fill(
                t("q_very_low_tip"),
                &[&((dur_s * 0.6) as i32).max(5).to_string()],
            ),
        }
    };

    let codec_name = codec.upper();
    q.description = i18n::fill(t("q_description"), &[&format!("{bppf:.4}"), codec_name]);
    q.bppf = (bppf * 10000.0).round() / 10000.0;
    q
}

fn validate_media_duration(video_info: &VideoInfo) -> Result<(), String> {
    if !video_info.duration.is_finite() || video_info.duration <= 0.0 {
        return Err("invalid media duration: expected a finite value greater than zero".into());
    }
    Ok(())
}

fn validate_video_frame(video_info: &VideoInfo) -> Result<(), String> {
    // Reject incomplete metadata before `display_size()` can hide zero
    // dimensions with `max(1)`.
    if video_info.width == 0 || video_info.height == 0 {
        return Err("invalid video dimensions: width and height must be greater than zero".into());
    }
    if !video_info.fps.is_finite() || video_info.fps <= 0.0 {
        return Err("invalid video frame rate: expected a finite value greater than zero".into());
    }
    Ok(())
}

fn validate_video_info(video_info: &VideoInfo) -> Result<(), String> {
    validate_media_duration(video_info)?;
    validate_video_frame(video_info)
}

fn validate_audio_info(video_info: &VideoInfo) -> Result<(), String> {
    validate_media_duration(video_info)?;
    // Audio-only gallery probes use (0, 0, 0) as an explicit sentinel: there
    // is no picture to validate. Any partial or invalid video metadata is
    // still rejected instead of being silently accepted.
    if video_info.width == 0 && video_info.height == 0 && video_info.fps == 0.0 {
        return Ok(());
    }
    validate_video_frame(video_info)
}

fn validate_time_range(video_info: &VideoInfo, start_s: f64, end_s: f64) -> Result<f64, String> {
    if !start_s.is_finite() || !end_s.is_finite() {
        return Err("invalid trim range: start and end must be finite".into());
    }
    if start_s < 0.0 || end_s < 0.0 {
        return Err("invalid trim range: start and end must be non-negative".into());
    }
    if end_s <= start_s {
        return Err("invalid trim range: end must be greater than start".into());
    }
    if start_s > video_info.duration || end_s > video_info.duration {
        return Err(format!(
            "trim range {start_s:.3}-{end_s:.3}s exceeds the source duration {:.3}s",
            video_info.duration
        ));
    }
    Ok(end_s - start_s)
}

fn validate_target(target_mb: f64, unit: SizeUnit) -> Result<(), String> {
    // Positive infinity is the public `No limit` representation. NaN and all
    // non-positive values, including negative infinity, are invalid.
    if target_mb.is_nan() || target_mb <= 0.0 {
        return Err(
            "invalid size limit: expected a positive value or +infinity for no limit".into(),
        );
    }
    if target_mb.is_finite() {
        let bytes = target_mb * unit.bytes_per_unit();
        if !bytes.is_finite() || bytes > i64::MAX as f64 {
            return Err("invalid size limit: value is out of range".into());
        }
    }
    Ok(())
}

fn validate_crop(video_info: &VideoInfo, crop_box: Option<&CropBox>) -> Result<(), String> {
    let Some(crop) = crop_box else {
        return Ok(());
    };
    // `original` is a sentinel for "do not crop", not a rectangle to validate.
    if crop.ratio_type == "original" {
        return Ok(());
    }
    let (width, height) = video_info.display_size();
    let right = i64::from(crop.x) + i64::from(crop.w);
    let bottom = i64::from(crop.y) + i64::from(crop.h);
    if crop.x < 0
        || crop.y < 0
        || crop.w <= 0
        || crop.h <= 0
        || right > i64::from(width)
        || bottom > i64::from(height)
    {
        return Err("crop rectangle is outside the source frame".into());
    }
    Ok(())
}

/// Validates explicit `0:a:N` selections when stream metadata is available.
/// Empty selections are the intentional "mute all audio" case. The legacy
/// fallback probe does not enumerate streams; with no metadata there is no
/// sound way to prove an ordinal invalid, so that compatibility path stays
/// unchanged. Strict probes and the GUI supply `audio_streams` whenever a
/// selection is offered.
pub(crate) fn validate_audio_stream_selection(
    video_info: &VideoInfo,
    include_audio: Option<&[u32]>,
) -> Result<(), String> {
    let Some(selected) = include_audio else {
        return Ok(());
    };
    if selected.is_empty() || video_info.audio_streams.is_empty() {
        return Ok(());
    }
    for ordinal in selected {
        if !video_info
            .audio_streams
            .iter()
            .any(|stream| stream.ordinal == *ordinal)
        {
            return Err(format!("audio stream index {ordinal} does not exist"));
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub fn calculate_plan(
    video_info: &VideoInfo,
    start_s: f64,
    end_s: f64,
    target_mb: f64,
    unit: SizeUnit,
    codec: VideoCodec,
    speed: &str,
    prefer_hardware: bool,
    input_path: &str,
    lang: &str,
    crop_box: Option<&CropBox>,
) -> Result<Plan, String> {
    calculate_plan_with_audio(
        video_info,
        start_s,
        end_s,
        target_mb,
        unit,
        codec,
        speed,
        prefer_hardware,
        input_path,
        lang,
        crop_box,
        None,
        AudioTrackMode::Separate,
    )
}

/// Calculates a video plan with the actual audio layout known in advance.
/// Separate tracks each receive the full per-track audio rate; a mix has one
/// output stream and therefore reserves only one audio budget.
#[allow(clippy::too_many_arguments)]
pub fn calculate_plan_with_audio(
    video_info: &VideoInfo,
    start_s: f64,
    end_s: f64,
    target_mb: f64,
    unit: SizeUnit,
    codec: VideoCodec,
    speed: &str,
    prefer_hardware: bool,
    input_path: &str,
    lang: &str,
    crop_box: Option<&CropBox>,
    include_audio: Option<&[u32]>,
    audio_mode: AudioTrackMode,
) -> Result<Plan, String> {
    let resolved = ffmpeg::resolve_encoder(codec, speed, prefer_hardware);
    calculate_plan_with_audio_and_encoder(
        video_info,
        start_s,
        end_s,
        target_mb,
        unit,
        input_path,
        lang,
        crop_box,
        include_audio,
        audio_mode,
        &resolved,
    )
}

/// Variant used when the caller has already selected an encoder (notably the
/// Discord hardware-first profile). Planning and encoding then cannot choose
/// different codecs through two independent resolver calls.
#[allow(clippy::too_many_arguments)]
pub fn calculate_plan_with_audio_and_encoder(
    video_info: &VideoInfo,
    start_s: f64,
    end_s: f64,
    target_mb: f64,
    unit: SizeUnit,
    input_path: &str,
    lang: &str,
    crop_box: Option<&CropBox>,
    include_audio: Option<&[u32]>,
    audio_mode: AudioTrackMode,
    resolved: &ffmpeg::ResolvedEncoder,
) -> Result<Plan, String> {
    validate_video_info(video_info)?;
    let dur_s = validate_time_range(video_info, start_s, end_s)?;
    validate_target(target_mb, unit)?;
    validate_crop(video_info, crop_box)?;
    validate_audio_stream_selection(video_info, include_audio)?;

    let actual_codec = resolved.codec;

    let hard_limit_bytes = get_hard_limit_bytes(target_mb, unit);
    let target_bytes = calculate_target_bytes(target_mb, actual_codec, unit);
    let (source_w, source_h) = video_info.display_size();

    let has_crop = crop_box
        .map(|c| c.ratio_type != "original" && (c.w < source_w as i32 || c.h < source_h as i32))
        .unwrap_or(false);

    let is_remux = if has_crop {
        false
    } else if !input_path.is_empty() {
        can_stream_copy(
            video_info,
            input_path,
            start_s,
            end_s,
            target_mb,
            unit,
            Some(actual_codec),
        )
    } else {
        false
    };

    let has_audio = video_info.has_audio();
    let audio_bps = if has_audio {
        if matches!(actual_codec, VideoCodec::Hevc | VideoCodec::Av1) {
            96_000.0
        } else {
            128_000.0
        }
    } else {
        0.0
    };
    let audio_kbps = (audio_bps / 1000.0) as i32;

    let overhead_bytes = 30_000 + (dur_s * 350.0) as i64;
    let output_audio_streams = if !has_audio {
        0
    } else {
        match include_audio {
            Some([]) => 0,
            Some(selected) if audio_mode == AudioTrackMode::Separate || selected.len() == 1 => {
                selected.len()
            }
            Some(_) => 1,
            None => 1,
        }
    };
    // `audio_kbps` is the rate of one output stream. Separate tracks each
    // use that rate, while a mix has only one stream; reserve the corresponding
    // bytes before calculating the video budget so the hard limit remains real.
    let audio_bytes = if output_audio_streams > 0 {
        (audio_bps * dur_s / 8.0 * output_audio_streams as f64) as i64
    } else {
        0
    };
    let net_video_bytes = target_bytes - audio_bytes - overhead_bytes;

    if net_video_bytes <= 0 || (net_video_bytes as f64 * 8.0 / dur_s) < 30_000.0 {
        let unit_label = unit.suffix();
        return Err(format!(
            "{} ({target_mb:.1} {unit_label}) - {} ({dur_s:.1} s). {}",
            i18n::t_for(lang, "plan_target_too_small_title"),
            i18n::t_for(lang, "plan_target_too_small_clip"),
            i18n::t_for(lang, "plan_target_too_small")
        ));
    }

    let wanted_kbps = (((net_video_bytes as f64 * 8.0 / dur_s) / 1000.0) as i32).max(30);
    // The output is never larger than the source, so the source area is the right
    // ceiling: a huge limit on a short clip cannot be spent on pixels that are
    // not there.
    let bpp_ceiling =
        (source_w as f64 * source_h as f64 * video_info.fps.max(1.0) * MAX_BITS_PER_PIXEL / 1000.0)
            as i32;
    let bitrate_capped = wanted_kbps > bpp_ceiling.max(30);
    let video_kbps = wanted_kbps.min(bpp_ceiling.max(30));

    let mut filters: Vec<String> = Vec::new();

    // HDR cannot just be dropped into 8-bit: PQ/HLG has to be flattened into
    // linear light and tone mapped first, or the export comes out grey and flat.
    // `zscale` (libzimg) is not in every ffmpeg build, so the chain is only
    // added when it is actually there; otherwise the export keeps its HDR
    // numbers and the plan says so instead of silently wrecking the colours.
    let hdr_tonemapped = video_info.is_hdr() && ffmpeg::supports_filter("zscale");
    let hdr_untouched = video_info.is_hdr() && !hdr_tonemapped;
    if hdr_tonemapped {
        filters.extend([
            "zscale=t=linear:npl=100".to_string(),
            "format=gbrpf32le".to_string(),
            "zscale=p=bt709".to_string(),
            "tonemap=tonemap=hable:desat=0".to_string(),
            "zscale=t=bt709:m=bt709:r=tv".to_string(),
            "format=yuv420p".to_string(),
        ]);
    }

    let (base_w, base_h) = if has_crop {
        let crop = crop_box.unwrap();
        filters.push(crop.to_filter());
        (crop.w, crop.h)
    } else {
        (source_w as i32, source_h as i32)
    };

    let mut out_w = base_w;
    let mut out_h = base_h;
    let mut out_fps = video_info.fps;

    if video_kbps < 450 {
        if base_h > 480 {
            filters.push("scale=-2:480".into());
            out_h = 480;
            out_w = if base_h > 0 {
                base_w * 480 / base_h
            } else {
                854
            };
            out_w = if out_w % 2 == 0 { out_w } else { out_w + 1 };
        }
        if video_info.fps > 30.0 {
            filters.push("fps=30".into());
            out_fps = 30.0;
        }
    } else if video_kbps < 900 {
        if base_h > 720 {
            filters.push("scale=-2:720".into());
            out_h = 720;
            out_w = if base_h > 0 {
                base_w * 720 / base_h
            } else {
                1280
            };
            out_w = if out_w % 2 == 0 { out_w } else { out_w + 1 };
        }
        if video_info.fps > 45.0 {
            filters.push("fps=30".into());
            out_fps = 30.0;
        }
    }
    let _ = base_w;

    let filter_str = if filters.is_empty() {
        None
    } else {
        Some(filters.join(","))
    };

    let quality = assess_quality(
        video_kbps,
        out_w,
        out_h,
        out_fps,
        is_remux,
        dur_s,
        actual_codec,
        lang,
    );

    Ok(Plan {
        duration_s: dur_s,
        source_duration_s: video_info.duration,
        target_bytes,
        hard_limit_bytes,
        video_kbps,
        audio_kbps,
        audio_bytes,
        overhead_bytes,
        has_audio,
        codec: actual_codec,
        encoder_name: resolved.encoder_name.clone(),
        is_hardware: resolved.is_hardware,
        is_fallback: resolved.is_fallback,
        fallback_reason: resolved.fallback_reason.clone(),
        filter_str,
        is_remux,
        out_width: out_w,
        out_height: out_h,
        out_fps,
        quality,
        crop_box: crop_box.cloned(),
        hdr_tonemapped,
        hdr_untouched,
        audio_channels: if has_audio { 2 } else { 0 },
        bitrate_capped,
        include_audio: include_audio.map(|selected| selected.to_vec()),
        include_audio_gains: None,
        audio_mode,
    })
}

#[derive(Clone, Debug)]
pub struct AudioPlan {
    pub format: String,
    pub extension: String,
    pub codec: String,
    pub audio_kbps: i32,
    pub default_kbps: i32,
    pub duration_s: f64,
    pub has_audio: bool,
    pub hard_limit_bytes: Option<i64>,
    pub audio_bytes: i64,
    pub overhead_bytes: i64,
    /// Audio stream ordinals to extract; `None` = the first track.
    pub include_audio: Option<Vec<u32>>,
    /// Per-track volume percents aligned with `include_audio` (100 =
    /// the recorded level); `None` (or all-100) leaves levels untouched.
    pub include_audio_gains: Option<Vec<f32>>,
    /// Audio-only containers hold a single stream, so `Separate` keeps
    /// the first selected track and `Mix` sums all selected tracks.
    pub audio_mode: AudioTrackMode,
}

pub fn normalize_export_format(fmt: &str) -> String {
    let f = fmt.trim().trim_start_matches('.').to_ascii_lowercase();
    match f.as_str() {
        "mp4" | "mkv" | "m4a" | "opus" | "mp3" => f,
        _ => "mp4".into(),
    }
}

pub fn is_audio_export_format(fmt: &str) -> bool {
    matches!(
        normalize_export_format(fmt).as_str(),
        "m4a" | "opus" | "mp3"
    )
}

pub fn get_export_extension(fmt: &str) -> String {
    match normalize_export_format(fmt).as_str() {
        "m4a" => ".m4a".into(),
        "opus" => ".opus".into(),
        "mp3" => ".mp3".into(),
        "mkv" => ".mkv".into(),
        _ => ".mp4".into(),
    }
}

pub fn audio_spec(fmt: &str) -> (&'static str, &'static str, i32, i32) {
    match normalize_export_format(fmt).as_str() {
        "opus" => ("libopus", ".opus", 96, 192),
        "mp3" => ("libmp3lame", ".mp3", 192, 320),
        _ => ("aac", ".m4a", 160, 256),
    }
}

pub fn calculate_audio_plan(
    video_info: &VideoInfo,
    start_s: f64,
    end_s: f64,
    target_mb: Option<f64>,
    unit: SizeUnit,
    audio_format: &str,
    bitrate_kbps: Option<i32>,
) -> Result<AudioPlan, String> {
    validate_audio_info(video_info)?;
    let dur_s = validate_time_range(video_info, start_s, end_s)?;
    if let Some(target) = target_mb {
        validate_target(target, unit)?;
    }

    let fmt = normalize_export_format(audio_format);
    let (codec, extension, default_kbps, max_kbps) = audio_spec(&fmt);

    let has_audio = video_info.has_audio();
    let overhead_bytes = 4096 + (dur_s * 64.0) as i64;
    let hard_limit_bytes = target_mb.map(|target| get_hard_limit_bytes(target, unit));

    if has_audio {
        // The plan must be able to hold the audio overhead plus the smallest
        // allowed bitrate; otherwise the hard limit cannot be kept.
        if let Some(limit) = hard_limit_bytes {
            let min_audio_bytes = (16.0 * 1000.0 * dur_s / 8.0) as i64;
            if overhead_bytes + min_audio_bytes > limit {
                return Err(format!(
                    "audio ({} bytes) does not fit the hard limit of {} bytes",
                    overhead_bytes + min_audio_bytes,
                    limit
                ));
            }
        }
    }

    let mut kbps = bitrate_kbps.unwrap_or(default_kbps);
    if let Some(limit) = hard_limit_bytes {
        let budget = ((limit - overhead_bytes) as f64 * 8.0 / dur_s / 1000.0) as i32;
        kbps = kbps.min(budget.max(16));
    }
    kbps = kbps.clamp(16, max_kbps);

    Ok(AudioPlan {
        format: fmt,
        extension: extension.into(),
        codec: codec.into(),
        audio_kbps: kbps,
        default_kbps,
        duration_s: dur_s,
        has_audio,
        hard_limit_bytes,
        audio_bytes: (kbps as f64 * 1000.0 * dur_s / 8.0) as i64,
        overhead_bytes,
        include_audio: None,
        include_audio_gains: None,
        audio_mode: AudioTrackMode::Separate,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(w: u32, h: u32, dur: f64, fps: f64, audio: bool) -> VideoInfo {
        VideoInfo {
            duration: dur,
            width: w,
            height: h,
            fps,
            bitrate: 0,
            codec: "h264".into(),
            audio_codec: if audio { Some("aac".into()) } else { None },
            rotation: 0,
            pix_fmt: "yuv420p".into(),
            color_transfer: "bt709".into(),
            audio_channels: if audio { 2 } else { 0 },
            audio_streams: Vec::new(),
        }
    }

    #[test]
    fn audio_plan_respects_hard_limit() {
        let plan = calculate_audio_plan(
            &info(1920, 1080, 60.0, 60.0, true),
            0.0,
            60.0,
            Some(20.0),
            SizeUnit::Megabyte,
            "m4a",
            None,
        )
        .expect("audio plan");
        assert!(plan.audio_bytes <= plan.hard_limit_bytes.unwrap());
        assert!(plan.audio_kbps >= 16);
    }

    #[test]
    fn audio_plan_rejects_a_limit_too_small_for_the_minimum_bitrate() {
        // 60 s at the 16 kb/s floor needs 120_000 bytes of audio alone, so a
        // 10_000-byte hard limit can never hold this plan.
        let err = calculate_audio_plan(
            &info(1920, 1080, 60.0, 60.0, true),
            0.0,
            60.0,
            Some(0.01),
            SizeUnit::Megabyte,
            "m4a",
            None,
        )
        .expect_err("plan below the minimum bitrate must be rejected");
        assert!(err.contains("does not fit"), "{err}");
    }

    #[test]
    fn video_bitrate_fits_budget() {
        let plan = calculate_plan(
            &info(1920, 1080, 60.0, 60.0, true),
            0.0,
            60.0,
            20.0,
            SizeUnit::Megabyte,
            VideoCodec::H264,
            "hq",
            false,
            "",
            "pl",
            None,
        )
        .expect("plan");
        let estimated = plan.video_kbps as i64 * 1000 / 8 * plan.duration_s as i64;
        assert!(estimated <= plan.target_bytes);
        assert!(plan.hard_limit_bytes == 20_000_000);
    }

    #[test]
    fn separate_tracks_reserve_their_full_audio_budget() {
        let info = sample_info();
        let base = calculate_plan(
            &info,
            0.0,
            20.0,
            20.0,
            SizeUnit::Megabyte,
            VideoCodec::H264,
            "hq",
            false,
            "",
            "en",
            None,
        )
        .expect("base plan");
        let separate = calculate_plan_with_audio(
            &info,
            0.0,
            20.0,
            20.0,
            SizeUnit::Megabyte,
            VideoCodec::H264,
            "hq",
            false,
            "",
            "en",
            None,
            Some(&[0, 1]),
            AudioTrackMode::Separate,
        )
        .expect("separate plan");
        let mixed = calculate_plan_with_audio(
            &info,
            0.0,
            20.0,
            20.0,
            SizeUnit::Megabyte,
            VideoCodec::H264,
            "hq",
            false,
            "",
            "en",
            None,
            Some(&[0, 1]),
            AudioTrackMode::Mix,
        )
        .expect("mixed plan");

        assert_eq!(separate.audio_bytes, base.audio_bytes * 2);
        assert_eq!(mixed.audio_bytes, base.audio_bytes);
        assert!(separate.video_kbps < base.video_kbps);
        assert_eq!(mixed.video_kbps, base.video_kbps);
        let estimated = separate.video_kbps as i64 * 1000 / 8 * separate.duration_s as i64
            + separate.audio_bytes
            + separate.overhead_bytes;
        assert!(estimated <= separate.target_bytes);
    }

    #[test]
    fn av1_uses_stricter_margin() {
        assert_eq!(
            calculate_target_bytes(20.0, VideoCodec::H264, SizeUnit::Megabyte),
            19_600_000
        );
        assert_eq!(
            calculate_target_bytes(20.0, VideoCodec::Av1, SizeUnit::Megabyte),
            19_400_000
        );
        assert!(
            calculate_target_bytes(20.0, VideoCodec::Av1, SizeUnit::Megabyte)
                < calculate_target_bytes(20.0, VideoCodec::H264, SizeUnit::Megabyte)
        );
    }

    #[test]
    fn size_format_shows_decimal_mb_and_binary_mib() {
        assert_eq!(format_size_mb_and_mib(19_600_000), "19.60 MB (18.69 MiB)");
        assert_eq!(format_size_mb_and_mib(20_000_000), "20.00 MB (19.07 MiB)");
    }

    #[test]
    fn size_unit_controls_hard_limit_and_gui_format() {
        assert_eq!(get_hard_limit_bytes(20.0, SizeUnit::Megabyte), 20_000_000);
        assert_eq!(get_hard_limit_bytes(20.0, SizeUnit::Mebibyte), 20_971_520);
        assert_eq!(
            format_size_for_unit(20_971_520, SizeUnit::Mebibyte),
            "20.00 MiB"
        );
    }

    #[test]
    fn crop_16_9_from_4_3() {
        let c = CropBox::calculate_default(1440, 1080, "16:9", "center");
        assert_eq!(c.w, 1440);
        assert_eq!(c.h, 810);
        assert!(c.to_filter().starts_with("crop="));
    }

    #[test]
    fn plan_preserves_the_exact_encoder_for_export_reuse() {
        let resolved = ffmpeg::ResolvedEncoder {
            encoder_name: "hevc_nvenc".into(),
            codec: VideoCodec::Hevc,
            is_hardware: true,
            is_fallback: true,
            fallback_reason: Some("AV1 hardware unavailable".into()),
        };
        let plan = calculate_plan_with_audio_and_encoder(
            &sample_info(),
            0.0,
            10.0,
            20.0,
            SizeUnit::Megabyte,
            "",
            "en",
            None,
            None,
            AudioTrackMode::Mix,
            &resolved,
        )
        .expect("plan with an explicit encoder");
        assert_eq!(plan.encoder_name, "hevc_nvenc");
        assert_eq!(plan.codec, VideoCodec::Hevc);
        let reused = plan.resolved_encoder();
        assert_eq!(reused.encoder_name, resolved.encoder_name);
        assert_eq!(reused.codec, resolved.codec);
        assert_eq!(reused.fallback_reason, resolved.fallback_reason);
    }

    #[test]
    fn tiny_target_is_rejected() {
        let err = calculate_plan(
            &info(1920, 1080, 60.0, 60.0, true),
            0.0,
            60.0,
            0.000001,
            SizeUnit::Megabyte,
            VideoCodec::H264,
            "hq",
            false,
            "",
            "pl",
            None,
        )
        .unwrap_err();
        assert!(err.contains("nierealny"));
    }

    fn sample_info() -> VideoInfo {
        VideoInfo {
            duration: 22.0,
            width: 1920,
            height: 1080,
            fps: 60.0,
            bitrate: 6_000_000,
            codec: "h264".into(),
            audio_codec: Some("aac".into()),
            rotation: 0,
            pix_fmt: "yuv420p".into(),
            color_transfer: "bt709".into(),
            audio_channels: 2,
            audio_streams: vec![
                AudioStreamInfo {
                    ordinal: 0,
                    codec: "aac".into(),
                    channels: 2,
                    title: "System".into(),
                },
                AudioStreamInfo {
                    ordinal: 1,
                    codec: "aac".into(),
                    channels: 2,
                    title: "Microphone".into(),
                },
            ],
        }
    }

    #[test]
    fn portrait_rotation_is_planned_on_the_displayed_frame() {
        let mut info = sample_info();
        info.width = 1920;
        info.height = 1080;
        info.rotation = -90;
        let crop = CropBox::calculate_default(1080, 1920, "9:16", "center");
        let plan = calculate_plan(
            &info,
            0.0,
            10.0,
            20.0,
            SizeUnit::Megabyte,
            VideoCodec::H264,
            "hq",
            false,
            "",
            "pl",
            Some(&crop),
        )
        .expect("plan");
        // 9:16 of a portrait picture is the picture itself, not a slice of the
        // pre-rotation landscape frame.
        assert_eq!((plan.out_width, plan.out_height), (1080, 1920));
    }

    #[test]
    fn hdr_sources_get_a_tonemap_chain() {
        let mut info = sample_info();
        info.pix_fmt = "yuv420p10le".into();
        info.color_transfer = "smpte2084".into();
        let plan = calculate_plan(
            &info,
            0.0,
            10.0,
            20.0,
            SizeUnit::Megabyte,
            VideoCodec::H264,
            "hq",
            false,
            "",
            "pl",
            None,
        )
        .expect("plan");
        let filters = plan.filter_str.clone().unwrap_or_default();
        if crate::ffmpeg::supports_filter("zscale") {
            assert!(plan.hdr_tonemapped && !plan.hdr_untouched);
            assert!(filters.contains("tonemap"), "{filters}");
            assert!(filters.contains("format=yuv420p"), "{filters}");
        } else {
            // Without libzimg the colours cannot be mapped; the plan has to say so
            // instead of pretending the export is fine.
            assert!(plan.hdr_untouched && !plan.hdr_tonemapped);
            assert!(!filters.contains("tonemap"));
        }
    }

    #[test]
    fn a_huge_limit_is_capped_at_bits_per_pixel_not_encoder_limits() {
        // Four seconds of 360p under a 500 MB limit works out to ~1 Gb/s, which
        // NVENC/AMF refuse to open ("invalid param"), so the plan has to cap it.
        let plan = calculate_plan(
            &info(640, 360, 4.0, 60.0, true),
            0.0,
            4.0,
            500.0,
            SizeUnit::Megabyte,
            VideoCodec::H264,
            "hq",
            true,
            "",
            "pl",
            None,
        )
        .expect("plan");
        let ceiling = (640.0 * 360.0 * 60.0 * MAX_BITS_PER_PIXEL / 1000.0) as i32;
        assert_eq!(plan.video_kbps, ceiling);
        assert!(plan.bitrate_capped);
        // 1080p60 with a normal limit is untouched.
        let normal = calculate_plan(
            &info(1920, 1080, 20.0, 60.0, true),
            0.0,
            20.0,
            20.0,
            SizeUnit::Megabyte,
            VideoCodec::H264,
            "hq",
            true,
            "",
            "pl",
            None,
        )
        .expect("plan");
        assert!(!normal.bitrate_capped);
    }

    #[test]
    fn audio_channels_are_stereo_in_the_plan() {
        let mut info = sample_info();
        info.audio_channels = 6;
        let plan = calculate_plan(
            &info,
            0.0,
            10.0,
            20.0,
            SizeUnit::Megabyte,
            VideoCodec::H264,
            "hq",
            false,
            "",
            "pl",
            None,
        )
        .expect("plan");
        assert_eq!(plan.audio_channels, 2);
    }

    #[test]
    fn quality_assessment_is_translated() {
        let pl = assess_quality(4000, 1920, 1080, 60.0, false, 40.0, VideoCodec::Av1, "pl");
        let en = assess_quality(4000, 1920, 1080, 60.0, false, 40.0, VideoCodec::Av1, "en");
        assert_eq!(pl.label, "OK do wysłania");
        assert_eq!(en.label, "OK for Sharing");
        assert_ne!(pl.tip, en.tip);
        assert!(pl.description.contains("bppf"));
        assert!(en.description.contains("bppf"));
    }

    #[test]
    fn plan_uses_the_requested_language() {
        let pl = calculate_plan(
            &sample_info(),
            0.0,
            20.0,
            20.0,
            SizeUnit::Megabyte,
            VideoCodec::H264,
            "hq",
            false,
            "clip.mp4",
            "pl",
            None,
        )
        .unwrap();
        let en = calculate_plan(
            &sample_info(),
            0.0,
            20.0,
            20.0,
            SizeUnit::Megabyte,
            VideoCodec::H264,
            "hq",
            false,
            "clip.mp4",
            "en",
            None,
        )
        .unwrap();
        assert_ne!(pl.quality.label, en.quality.label);
        assert!(!pl.quality.description.is_empty());
        assert!(!en.quality.description.is_empty());
    }

    #[test]
    fn planners_reject_invalid_ranges_and_video_metadata() {
        let valid = sample_info();
        for (start, end) in [
            (f64::NAN, 1.0),
            (0.0, f64::NAN),
            (f64::INFINITY, 2.0),
            (0.0, f64::INFINITY),
            (-1.0, 1.0),
            (0.0, -1.0),
            (1.0, 1.0),
            (2.0, 1.0),
            (0.0, valid.duration + 1.0),
        ] {
            assert!(
                calculate_plan(
                    &valid,
                    start,
                    end,
                    20.0,
                    SizeUnit::Megabyte,
                    VideoCodec::H264,
                    "hq",
                    false,
                    "",
                    "en",
                    None,
                )
                .is_err(),
                "video range {start}-{end} was accepted"
            );
            assert!(
                calculate_audio_plan(
                    &valid,
                    start,
                    end,
                    Some(20.0),
                    SizeUnit::Megabyte,
                    "m4a",
                    None,
                )
                .is_err(),
                "audio range {start}-{end} was accepted"
            );
        }

        for (width, height, fps) in [
            (0, 1080, 60.0),
            (1920, 0, 60.0),
            (1920, 1080, 0.0),
            (1920, 1080, f64::NAN),
            (1920, 1080, f64::INFINITY),
        ] {
            let mut invalid = valid.clone();
            invalid.width = width;
            invalid.height = height;
            invalid.fps = fps;
            assert!(calculate_plan(
                &invalid,
                0.0,
                10.0,
                20.0,
                SizeUnit::Megabyte,
                VideoCodec::H264,
                "hq",
                false,
                "",
                "en",
                None,
            )
            .is_err());
            assert!(calculate_audio_plan(
                &invalid,
                0.0,
                10.0,
                Some(20.0),
                SizeUnit::Megabyte,
                "m4a",
                None,
            )
            .is_err());
        }

        for duration in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            let mut invalid = valid.clone();
            invalid.duration = duration;
            assert!(calculate_plan(
                &invalid,
                0.0,
                10.0,
                20.0,
                SizeUnit::Megabyte,
                VideoCodec::H264,
                "hq",
                false,
                "",
                "en",
                None,
            )
            .is_err());
            assert!(calculate_audio_plan(
                &invalid,
                0.0,
                10.0,
                Some(20.0),
                SizeUnit::Megabyte,
                "m4a",
                None,
            )
            .is_err());
        }
    }

    #[test]
    fn audio_plan_allows_the_audio_only_probe_sentinel() {
        let mut info = sample_info();
        info.width = 0;
        info.height = 0;
        info.fps = 0.0;
        assert!(calculate_audio_plan(
            &info,
            0.0,
            10.0,
            Some(20.0),
            SizeUnit::Megabyte,
            "m4a",
            None,
        )
        .is_ok());
        assert!(calculate_plan(
            &info,
            0.0,
            10.0,
            20.0,
            SizeUnit::Megabyte,
            VideoCodec::H264,
            "hq",
            false,
            "",
            "en",
            None,
        )
        .is_err());
    }

    #[test]
    fn planners_reject_invalid_limits_and_preserve_no_limit() {
        let info = sample_info();
        for target in [f64::NAN, f64::NEG_INFINITY, 0.0, -1.0, f64::MAX] {
            assert!(calculate_plan(
                &info,
                0.0,
                10.0,
                target,
                SizeUnit::Megabyte,
                VideoCodec::H264,
                "hq",
                false,
                "",
                "en",
                None,
            )
            .is_err());
            assert!(calculate_audio_plan(
                &info,
                0.0,
                10.0,
                Some(target),
                SizeUnit::Megabyte,
                "m4a",
                None,
            )
            .is_err());
        }

        assert!(calculate_plan(
            &info,
            0.0,
            10.0,
            f64::INFINITY,
            SizeUnit::Megabyte,
            VideoCodec::H264,
            "hq",
            false,
            "",
            "en",
            None,
        )
        .is_ok());
        assert!(calculate_audio_plan(
            &info,
            0.0,
            10.0,
            Some(f64::INFINITY),
            SizeUnit::Megabyte,
            "m4a",
            None,
        )
        .is_ok());
        assert!(
            calculate_audio_plan(&info, 0.0, 10.0, None, SizeUnit::Megabyte, "m4a", None,).is_ok()
        );
    }

    #[test]
    fn plan_rejects_crop_outside_the_display_frame() {
        let info = sample_info();
        let outside = CropBox {
            x: 1900,
            y: 0,
            w: 100,
            h: 100,
            ratio_type: "16:9".into(),
        };
        assert!(calculate_plan(
            &info,
            0.0,
            10.0,
            20.0,
            SizeUnit::Megabyte,
            VideoCodec::H264,
            "hq",
            false,
            "",
            "en",
            Some(&outside),
        )
        .is_err());

        let negative = CropBox {
            x: -1,
            y: 0,
            w: 100,
            h: 100,
            ratio_type: "16:9".into(),
        };
        assert!(calculate_plan(
            &info,
            0.0,
            10.0,
            20.0,
            SizeUnit::Megabyte,
            VideoCodec::H264,
            "hq",
            false,
            "",
            "en",
            Some(&negative),
        )
        .is_err());

        let mut rotated = info.clone();
        rotated.rotation = -90;
        let outside_after_rotation = CropBox {
            x: 1000,
            y: 0,
            w: 100,
            h: 100,
            ratio_type: "16:9".into(),
        };
        assert!(calculate_plan(
            &rotated,
            0.0,
            10.0,
            20.0,
            SizeUnit::Megabyte,
            VideoCodec::H264,
            "hq",
            false,
            "",
            "en",
            Some(&outside_after_rotation),
        )
        .is_err());

        let original = CropBox::original(1920, 1080);
        assert!(calculate_plan(
            &info,
            0.0,
            10.0,
            20.0,
            SizeUnit::Megabyte,
            VideoCodec::H264,
            "hq",
            false,
            "",
            "en",
            Some(&original),
        )
        .is_ok());
    }

    #[test]
    fn plan_rejects_unknown_audio_stream_indices() {
        let info = sample_info();
        let error = calculate_plan_with_audio(
            &info,
            0.0,
            10.0,
            20.0,
            SizeUnit::Megabyte,
            VideoCodec::H264,
            "hq",
            false,
            "",
            "en",
            None,
            Some(&[2]),
            AudioTrackMode::Separate,
        )
        .unwrap_err();
        assert!(error.contains("index 2"), "{error}");

        let mut without_metadata = info;
        without_metadata.audio_streams.clear();
        assert!(calculate_plan_with_audio(
            &without_metadata,
            0.0,
            10.0,
            20.0,
            SizeUnit::Megabyte,
            VideoCodec::H264,
            "hq",
            false,
            "",
            "en",
            None,
            Some(&[0]),
            AudioTrackMode::Separate,
        )
        .is_ok());
        assert!(calculate_plan_with_audio(
            &without_metadata,
            0.0,
            10.0,
            20.0,
            SizeUnit::Megabyte,
            VideoCodec::H264,
            "hq",
            false,
            "",
            "en",
            None,
            Some(&[]),
            AudioTrackMode::Separate,
        )
        .is_ok());
    }
}
