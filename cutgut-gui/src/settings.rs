//! Persistent GUI settings stored as a tiny key=value file in %APPDATA%.

use std::{io::Write, path::PathBuf};

use cutgut::clipcap::RecordingContainer;
use cutgut::plan::{SizeUnit, VideoCodec};

use crate::i18n::Lang;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum OriginalCleanup {
    Off,
    #[default]
    Ask,
    Automatic,
}

/// What happens when the clips folder grows past
/// `RecorderSettings::clip_storage_limit_gb`.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ClipStorageLimitAction {
    /// Permanently delete the oldest clips that are not favorited
    /// (together with their `.cutgut.json` sidecar) until the folder is
    /// back under the limit. Never asks, so it is an explicit opt-in.
    AutoDeleteOldest,
    /// Show the red storage alert (largest/oldest quick-pick lists) and
    /// notify from the tray while the window is hidden or another app
    /// (a game) has focus. The default: existing libraries must never
    /// lose clips just because a new limit appeared.
    #[default]
    WarnOverlay,
}

impl ClipStorageLimitAction {
    pub const OPTIONS: [(Self, &'static str); 2] = [
        (Self::WarnOverlay, "clip_storage_limit_action_warn"),
        (Self::AutoDeleteOldest, "clip_storage_limit_action_auto"),
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::WarnOverlay => "clip_storage_limit_action_warn",
            Self::AutoDeleteOldest => "clip_storage_limit_action_auto",
        }
    }

    fn code(self) -> &'static str {
        match self {
            Self::WarnOverlay => "warn",
            Self::AutoDeleteOldest => "auto_delete_oldest",
        }
    }

    fn from_code(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "auto_delete_oldest" | "autodeleteoldest" | "auto-delete-oldest" | "auto" => {
                Self::AutoDeleteOldest
            }
            _ => Self::WarnOverlay,
        }
    }
}

/// Persistent profile indices retained from the earlier export presets.
/// `0` is the Discord Free preset; `5` is Custom. Other legacy indices are
/// treated as Custom so they never activate the new preset accidentally.
pub const EXPORT_PROFILE_DISCORD: usize = 0;
pub const EXPORT_PROFILE_CUSTOM: usize = 5;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ExportSettings {
    pub profile: usize,
    pub crop: usize,
    pub limit: usize,
    /// Numeric custom limit in `size_unit`; the name is kept for settings compatibility.
    pub custom_mb: f64,
    pub size_unit: SizeUnit,
    pub codec: VideoCodec,
    pub engine: usize,
    pub format: usize,
}

/// Clip recorder (replay buffer) preferences. `enabled` is the master
/// switch: when it is off there is no recorder process at all, and turning it
/// on spawns one. The recorder reads a snapshot of these values through
/// `cutgut::clipcap::RecorderConfig`.
#[derive(Clone, Debug, PartialEq)]
pub struct RecorderSettings {
    pub enabled: bool,
    pub clip_seconds: u32,
    /// 30, 60 or 120.
    pub fps: u32,
    /// -1 = auto (monitor of the foreground window), otherwise DXGI output.
    pub monitor: i32,
    /// Auto mode only: keep following the focused window's monitor as
    /// the user switches apps/displays (default off). Off: auto resolves
    /// once when the recorder starts and stays on that monitor, except
    /// game-aware locking and the native DXGI temporary ~2 s switch to a
    /// clicked window on another monitor (which returns to the game after
    /// 400 ms). On: legacy ddagrab also follows non-game focus after 3 s.
    pub monitor_follow_focus: bool,
    /// Games-only mode (default off): the capture session does not
    /// start while the bare desktop is in the foreground; it begins
    /// automatically once a game/app window is focused.
    pub only_in_games: bool,
    /// Smart Idle Pause (default on): stop the capture process after
    /// 15 s without input/foreground/app-audio activity (or when the
    /// session locks), keeping the RAM buffer; resume on activity.
    pub pause_on_idle: bool,
    /// 0 = per-app tracks + system safety track, 1 = system only,
    /// 2 = per-app tracks only.
    pub audio_mode: u8,
    /// Give every app that is actually playing sound its own track.
    pub audio_auto_detect: bool,
    /// Peak threshold (dBFS) for "actually playing sound"; clamped to
    /// -60..0. Quieter apps are treated as silent.
    pub audio_threshold_db: f32,
    /// Exe stems (no `.exe`, lowercase) always captured.
    pub audio_include_apps: Vec<String>,
    /// Exe stems never given their own track.
    pub audio_exclude_apps: Vec<String>,
    pub include_mic: bool,
    /// WASAPI endpoint id of the chosen microphone input; empty = the
    /// system default device. The recorder falls back to the default
    /// device when the chosen one is gone.
    pub microphone_id: String,
    /// Friendly name shown for `microphone_id` in the picker (the id is
    /// what the recorder actually opens).
    pub microphone_label: String,
    pub include_discord: bool,
    /// `ddagrab` by default, or `dxgi_hw` for the explicit experimental option.
    pub capture_backend: String,
    /// 0 auto, 1 nvenc, 2 amf, 3 qsv, 4 cpu.
    pub encoder: u8,
    /// 0 = H.264, 1 = AV1 (roughly half the clip size at equal quality).
    pub format: u8,
    /// Final saved-clip container; MKV remains the default for compatibility
    /// with existing recordings and multi-track audio.
    pub container: RecordingContainer,
    /// 0 = auto by fps.
    pub bitrate_mbps: u32,
    /// `keybinds::Binding` text form, e.g. "ctrl+alt+f9".
    pub hotkey: String,
    pub clips_dir: String,
    /// Save each clip into a subfolder named after the game/app it was
    /// recorded in (`<clips_dir>\<Game>\…`), like NVIDIA's replay buffer.
    pub organize_by_app: bool,
    /// Storage budget for `clips_dir` in gigabytes. Kept separate
    /// from `clip_storage_limit_enabled` so switching the limit off
    /// remembers the budget for when it is switched back on; a legacy
    /// `0` here (files predating the switch) reads as switched off.
    pub clip_storage_limit_gb: u32,
    /// Whether the storage limit is enforced at all (no alert, no
    /// automatic cleanup while off).
    pub clip_storage_limit_enabled: bool,
    /// Reaction once the clips folder passes the budget above.
    pub clip_storage_limit_action: ClipStorageLimitAction,
}

pub fn default_clips_dir() -> String {
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    home.join("Videos")
        .join("CutGut Clips")
        .to_string_lossy()
        .into_owned()
}

impl Default for RecorderSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            clip_seconds: 60,
            fps: 60,
            monitor: -1,
            monitor_follow_focus: false,
            only_in_games: false,
            pause_on_idle: true,
            audio_mode: 0,
            audio_auto_detect: true,
            audio_threshold_db: -45.0,
            audio_include_apps: Vec::new(),
            audio_exclude_apps: Vec::new(),
            include_mic: true,
            microphone_id: String::new(),
            microphone_label: String::new(),
            include_discord: true,
            capture_backend: "ddagrab".into(),
            encoder: 0,
            format: 1,
            container: RecordingContainer::Mkv,
            bitrate_mbps: 0,
            hotkey: "ctrl+alt+f9".to_string(),
            clips_dir: default_clips_dir(),
            organize_by_app: true,
            clip_storage_limit_gb: 50,
            clip_storage_limit_enabled: true,
            clip_storage_limit_action: ClipStorageLimitAction::default(),
        }
    }
}

