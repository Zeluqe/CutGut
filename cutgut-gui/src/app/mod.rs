//! Main CutGut window (egui): preview, timeline, export panel, quality plan,
//! gallery and settings.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use cutgut::ffmpeg::{self, CancellationToken, ProgressUpdate};
use cutgut::media;
use cutgut::plan::{self, AudioPlan, AudioTrackMode, CropBox, Plan, VideoCodec, VideoInfo};
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, FontId, Layout, Rect, RichText, Sense, Stroke,
    TextureHandle, Vec2,
};

use crate::gallery::Gallery;
use crate::i18n::{t, Lang};
use crate::icons::{self, Icon};
use crate::player::{self, PlaybackRate, Player, PreviewSize};
use crate::recorder_service::{RecorderEvent, RecorderService, RecorderState};
use crate::scrub::ScrubCache;
use crate::settings::{
    ExportSettings, OriginalCleanup, Settings, EXPORT_PROFILE_CUSTOM, EXPORT_PROFILE_DISCORD,
};
use crate::still_preview::StillPreview;
use crate::theme::{self, Palette};
use crate::tray::{TrayEvent, TrayIcon};
use crate::widgets::{self, BtnKind, Volume};

mod export;
mod keyboard;
mod playback;
mod settings_ui;
pub(crate) mod system;
#[cfg(test)]
mod tests;
mod ui_chrome;
mod window_resize;
use export::{Cleanup, EncodeState};
#[allow(unused_imports)]
// CleanupRequest/OriginalFile are used by the inline tests via super::
use export::{CleanupRequest, OriginalFile};
use keyboard::KeyboardEditor;
#[allow(unused_imports)] // frame_step_position is used by the inline tests via super::
use playback::frame_step_position;
use playback::{DragMode, Playback};
use settings_ui::SettingsPage;
#[cfg(not(windows))]
use system::TrayHide;
#[allow(unused_imports)] // used by the inline tests via super::
use system::{ribbon_paper_texture, ribbon_path, size_delta, update_is_silenced, version_line};
#[allow(unused_imports)] // used by settings_ui (super::{...}) and tests via super::
use ui_chrome::{
    audio_bitrate_split, codec_hint, preset_thumb, preview_track_mix, storage_usage_ui, tick_label,
    tick_step, timeline_window, zoomed_window,
};

const LIMIT_VALUES: [f64; 5] = [10.0, 20.0, 50.0, 500.0, 0.0];
/// Quiet period before a settings change is written to disk.
const SETTINGS_SAVE_DELAY: std::time::Duration = std::time::Duration::from_millis(400);
const FORMATS: [&str; 5] = ["mp4", "mkv", "m4a", "opus", "mp3"];

/// Reads a QA-only environment variable (screenshot hooks such as
/// `CUTGUT_SETTINGS_QUERY`, `CUTGUT_FAKE_UPDATE*`). In release builds without
/// the `qa` feature they always return `None`, so a shipped binary cannot be
/// steered into QA states by its environment.
pub(crate) fn qa_env(name: &str) -> Option<String> {
    #[cfg(any(debug_assertions, feature = "qa"))]
    {
        std::env::var(name).ok()
    }
    #[cfg(not(any(debug_assertions, feature = "qa")))]
    {
        let _ = name;
        None
    }
}

// Update dialog metrics. Everything vertical lives here, so nudging the
// spacing does not mean hunting through the layout code below.
#[allow(dead_code)] // dormant update dialog metrics
const UPDATE_TOP_GAP: f32 = 16.0;
#[allow(dead_code)] // dormant update dialog metrics
const UPDATE_STAT_ROW: f32 = 17.0;
#[allow(dead_code)] // dormant update dialog metrics
const UPDATE_HEADING_DROP: f32 = 10.0;
#[allow(dead_code)] // dormant update dialog metrics
const UPDATE_NOTES_MAX: f32 = 300.0;
#[allow(dead_code)] // dormant update dialog metrics
const UPDATE_FOOTER_GAP: f32 = 7.0;
#[allow(dead_code)] // dormant update dialog metrics
const UPDATE_BUTTON_GAP: f32 = 6.0;
#[allow(dead_code)] // dormant update dialog metrics
const UPDATE_CHECK_ROW: f32 = 13.0;
/// Height of the frameless title bar; every control fills it edge to edge.
const TOP_BAR_HEIGHT: f32 = 40.0;

/// Pending still-snapshot render: loads a path, answers with its image.
type SnapshotReceiver = Receiver<Result<(PathBuf, Option<egui::ColorImage>), String>>;

struct VideoState {
    path: String,
    name: String,
    info: VideoInfo,
}

/// What a toast reports, driving the colour of its status icon in
/// `toast_window` (red error, green success, blue info).
#[derive(Clone, Copy, PartialEq, Eq)]
enum ToastKind {
    Info,
    Success,
    Error,
}

struct PendingTheme {
    capture: egui::UserData,
    origin: egui::Pos2,
    requested: Instant,
}

pub struct CutGutApp {
    lang: Lang,
    logo: TextureHandle,
    background: theme::Background,
    settings: Settings,
    /// Set when the settings file needs rewriting; the write is deferred so that
    /// dragging a slider does not rewrite `settings.ini` on every frame.
    settings_dirty: bool,
    settings_changed_at: Option<Instant>,

    video: Option<VideoState>,
    position: f64,
    in_s: f64,
    out_s: f64,
    loop_play: bool,
    playback: Option<Playback>,
    playback_rate: PlaybackRate,
    preview_press: widgets::PreviewPress,
    playback_end: f64,
    pending_video: Option<Receiver<(String, Result<VideoInfo, String>)>>,
    /// Position (seconds) a pending video should open on, from the gallery preview.
    pending_start: f64,
    snapshot: Option<SnapshotReceiver>,
    ctx: egui::Context,
    player: Player,
    volume: Volume,
    /// Transient play/pause badge: `true` = paused (||), `false` = playing (>).
    overlay: Option<(bool, Instant)>,
    /// Speed badge that slides in from the top while the picture is held down
    /// (or right after the speed was picked from the menu).
    rate_osd: Option<(PlaybackRate, Instant)>,
    /// Held down: the badge stays until the button comes back up.
    rate_osd_held: bool,