impl RecorderSettings {
    /// The limit bites only when switched on and a budget is set
    /// (legacy files with `0` GB read as switched off).
    pub fn clip_storage_limit_active(&self) -> bool {
        self.clip_storage_limit_enabled && self.clip_storage_limit_gb > 0
    }

    pub fn encoder_name(&self) -> &'static str {
        match self.encoder {
            1 => "nvenc",
            2 => "amf",
            3 => "qsv",
            4 => "cpu",
            _ => "auto",
        }
    }

    pub fn format_name(&self) -> &'static str {
        if self.format == 0 {
            "h264"
        } else {
            "av1"
        }
    }

    pub fn audio_mode_name(&self) -> &'static str {
        match self.audio_mode {
            1 => "system",
            2 => "apps",
            _ => "both",
        }
    }

    /// Parses a `;`-joined exe-stem list from settings text: entries are
    /// trimmed, lowercased, stripped of a trailing `.exe`, deduplicated.
    fn parse_app_list(value: &str) -> Vec<String> {
        let mut apps: Vec<String> = Vec::new();
        for part in value.split(';') {
            let stem = part.trim().to_ascii_lowercase();
            let stem = stem
                .strip_suffix(".exe")
                .unwrap_or(&stem)
                .trim()
                .to_string();
            if !stem.is_empty() && !apps.contains(&stem) {
                apps.push(stem);
            }
        }
        apps
    }

    fn read(&mut self, key: &str, value: &str) {
        let value = value.trim();
        match key {
            "recorder_enabled" => self.enabled = parse_bool(value, false),
            "recorder_seconds" => {
                if let Ok(seconds) = value.parse::<u32>() {
                    self.clip_seconds = seconds.clamp(10, 300);
                }
            }
            "recorder_fps" => {
                self.fps = match value.parse::<u32>() {
                    Ok(30) => 30,
                    Ok(120) => 120,
                    Ok(_) => 60,
                    Err(_) => self.fps,
                };
            }
            "recorder_monitor" => {
                if let Ok(monitor) = value.parse::<i32>() {
                    self.monitor = if monitor < 0 { -1 } else { monitor.min(15) };
                }
            }
            "recorder_monitor_follow" => {
                self.monitor_follow_focus = parse_bool(value, false);
            }
            "recorder_only_in_games" => {
                self.only_in_games = parse_bool(value, false);
            }
            "recorder_pause_on_idle" => {
                self.pause_on_idle = parse_bool(value, true);
            }
            "recorder_audio_mode" => {
                self.audio_mode = match value {
                    "1" => 1,
                    "2" => 2,
                    _ => 0,
                }
            }
            "recorder_audio_auto" => self.audio_auto_detect = parse_bool(value, true),
            "recorder_audio_threshold" => {
                if let Ok(db) = value.parse::<f32>() {
                    self.audio_threshold_db = db.clamp(-60.0, 0.0);
                }
            }
            "recorder_audio_include" => self.audio_include_apps = Self::parse_app_list(value),
            "recorder_audio_exclude" => self.audio_exclude_apps = Self::parse_app_list(value),
            "recorder_mic" => self.include_mic = parse_bool(value, true),
            "recorder_mic_id" => self.microphone_id = value.trim().to_string(),
            "recorder_mic_label" => self.microphone_label = value.trim().to_string(),
            "recorder_discord" => self.include_discord = parse_bool(value, true),
            "recorder_capture_backend" => {
                self.capture_backend = if value.eq_ignore_ascii_case("dxgi_hw") {
                    "dxgi_hw".into()
                } else {
                    "ddagrab".into()
                };
            }
            "recorder_encoder" => {
                if let Ok(encoder) = value.parse::<u8>() {
                    self.encoder = encoder.min(4);
                }
            }
            "recorder_format" => self.format = if value == "0" { 0 } else { 1 },
            "recorder_container" => {
                self.container = RecordingContainer::from_code(value);
            }
            "recorder_bitrate" => {
                if let Ok(bitrate) = value.parse::<u32>() {
                    // 0 = auto; anything else lives on the 2-50 Mb/s slider.
                    self.bitrate_mbps = if bitrate == 0 {
                        0
                    } else {
                        bitrate.clamp(2, 50)
                    };
                }
            }
            "recorder_hotkey" => {
                if crate::keybinds::Binding::decode(value).is_some() {
                    self.hotkey = value.trim().to_ascii_lowercase();
                }
            }
            "recorder_clips_dir" => {
                if !value.is_empty() {
                    self.clips_dir = value.to_string();
                }
            }
            "recorder_organize_by_app" => {
                self.organize_by_app = parse_bool(value, true);
            }
            "recorder_clip_storage_limit_gb" => {
                if let Ok(gb) = value.parse::<u32>() {
                    // Absurd values are clamped instead of breaking the
                    // byte conversion downstream (which saturates anyway).
                    self.clip_storage_limit_gb = gb.min(1_000_000);
                    // Legacy files used `0` GB as "no limit" and have
                    // no switch key: read that as switched off. Files
                    // written by current builds carry the explicit key
                    // below, which is parsed after this one.
                    if gb == 0 {
                        self.clip_storage_limit_enabled = false;
                    }
                }
            }
            "recorder_clip_storage_limit_action" => {
                self.clip_storage_limit_action = ClipStorageLimitAction::from_code(value);
            }
            "recorder_clip_storage_limit_enabled" => {
                self.clip_storage_limit_enabled = parse_bool(value, true);
            }
            _ => {}
        }
    }

    fn encode(&self) -> String {
        format!(
            "recorder_enabled={}\nrecorder_seconds={}\nrecorder_fps={}\nrecorder_monitor={}\nrecorder_monitor_follow={}\nrecorder_audio_mode={}\nrecorder_audio_auto={}\nrecorder_audio_threshold={:.1}\nrecorder_audio_include={}\nrecorder_audio_exclude={}\nrecorder_mic={}\nrecorder_mic_id={}\nrecorder_mic_label={}\nrecorder_discord={}\nrecorder_capture_backend={}\nrecorder_encoder={}\nrecorder_format={}\nrecorder_container={}\nrecorder_bitrate={}\nrecorder_hotkey={}\nrecorder_clips_dir={}\nrecorder_organize_by_app={}\nrecorder_only_in_games={}\nrecorder_pause_on_idle={}\nrecorder_clip_storage_limit_gb={}\nrecorder_clip_storage_limit_action={}\nrecorder_clip_storage_limit_enabled={}\n",
            self.enabled,
            self.clip_seconds,
            self.fps,
            self.monitor,
            self.monitor_follow_focus,
            self.audio_mode,
            self.audio_auto_detect,
            self.audio_threshold_db,
            self.audio_include_apps.join(";"),
            self.audio_exclude_apps.join(";"),
            self.include_mic,
            self.microphone_id,
            self.microphone_label,
            self.include_discord,
            self.capture_backend,
            self.encoder,
            self.format,
            self.container.code(),
            self.bitrate_mbps,
            self.hotkey,
            self.clips_dir,
            self.organize_by_app,
            self.only_in_games,
            self.pause_on_idle,
            self.clip_storage_limit_gb,
            self.clip_storage_limit_action.code(),
            self.clip_storage_limit_enabled,
        )
    }
}

impl Default for ExportSettings {
    fn default() -> Self {
        Self {
            profile: EXPORT_PROFILE_CUSTOM,
            crop: 0,
            limit: 1,
            custom_mb: 30.0,
            size_unit: SizeUnit::Megabyte,
            codec: VideoCodec::H264,
            engine: 0,
            format: 0,
        }
    }
}

impl ExportSettings {
    pub fn is_discord_profile(&self) -> bool {
        self.profile == EXPORT_PROFILE_DISCORD
    }

    /// Selects a profile without changing the saved export parameters.
    /// Discord's overrides are applied by [`Self::effective()`] at export
    /// time, so choosing it cannot flip the global MB/MiB preference.
    pub fn select_profile(&mut self, profile: usize) {
        self.profile = if profile == EXPORT_PROFILE_DISCORD {
            EXPORT_PROFILE_DISCORD
        } else {
            EXPORT_PROFILE_CUSTOM
        };
    }

    /// Leaves the preset and marks subsequent manual edits as Custom.
    pub fn mark_custom(&mut self) {
        self.profile = EXPORT_PROFILE_CUSTOM;
    }

    /// Applies a manual edit to the saved preferences without copying the
    /// other Discord overrides. `before`/`after` are effective widget values;
    /// `target` is the final visible limit in `after.size_unit`.
    pub fn apply_manual_edit(&mut self, before: &Self, after: &Self, target: f64) {
        let mut after = *after;
        if after.crop != before.crop {
            self.crop = after.crop;
        }
        if after.codec != before.codec {
            self.codec = after.codec;
        }
        if after.engine != before.engine {
            self.engine = after.engine;
        }
        if after.format != before.format {
            self.format = after.format;
        }

        if after.limit != before.limit || after.custom_mb != before.custom_mb {
            if after.custom_mb != before.custom_mb && after.limit != 4 && after.limit != 5 {
                after.limit = 4;
            }
            // A typed custom value is the source of truth even if a caller
            // has not normalized the index to the custom slot yet.
            let target = if after.custom_mb != before.custom_mb && after.limit != 5 {
                after.custom_mb
            } else {
                target
            };
            let global_unit = self.size_unit;
            if global_unit == after.size_unit {
                self.limit = after.limit;
                self.custom_mb = after.custom_mb;
            } else if target.is_finite() {
                // Discord displays decimal MB even when the saved preference
                // is MiB. Convert only an explicitly edited limit, preserving
                // both the byte target and the user's global unit.
                self.custom_mb = (target * after.size_unit.bytes_per_unit()
                    / global_unit.bytes_per_unit())
                .clamp(1.0, 2000.0);
                self.limit = 4;
            } else if target.is_infinite() {
                self.limit = 5;
            }
        }
        self.mark_custom();
    }

    /// Returns the effective export parameters without modifying the saved
    /// preferences. In particular, Discord always uses decimal MB even when
    /// the user's global unit is MiB.
    pub fn effective(&self) -> Self {
        let mut effective = *self;
        if self.is_discord_profile() {
            effective.limit = 1; // 20 in LIMIT_VALUES
            effective.custom_mb = 20.0;
            effective.size_unit = SizeUnit::Megabyte;
            effective.format = 0; // MP4
            effective.crop = 0; // original frame
            effective.engine = 0; // hardware-first, high quality
        }
        effective
    }

    fn read(&mut self, key: &str, value: &str) {
        let index = |limit: usize| value.parse::<usize>().ok().filter(|&index| index < limit);
        match key {
            "export_profile" => self.profile = index(6).unwrap_or(self.profile),
            "export_crop" => self.crop = index(4).unwrap_or(self.crop),
            "export_limit" => self.limit = index(6).unwrap_or(self.limit),
            "export_engine" => self.engine = index(4).unwrap_or(self.engine),
            "export_format" => self.format = index(5).unwrap_or(self.format),
            "export_size_unit" => {
                if let Some(unit) = SizeUnit::from_code(value) {
                    self.size_unit = unit;
                }
            }
            "export_codec" => self.codec = VideoCodec::parse(value).unwrap_or(self.codec),
            "export_custom_mb" => {
                if let Ok(mb) = value.parse::<f64>() {
                    if (1.0..=2000.0).contains(&mb) {
                        self.custom_mb = mb;
                    }
                }
            }
            _ => {}
        }
    }

    fn encode(self) -> String {
        format!(
            "export_profile={}\nexport_crop={}\nexport_limit={}\nexport_custom_mb={}\nexport_size_unit={}\nexport_codec={}\nexport_engine={}\nexport_format={}\n",
            self.profile,
            self.crop,
            self.limit,
            self.custom_mb,
            self.size_unit.code(),
            self.codec.as_str(),
            self.engine,
            self.format,
        )
    }
}

impl OriginalCleanup {
    pub const OPTIONS: [(Self, &'static str); 3] = [
        (Self::Ask, "cleanup_ask"),
        (Self::Automatic, "cleanup_automatic"),
        (Self::Off, "cleanup_off"),
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Ask => "cleanup_ask",
            Self::Automatic => "cleanup_automatic",
            Self::Off => "cleanup_off",
        }
    }

    fn code(self) -> &'static str {
        match self {
            Self::Ask => "ask",
            Self::Automatic => "automatic",
            Self::Off => "off",
        }
    }
}

/// Which release stream the update check follows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateChannel {
    Stable,
    Beta,
}

impl UpdateChannel {
    pub const ALL: [Self; 2] = [Self::Stable, Self::Beta];

    pub fn code(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Beta => "beta",
        }
    }

    pub fn from_code(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "beta" | "nightly" => Self::Beta,
            _ => Self::Stable,
        }
    }

    /// Beta also offers pre-releases; stable only finished builds.
    pub fn includes_prereleases(self) -> bool {
        matches!(self, Self::Beta)
    }
}

/// Allowed thumbnail cache limits, in binary MiB.
pub const THUMB_CACHE_LIMITS_MIB: [u64; 6] = [128, 256, 512, 1024, 2048, 4096];
/// Allowed gallery GPU texture budgets, in binary MiB.
pub const GPU_TEXTURE_BUDGET_LIMITS_MIB: [u64; 4] = [64, 128, 256, 512];

/// How many gallery background workers are active for each kind of job.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum GalleryWorkerProfile {
    Low,
    #[default]
    Normal,
    High,
}