    preview_tex: Option<TextureHandle>,
    /// Frames of the open clip, decoded once: scrubbing reads them from memory
    /// instead of starting a decoder per request.
    scrub: ScrubCache,
    /// Which cached frame is on screen, so a drag uploads only when it changes.
    preview_cached: Option<usize>,
    /// Timeline zoom (1 = the whole clip) and the left edge of what is shown.
    zoom: f64,
    view_start: f64,
    /// Sharp frames for the zoomed span; base tiles cover everything else.
    detail: crate::timeline_lod::DetailCache,
    still: StillPreview,
    last_frame_request: Option<(Instant, f64)>,
    drag_mode: DragMode,
    /// Playback mode to restore after scrubbing the playhead with the mouse.
    seek_resume: Option<Playback>,
    marker_grab_offset: f32,

    plan: Option<Plan>,
    audio_plan: Option<AudioPlan>,
    plan_error: Option<String>,
    plan_rx: Option<Receiver<Result<Plan, String>>>,
    plan_dirty: bool,

    encoding: Option<EncodeState>,
    cleanup: Option<Cleanup>,
    progress: f32,
    stage: String,
    status: String,
    last_output: Option<PathBuf>,
    /// ffmpeg's report from the last failed job, shown in a dialog: a toast
    /// cannot carry a page of stderr. The second field is the environment plus
    /// the log tail, read once when the job failed.
    export_error: Option<(String, String)>,

    show_gallery: bool,
    view_entered: Option<Instant>,
    pending_theme: Option<PendingTheme>,
    theme_reveal: Option<theme::Reveal>,
    show_settings: bool,
    opened_from_cleanup: bool,
    editing_from_cleanup: bool,
    settings_page: SettingsPage,
    /// Context time when the settings page changed, so its content can slide
    /// into place instead of appearing in one frame.
    settings_page_time: f64,
    ffmpeg_setup: crate::ffmpeg_setup::FfmpegSetup,
    update_status: crate::update::Status,
    update_rx: Option<Receiver<crate::update::Status>>,
    /// The check was asked for from Settings, so a silenced version still
    /// shows its dialog.
    update_manual: bool,
    update_prompt: Option<crate::update::Release>,
    update_download: Option<crate::update::Download>,
    update_downloaded: Option<PathBuf>,
    update_download_error: Option<String>,
    /// Release history for the timeline in the Updates page.
    history_rx: Option<Receiver<Vec<crate::update::Release>>>,
    history: Vec<crate::update::Release>,
    /// The history request finished, even when the feed was unreachable.
    history_loaded: bool,
    /// Query typed into the settings search field.
    settings_search: String,
    /// Refresh diagnostics when the System page is opened or its actions run.
    system_cache_refresh: bool,
    system_log_usage: Option<u64>,
    system_log_usage_rx: Option<Receiver<u64>>,
    system_log_refresh: bool,
    /// A setting just jumped to from the search results: the card that holds
    /// it lights up for a moment.
    search_flash: Option<(&'static str, f64)>,
    /// The keyboard sheet that remaps shortcuts.
    keyboard: KeyboardEditor,
    update_install_error: Option<String>,
    /// Generated paper grain for the painted ribbon across the update dialog.
    #[allow(dead_code)] // dormant update dialog textures
    ribbon_paper: Option<TextureHandle>,
    /// GitHub mark next to the newest version, decoded on first use.
    #[allow(dead_code)] // dormant update dialog textures
    github_mark: Option<TextureHandle>,
    /// Storage section shows a pie chart instead of the bar.
    storage_pie: bool,
    /// The clean-up sheet opened from the storage card.
    cleanup_sheet: settings_ui::CleanupSheet,
    /// Screenshot hook: opens the sheet once the gallery scan is in.
    qa_cleanup: bool,
    /// Small textures of the background themes, decoded the first time the picker
    /// is opened and reused afterwards.
    theme_thumbs: std::collections::HashMap<&'static str, egui::TextureHandle>,
    gallery: Gallery,
    /// Owner of the separate recorder process; present (and polled) even
    /// while disabled so enable/disable stays a pure process lifecycle.
    recorder: RecorderService,
    /// A settings change asked for a recorder restart: honored in
    /// `poll_recorder` once the old process has fully exited.
    recorder_restart_pending: bool,
    /// System-tray icon, present while the recorder process is active.
    tray: Option<TrayIcon>,
    tray_tx: std::sync::mpsc::Sender<TrayEvent>,
    tray_rx: Receiver<TrayEvent>,
    tray_menu_labels: Option<[String; 4]>,
    /// The main window was hidden to the tray by its close button while
    /// clips stayed enabled: the app keeps running (and recording) in the
    /// background until the user reopens it or exits from the tray menu.
    window_hidden_to_tray: bool,
    /// How the window is off screen while `window_hidden_to_tray` holds.
    #[cfg(not(windows))]
    tray_hide: TrayHide,
    /// Previous frame's minimized state, for detecting the transition
    /// into minimized (`handle_minimize_pause`).
    window_minimized: bool,
    /// A real quit was requested from the tray menu: the next close
    /// request must not hide to the tray again.
    exit_requested: bool,
    tray_failed: bool,
    /// True while the Clips settings hotkey button is capturing the next
    /// key combination the user presses.
    recorder_hotkey_listening: bool,
    /// Trigger the desktop really bound for the clip hotkey, reported by the
    /// recorder process; `None` until it reports one.
    recorder_bound_hotkey: Option<String>,
    /// Capture devices for the microphone picker, enumerated on first
    /// open of the Clips page and on demand via its refresh button.
    mic_devices: Vec<crate::recorder_engine::CaptureDevice>,
    mic_devices_loaded: bool,
    #[cfg(windows)]
    monitor_options: Option<Vec<(String, i32)>>,
    /// Live WASAPI session apps for the Clips audio include/exclude
    /// pickers; enumerated when a picker opens or refreshes.
    audio_apps_cache: Vec<crate::recorder_engine::AudioSessionApp>,
    audio_include_picker_open: bool,
    audio_exclude_picker_open: bool,
    /// Typed text in the include/exclude tag-input boxes.
    audio_include_input: String,
    audio_exclude_input: String,
    /// Natural tag-box heights from the previous frame, so the two
    /// editors in a row can stretch to a common height (equal bottom
    /// edges no matter how many chips each side holds).
    audio_include_box_height: f32,
    audio_exclude_box_height: f32,
    /// Screenshot-QA hook (`CUTGUT_AUDIO_PICKERS`): keep the include
    /// list editor scrolled to the top of the settings page.
    audio_lists_qa_scroll: bool,
    /// Per-track export toggles for multi-track clips (recorder clips carry
    /// one track per application plus the microphone). `None` for ordinary
    /// single-track sources.
    audio_track_selection: Option<Vec<bool>>,
    /// Per-track volume percents (0–200, 100 = the recorded level)
    /// aligned with `audio_track_selection`; heard live in the editor
    /// preview and baked into the export as `volume` filters. `None`
    /// for single-track sources, like the selection.
    audio_track_gains: Option<Vec<f32>>,
    /// How the checked tracks land in a video export: summed into one
    /// stereo track (the default — Discord and browsers reliably play it)
    /// or kept as separate streams. Session-only, like the selection
    /// itself; audio-only formats always mix (see `effective_audio_mode`).
    audio_track_mode: AudioTrackMode,
    toast: Option<(String, Instant, ToastKind)>,
    /// Screenshot-QA hook (`CUTGUT_EDITOR_SCROLL`, pixels): pins the editor
    /// scroll area at this offset so below-the-fold cards can be shot.
    editor_qa_scroll: Option<f32>,
    /// Screenshot-QA hook (`CUTGUT_SCREENSHOT_DELAY`, ms): how long the shot
    /// waits before it fires, for states that need the decoders to settle.
    screenshot_delay: Duration,
    /// Screenshot-QA hook (`CUTGUT_TIMELINE_ZOOM`): opens the timeline already
    /// zoomed, so the sharp-frame path can be shot without driving the wheel.
    qa_zoom: Option<f64>,
    screenshot_path: Option<PathBuf>,
    screenshot_at: Instant,
    screenshot_requested: bool,
}

impl CutGutApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let settings = Settings::load();
        theme::load_fonts(&cc.egui_ctx);
        theme::configure(
            &cc.egui_ctx,
            settings.dark_theme,
            !settings.background_theme.is_empty(),
            settings.accent,
        );
        // `+`/`-`/`0` belong to the timeline here. Left to itself, egui also uses
        // them (with Ctrl) to rescale the whole window, which looks like the app
        // is broken: fixed-width rows overlap and every layout shifts.
        cc.egui_ctx
            .options_mut(|options| options.zoom_with_keyboard = false);
        let lang = settings.lang;
        cutgut::i18n::set_lang(lang.code());
        // An encode that was killed mid-way leaves `.cg_tmp_*` files in the
        // output folder; clear the ones that can no longer belong to a job.
        cutgut::media::sweep_stale_temp_files(
            std::path::Path::new(&settings.output_dir),
            std::time::Duration::from_secs(6 * 60 * 60),
        );
        let ctx = cc.egui_ctx.clone();
        crate::shutdown::attach(&ctx);
        let (tray_tx, tray_rx) = mpsc::channel();
        // Relaunching the exe while CutGut is already running signals
        // this instance instead of opening a new one (see
        // `single_instance`); the listener feeds the same channel the
        // tray icon uses.
        #[cfg(windows)]
        crate::single_instance::spawn_listener(tray_tx.clone(), ctx.clone());
        let mut gallery =
            Gallery::new_with_system(settings.gallery_dirs.clone(), ctx.clone(), settings.system);
        gallery.set_keybinds(settings.keybinds.clone());
        gallery.set_output_dir(&settings.output_dir, settings.gallery_show_output);
        gallery.set_volume(settings.volume);
        gallery.set_layout(
            crate::gallery::GroupBy::from_index(settings.gallery_group),
            crate::gallery::CardSize::from_index(settings.gallery_card),
        );
        gallery.set_sort(settings.gallery_sort, settings.gallery_desc);
        gallery.set_clip_storage_limit(
            settings.recorder.clip_storage_limit_gb,
            settings.recorder.clip_storage_limit_action,
            settings.recorder.clip_storage_limit_active(),
            &settings.recorder.clips_dir,
        );
        let mut volume = Volume::default();
        volume.set_percent(settings.volume);
        let icon = crate::app_icon();
        let logo = ctx.load_texture(
            "CutGut logo",
            egui::ColorImage::from_rgba_unmultiplied(
                [icon.width as usize, icon.height as usize],
                &icon.rgba,
            ),
            egui::TextureOptions::LINEAR,
        );
        let mut app = Self {
            lang,
            logo,
            background: theme::Background::new(cc.gl.clone()),
            video: None,
            position: 0.0,
            in_s: 0.0,
            out_s: 0.0,
            loop_play: false,
            playback: None,
            playback_rate: PlaybackRate::default(),
            preview_press: widgets::PreviewPress::default(),
            playback_end: 0.0,
            pending_video: None,
            pending_start: 0.0,
            snapshot: None,
            ctx: ctx.clone(),
            player: Player::new(ctx.clone()),
            volume,
            overlay: None,
            rate_osd: None,
            rate_osd_held: false,
            preview_tex: None,
            scrub: ScrubCache::default(),
            preview_cached: None,
            zoom: 1.0,
            view_start: 0.0,
            detail: crate::timeline_lod::DetailCache::default(),
            still: StillPreview::new(ctx),
            last_frame_request: None,
            drag_mode: DragMode::None,
            seek_resume: None,
            marker_grab_offset: 0.0,
            plan: None,
            audio_plan: None,
            plan_error: None,
            plan_rx: None,
            plan_dirty: false,
            encoding: None,
            cleanup: None,
            progress: 0.0,
            stage: String::new(),
            status: t(lang, "ready").to_string(),
            last_output: None,
            export_error: None,
            show_gallery: false,
            view_entered: None,
            pending_theme: None,
            theme_reveal: None,
            show_settings: false,
            opened_from_cleanup: false,
            editing_from_cleanup: false,
            settings_page: SettingsPage::General,
            settings_page_time: f64::NEG_INFINITY,
            keyboard: KeyboardEditor::default(),
            ffmpeg_setup: crate::ffmpeg_setup::FfmpegSetup::new(),
            update_status: crate::update::Status::Idle,
            update_rx: None,
            update_manual: false,
            update_prompt: None,
            update_download: None,
            update_downloaded: None,
            update_download_error: None,
            update_install_error: None,
            history_rx: None,
            history: Vec::new(),
            history_loaded: false,
            settings_search: String::new(),
            system_cache_refresh: true,
            system_log_usage: None,
            system_log_usage_rx: None,
            system_log_refresh: true,
            search_flash: None,
            ribbon_paper: None,
            github_mark: None,
            storage_pie: false,
            cleanup_sheet: settings_ui::CleanupSheet::default(),
            qa_cleanup: false,
            theme_thumbs: std::collections::HashMap::new(),
            gallery,
            recorder: RecorderService::new(),
            recorder_restart_pending: false,
            tray: None,
            tray_tx,
            tray_rx,
            tray_menu_labels: None,
            window_hidden_to_tray: false,
            #[cfg(not(windows))]
            tray_hide: TrayHide::Shown,
            window_minimized: false,
            exit_requested: false,
            tray_failed: false,
            recorder_hotkey_listening: false,
            recorder_bound_hotkey: None,
            mic_devices: Vec::new(),
            mic_devices_loaded: false,
            #[cfg(windows)]
            monitor_options: None,
            audio_apps_cache: Vec::new(),
            audio_include_picker_open: false,
            audio_include_input: String::new(),
            audio_exclude_input: String::new(),
            audio_include_box_height: 0.0,
            audio_exclude_box_height: 0.0,
            audio_lists_qa_scroll: false,
            audio_exclude_picker_open: false,
            audio_track_selection: None,
            audio_track_gains: None,
            audio_track_mode: AudioTrackMode::Mix,
            toast: None,
            editor_qa_scroll: None,
            qa_zoom: None,
            settings,
            settings_dirty: false,
            settings_changed_at: None,
            screenshot_delay: Duration::from_millis(4200),
            screenshot_path: None,
            screenshot_at: Instant::now(),
            screenshot_requested: false,
        };
        app.player.set_volume(app.volume.percent());
        if app.settings.recorder.enabled {
            app.ensure_clips_dir_in_gallery(false);
            let ctx = app.ctx.clone();
            if let Err(error) = app.recorder.start(&app.settings, &ctx) {
                crate::log::write("recorder", &error);
            }
        }
        // A restarted portable update prepends `--wait-for-pid <pid>` to
        // this argv (see `update::install_in_place`). Strip the hand-off
        // before the positional parsing below, or the flag is taken for a
        // file path at index 1 and an "open with" video (or the
        // `--screenshot` layout) passed after it is silently missed.
        #[cfg(windows)]
        let args =
            crate::single_instance::strip_wait_for_pid(&std::env::args().collect::<Vec<_>>());
        #[cfg(not(windows))]
        let args: Vec<String> = std::env::args().collect();
        let video_arg = match args.get(1).map(String::as_str) {
            Some("--screenshot") => args.get(3).is_some_and(|path| Path::new(path).is_file()),
            Some(path) => Path::new(path).is_file(),
            None => false,
        };
        if app.settings.gallery_on_startup && !video_arg {
            app.show_gallery = true;
            app.gallery.set_dirs(app.settings.gallery_dirs.clone());
        }
        if args.len() >= 3 && args[1] == "--screenshot" {
            app.screenshot_path = Some(PathBuf::from(&args[2]));
            app.screenshot_at = Instant::now();
            // Screenshot hook: pin the editor scroll offset (pixels) so
            // cards below the fold are in frame.
            if let Some(scroll) = qa_env("CUTGUT_EDITOR_SCROLL") {
                app.editor_qa_scroll = scroll.parse().ok();
            }
            app.qa_zoom = qa_env("CUTGUT_TIMELINE_ZOOM").and_then(|zoom| zoom.parse().ok());
            if let Some(delay) = qa_env("CUTGUT_SCREENSHOT_DELAY").and_then(|ms| ms.parse().ok()) {
                app.screenshot_delay = Duration::from_millis(delay);
            }
            // Lets UI QA land on a filtered settings view without typing.
            if let Some(query) = qa_env("CUTGUT_SETTINGS_QUERY") {
                app.settings_search = query;
            }
            // Screenshot hook: opens the storage clean-up sheet, once the
            // gallery scan has clips to list.
            app.qa_cleanup = qa_env("CUTGUT_QA_CLEANUP").is_some();
            app.show_settings = args.iter().any(|arg| {
                matches!(
                    arg.as_str(),
                    "--settings"
                        | "--keybinds"
                        | "--updates"
                        | "--folders"
                        | "--clips"
                        | "--system"
                )
            });
            if args.iter().any(|arg| arg == "--keybinds") {
                app.settings_page = SettingsPage::Keybinds;
            }
            if args.iter().any(|arg| arg == "--keyboard") {
                app.settings_page = SettingsPage::Keybinds;
                // Screenshot hook: opens the sheet on a given action.
                let action = qa_env("CUTGUT_KEYBIND_ARMED")
                    .and_then(|id| crate::keybinds::Action::from_id(&id));
                app.keyboard.open(action, &app.settings.keybinds);
                if let Some(action) = qa_env("CUTGUT_KEYBIND_LISTEN")
                    .and_then(|id| crate::keybinds::Action::from_id(&id))
                {
                    app.keyboard.arm_capture(action);
                }
            }
            if args.iter().any(|arg| arg == "--updates") {
                app.settings_page = SettingsPage::Updates;
            }
            if args.iter().any(|arg| arg == "--folders") {
                app.settings_page = SettingsPage::Folders;
            }
            if args.iter().any(|arg| arg == "--clips") {
                app.settings_page = SettingsPage::Clips;
                // Screenshot hook: open both audio app pickers and
                // scroll the include editor into view.
                if qa_env("CUTGUT_AUDIO_PICKERS").is_some() {
                    app.audio_include_picker_open = true;
                    app.audio_exclude_picker_open = true;
                    app.audio_apps_cache = crate::recorder_engine::list_audio_session_apps();
                    app.audio_lists_qa_scroll = true;
                }
            }
            if args.iter().any(|arg| arg == "--system") {
                app.settings_page = SettingsPage::System;
                app.system_cache_refresh = true;
                app.system_log_refresh = true;
            }
            if args.get(3).map(|s| s.as_str()) == Some("--gallery") {
                if let Some(dir) = args.get(4) {
                    app.settings.gallery_dirs = vec![dir.clone()];
                    app.gallery.set_dirs(app.settings.gallery_dirs.clone());
                    app.show_gallery = true;
                    if args.iter().any(|arg| arg == "--open-first") {
                        app.gallery.open_first();
                    }
                    if args.iter().any(|arg| arg == "--play-first") {
                        app.gallery.play_selected();
                    }
                }
            } else if let Some(video) = args.get(3) {
                if std::path::Path::new(video).is_file() {
                    app.load_video(video);
                }
            }
            // Screenshot hook: open a specific clip's preview modal.
            if let Some(path) = qa_env("CUTGUT_QA_OPEN") {
                app.gallery.open_path(std::path::Path::new(&path));
            }
            // Screenshot hook: also open the audio-tracks popover.
            if qa_env("CUTGUT_QA_POPOVER").is_some() {
                app.gallery.qa_open_tracks_popover();
            }
            if let Some(position) = args.iter().position(|arg| arg == "--crop") {
                if let Some(value) = args.get(position + 1) {
                    let before = app.settings.export.effective();
                    let mut export = before;
                    export.crop = match value.as_str() {
                        "9:16" => 1,
                        "1:1" => 2,
                        "16:9" => 3,
                        _ => 0,
                    };
                    app.commit_export_edit(before, export, true);
                    app.plan_dirty = true;
                }
            }
        } else if let Some(arg) = args.get(1) {
            if std::path::Path::new(arg).is_file() {
                app.load_video(arg);
            }
        }
        if app.pending_video.is_some() {
            app.show_gallery = false;
        }
        if args.iter().any(|arg| arg == "--assign-first") {
            app.gallery.set_assign_on_scan();
        }
        let fake_update = qa_env("CUTGUT_FAKE_UPDATE").is_some();
        if app.settings.update_check
            && (fake_update || !args.iter().any(|arg| arg == "--screenshot"))
        {
            app.start_update_check(false);
        }
        // Autostart: while the option is on, keep the autostart entry
        // pointed at the exe that is actually running, so moving or
        // updating the binary never strands a stale path. The entry
        // launches with `--autostart`, which starts hidden in the tray
        // (the window itself is created invisible by `main.rs`).
        if app.settings.launch_on_startup {
            system::sync_autostart(true);
        }
        if args.iter().any(|arg| arg == "--autostart") {
            app.window_hidden_to_tray = true;
            // The window is mapped whatever the builder asked for, so the
            // first frame has to hide it; keep frames coming until that
            // one has run.
            app.ctx
                .request_repaint_after(std::time::Duration::from_millis(50));
            crate::log::write("app", "started hidden in tray (--autostart)");
        }
        app
    }

    fn open_dialog(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter(t(self.lang, "media_files"), media::VIDEO_EXTS)
            .pick_file()
        {
            self.load_video(&path.to_string_lossy());
        }
    }

    fn load_video(&mut self, path: &str) {
        self.load_video_at(path, 0.0);
    }

    /// Opens a clip in the editor, optionally already parked on `start` seconds:
    /// "Edit in CutGut" from the gallery preview hands over its position.
    fn load_video_at(&mut self, path: &str, start: f64) {
        self.pause_playback();
        let ctx = self.ctx.clone();
        let path = path.to_owned();
        self.pending_start = start;
        let (tx, rx) = mpsc::channel();
        self.pending_video = Some(rx);
        std::thread::spawn(move || {
            let info = media::probe_video(&path);
            let _ = tx.send((path, info));
            ctx.request_repaint();
        });
    }

    fn poll_video(&mut self) {
        let Some(rx) = &self.pending_video else {
            return;
        };
        let (path, result) = match rx.try_recv() {
            Ok(message) => message,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.pending_video = None;
                return;
            }
        };
        self.pending_video = None;
        let Ok(info) = result else {
            self.show_toast_kind(
                ToastKind::Error,
                format!("{} · {path}", t(self.lang, "media_missing")),
            );
            return;
        };
        if !Path::new(&path).is_file() {
            return;
        }
        self.pause_playback();
        self.still.clear();
        self.last_frame_request = None;
        self.drag_mode = DragMode::None;
        self.overlay = None;
        // "Edit in CutGut" from the gallery preview opens on the frame the
        // preview was showing; everything else starts at zero.
        self.position =
            std::mem::take(&mut self.pending_start).clamp(0.0, info.duration.max(0.001));
        self.in_s = 0.0;
        self.out_s = info.duration.max(0.001);
        self.preview_tex = None;
        self.plan = None;
        self.audio_plan = None;
        self.audio_track_selection = if info.audio_streams.is_empty() {
            None
        } else {
            Some(crate::gallery::default_track_selection(&info.audio_streams))
        };
        self.audio_track_gains = if info.audio_streams.is_empty() {
            None
        } else {
            Some(vec![100.0; info.audio_streams.len()])
        };
        self.plan_error = None;
        self.last_output = None;

        let name = Path::new(&path)
            .file_name()
            .map(|f| f.to_string_lossy().to_string())
            .unwrap_or_else(|| path.to_string());

        self.video = Some(VideoState {
            path: path.to_string(),
            name,
            info,
        });
        self.status = t(self.lang, "ready").to_string();

        self.zoom = 1.0;
        self.view_start = 0.0;
        // Screenshot hook: open already zoomed around the playhead, so the
        // sharp-frame path can be shot without driving the wheel.
        if let Some(zoom) = self.qa_zoom.take() {
            let duration = self.video.as_ref().map_or(1.0, |video| video.info.duration);
            if zoom > 1.0 {
                let anchor = self.position;
                let (zoom, start) = zoomed_window(1.0, 0.0, duration, zoom, anchor);
                self.zoom = zoom;
                self.view_start = start;
            }
        }
        self.preview_cached = None;
        self.request_frame(true);
        if let Some(video) = &self.video {
            self.scrub.open(&self.ctx, &video.path, &video.info);
        }
        self.request_plan();
    }

    /// Closes the clip and goes back to the empty editor: decoders stopped, the
    /// frame cache dropped, nothing left holding a file handle.
    fn unload_video(&mut self) {
        self.player.stop();
        self.playback = None;
        self.playback_end = 0.0;
        self.scrub.clear();
        self.detail.clear();
        self.still.clear();
        self.preview_tex = None;
        self.preview_cached = None;
        self.overlay = None;
        self.rate_osd = None;
        self.rate_osd_held = false;
        self.video = None;
        self.plan = None;
        self.audio_plan = None;
        self.plan_error = None;
        self.position = 0.0;
        self.in_s = 0.0;
        self.out_s = 0.0;
        self.zoom = 1.0;
        self.view_start = 0.0;
        self.drag_mode = DragMode::None;
        self.seek_resume = None;
        self.status = t(self.lang, "no_file").to_string();
        self.toast = Some((
            t(self.lang, "video_unloaded").to_string(),
            Instant::now(),
            ToastKind::Info,
        ));
    }

    /// Marks the settings file as stale. Writing is deferred: a slider drag
    /// changes the value on every frame, and an atomic rewrite per frame would
    /// hammer the disk for nothing.
    fn queue_settings_save(&mut self) {
        // The gallery preview keeps its own copy, so a remap applies at once.
        self.gallery.set_keybinds(self.settings.keybinds.clone());
        self.settings_dirty = true;
        self.settings_changed_at = Some(Instant::now());
        self.ctx.request_repaint_after(SETTINGS_SAVE_DELAY);
    }

    /// Writes the deferred settings once the user stopped tweaking, or straight
    /// away when the window is closing.
    fn flush_settings(&mut self, ctx: &egui::Context) {
        if !self.settings_dirty {
            return;
        }
        let closing = ctx.input(|input| input.viewport().close_requested());
        let waited = self
            .settings_changed_at
            .map(|changed| changed.elapsed())
            .unwrap_or_default();
        if closing || waited >= SETTINGS_SAVE_DELAY {
            self.settings.save();
            self.settings_dirty = false;
            self.settings_changed_at = None;
        } else {
            ctx.request_repaint_after(SETTINGS_SAVE_DELAY - waited);
        }
    }

    fn show_toast(&mut self, text: impl Into<String>) {
        self.show_toast_kind(ToastKind::Info, text);
    }

    fn show_toast_kind(&mut self, kind: ToastKind, text: impl Into<String>) {
        self.toast = Some((text.into(), Instant::now(), kind));
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        // The keyboard sheet is a remapper: a shortcut pressed there is the
        // one being remapped, not a command. It keeps the app's shortcuts
        // from firing underneath it (O used to open a file dialog).
        if self.show_settings
            || self.keyboard.is_open()
            || self.update_prompt.is_some()
            || self.ffmpeg_setup.visible()
            || matches!(self.cleanup, Some(Cleanup::Ask(_)))
            || self.gallery.has_modal()
            || egui::Popup::is_any_open(ctx)
            || ctx.wants_keyboard_input()
        {
            return;
        }
        let keybinds = &self.settings.keybinds;
        if self.show_gallery {
            let (escape, back, import, select_all) = ctx.input_mut(|input| {
                (
                    input.key_pressed(egui::Key::Escape),
                    keybinds.consume(input, crate::keybinds::Action::GalleryBack),
                    keybinds.consume(input, crate::keybinds::Action::GalleryImport),
                    keybinds.consume(input, crate::keybinds::Action::GallerySelectAll),
                )
            });
            if import {
                self.gallery.import_dialog(self.lang);
            } else if select_all {
                self.gallery.mark_all(self.lang);
            } else if escape || back {
                // Escape drops a selection first, and only then leaves the gallery.
                if !self.gallery.clear_marks() {
                    self.switch_view(false);
                }
            }
            return;
        }

        // Every action in priority order: whichever binding takes the key first
        // wins, so a conflict can never fire two commands at once.
        let mut fired = Vec::new();
        ctx.input_mut(|input| {
            for action in crate::keybinds::Action::ALL {
                if keybinds.consume_with_extras(input, action) {
                    fired.push(action);
                }
            }
        });
        let fired = |action: crate::keybinds::Action| fired.contains(&action);
        let frame_back = fired(crate::keybinds::Action::FrameBack);
        let frame_forward = fired(crate::keybinds::Action::FrameForward);
        // Shift turns the arrow keys into frame steps: a second is a lot when you
        // are trying to land on one specific frame.
        let step_back = fired(crate::keybinds::Action::StepBack) && !frame_back;
        let step_forward = fired(crate::keybinds::Action::StepForward) && !frame_forward;

        if fired(crate::keybinds::Action::OpenVideo) {
            self.open_dialog();
        }
        if fired(crate::keybinds::Action::PlayPause) {
            self.toggle_play(self.playback.unwrap_or(Playback::Full));
        }
        if fired(crate::keybinds::Action::TrimIn) {
            self.set_in_point();
        }
        if fired(crate::keybinds::Action::TrimOut) {
            self.set_out_point();
        }
        if fired(crate::keybinds::Action::GalleryBack) {
            self.switch_view(true);
        }
        if fired(crate::keybinds::Action::Fullscreen) {
            let fullscreen = ctx.input(|input| input.viewport().fullscreen.unwrap_or(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(!fullscreen));
        }
        if fired(crate::keybinds::Action::Snapshot) {
            self.save_png();
        }
        if frame_back {
            self.step_frames(-1);
        } else if step_back {
            self.pause_playback();
            self.position = self.snap((self.position - 1.0).max(0.0));
            self.request_frame(true);
        }
        if frame_forward {
            self.step_frames(1);
        } else if step_forward {
            self.pause_playback();
            self.position = self.snap((self.position + 1.0).min(self.duration()));
            self.request_frame(true);
        }
        if fired(crate::keybinds::Action::JumpStart) {
            self.pause_playback();
            self.position = 0.0;
            self.request_frame(true);
        }
        if fired(crate::keybinds::Action::JumpEnd) {
            self.pause_playback();
            let duration = self.duration();
            self.position = self.snap(duration);
            self.request_frame(true);
        }
        let duration = self.duration();
        if fired(crate::keybinds::Action::ZoomIn) {
            self.zoom_timeline(1.6, self.position, duration);
        }
        if fired(crate::keybinds::Action::ZoomOut) {
            self.zoom_timeline(1.0 / 1.6, self.position, duration);
        }
        if fired(crate::keybinds::Action::ZoomReset) {
            self.zoom = 1.0;
            self.view_start = 0.0;
        }
    }
}