impl GalleryWorkerProfile {
    pub fn code(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Normal => "normal",
            Self::High => "high",
        }
    }

    pub fn from_code(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "low" => Self::Low,
            "high" => Self::High,
            _ => Self::Normal,
        }
    }

    pub fn label_key(self) -> &'static str {
        match self {
            Self::Low => "system_workers_low",
            Self::Normal => "system_workers_normal",
            Self::High => "system_workers_high",
        }
    }

    /// Thumbnail generation workers.
    pub fn thumbnail_workers(self) -> usize {
        match self {
            Self::Low => 1,
            Self::Normal => 3,
            Self::High => 6,
        }
    }

    /// Duration and media-info probe workers.
    pub fn media_info_workers(self) -> usize {
        match self {
            Self::Low => 1,
            Self::Normal => 2,
            Self::High => 4,
        }
    }
}

/// Settings owned by the System tab. Keeping them together makes the reset
/// action restore exactly this tab without touching recorder or export prefs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SystemSettings {
    pub thumbnail_cache_mib: u64,
    pub gpu_texture_budget_mib: u64,
    pub gallery_workers: GalleryWorkerProfile,
}

impl Default for SystemSettings {
    fn default() -> Self {
        Self {
            thumbnail_cache_mib: 512,
            gpu_texture_budget_mib: 128,
            gallery_workers: GalleryWorkerProfile::Normal,
        }
    }
}

impl SystemSettings {
    pub fn thumbnail_cache_bytes(self) -> u64 {
        self.thumbnail_cache_mib.saturating_mul(1024 * 1024)
    }

    pub fn gpu_texture_budget_bytes(self) -> usize {
        (self.gpu_texture_budget_mib as usize).saturating_mul(1024 * 1024)
    }
}

#[derive(Clone, Debug)]
pub struct Settings {
    pub version: u32,
    pub lang: Lang,
    pub dark_theme: bool,
    pub accent: crate::theme::Accent,
    pub background_theme: String,
    /// How strongly the background image shows through, in percent.
    pub background_opacity: u8,
    /// Blur applied to the background image, in pixels (0 = sharp).
    pub background_blur: u8,
    pub output_dir: String,
    /// Exports and frame captures land next to the clip being edited
    /// instead of in `output_dir`.
    pub output_same_as_source: bool,
    pub pause_overlay: bool,
    /// Pause editor and gallery playback when the window is minimized.
    pub pause_on_minimize: bool,
    /// Launch hidden in the tray at Windows login. The HKCU `Run`
    /// entry is kept pointed at the running exe by `sync_autostart`.
    pub launch_on_startup: bool,
    pub gallery_on_startup: bool,
    /// Every recording folder the gallery scans, with the primary folder first.
    pub gallery_dirs: Vec<String>,
    pub gallery_show_output: bool,
    pub original_cleanup: OriginalCleanup,
    /// Gallery grouping mode and thumbnail density (indexes into the enums).
    pub gallery_group: u8,
    pub gallery_card: u8,
    pub gallery_sort: u8,
    pub gallery_desc: bool,
    /// Storage, texture and gallery-worker preferences from the System tab.
    pub system: SystemSettings,
    pub export: ExportSettings,
    pub recorder: RecorderSettings,
    /// Preview volume in percent (0–100), shared by the editor and the gallery.
    pub volume: f32,
    /// Check GitHub for a newer release once at startup.
    pub update_check: bool,
    /// Stable or beta release stream for the update check.
    pub update_channel: UpdateChannel,
    /// Version the user silenced with "Don't show again"; empty means none.
    pub skip_update_version: String,
    /// Remapped shortcuts. Empty means every action is on its default keys.
    pub keybinds: crate::keybinds::Keybinds,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            version: 2,
            lang: Lang::En,
            dark_theme: true,
            accent: crate::theme::Accent::default(),
            background_theme: String::new(),
            background_opacity: 100,
            background_blur: 0,
            output_dir: cutgut::media::get_default_output_dir()
                .to_string_lossy()
                .to_string(),
            output_same_as_source: false,
            pause_overlay: true,
            pause_on_minimize: true,
            launch_on_startup: false,
            gallery_on_startup: true,
            gallery_dirs: vec![cutgut::media::default_gallery_dir()
                .to_string_lossy()
                .into_owned()],
            gallery_show_output: true,
            original_cleanup: OriginalCleanup::default(),
            gallery_group: 0,
            gallery_card: 1,
            gallery_sort: 0,
            gallery_desc: true,
            system: SystemSettings::default(),
            export: ExportSettings::default(),
            recorder: RecorderSettings::default(),
            volume: 100.0,
            update_check: true,
            update_channel: UpdateChannel::Stable,
            skip_update_version: String::new(),
            keybinds: crate::keybinds::Keybinds::default(),
        }
    }
}

pub fn config_dir() -> PathBuf {
    // Windows keeps the ini in the roaming profile; everywhere else the
    // freedesktop XDG config dir.
    #[cfg(windows)]
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("USERPROFILE")
                .map(|h| PathBuf::from(h).join("AppData").join("Roaming"))
        })
        .unwrap_or_else(|| PathBuf::from("."));
    #[cfg(not(windows))]
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|value| !value.is_empty())
                .map(|home| PathBuf::from(home).join(".config"))
        })
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("CutGut")
}

impl Settings {
    pub fn load() -> Self {
        let Ok(text) = std::fs::read_to_string(config_dir().join("settings.ini")) else {
            return Settings::default();
        };
        Settings::parse(&text)
    }