impl eframe::App for CutGutApp {
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        // Stop every child process (preview decoder and ffplay audio) before
        // the window is destroyed, so no audio can outlive the application.
        self.player.stop();
        self.playback = None;
        self.recorder.stop(&self.ctx);
        self.gallery.stop_all();
        if let Some(state) = &self.encoding {
            state.cancel.cancel();
        }
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.flush_settings(ctx);
        self.poll_system_settings(ctx);
        self.poll_theme(ctx);
        self.poll_plan();
        self.poll_encoding();
        self.poll_cleanup();
        self.poll_video();
        self.poll_snapshot();
        self.poll_recorder();
        self.sync_tray();
        self.poll_shutdown(ctx);
        #[cfg(not(windows))]
        self.poll_instance_request();
        // Before the tray events: a close that queued while the window was
        // minimized is consumed here, so a tray Open on the same frame wins.
        self.handle_close_request(ctx);
        self.poll_tray_events();
        self.poll_tray_hide(ctx);
        self.poll_clip_storage_limit(ctx);
        self.handle_minimize_pause(ctx);
        if let Some(image) = self.still.poll() {
            self.preview_cached = None;
            player::upload(ctx, &mut self.preview_tex, "preview", image);
        }
        self.poll_playback(ctx);
        self.update_plan();
        self.handle_shortcuts(ctx);
        self.handle_dropped_files(ctx);
        self.gallery.sync_window(ctx);
        if self.opened_from_cleanup && !self.gallery.has_modal() {
            self.opened_from_cleanup = false;
            self.show_gallery = false;
            self.show_settings = true;
            self.cleanup_sheet.open = true;
        }

        if self.qa_cleanup && self.gallery.scan_done() {
            self.qa_cleanup = false;
            self.open_cleanup(self.lang);
        }
        let glass = !self.settings.background_theme.is_empty();
        self.background.paint(
            ctx,
            &self.settings.background_theme,
            self.settings.dark_theme,
            self.settings.background_opacity,
            self.settings.background_blur,
        );
        // A fullscreen preview owns the whole window; the top bar would only
        // peek through at the edges.
        let fullscreen_preview = self.show_gallery
            && self.gallery.has_modal()
            && ctx.input(|input| input.viewport().fullscreen.unwrap_or(false));
        if !fullscreen_preview {
            self.top_bar(ctx);
        }
        let margin = if self.show_gallery {
            egui::Margin {
                bottom: 10,
                ..egui::Margin::symmetric(5, 4)
            }
        } else {
            egui::Margin::symmetric(5, 4)
        };
        let mut central_frame = egui::Frame::central_panel(&ctx.style()).inner_margin(margin);
        if glass {
            central_frame.fill = Color32::TRANSPARENT;
        }
        egui::CentralPanel::default()
            .frame(central_frame)
            .show(ctx, |ui| {
                if let Some(start) = self.view_entered {
                    let remaining = (1.0 - start.elapsed().as_secs_f32() / 0.19).max(0.0);
                    if remaining > 0.0 {
                        let ease = remaining * remaining;
                        ui.set_opacity(1.0 - 0.30 * ease);
                        ui.add_space(6.0 * ease);
                        ctx.request_repaint();
                    } else {
                        self.view_entered = None;
                    }
                }
                if self.show_gallery && !glass {
                    theme::background(ui);
                }
                if self.show_gallery {
                    ui.set_clip_rect(ui.clip_rect().intersect(ui.max_rect()));
                    self.gallery.ui(
                        ui,
                        ctx,
                        self.lang,
                        self.settings.pause_overlay,
                        self.show_settings
                            || self.update_prompt.is_some()
                            || self.ffmpeg_setup.visible()
                            || matches!(self.cleanup, Some(Cleanup::Ask(_))),
                    );
                    if let Some(volume) = self.gallery.take_volume_change() {
                        self.save_volume(volume);
                    }
                    let (group, card) = (
                        self.gallery.group_by().index(),
                        self.gallery.card_size().index(),
                    );
                    let (sort, descending) = self.gallery.sort_state();
                    if (group, card) != (self.settings.gallery_group, self.settings.gallery_card)
                        || (sort, descending)
                            != (self.settings.gallery_sort, self.settings.gallery_desc)
                    {
                        self.settings.gallery_group = group;
                        self.settings.gallery_card = card;
                        self.settings.gallery_sort = sort;
                        self.settings.gallery_desc = descending;
                        self.queue_settings_save();
                    }
                    if let Some(message) = self.gallery.take_notice() {
                        self.show_toast(message);
                    }
                    if let Some((path, at)) = self.gallery.take_edit() {
                        if self.opened_from_cleanup {
                            self.editing_from_cleanup = true;
                        }
                        self.opened_from_cleanup = false;
                        self.switch_view(false);
                        self.load_video_at(&path, at);
                    }
                } else {
                    self.editor_ui(ui);
                }
            });