    /// Reads the ini format; kept separate from the file so tests can round-trip
    /// the whole file through it.
    fn parse(text: &str) -> Self {
        let mut settings = Settings::default();
        let mut saw_version = false;
        let mut saved_folders = None;
        let mut legacy_primary = None;
        let mut legacy_folders = Vec::new();
        for line in text.trim_start_matches('\u{feff}').lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            match key.trim() {
                "version" => {
                    saw_version = true;
                    settings.version = value.trim().parse().unwrap_or(2);
                }
                "lang" => settings.lang = Lang::from_code(value),
                "dark_theme" => settings.dark_theme = parse_bool(value, true),
                "accent" => settings.accent = crate::theme::Accent::from_code(value.trim()),
                "background_theme" => {
                    settings.background_theme = crate::theme::background_preset(value.trim())
                        .map_or_else(String::new, |preset| preset.id.to_owned());
                }
                "background_opacity" => {
                    settings.background_opacity =
                        value.trim().parse::<u8>().unwrap_or(100).min(100);
                }
                "background_blur" => {
                    settings.background_blur = value.trim().parse::<u8>().unwrap_or(0).min(32);
                }
                "output_dir" => {
                    if !value.trim().is_empty() {
                        settings.output_dir = value.trim().to_string();
                    }
                }
                "output_same_as_source" => {
                    settings.output_same_as_source = parse_bool(value, false);
                }
                "pause_overlay" => settings.pause_overlay = parse_bool(value, true),
                "pause_on_minimize" => settings.pause_on_minimize = parse_bool(value, true),
                "launch_on_startup" => settings.launch_on_startup = parse_bool(value, false),
                "gallery_on_startup" => settings.gallery_on_startup = parse_bool(value, false),
                "gallery_show_output" => settings.gallery_show_output = parse_bool(value, true),
                "gallery_folders" => {
                    saved_folders = serde_json::from_str::<Vec<String>>(value).ok()
                }
                "gallery_dir" => {
                    if !value.trim().is_empty() {
                        legacy_primary = Some(value.trim().to_owned());
                    }
                }
                "gallery_dirs" => {
                    legacy_folders = value
                        .split(';')
                        .map(str::trim)
                        .filter(|dir| !dir.is_empty())
                        .map(str::to_owned)
                        .collect();
                }
                "volume" => {
                    settings.volume = value
                        .trim()
                        .parse::<f32>()
                        .map(|volume| volume.clamp(0.0, 100.0))
                        .unwrap_or(100.0);
                }
                "gallery_group" => {
                    settings.gallery_group = value.trim().parse().unwrap_or(0);
                }
                "gallery_card" => {
                    settings.gallery_card = value.trim().parse().unwrap_or(1);
                }
                "gallery_sort" => {
                    settings.gallery_sort = value.trim().parse().unwrap_or(0);
                }
                "gallery_desc" => settings.gallery_desc = parse_bool(value, true),
                "system_thumbnail_cache_mib" => {
                    settings.system.thumbnail_cache_mib = value
                        .trim()
                        .parse::<u64>()
                        .ok()
                        .filter(|limit| THUMB_CACHE_LIMITS_MIB.contains(limit))
                        .unwrap_or(512);
                }
                "system_gpu_texture_budget_mib" => {
                    settings.system.gpu_texture_budget_mib = value
                        .trim()
                        .parse::<u64>()
                        .ok()
                        .filter(|budget| GPU_TEXTURE_BUDGET_LIMITS_MIB.contains(budget))
                        .unwrap_or(128);
                }
                "system_gallery_workers" => {
                    settings.system.gallery_workers = GalleryWorkerProfile::from_code(value);
                }
                "update_check" => settings.update_check = parse_bool(value, true),
                "update_channel" => {
                    settings.update_channel = UpdateChannel::from_code(value);
                }
                "skip_update" => settings.skip_update_version = value.trim().to_owned(),
                "keybinds" => settings.keybinds = crate::keybinds::Keybinds::decode(value.trim()),
                key if key.starts_with("recorder_") => settings.recorder.read(key, value),
                "original_cleanup" => {
                    settings.original_cleanup = match value.trim() {
                        "automatic" => OriginalCleanup::Automatic,
                        "off" => OriginalCleanup::Off,
                        _ => OriginalCleanup::Ask,
                    };
                }
                key => settings.export.read(key, value.trim()),
            }
        }
        let folders = saved_folders.or_else(|| {
            if legacy_primary.is_none() && legacy_folders.is_empty() {
                return None;
            }
            Some(legacy_primary.into_iter().chain(legacy_folders).collect())
        });
        if let Some(folders) = folders {
            settings.gallery_dirs.clear();
            for folder in folders {
                settings.add_gallery_folder(folder);
            }
        }
        if !saw_version {
            // Older builds defaulted this to false; enable the automatic gallery
            // once when migrating to the versioned settings file.
            settings.version = 2;
            settings.gallery_on_startup = true;
        }
        settings
    }

    pub fn add_gallery_folder(&mut self, folder: String) -> bool {
        if folder.trim().is_empty() || self.has_gallery_folder(&folder) {
            return false;
        }
        self.gallery_dirs.push(folder);
        true
    }

    pub fn has_gallery_folder(&self, folder: &str) -> bool {
        self.gallery_dirs
            .iter()
            .any(|known| std::path::Path::new(known) == std::path::Path::new(folder))
    }

    pub fn save(&self) {
        let dir = config_dir();
        let text = self.encode();
        if std::fs::create_dir_all(&dir).is_ok() {
            if let Ok(mut pending) = tempfile::NamedTempFile::new_in(&dir) {
                if pending.write_all(text.as_bytes()).is_ok() {
                    let _ = pending.persist(dir.join("settings.ini"));
                }
            }
        }
    }

    /// The settings file contents, so tests can check every key without disk.
    fn encode(&self) -> String {
        let mut text = format!(
            "version={}\nlang={}\ndark_theme={}\noutput_dir={}\noutput_same_as_source={}\npause_overlay={}\npause_on_minimize={}\ngallery_on_startup={}\ngallery_folders={}\ngallery_show_output={}\nvolume={:.0}\noriginal_cleanup={}\n",
            self.version,
            self.lang.code(),
            self.dark_theme,
            self.output_dir,
            self.output_same_as_source,
            self.pause_overlay,
            self.pause_on_minimize,
            self.gallery_on_startup,
            serde_json::json!(self.gallery_dirs),
            self.gallery_show_output,
            self.volume.clamp(0.0, 100.0),
            self.original_cleanup.code(),
        );
        text.push_str(&format!(
            "gallery_group={}\ngallery_card={}\ngallery_sort={}\ngallery_desc={}\nupdate_check={}\nupdate_channel={}\nskip_update={}\nlaunch_on_startup={}\n",
            self.gallery_group,
            self.gallery_card,
            self.gallery_sort,
            self.gallery_desc,
            self.update_check,
            self.update_channel.code(),
            self.skip_update_version,
            self.launch_on_startup
        ));
        text.push_str(&format!(
            "system_thumbnail_cache_mib={}\nsystem_gpu_texture_budget_mib={}\nsystem_gallery_workers={}\n",
            self.system.thumbnail_cache_mib,
            self.system.gpu_texture_budget_mib,
            self.system.gallery_workers.code(),
        ));
        text.push_str(&format!(
            "background_theme={}\nbackground_opacity={}\nbackground_blur={}\nkeybinds={}\n",
            self.background_theme,
            self.background_opacity.min(100),
            self.background_blur.min(32),
            self.keybinds.encode()
        ));
        match self.accent {
            crate::theme::Accent::Custom(hue) => {
                text.push_str(&format!("accent=accent_custom:{hue}\n"));
            }
            accent => text.push_str(&format!("accent={}\n", accent.code())),
        }
        text.push_str(&self.export.encode());
        text.push_str(&self.recorder.encode());
        text
    }
}