        self.poll_update();
        self.poll_history();
        self.settings_window(ctx);
        self.cleanup_sheet(ctx, self.lang);
        // Above the settings sheet, so the keyboard gets every click.
        let clips_before = (
            self.settings.recorder.enabled,
            self.settings.recorder.hotkey.clone(),
        );
        let remapped = self
            .keyboard
            .show(ctx, self.lang, &mut self.settings, &mut self.recorder);
        if remapped {
            self.queue_settings_save();
        }
        if self.settings.recorder.hotkey != clips_before.1 {
            self.recorder
                .set_hotkey(&self.settings.recorder.hotkey.clone());
        }
        if self.settings.recorder.enabled != clips_before.0 {
            let enabled = self.settings.recorder.enabled;
            self.set_recorder_enabled(enabled);
        }
        if self.ffmpeg_setup.ui(ctx, self.lang) {
            self.gallery.reload();
            self.request_plan();
        }
        self.update_window(ctx);
        self.cleanup_window(ctx);
        self.error_window(ctx);
        self.toast_window(ctx);
        // The storage-limit alert paints last (above everything else),
        // but only while the window is actually open on screen: hidden
        // in the tray or minimized it must never wake/raise the window
        // (a game may own the focus); the tray balloon already told
        // the user, and the pending flag brings the alert back the
        // moment the window is shown again.
        let window_active = !self.window_hidden_to_tray
            && !ctx.input(|input| input.viewport().minimized.unwrap_or(false));
        let storage_deleted = self
            .gallery
            .storage_limit_alert(ctx, self.lang, window_active);
        let editor_clip_deleted = !storage_deleted.is_empty()
            && self
                .video
                .as_ref()
                .is_some_and(|video| storage_deleted.contains(&PathBuf::from(&video.path)));
        if editor_clip_deleted {
            // The clip open in the editor was just deleted from under
            // it by the alert: unload it instead of leaving a ghost.
            self.unload_video();
        }

        if let Some(reveal) = &self.theme_reveal {
            if !reveal.paint(ctx) {
                self.theme_reveal = None;
            }
        }

        if let Some(path) = self.screenshot_path.clone() {
            if !self.screenshot_requested {
                let remaining = self
                    .screenshot_delay
                    .saturating_sub(self.screenshot_at.elapsed());
                if remaining.is_zero() {
                    self.screenshot_requested = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(
                        egui::UserData::default(),
                    ));
                } else {
                    ctx.request_repaint_after(remaining);
                }
            }
            let events = ctx.input(|input| input.events.clone());
            for event in events {
                if let egui::Event::Screenshot {
                    image, user_data, ..
                } = event
                {
                    if user_data.data.is_some() {
                        continue;
                    }
                    let [width, height] = image.size;
                    let mut bytes = Vec::with_capacity(width * height * 4);
                    for pixel in &image.pixels {
                        bytes.extend_from_slice(&pixel.to_array());
                    }
                    if let Some(buffer) =
                        image::RgbaImage::from_raw(width as u32, height as u32, bytes)
                    {
                        let _ = buffer.save(&path);
                    }
                    self.screenshot_path = None;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }

        if self.encoding.is_some() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        // Last so the border resize cursor wins over widget hover cursors
        // and a press in the 6 px border strip starts the OS resize drag.
        window_resize::handle(ctx);
    }
}

/// Decodes the GitHub mark once, the first time the update dialog is opened.
pub(crate) fn load_github_mark(ctx: &egui::Context) -> Option<TextureHandle> {
    let image = image::load_from_memory(include_bytes!("../../assets/github.png"))
        .ok()?
        .to_rgba8();
    let size = [image.width() as usize, image.height() as usize];
    Some(ctx.load_texture(
        "github_mark",
        egui::ColorImage::from_rgba_unmultiplied(size, image.as_raw()),
        egui::TextureOptions::LINEAR,
    ))
}

impl Drop for CutGutApp {
    fn drop(&mut self) {
        self.player.stop();
        self.gallery.stop_all();
        if let Some(state) = &self.encoding {
            state.cancel.cancel();
        }
    }
}