fn parse_bool(value: &str, default: bool) -> bool {
    match value.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => true,
        "0" | "false" | "no" | "off" => false,
        _ => default,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keybinds::{Action, Binding};

    #[test]
    fn unknown_background_theme_falls_back_to_default() {
        // A settings.ini written by an older build may name a theme
        // that no longer ships: parsing must land on the Default
        // (empty id) silently — no panic, no leftover id.
        let settings = Settings::parse("background_theme=crimson-dither\n");
        assert!(settings.background_theme.is_empty());
        let settings = Settings::parse("background_theme=does-not-exist\n");
        assert!(settings.background_theme.is_empty());
        // Shipped themes (and the empty Default) survive untouched.
        let settings = Settings::parse("background_theme=halo-veil\n");
        assert_eq!(settings.background_theme, "halo-veil");
        let settings = Settings::parse("background_theme=custom-media\n");
        assert_eq!(settings.background_theme, "custom-media");
        let settings = Settings::parse("background_theme=\n");
        assert!(settings.background_theme.is_empty());
    }

    #[test]
    fn legacy_gallery_folders_keep_the_primary_folder_first() {
        let settings = Settings::parse("gallery_dirs=C:/b;C:/a; ;;C:/c\ngallery_dir=C:/a\n");
        assert_eq!(settings.gallery_dirs, ["C:/a", "C:/b", "C:/c"]);
        let settings = Settings::parse("gallery_dir=C:/a\n");
        assert_eq!(settings.gallery_dirs, ["C:/a"]);
        assert!(settings.gallery_show_output);
    }

    #[test]
    fn gallery_folder_settings_round_trip_with_semicolons_and_no_sources() {
        let mut settings = Settings {
            gallery_dirs: vec!["C:/B".to_owned(), "D:/Clips;2026".to_owned()],
            gallery_show_output: false,
            ..Settings::default()
        };
        let restored = Settings::parse(&settings.encode());
        assert_eq!(restored.gallery_dirs, settings.gallery_dirs);
        assert!(!restored.gallery_show_output);
        settings.gallery_dirs.clear();
        let restored = Settings::parse(&format!("{}gallery_dir=C:/legacy\n", settings.encode()));
        assert!(restored.gallery_dirs.is_empty());
        assert!(!restored.gallery_show_output);
    }

    #[test]
    fn keybinds_round_trip_through_the_settings_file() {
        let mut settings = Settings::default();
        settings
            .keybinds
            .set(Action::TrimIn, Binding::decode("o").unwrap());
        let encoded = settings.encode();
        let restored = Settings::parse(&encoded);
        assert_eq!(restored.keybinds, settings.keybinds);
        assert_eq!(
            restored.keybinds.conflicts(Action::TrimIn),
            vec![Action::TrimOut]
        );
    }

    #[test]
    fn background_opacity_and_blur_round_trip() {
        let settings = Settings {
            background_opacity: 40,
            background_blur: 12,
            ..Settings::default()
        };
        let text = settings.encode();
        assert!(text.contains("background_opacity=40"), "{text}");
        assert!(text.contains("background_blur=12"), "{text}");
        let restored = Settings::parse(&text);
        assert_eq!(restored.background_opacity, 40);
        assert_eq!(restored.background_blur, 12);
        // Out-of-range values are clamped on the way in.
        let restored = Settings::parse(
            "background_opacity=250
background_blur=99
",
        );
        assert_eq!(restored.background_opacity, 100);
        assert_eq!(restored.background_blur, 32);
    }

    #[test]
    fn gallery_layout_and_sort_round_trip() {
        let settings = Settings {
            lang: Lang::En,
            gallery_group: 2,
            gallery_card: 0,
            gallery_sort: 3,
            gallery_desc: false,
            ..Settings::default()
        };
        let title = settings.encode();
        for key in [
            "gallery_group=2",
            "gallery_card=0",
            "gallery_sort=3",
            "gallery_desc=false",
        ] {
            assert!(title.contains(key), "missing {key}");
        }
        let restored = Settings::parse(&title);
        assert_eq!(restored.gallery_group, 2);
        assert_eq!(restored.gallery_card, 0);
        assert_eq!(restored.gallery_sort, 3);
        assert!(!restored.gallery_desc);
        assert_eq!(restored.lang, Lang::En);
    }

    #[test]
    fn pause_on_minimize_round_trips_and_defaults_on() {
        // Files without the key (older builds) keep the default: on.
        assert!(Settings::parse("version=2\n").pause_on_minimize);
        let settings = Settings {
            pause_on_minimize: false,
            ..Default::default()
        };
        let encoded = settings.encode();
        assert!(encoded.contains("pause_on_minimize=false"));
        assert!(!Settings::parse(&encoded).pause_on_minimize);
    }

    #[test]
    fn launch_on_startup_round_trips_and_defaults_off() {
        // Files without the key (older builds) keep the default: off.
        assert!(!Settings::parse("version=2\n").launch_on_startup);
        let settings = Settings {
            launch_on_startup: true,
            ..Default::default()
        };
        let encoded = settings.encode();
        assert!(encoded.contains("launch_on_startup=true"));
        assert!(Settings::parse(&encoded).launch_on_startup);
    }

    #[test]
    fn accent_presets_round_trip_and_old_settings_keep_blue() {
        use crate::theme::Accent;
        assert_eq!(Settings::parse("version=2\n").accent, Accent::Blue);
        assert_eq!(
            Settings::parse("version=2\naccent=#fff\n").accent,
            Accent::Blue
        );
        assert_eq!(
            Settings::parse("accent=accent_custom:360\n").accent,
            Accent::Blue
        );
        for accent in Accent::ALL.into_iter().chain([Accent::Custom(279)]) {
            let settings = Settings {
                accent,
                ..Settings::default()
            };
            assert_eq!(Settings::parse(&settings.encode()).accent, accent);
        }
    }

    /// "Don't show again" has to survive a restart, or the dialog would come
    /// back on the next launch.
    #[test]
    fn the_silenced_update_version_round_trips() {
        let settings = Settings {
            skip_update_version: "0.3.0".to_owned(),
            ..Settings::default()
        };
        let encoded = settings.encode();
        assert!(encoded.contains("skip_update=0.3.0"));
        assert_eq!(Settings::parse(&encoded).skip_update_version, "0.3.0");
        // A file written by an older build simply has no key.
        let old = encoded.replace(
            "skip_update=0.3.0
",
            "",
        );
        assert_eq!(Settings::parse(&old).skip_update_version, "");
    }

    #[test]
    fn recorder_preferences_round_trip_and_clamp() {
        let settings = Settings {
            recorder: RecorderSettings {
                enabled: true,
                clip_seconds: 90,
                fps: 120,
                monitor: 1,
                monitor_follow_focus: false,
                only_in_games: true,
                pause_on_idle: false,
                audio_mode: 1,
                audio_auto_detect: false,
                audio_threshold_db: -30.5,
                audio_include_apps: vec!["chrome".into(), "spotify".into()],
                audio_exclude_apps: vec!["teams".into()],
                include_mic: false,
                microphone_id: "{0.0.1.00000000}.{user-chosen-mic}".to_string(),
                microphone_label: "Yeti X (USB)".to_string(),
                include_discord: false,
                capture_backend: "dxgi_hw".into(),
                encoder: 1,
                format: 0,
                container: RecordingContainer::Mp4,
                bitrate_mbps: 35,
                hotkey: "ctrl+alt+f10".to_string(),
                clips_dir: "D:/Clips".to_string(),
                organize_by_app: false,
                clip_storage_limit_gb: 25,
                clip_storage_limit_enabled: true,
                clip_storage_limit_action: ClipStorageLimitAction::AutoDeleteOldest,
            },
            ..Default::default()
        };
        let restored = Settings::parse(&settings.encode());
        assert_eq!(restored.recorder, settings.recorder);
        assert_eq!(restored.recorder.encoder_name(), "nvenc");
        assert_eq!(restored.recorder.container, RecordingContainer::Mp4);
        assert!(settings.encode().contains("recorder_container=mp4"));
        assert_eq!(
            RecorderSettings::default().container,
            RecordingContainer::Mkv
        );
        let mut container = RecorderSettings::default();
        container.read("recorder_container", "not-a-container");
        assert_eq!(container.container, RecordingContainer::Mkv);
        container.read("recorder_container", "MP4");
        assert_eq!(container.container, RecordingContainer::Mp4);
        // Defaults: recorder off until the user opts in; auto-monitor
        // follow is off unless explicitly enabled (absent key included);
        // games-only capture stays off until it is asked for.
        let fresh = Settings::default();
        assert!(!fresh.recorder.enabled);
        assert!(!fresh.recorder.monitor_follow_focus);
        assert!(!fresh.recorder.only_in_games);
        assert!(!Settings::parse("").recorder.monitor_follow_focus);
        let mut legacy = RecorderSettings::default();
        legacy.read("recorder_monitor_follow", "not-a-bool");
        assert!(!legacy.monitor_follow_focus);
        // Audio list parsing: trim/case/`.exe` normalized, junk dropped.
        let mut lists = RecorderSettings::default();
        lists.read("recorder_audio_include", " Chrome.exe ; ;SPOTIFY;");
        assert_eq!(lists.audio_include_apps, vec!["chrome", "spotify"]);
        lists.read("recorder_audio_threshold", "-999");
        assert_eq!(lists.audio_threshold_db, -60.0);
        assert_eq!(RecorderSettings::default().audio_mode_name(), "both");
        let mut follow = RecorderSettings::default();
        follow.read("recorder_monitor_follow", "0");
        assert!(!follow.monitor_follow_focus);
        follow.read("recorder_monitor_follow", "1");
        assert!(follow.monitor_follow_focus);
        let enabled = Settings {
            recorder: follow,
            ..Default::default()
        };
        assert!(
            Settings::parse(&enabled.encode())
                .recorder
                .monitor_follow_focus
        );
        // Games-only defaults off (also for settings files predating
        // the key) and round-trips when enabled.
        assert!(!RecorderSettings::default().only_in_games);
        let mut games = RecorderSettings::default();
        games.read("recorder_only_in_games", "1");
        assert!(games.only_in_games);
        games.read("recorder_only_in_games", "0");
        assert!(!games.only_in_games);
        assert!(games.encode().contains("recorder_only_in_games=false"));
        // Smart Idle Pause defaults ON (absent key included) and
        // round-trips when turned off.
        assert!(RecorderSettings::default().pause_on_idle);
        let mut idle = RecorderSettings::default();
        idle.read("recorder_pause_on_idle", "0");
        assert!(!idle.pause_on_idle);
        idle.read("recorder_pause_on_idle", "1");
        assert!(idle.pause_on_idle);
        assert!(idle.encode().contains("recorder_pause_on_idle=true"));
        assert_eq!(fresh.recorder.capture_backend, "ddagrab");
        assert_eq!(Settings::parse("").recorder.capture_backend, "ddagrab");
        assert!(settings
            .encode()
            .contains("recorder_capture_backend=dxgi_hw"));
        let mut legacy_backend = RecorderSettings::default();
        legacy_backend.read("recorder_capture_backend", "unknown");
        assert_eq!(legacy_backend.capture_backend, "ddagrab");
        assert_eq!(fresh.recorder.clip_seconds, 60);
        assert_eq!(fresh.recorder.fps, 60);
        // Invalid values are ignored/clamped instead of breaking the feature.
        let mut loaded = RecorderSettings::default();
        loaded.read("recorder_fps", "999");
        assert_eq!(loaded.fps, 60);
        loaded.read("recorder_seconds", "100000");
        assert_eq!(loaded.clip_seconds, 300);
        loaded.read("recorder_hotkey", "notakey!!");
        assert_eq!(loaded.hotkey, "ctrl+alt+f9");
    }

    #[test]
    fn clip_storage_limit_defaults_round_trip_and_clamps() {
        // Older builds have no key: 50 GB with the non-destructive
        // warning, so an existing large library is never trimmed by
        // surprise on the first run after the upgrade.
        let fresh = Settings::parse("version=2\n");
        assert_eq!(fresh.recorder.clip_storage_limit_gb, 50);
        assert_eq!(
            fresh.recorder.clip_storage_limit_action,
            ClipStorageLimitAction::WarnOverlay
        );
        // `0` is a real setting (limit off), not a missing key.
        let mut settings = Settings::default();
        settings.recorder.clip_storage_limit_gb = 0;
        settings.recorder.clip_storage_limit_action = ClipStorageLimitAction::AutoDeleteOldest;
        let encoded = settings.encode();
        assert!(encoded.contains("recorder_clip_storage_limit_gb=0"));
        assert!(encoded.contains("recorder_clip_storage_limit_action=auto_delete_oldest"));
        let restored = Settings::parse(&encoded);
        assert_eq!(restored.recorder.clip_storage_limit_gb, 0);
        assert_eq!(
            restored.recorder.clip_storage_limit_action,
            ClipStorageLimitAction::AutoDeleteOldest
        );
        // Junk values cannot break the feature: an unknown action reads
        // as the safe warning, a non-number leaves the limit alone, and
        // an absurd number is clamped.
        let mut loaded = RecorderSettings::default();
        loaded.read("recorder_clip_storage_limit_action", "shred_everything");
        assert_eq!(
            loaded.clip_storage_limit_action,
            ClipStorageLimitAction::WarnOverlay
        );
        loaded.read("recorder_clip_storage_limit_gb", "lots");
        assert_eq!(loaded.clip_storage_limit_gb, 50);
        loaded.read("recorder_clip_storage_limit_gb", "999999999");
        assert_eq!(loaded.clip_storage_limit_gb, 1_000_000);
        // The switch state round-trips with the budget remembered, so
        // turning the limit back on restores the same GB value.
        assert!(fresh.recorder.clip_storage_limit_enabled);
        assert!(fresh.recorder.clip_storage_limit_active());
        let mut off = Settings::default();
        off.recorder.clip_storage_limit_enabled = false;
        off.recorder.clip_storage_limit_gb = 25;
        let encoded = off.encode();
        assert!(encoded.contains("recorder_clip_storage_limit_enabled=false"));
        let restored = Settings::parse(&encoded);
        assert!(!restored.recorder.clip_storage_limit_enabled);
        assert_eq!(restored.recorder.clip_storage_limit_gb, 25);
        assert!(!restored.recorder.clip_storage_limit_active());
        // Legacy file: `0` GB with no switch key reads as switched off.
        let legacy = Settings::parse("recorder_clip_storage_limit_gb=0\n");
        assert!(!legacy.recorder.clip_storage_limit_active());
    }

    #[test]
    fn system_settings_round_trip_and_reject_unknown_choices() {
        let settings = Settings {
            system: SystemSettings {
                thumbnail_cache_mib: 1024,
                gpu_texture_budget_mib: 256,
                gallery_workers: GalleryWorkerProfile::High,
            },
            ..Settings::default()
        };
        let encoded = settings.encode();
        assert!(encoded.contains("system_thumbnail_cache_mib=1024"));
        assert!(encoded.contains("system_gpu_texture_budget_mib=256"));
        assert!(encoded.contains("system_gallery_workers=high"));
        assert_eq!(Settings::parse(&encoded).system, settings.system);

        let invalid = Settings::parse(
            "system_thumbnail_cache_mib=123\nsystem_gpu_texture_budget_mib=999\nsystem_gallery_workers=turbo\n",
        );
        assert_eq!(invalid.system, SystemSettings::default());
        assert_eq!(
            SystemSettings::default().thumbnail_cache_bytes(),
            512 * 1024 * 1024
        );
        assert_eq!(
            SystemSettings::default().gpu_texture_budget_bytes(),
            128 * 1024 * 1024
        );
    }

    #[test]
    fn gallery_worker_profiles_have_distinct_workload_limits() {
        assert_eq!(GalleryWorkerProfile::Low.thumbnail_workers(), 1);
        assert_eq!(GalleryWorkerProfile::Low.media_info_workers(), 1);
        assert_eq!(GalleryWorkerProfile::Normal.thumbnail_workers(), 3);
        assert_eq!(GalleryWorkerProfile::Normal.media_info_workers(), 2);
        assert_eq!(GalleryWorkerProfile::High.thumbnail_workers(), 6);
        assert_eq!(GalleryWorkerProfile::High.media_info_workers(), 4);
        assert_eq!(
            GalleryWorkerProfile::from_code("LOW"),
            GalleryWorkerProfile::Low
        );
        assert_eq!(
            GalleryWorkerProfile::from_code("unknown"),
            GalleryWorkerProfile::Normal
        );
    }

    #[test]
    fn export_preferences_round_trip_and_ignore_invalid_values() {
        assert_eq!(ExportSettings::default().size_unit, SizeUnit::Megabyte);
        let chosen = ExportSettings {
            profile: 5,
            crop: 3,
            limit: 4,
            custom_mb: 73.5,
            size_unit: SizeUnit::Mebibyte,
            codec: VideoCodec::Av1,
            engine: 2,
            format: 1,
        };
        let mut loaded = ExportSettings::default();
        for line in chosen.encode().lines() {
            let (key, value) = line.split_once('=').unwrap();
            loaded.read(key, value);
        }
        loaded.read("export_format", "500");
        loaded.read("export_custom_mb", "NaN");
        assert_eq!(loaded, chosen);
    }

    #[test]
    fn discord_profile_forces_twenty_decimal_mb_without_changing_global_unit() {
        let mut settings = ExportSettings {
            profile: EXPORT_PROFILE_CUSTOM,
            crop: 2,
            limit: 2,
            custom_mb: 50.0,
            size_unit: SizeUnit::Mebibyte,
            codec: VideoCodec::Av1,
            engine: 3,
            format: 1,
        };
        settings.select_profile(EXPORT_PROFILE_DISCORD);

        // Selecting the profile is non-destructive: the saved global unit and
        // the other preferences remain exactly as they were.
        assert_eq!(settings.size_unit, SizeUnit::Mebibyte);
        assert_eq!(settings.limit, 2);
        assert_eq!(settings.format, 1);
        assert_eq!(settings.crop, 2);

        let effective = settings.effective();
        assert_eq!(effective.limit, 1); // 20 in LIMIT_VALUES
        assert_eq!(effective.custom_mb, 20.0);
        assert_eq!(effective.size_unit, SizeUnit::Megabyte);
        assert_eq!(effective.format, 0); // MP4
        assert_eq!(effective.crop, 0); // original frame
        assert_eq!(effective.engine, 0);
        assert_eq!(effective.codec, VideoCodec::Av1);
        assert_eq!(settings.size_unit, SizeUnit::Mebibyte);
    }

    #[test]
    fn manual_change_leaves_discord_as_custom_without_reapplying_preset() {
        let mut settings = ExportSettings {
            profile: EXPORT_PROFILE_DISCORD,
            crop: 2,
            limit: 2,
            custom_mb: 50.0,
            size_unit: SizeUnit::Mebibyte,
            codec: VideoCodec::Av1,
            engine: 3,
            format: 1,
        };
        let before = settings.effective();
        let mut after = before;
        after.codec = VideoCodec::Hevc;
        // The UI commits only the codec field touched by the user. The other
        // saved preferences, including the global unit, stay untouched.
        settings.apply_manual_edit(&before, &after, 20.0);

        assert_eq!(settings.profile, EXPORT_PROFILE_CUSTOM);
        assert!(!settings.is_discord_profile());
        assert_eq!(settings.codec, VideoCodec::Hevc);
        assert_eq!(settings.limit, 2);
        assert_eq!(settings.custom_mb, 50.0);
        assert_eq!(settings.size_unit, SizeUnit::Mebibyte);
        assert_eq!(settings.crop, 2);
        assert_eq!(settings.engine, 3);
        assert_eq!(settings.format, 1);
    }

    #[test]
    fn discord_limit_edit_converts_to_saved_mib_without_copying_other_overrides() {
        let mut settings = ExportSettings {
            profile: EXPORT_PROFILE_DISCORD,
            crop: 2,
            limit: 2,
            custom_mb: 50.0,
            size_unit: SizeUnit::Mebibyte,
            codec: VideoCodec::Av1,
            engine: 3,
            format: 1,
        };
        let before = settings.effective();
        let mut after = before;
        after.limit = 2; // the visible 50 MB quick-pick
        settings.apply_manual_edit(&before, &after, 50.0);

        assert_eq!(settings.profile, EXPORT_PROFILE_CUSTOM);
        assert_eq!(settings.size_unit, SizeUnit::Mebibyte);
        assert_eq!(settings.limit, 4);
        let expected_mib = 50.0 * 1_000_000.0 / 1_048_576.0;
        assert!((settings.custom_mb - expected_mib).abs() < 0.0001);
        // Only the limit was edited; Discord's other visible overrides do not
        // replace the saved crop, format, engine, or codec preferences.
        assert_eq!(settings.crop, 2);
        assert_eq!(settings.format, 1);
        assert_eq!(settings.engine, 3);
        assert_eq!(settings.codec, VideoCodec::Av1);
    }

    #[test]
    fn no_limit_export_preference_survives_a_settings_restart() {
        let settings = Settings {
            export: ExportSettings {
                limit: 5,
                ..ExportSettings::default()
            },
            ..Settings::default()
        };
        let restored = Settings::parse(&settings.encode());
        assert_eq!(restored.export.limit, 5);
        assert_eq!(restored.export, settings.export);
    }
}
