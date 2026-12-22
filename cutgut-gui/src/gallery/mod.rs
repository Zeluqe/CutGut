//! Gallery view: chips for games, compact thumbnail cards, and a large
//! frosted-style preview modal with inline playback and file actions.

use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::TimeZone;
use cutgut::ffmpeg;
use cutgut::media::{self, Clip};
use cutgut::plan::{AudioStreamInfo, VideoInfo};
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, FontId, Layout, Pos2, Rect, RichText, Sense,
    Stroke, TextureHandle, Vec2,
};

use crate::game_icons::{self, GameIcons};
use crate::i18n::{clip_count, t, Lang};
use crate::icons::{self, Icon};
use crate::keybinds::{Action, Keybinds};
use crate::library::Library;
use crate::player::{self, PlaybackRate, Player, PreviewSize, TrackMix};
use crate::scrub::ScrubCache;
use crate::settings::{ClipStorageLimitAction, SystemSettings};
use crate::still_preview::StillPreview;
use crate::theme::{self, Palette};
use crate::widgets::{self, BtnKind, Volume};

mod cache;
mod grid;
mod modals;
mod organize;
mod preview;
mod scan;
#[cfg(not(windows))]
pub(crate) use scan::{apply_sidecar_tracks as recorded_tracks, recorded_game};
mod usage;

#[cfg(test)]
mod tests;

use cache::{clip_info_workers, load_gallery_image, thumb_cache_path, thumbnail_workers};
use scan::{
    apply_category_order, apply_game_overrides, chip_insertion_index, group_games, move_group,
    scan_gallery,
};
#[allow(unused_imports)] // category_color is exercised via this path by tests
pub use usage::{category_color, clip_sidecar_path, CategoryUsage};
use usage::{clip_effective_size, format_bytes, storage_limit_bytes, usage_menu};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum Filter {
    #[default]
    All,
    Favorites,
    Imported,
    Output,
    Group(String),
}

/// A completed quick merge. `replace_original` is captured when the merge
/// starts, so changing the popover checkbox while FFmpeg runs cannot change
/// what happens to the source file.
#[derive(Clone, Debug)]
struct AudioMergeOutcome {
    original: PathBuf,
    output: PathBuf,
    replace_original: bool,
}

/// Whether a clip passes the text/tag/favorite part of the gallery filters.
///
/// Every comparison is case-insensitive: the search box matches the file
/// name, the tag filter needs *all* selected tags (AND), and favorites are
/// keyed by the clip's current path. The game/folder chip is applied by the
/// caller, which owns the `Filter` state.
pub(super) fn clip_matches_filters(
    clip: &Clip,
    library: &Library,
    search: &str,
    tag_filter: &BTreeSet<String>,
    favorites_only: bool,
) -> bool {
    if favorites_only && !library.favorites.contains(&clip.path) {
        return false;
    }
    let query = search.trim().to_lowercase();
    if !query.is_empty() && !clip.name().to_lowercase().contains(&query) {
        return false;
    }
    if !tag_filter.is_empty() {
        let Some(tags) = library.tags.get(&clip.path) else {
            return false;
        };
        let carries_all = tag_filter
            .iter()
            .all(|wanted| tags.iter().any(|known| known.eq_ignore_ascii_case(wanted)));
        if !carries_all {
            return false;
        }
    }
    true
}

/// How the gallery splits its clips into headed sections.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum GroupBy {
    /// One section per game / category.
    #[default]
    Game,
    /// One section per gallery folder (or per game folder inside a root).
    Folder,
    /// Videos and images.
    FileType,
    /// One section per recording day.
    Date,
    /// A single section with no heading.
    None,
}

impl GroupBy {
    pub const ALL: [Self; 5] = [
        Self::Game,
        Self::Folder,
        Self::FileType,
        Self::Date,
        Self::None,
    ];

    pub fn from_index(index: u8) -> Self {
        Self::ALL.get(index as usize).copied().unwrap_or_default()
    }

    pub fn index(self) -> u8 {
        Self::ALL.iter().position(|mode| *mode == self).unwrap_or(0) as u8
    }

    fn icon(self) -> Icon {
        match self {
            Self::Game => Icon::Gamepad,
            Self::Folder => Icon::Folder,
            Self::FileType => Icon::Film,
            Self::Date => Icon::Calendar,
            Self::None => Icon::Sort,
        }
    }

    fn label(self, lang: Lang) -> &'static str {
        match self {
            Self::Game => t(lang, "group_game"),
            Self::Folder => t(lang, "group_folder"),
            Self::FileType => t(lang, "group_type"),
            Self::Date => t(lang, "group_date"),
            Self::None => t(lang, "group_none"),
        }
    }
}

/// Thumbnail density of the grid, kept small so a row still shows a few clips.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum CardSize {
    Small,
    #[default]
    Medium,
    Large,
}

impl CardSize {
    pub const ALL: [Self; 3] = [Self::Small, Self::Medium, Self::Large];

    pub fn from_index(index: u8) -> Self {
        Self::ALL.get(index as usize).copied().unwrap_or_default()
    }

    pub fn index(self) -> u8 {
        Self::ALL.iter().position(|size| *size == self).unwrap_or(1) as u8
    }

    /// Target card width; the grid then fits as many columns as possible.
    fn target_width(self) -> f32 {
        match self {
            Self::Small => 150.0,
            Self::Medium => 204.0,
            Self::Large => 268.0,
        }
    }

    fn label(self, lang: Lang) -> &'static str {
        match self {
            Self::Small => t(lang, "card_small"),
            Self::Medium => t(lang, "card_medium"),
            Self::Large => t(lang, "card_large"),
        }
    }

    fn icon(self) -> Icon {
        match self {
            Self::Small => Icon::GridSmall,
            Self::Medium => Icon::GridMedium,
            Self::Large => Icon::GridLarge,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Default)]
enum SortBy {
    #[default]
    Date,
    Name,
    FileType,
    Size,
    Duration,
}

impl SortBy {
    const ALL: [Self; 5] = [
        Self::Date,
        Self::Name,
        Self::FileType,
        Self::Size,
        Self::Duration,
    ];

    fn index(self) -> u8 {
        Self::ALL.iter().position(|sort| *sort == self).unwrap_or(0) as u8
    }

    /// A small icon that identifies the criterion in the sort menu.
    fn icon(self) -> Option<Icon> {
        Some(match self {
            Self::Date => Icon::Calendar,
            Self::Name => Icon::Text,
            Self::FileType => Icon::Film,
            Self::Size => Icon::Storage,
            Self::Duration => Icon::Clock,
        })
    }

    fn label(self, lang: Lang) -> &'static str {
        match (self, lang) {
            (Self::Date, Lang::Pl) => "Data",
            (Self::Name, Lang::Pl) => "Nazwa",
            (Self::FileType, Lang::Pl) => "Typ pliku",
            (Self::Size, Lang::Pl) => "Rozmiar",
            (Self::Duration, Lang::Pl) => "Czas trwania",
            (Self::Date, Lang::En) => "Date",
            (Self::Name, Lang::En) => "Name",
            (Self::FileType, Lang::En) => "File type",
            (Self::Size, Lang::En) => "File size",
            (Self::Duration, Lang::En) => "Duration",
        }
    }
}

/// Orders any slice of clips (or clip references) by one criterion. Clips
/// without a value for the criterion always sink to the bottom, and the path
/// breaks ties so the order never flickers between equal entries.
fn sort_clips<T, K: Ord>(
    clips: &mut [T],
    descending: bool,
    path: impl Fn(&T) -> &Path,
    key: impl Fn(&T) -> Option<K>,
) {
    clips.sort_by_cached_key(|clip| {
        let value = key(clip);
        let missing = value.is_none();
        let order = if descending {
            (None, value.map(std::cmp::Reverse))
        } else {
            (value, None)
        };
        (missing, order, path(clip).to_path_buf())
    });
}

/// Applies a criterion and direction to a slice of clips or clip references,
/// so the per-group sort and the gallery-wide section order cannot drift.
fn sort_items<T>(
    sort_by: SortBy,
    descending: bool,
    durations: &HashMap<String, f64>,
    items: &mut [T],
    clip: impl Fn(&T) -> &Clip,
) {
    match sort_by {
        SortBy::Date => sort_clips(
            items,
            descending,
            |item| clip(item).path.as_path(),
            |item| recording_timestamp(clip(item)),
        ),
        SortBy::Name => sort_clips(
            items,
            descending,
            |item| clip(item).path.as_path(),
            |item| Some(clip(item).name().to_lowercase()),
        ),
        SortBy::FileType => sort_clips(
            items,
            descending,
            |item| clip(item).path.as_path(),
            |item| {
                let clip = clip(item);
                Some((
                    clip.path
                        .extension()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .to_ascii_lowercase(),
                    clip.name().to_lowercase(),
                ))
            },
        ),
        SortBy::Size => sort_clips(
            items,
            descending,
            |item| clip(item).path.as_path(),
            |item| Some(clip(item).size),
        ),
        SortBy::Duration => sort_clips(
            items,
            descending,
            |item| clip(item).path.as_path(),
            |item| {
                durations
                    .get(clip(item).path.to_string_lossy().as_ref())
                    .map(|seconds| (seconds * 1_000_000.0) as u64)
            },
        ),
    }
}

/// Recording time as a comparable timestamp: the stamp in the file name when
/// there is one, the file's modification time otherwise.
fn recording_timestamp(clip: &Clip) -> Option<i64> {
    recording_datetime(clip)
        .map(|date| date.and_utc().timestamp())
        .or_else(|| {
            chrono::Local
                .timestamp_opt(clip.mtime as i64, 0)
                .single()
                .map(|date| date.naive_local().and_utc().timestamp())
        })
}
struct ThumbMsg {
    clip: Clip,
    image: Option<egui::ColorImage>,
}

struct ClipInfoMsg {
    clip: Clip,
    info: Option<media::ClipInfo>,
}

/// What the user did with a gallery card this frame.
enum CardAction {
    None,
    Open,
    /// Dragged far enough to start an OS drag of the file out of the app.
    DragOut,
    /// Ctrl+click: add or remove this clip from the marked set.
    Mark,
    /// Shift+click: mark the range from the anchor to this clip.
    MarkRange,
    /// A row of the right-click menu was chosen.
    Menu(ClipCommand),
}

type Groups = Vec<(String, Vec<Clip>)>;
type GalleryScan = (Groups, HashSet<PathBuf>);

struct ScanUpdate {
    result: GalleryScan,
    finished: bool,
}

type GameCache = BTreeMap<PathBuf, (u64, u64, Option<String>)>;

#[derive(Clone, Copy)]
enum CacheMaintenanceRequest {
    Measure,
    Clean { max_bytes: u64, clear_all: bool },
}

impl CacheMaintenanceRequest {
    fn is_clear_all(self) -> bool {
        matches!(
            self,
            Self::Clean {
                clear_all: true,
                ..
            }
        )
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct CacheMaintenanceResult {
    after_bytes: u64,
}

/// While duration results are still arriving, rewrite the whole cache at
/// most this often instead of serializing it again for every frame batch.
const DURATION_CACHE_MIN_INTERVAL: Duration = Duration::from_secs(30);

/// Quiet period after the last duration change before a settled cache is
/// worth rewriting.
const DURATION_CACHE_SETTLE: Duration = Duration::from_millis(250);

/// How long the clip slide-in animation lasts.
const SLIDE_TIME: f32 = 0.26;

/// How long the fullscreen transport bar stays up after the mouse stops moving.
const FULLSCREEN_BAR_IDLE: f64 = 2.6;

/// Height of the fullscreen transport bar.
const FULLSCREEN_BAR_HEIGHT: f32 = 54.0;

/// Probed durations keyed by path, with the (mtime, size) they were probed at.
type DurationCache = BTreeMap<PathBuf, (u64, u64, f64)>;
type ClipInfoCache = BTreeMap<PathBuf, (u64, u64, media::ClipInfo)>;

/// Writes a JSON cache only when its serialized content changed. The temporary
/// file is in the destination directory, so publication is an atomic rename.
fn write_json_cache_if_changed<T: serde::Serialize>(
    path: &Path,
    value: &T,
) -> std::io::Result<bool> {
    use std::io::Write as _;

    let bytes = serde_json::to_vec(value)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
    if std::fs::read(path).is_ok_and(|old| old.as_slice() == bytes.as_slice()) {
        return Ok(false);
    }
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    temporary.as_file_mut().write_all(&bytes)?;
    temporary.as_file_mut().flush()?;
    temporary
        .persist(path)
        .map(|_| ())
        .map_err(|error| error.error)?;
    Ok(true)
}

/// How long the thumbnail takes to grow out of its card.
const ZOOM_TIME: f32 = 0.26;
/// The way back takes a little longer, so it reads as a glide rather than a snap.
const ZOOM_BACK_TIME: f32 = 0.34;

/// A thumbnail morphing between a gallery card and the preview picture.
/// What the "Assign to game" dialog is working on. The clip paths are captured
/// when the menu opens, so marking another card while the dialog is up cannot
/// change the selection underneath it.
#[derive(Clone)]
struct AssignGame {
    paths: Vec<PathBuf>,
    name: String,
    icon: Option<PathBuf>,
    clear_icon: bool,
    /// Whether the autocomplete list is open under the name field.
    suggestions_open: bool,
    /// Keyboard-highlighted suggestion row.
    highlight: usize,
    /// Scroll the highlighted row into view after an arrow key.
    scroll_to_highlight: bool,
}

struct ZoomAnim {
    /// Where the thumbnail starts (the card image) and where it goes.
    from: Rect,
    to: Rect,
    texture: Option<TextureHandle>,
    opened_at: f64,
    /// Set when the preview starts closing; the panel fades while the
    /// thumbnail flies back to `to`.
    closing: Option<f64>,
    /// True once the opening morph has landed: nothing is painted any more,
    /// but the card rect and the texture stay ready for the way back.
    settled: bool,
}

/// Persistent state of the "Move to…" sheet. Selecting a folder only sets
/// `destination`; the move runs when the footer action is confirmed.
#[derive(Clone)]
pub(super) struct MoveToState {
    pub paths: Vec<PathBuf>,
    pub folder_name: String,
    pub destination: Option<PathBuf>,
}

pub struct Gallery {
    /// Recording folders, with the primary folder first.
    dirs: Vec<String>,
    output_dir: PathBuf,
    show_output: bool,
    output_paths: HashSet<PathBuf>,
    groups: Groups,
    game_icons: GameIcons,
    filter: Filter,
    /// Custom tags the grid is narrowed to; a clip must carry every one of
    /// them (AND), compared case-insensitively.
    tag_filter: BTreeSet<String>,
    /// Clip whose tags are being edited, plus the tag buffer of the dialog.
    tag_edit: Option<(Vec<PathBuf>, String)>,
    /// Destination picker for "Move to…": the clips to move, the folder
    /// typed into the "new folder" field and the folder selected as the
    /// destination (kept across frames until Move is confirmed).
    move_to: Option<MoveToState>,
    /// Filter to return to when the active game chip is clicked again.
    filter_before_group: Filter,
    sort_by: SortBy,
    descending: bool,
    sort_dirty: bool,
    group_by: GroupBy,
    card_size: CardSize,
    library: Library,
    imported: Vec<Clip>,
    notice: Option<String>,
    backdrop: Option<TextureHandle>,
    search: String,
    filters_open: bool,
    /// The game chips are folded away: the row keeps the fixed filters and
    /// the active category only.
    groups_collapsed: bool,
    /// The user chose the folded state, so a scan must not override it.
    groups_touched: bool,
    scroll_anchor: f32,
    scroll_height: f32,
    scroll_pending: f32,
    reset_scroll: bool,
    textures: HashMap<String, TextureHandle>,
    /// Recency order of `textures`, least recently used first: hits move their
    /// key to the back, eviction takes from the front.
    texture_order: VecDeque<String>,
    /// Per-texture byte size (`w * h * 4`) backing the byte budget.
    texture_sizes: HashMap<String, usize>,
    texture_bytes_total: usize,
    thumb_pool: cache::WorkerPool<Clip, ThumbMsg>,
    thumb_pending: HashSet<(PathBuf, u64, u64)>,
    thumb_versions: HashMap<String, (u64, u64)>,
    thumb_cache_dir: PathBuf,
    thumb_cache_max_bytes: u64,
    texture_budget_bytes: usize,
    cache_maintenance_rx: Option<Receiver<CacheMaintenanceResult>>,
    cache_maintenance_active: Option<CacheMaintenanceRequest>,
    cache_maintenance_pending: Option<CacheMaintenanceRequest>,
    cache_usage_bytes: Option<u64>,
    /// Probed durations by path key; a version without a value means probing
    /// already failed for that exact file (so it is not retried).
    durations: HashMap<String, f64>,
    duration_pool: cache::WorkerPool<Clip, ClipInfoMsg>,
    duration_pending: HashSet<(PathBuf, u64, u64)>,
    duration_versions: HashMap<String, (u64, u64)>,
    duration_cache: DurationCache,
    duration_cache_file: PathBuf,
    clip_info_cache: ClipInfoCache,
    clip_info_cache_file: PathBuf,
    clip_infos: HashMap<String, media::ClipInfo>,
    duration_cache_dirty: bool,
    duration_cache_dirty_since: Option<Instant>,
    duration_cache_changed_at: Option<Instant>,
    duration_cache_persisted_at: Option<Instant>,
    scanned: bool,
    scan: Option<Receiver<ScanUpdate>>,
    /// Set when a scan is superseded (folder change, refresh, window closing) so
    /// its worker threads stop spawning ffprobe processes for a folder nobody is
    /// looking at any more.
    scan_cancel: Arc<AtomicBool>,
    ctx: egui::Context,
    open_on_scan: bool,
    assign_on_scan: bool,
    play_on_probe: bool,
    rename: Option<(String, String)>,
    /// Clips waiting for the delete confirmation.
    delete: Option<Vec<String>>,
    /// The game/category assignment dialog. `None` when it is closed.
    assign: Option<AssignGame>,
    edit_request: Option<String>,
    /// Position (seconds) the preview was on when "Edit in CutGut" was clicked,
    /// so the editor opens on the same frame.
    edit_position: f64,
    /// Clip to keep highlighted (e.g. just exported) until it is opened.
    highlight: Option<PathBuf>,
    /// Card focused by keyboard navigation (arrows/Home/End); ring-drawn in
    /// the grid and opened with Enter/Space.
    focused_clip: Option<PathBuf>,
    /// Scroll position (content y) of the highlighted card, once located.
    highlight_y: Option<f32>,
    /// Still need to scroll the grid to the highlighted card.
    highlight_scroll: bool,
    selected: Option<Clip>,
    frame_png: Option<std::sync::mpsc::Receiver<Result<PathBuf, String>>>,
    selected_info: Option<VideoInfo>,
    /// Clips marked for a bulk action (Ctrl+click, Shift+click, Ctrl+A).
    marked: Vec<PathBuf>,
    /// Where a Shift+click range starts.
    mark_anchor: Option<PathBuf>,
    player: Player,
    /// The shortcuts from settings, so a remap also drives the preview.
    keybinds: Keybinds,
    preview_tex: Option<TextureHandle>,
    playing: bool,
    playback_rate: PlaybackRate,
    /// Which of the opened clip's audio tracks the preview plays, by
    /// `audio_streams` order. `None` = every track (the preview mixes
    /// them); reset for each opened clip.
    preview_tracks: Option<Vec<bool>>,
    /// Per-track preview gains in percent (100 = recorded level),
    /// parallel to `preview_tracks`; reset for each opened clip.
    preview_track_gains: Option<Vec<f32>>,
    /// Whether the audio-track popover above the transport bar is open.
    tracks_popover_open: bool,
    /// Live rect of the tracks pill button in the transport bar; the
    /// popover anchors its right edge to this rect's right edge.
    tracks_button_rect: Option<Rect>,
    /// Rect the tracks popover occupied in the last frame; presses
    /// inside it never close the popover (or the modal).
    tracks_popover_rect: Option<Rect>,
    /// Result of a quick audio merge running on its own thread.
    audio_merge_rx: Option<Receiver<Result<AudioMergeOutcome, String>>>,
    audio_merging: bool,
    /// Opt-in replacement of the source after a successful merge. Always
    /// starts off; `start_audio_merge` captures and resets it for each run.
    replace_original_after_merge: bool,
    /// Result of a Discord-fit (10 MB) export running on its own thread;
    /// the finished file is copied to the clipboard when it lands.
    discord_rx: Option<Receiver<Result<PathBuf, String>>>,
    discord_exporting: bool,
    preview_press: widgets::PreviewPress,
    /// Speed badge that slides in from the top of the picture while it is held
    /// down (or right after the speed was picked from the menu).
    rate_osd: Option<(PlaybackRate, Instant)>,
    /// Held down: the badge stays until the button comes back up.
    rate_osd_held: bool,
    /// Card-to-screen zoom that plays when a clip is opened or closed.
    zoom: Option<ZoomAnim>,
    /// Live on-screen rect of every visible card, so closing the preview can
    /// send the thumbnail back exactly where it came from.
    card_rects: HashMap<PathBuf, Rect>,
    /// Rect the preview picture occupied in the last frame.
    picture_rect: Option<Rect>,
    /// Space reserved below the preview picture, measured from the
    /// last frame's control card: card height + trailing gap + slack.
    /// Starts at the plain transport's reserve and converges within
    /// a frame.
    preview_reserve_below: f32,
    /// Measured header-row height of the preview (title + buttons),
    /// fed back into the next frame's media fit so the header can stick
    /// directly above the picture.
    preview_header_h: f32,
    /// Bottom edge of the app's top bar in screen coordinates, recorded
    /// by `top_bar` every frame so the preview area can start exactly
    /// below it instead of covering it.
    top_bar_bottom: f32,
    /// Media position (seconds) of the frame that is/should be on screen.
    position: f64,
    duration: f64,
    /// True while the seek bar is being dragged.
    seeking: bool,
    /// Resume playback when the current seek finishes.
    seek_resume: bool,
    /// Transient play/pause feedback: `true` = paused (||), `false` = playing (>).
    flash: Option<(bool, Instant)>,
    probe: Option<Receiver<Result<VideoInfo, String>>>,
    still: StillPreview,
    /// Frames of the open clip, decoded once in parallel chunks: scrubbing the
    /// seek bar reads them from memory instead of starting a decoder per request.
    scrub: ScrubCache,
    /// Which cached frame is on screen, so a drag uploads only when it changes.
    preview_cached: Option<usize>,
    /// Last still request, so a drag does not spawn a decoder per pixel.
    last_frame_request: Option<(Instant, f64)>,
    backdrop_rx: Option<Receiver<Option<egui::ColorImage>>>,
    /// Time the preview modal appeared, used for the smooth zoom-in animation.
    modal_opened_at: Option<f64>,
    /// The preview asked for a fullscreen window, so closing it gives the frame back.
    preview_fullscreen: bool,
    /// Browser-style middle-click autoscroll of the grid: the anchor point
    /// the user middle-clicked and the scroll offset to continue from.
    /// The farther the pointer strays from the anchor, the faster it scrolls.
    /// A single quick click latches it on; pressing any mouse button
    /// while it runs stops it dead in place.
    autoscroll: Option<(Pos2, f32)>,
    /// Middle-button hold-to-pan of the grid (plain 1:1 drag): pointer y
    /// and scroll offset when the press started.
    pan: Option<(f32, f32)>,
    /// Glide velocity (pointer convention, px/s) after a pan flick
    /// release; decays with friction until it rests.
    pan_glide: Option<f32>,
    /// A middle press in flight: where and when it started, the grid
    /// offset then, and whether autoscroll was running (a click then
    /// only stops it instead of restarting it).
    middle_press: Option<(Pos2, f64, f32, bool)>,
    /// Game chip being dragged to reorder the category row: its name, the
    /// grab offset (pointer minus chip center) and the chip size.
    chip_drag: Option<(String, Vec2, Vec2)>,
    /// Previous frame's game chip rects, for drop-target maths.
    chip_rects: Vec<(String, Rect)>,
    /// Last known vertical scroll offset of the grid.
    grid_offset: f32,
    /// When the last clip change happened and which way it came from (-1 / +1),
    /// used for the slide-in animation.
    slide_at: Option<f64>,
    slide_dir: f32,
    /// Where the fullscreen transport bar sits, so hovering it keeps it visible.
    fullscreen_bar: Option<Rect>,
    /// Last time the pointer moved in a fullscreen preview.
    fullscreen_bar_shown: Option<f64>,
    volume: Volume,
    /// Volume just changed by the user; the app persists it in the settings file.
    volume_change: Option<f32>,
    /// Clips-folder storage limit pushed from settings (`0` = off); see
    /// `usage.rs`. Kept in sync by the app every frame, so edits in the
    /// settings window apply without a restart.
    storage_limit_gb: u32,
    storage_limit_action: ClipStorageLimitAction,
    /// The on/off switch behind the limit; while off the alert and
    /// the automatic cleanup stay completely inert, whatever the
    /// remembered budget is.
    storage_limit_enabled: bool,
    storage_clips_dir: String,
    /// Last on-disk snapshot of the clips folder (video files only, with
    /// real sizes/mtimes from `media::scan_gallery`), taken independently
    /// of the gallery scan so the limit also works while the window is in
    /// the tray and the gallery view was never opened.
    storage_snapshot: Vec<Clip>,
    /// Bytes the snapshot occupies, sidecars (`.cutgut.json`) included.
    storage_snapshot_used: u64,
    storage_snapshot_at: Option<Instant>,
    storage_snapshot_dirty: bool,
    /// The red alert should be on screen (over the limit and not
    /// silenced). It is only painted while the window is open and not
    /// minimized; otherwise the tray notification carries the news.
    storage_alert_pending: bool,
    /// Set once per crossing into the over-limit state; the app drains it
    /// to send a single tray balloon instead of one per frame.
    storage_notify_pending: bool,
    /// Snapshot usage at the moment the user pressed "Ignore"; the alert
    /// stays hidden until usage grows another 5 GB past it (or the app
    /// restarts, which clears this in-memory silence).
    storage_silenced_at: Option<u64>,
    /// Clips ticked in the alert's quick-pick lists.
    storage_selected: HashSet<PathBuf>,
}

/// The recorder's system safety track carries this exact title. It is
/// the full output mix — every app's sound summed — so matching on the
/// title is what lets the preview/export defaults avoid doubling:
/// that mix is already inside every per-app track.
pub(crate) fn is_system_mix_stream(stream: &AudioStreamInfo) -> bool {
    stream.title.trim().eq_ignore_ascii_case("System output")
}

/// Microphone tracks ("Microphone", or a device label like
/// "Mic (MCHOSE V9 PRO)") never overlap the system mix, so they do
/// not count as app tracks for the doubling rule.
fn is_microphone_stream(stream: &AudioStreamInfo) -> bool {
    let title = stream.title.trim().to_ascii_lowercase();
    title == "microphone" || title.starts_with("mic (") || title.starts_with("mic:")
}

/// A stream with its own sound source that the system mix also
/// contains (per-app process-loopback tracks, Discord, games).
fn is_app_stream(stream: &AudioStreamInfo) -> bool {
    !is_system_mix_stream(stream) && !is_microphone_stream(stream)
}

fn rename_with_retry(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut result = std::fs::rename(from, to);
    for _ in 1..RENAME_RETRIES {
        if result.is_ok() {
            return result;
        }
        std::thread::sleep(RENAME_RETRY_DELAY);
        result = std::fs::rename(from, to);
    }
    result
}

/// Copies through a temporary file in the destination directory and publishes
/// it with an atomic rename. The caller selects an unused destination, so a
/// failed copy never leaves a partial video or sidecar at its final path.
fn copy_file_atomic(src: &Path, dst: &Path) -> Result<(), String> {
    use std::io::Write as _;

    if dst.exists() {
        return Err(format!("destination already exists: {}", dst.display()));
    }
    let parent = dst
        .parent()
        .ok_or_else(|| format!("destination has no parent: {}", dst.display()))?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent)
        .map_err(|error| format!("could not create temporary file: {error}"))?;
    let mut input = std::fs::File::open(src)
        .map_err(|error| format!("could not open {}: {error}", src.display()))?;
    std::io::copy(&mut input, temporary.as_file_mut())
        .map_err(|error| format!("could not copy {}: {error}", src.display()))?;
    temporary
        .as_file_mut()
        .flush()
        .map_err(|error| format!("could not flush {}: {error}", src.display()))?;
    temporary
        .persist(dst)
        .map(|_| ())
        .map_err(|error| format!("could not publish {}: {}", dst.display(), error.error))?;
    Ok(())
}

fn remove_if_exists(path: &Path) {
    if path.exists() {
        let _ = std::fs::remove_file(path);
    }
}

fn try_move_clip_with_sidecar(src: &Path, dest_dir: &Path) -> Result<PathBuf, String> {
    let file_name = src
        .file_name()
        .ok_or_else(|| format!("source has no file name: {}", src.display()))?
        .to_string_lossy()
        .into_owned();
    let stem = src
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| file_name.clone());
    let extension = src
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    let mut target = dest_dir.join(&file_name);
    let mut counter = 2;
    // An orphaned destination sidecar is just as much a collision as an
    // existing video: never overwrite it while choosing the target name.
    while target != src && (target.exists() || clip_sidecar_path(&target).exists()) {
        target = dest_dir.join(format!("{stem} ({counter}){extension}"));
        counter += 1;
    }
    if target == src {
        return Ok(target);
    }

    let src_sidecar = clip_sidecar_path(src);
    if src_sidecar.exists() && !src_sidecar.is_file() {
        return Err(format!("sidecar is not a file: {}", src_sidecar.display()));
    }
    let has_sidecar = src_sidecar.is_file();
    let dst_sidecar = clip_sidecar_path(&target);

    // Fast path: same-volume renames are atomic individually. If the second
    // rename fails, put the video back before reporting the failure. Also
    // recognize the rare case where rename reported an error after moving the
    // file, so we do not start a duplicate copy from a missing source.
    let renamed = rename_with_retry(src, &target).is_ok();
    if renamed || (!src.exists() && target.exists()) {
        if has_sidecar {
            if let Err(error) = rename_with_retry(&src_sidecar, &dst_sidecar) {
                let video_restored = rename_with_retry(&target, src).is_ok();
                let sidecar_restored = !dst_sidecar.exists()
                    || (src_sidecar.exists()
                        || rename_with_retry(&dst_sidecar, &src_sidecar).is_ok());
                return Err(format!(
                    "sidecar rename failed: {error}; video restored: {video_restored}; sidecar restored: {sidecar_restored}"
                ));
            }
        }
        return Ok(target);
    }

    // Cross-volume fallback: publish both copies before removing either
    // source. Each destination is complete before the next step starts.
    if let Err(error) = copy_file_atomic(src, &target) {
        remove_if_exists(&target);
        return Err(format!("video copy failed: {error}"));
    }
    if has_sidecar {
        if let Err(error) = copy_file_atomic(&src_sidecar, &dst_sidecar) {
            remove_if_exists(&target);
            remove_if_exists(&dst_sidecar);
            return Err(format!("sidecar copy failed: {error}"));
        }
    }

    if let Err(error) = std::fs::remove_file(src) {
        if src.exists() {
            // The source is still intact, so removing the new copies restores
            // the exact pre-move state.
            remove_if_exists(&target);
            if has_sidecar {
                remove_if_exists(&dst_sidecar);
            }
            return Err(format!("could not remove source video: {error}"));
        }
        // Some filesystems can report an error after a successful remove.
        // Continue using the actual on-disk state rather than deleting the
        // only remaining copy.
    }

    if has_sidecar {
        if let Err(error) = std::fs::remove_file(&src_sidecar) {
            // The video is already gone. Restore both source files when
            // possible; if restoration fails, keep the destination copies as
            // backups instead of deleting the last good metadata.
            let video_restored = src.exists() || copy_file_atomic(&target, src).is_ok();
            let sidecar_restored =
                src_sidecar.exists() || copy_file_atomic(&dst_sidecar, &src_sidecar).is_ok();
            if video_restored && sidecar_restored {
                remove_if_exists(&target);
                remove_if_exists(&dst_sidecar);
            }
            return Err(format!(
                "could not remove source sidecar: {error}; video restored: {video_restored}; sidecar restored: {sidecar_restored}"
            ));
        }
    }
    Ok(target)
}

/// Moves a clip and its sidecar as one logical operation. Errors are logged
/// with the failing half and rollback status; `None` makes the existing move
/// dialog show its generic failure notice.
fn move_clip_with_sidecar(src: &Path, dest_dir: &Path) -> Option<PathBuf> {
    match try_move_clip_with_sidecar(src, dest_dir) {
        Ok(target) => Some(target),
        Err(error) => {
            crate::log::write(
                "gallery",
                format!(
                    "could not move {} to {}: {error}",
                    src.display(),
                    dest_dir.display()
                ),
            );
            None
        }
    }
}

/// Check the merged sibling before it can cause the source to be recycled.
/// The basic non-empty check is kept for ordinary merges; replacement also
/// requires a strict FFprobe result with the expected video and one AAC audio
/// stream. `probe_video_strict` already rejects missing video metadata and
/// invalid duration, so a successful result proves a playable video stream.
fn validate_merged_output(output: &Path, replace_original: bool) -> Result<(), String> {
    let metadata =
        std::fs::metadata(output).map_err(|_| "merged file was not created".to_string())?;
    if !metadata.is_file() || metadata.len() == 0 {
        return Err("merged file was not created".to_string());
    }
    if replace_original {
        let info = media::probe_video_strict(&output.to_string_lossy())?;
        let audio = info.audio_streams.first();
        if info.codec.trim().is_empty()
            || audio.is_none_or(|stream| {
                stream.codec.trim().is_empty()
                    || !stream.codec.eq_ignore_ascii_case("aac")
                    || stream.channels == 0
            })
            || info.audio_streams.len() != 1
        {
            return Err(
                "merged file must contain one video stream and one AAC audio stream".into(),
            );
        }
    }
    Ok(())
}

/// Write a manifest for the merged sibling, or remove a stale one when the
/// source had no manifest. The source manifest is left alone here; the caller
/// recycles it only after the source video has been recycled successfully.
fn write_merged_sidecar(original: &Path, output: &Path) -> Result<(), String> {
    let source = clip_sidecar_path(original);
    let destination = clip_sidecar_path(output);
    if !source.is_file() {
        if destination.is_file() {
            std::fs::remove_file(&destination)
                .map_err(|error| format!("could not remove stale merged manifest: {error}"))?;
        }
        return Ok(());
    }

    let bytes =
        std::fs::read(&source).map_err(|error| format!("could not read clip manifest: {error}"))?;
    let manifest: cutgut::clipcap::ClipManifest = serde_json::from_slice(&bytes)
        .map_err(|error| format!("could not parse clip manifest: {error}"))?;
    let text = serde_json::to_string_pretty(&cutgut::clipcap::merged_manifest(&manifest))
        .map_err(|error| format!("could not serialize merged manifest: {error}"))?;

    // Write beside the destination and atomically replace it, rather than
    // leaving a partial JSON file or a missing sidecar during the update.
    use std::io::Write as _;
    let parent = destination
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut temporary = tempfile::NamedTempFile::new_in(parent)
        .map_err(|error| format!("could not create merged manifest temporary file: {error}"))?;
    temporary
        .as_file_mut()
        .write_all(text.as_bytes())
        .map_err(|error| format!("could not write merged manifest: {error}"))?;
    temporary
        .as_file_mut()
        .flush()
        .map_err(|error| format!("could not flush merged manifest: {error}"))?;
    temporary
        .persist(&destination)
        .map(|_| ())
        .map_err(|error| format!("could not finalize merged manifest: {}", error.error))?;
    Ok(())
}

/// Replace the source only after `validate_merged_output` has succeeded. The
/// original video is always sent to the desktop recycle bin, never permanently
/// deleted. Its sidecar is metadata, so if recycling it is unavailable we fall
/// back to removing just that sidecar to avoid leaving stale track roles.
fn replace_original_with_merged(original: &Path, output: &Path) -> Result<(), String> {
    write_merged_sidecar(original, output)?;
    if !ffmpeg::recycle_path(&original.to_string_lossy()) {
        return Err("could not move the original clip to the Recycle Bin".into());
    }

    let sidecar = clip_sidecar_path(original);
    if sidecar.is_file() && !ffmpeg::recycle_path(&sidecar.to_string_lossy()) {
        if let Err(error) = std::fs::remove_file(&sidecar) {
            crate::log::write(
                "gallery",
                format!(
                    "merged sidecar cleanup failed {}: {error}",
                    sidecar.display()
                ),
            );
        }
    }
    Ok(())
}

/// Default ticked tracks for a freshly opened clip: everything on,
/// except the system safety mix when the clip also has per-app
/// tracks — those already carry the same sound, so mixing the safety
/// track in would play every app twice. System-only clips (system +
/// microphone) keep the mix ticked: it is their only app sound.
pub(crate) fn default_track_selection(streams: &[AudioStreamInfo]) -> Vec<bool> {
    let has_app = streams.iter().any(is_app_stream);
    streams
        .iter()
        .map(|stream| !(has_app && is_system_mix_stream(stream)))
        .collect()
}

/// True when `selection` mixes the system safety track together with
/// at least one app track — the combination that doubles app sounds
/// in the preview mix (and in a merged sibling).
pub(crate) fn selection_doubles_system(streams: &[AudioStreamInfo], selection: &[bool]) -> bool {
    if selection.len() != streams.len() {
        return false;
    }
    let system_on = streams
        .iter()
        .zip(selection)
        .any(|(stream, on)| *on && is_system_mix_stream(stream));
    let app_on = streams
        .iter()
        .zip(selection)
        .any(|(stream, on)| *on && is_app_stream(stream));
    system_on && app_on
}

/// What a track row represents: the app (or source) behind the stream,
/// decided from its title alone — that is all the probe keeps.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum TrackKind {
    System,
    Microphone,
    Discord,
    Chrome,
    Spotify,
    /// A game or any other titled app, keyed by the name `GameIcons`
    /// resolves art for ("Overwatch" arrives as "Overwatch 2").
    App(String),
    /// An untitled stream: only its codec label is known.
    Generic,
}

pub(crate) fn track_kind(stream: &AudioStreamInfo) -> TrackKind {
    if is_system_mix_stream(stream) {
        return TrackKind::System;
    }
    if is_microphone_stream(stream) {
        return TrackKind::Microphone;
    }
    let title = stream.title.trim();
    if title.is_empty() {
        return TrackKind::Generic;
    }
    let lower = title.to_ascii_lowercase();
    if lower == "discord" {
        TrackKind::Discord
    } else if lower.contains("chrome") {
        TrackKind::Chrome
    } else if lower.contains("spotify") {
        TrackKind::Spotify
    } else {
        TrackKind::App(game_icons::game_name(title).to_owned())
    }
}

impl Gallery {
    /// The colour a track row wears: the brand/dominant colour of the
    /// app behind it (the art's own dominant colour for games).
    pub(crate) fn track_dominant_color(&self, stream: &AudioStreamInfo) -> Color32 {
        match track_kind(stream) {
            TrackKind::System => Color32::from_rgb(31, 111, 186),
            TrackKind::Microphone => Color32::from_rgb(229, 72, 77),
            TrackKind::Discord => Color32::from_rgb(88, 101, 242),
            TrackKind::Chrome => Color32::from_rgb(66, 133, 244),
            TrackKind::Spotify => Color32::from_rgb(29, 185, 84),
            TrackKind::App(name) => self.game_icons.tile_color(&name),
            TrackKind::Generic => Color32::from_rgb(80, 90, 105),
        }
    }

    /// The icon faces used outside the gallery (recording settings):
    /// the same cache the recorder fills with native exe icons.
    pub(crate) fn game_icons(&self) -> &GameIcons {
        &self.game_icons
    }

    /// The app's native exe icon, when the recorder has cached one.
    /// Returns whether anything was painted.
    pub(crate) fn paint_app_icon(&self, painter: &egui::Painter, name: &str, rect: Rect) -> bool {
        self.game_icons.paint_app_if_present(painter, name, rect)
    }

    /// Same tile, but the stroke glyphs (mic / system output / generic)
    /// are drawn in `glyph_color` instead of the track's dominant
    /// colour; brand logos and game art keep their own colours. The
    /// recorder's native exe icon wins over every glyph/art variant.
    pub(crate) fn paint_track_icon_styled(
        &self,
        painter: &egui::Painter,
        stream: &AudioStreamInfo,
        rect: Rect,
        glyph_color: Color32,
    ) {
        match track_kind(stream) {
            TrackKind::System => icons::paint(painter, Icon::Speaker, rect, glyph_color, 1.6),
            TrackKind::Microphone => icons::paint(painter, Icon::Mic, rect, glyph_color, 1.6),
            TrackKind::Discord => {
                if !self.paint_app_icon(painter, "Discord", rect) {
                    icons::paint(painter, Icon::Discord, rect, glyph_color, 1.6);
                }
            }
            TrackKind::Chrome => {
                if !self.paint_app_icon(painter, "Chrome", rect) {
                    icons::paint(painter, Icon::Chrome, rect, glyph_color, 1.6);
                }
            }
            TrackKind::Spotify => {
                if !self.paint_app_icon(painter, "Spotify", rect) {
                    icons::paint(painter, Icon::Spotify, rect, glyph_color, 1.6);
                }
            }
            TrackKind::App(name) => {
                // The cache is keyed by exe stem, which the raw track
                // title carries even when `game_name` renamed the app.
                if !self.paint_app_icon(painter, &name, rect)
                    && !self
                        .game_icons
                        .paint_app_if_present(painter, stream.title.trim(), rect)
                {
                    self.game_icons.paint(painter, &name, rect);
                }
            }
            TrackKind::Generic => icons::paint(painter, Icon::Audio, rect, glyph_color, 1.6),
        }
    }
}

impl Gallery {
    #[cfg(test)]
    pub fn new(dirs: Vec<String>, ctx: egui::Context) -> Self {
        Self::new_with_system(dirs, ctx, SystemSettings::default())
    }

    pub fn new_with_system(dirs: Vec<String>, ctx: egui::Context, system: SystemSettings) -> Self {
        let thumb_cache_dir = media::get_temp_dir().join("gallery_cache");
        let _ = cache::clean_thumbnail_cache_with_budget(
            &thumb_cache_dir,
            system.thumbnail_cache_bytes(),
        );
        let thumb_pool = thumbnail_workers(
            &thumb_cache_dir,
            &ctx,
            system.gallery_workers.thumbnail_workers(),
        );
        let duration_pool = clip_info_workers(&ctx, system.gallery_workers.media_info_workers());
        let duration_cache_file = thumb_cache_dir.join("durations.json");
        let duration_cache: DurationCache = std::fs::read(&duration_cache_file)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let clip_info_cache_file = thumb_cache_dir.join("clip_info.json");
        let clip_info_cache: ClipInfoCache = std::fs::read(&clip_info_cache_file)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let library = Library::load_with_roots(dirs.iter().map(PathBuf::from).collect::<Vec<_>>());
        let _ = library.migrate_clip_meta();
        let mut game_icons = GameIcons::new(&ctx);
        game_icons.load_custom(&ctx, &library.game_icons);
        Self {
            dirs,
            output_dir: PathBuf::new(),
            show_output: true,
            output_paths: Default::default(),
            groups: Vec::new(),
            game_icons,
            filter: Filter::All,
            tag_filter: BTreeSet::new(),
            tag_edit: None,
            move_to: None,
            filter_before_group: Filter::All,
            sort_by: SortBy::Date,
            group_by: GroupBy::default(),
            card_size: CardSize::default(),
            descending: true,
            sort_dirty: true,
            library,
            imported: Vec::new(),
            notice: None,
            backdrop: None,
            search: String::new(),
            filters_open: true,
            groups_collapsed: false,
            groups_touched: false,
            scroll_anchor: 0.0,
            scroll_height: 0.0,
            scroll_pending: 0.0,
            reset_scroll: false,
            textures: HashMap::new(),
            texture_order: VecDeque::new(),
            texture_sizes: HashMap::new(),
            texture_bytes_total: 0,
            thumb_pool,
            thumb_pending: HashSet::new(),
            thumb_versions: HashMap::new(),
            thumb_cache_dir,
            thumb_cache_max_bytes: system.thumbnail_cache_bytes(),
            texture_budget_bytes: system.gpu_texture_budget_bytes(),
            cache_maintenance_rx: None,
            cache_maintenance_active: None,
            cache_maintenance_pending: None,
            cache_usage_bytes: None,
            durations: HashMap::new(),
            duration_pool,
            duration_pending: HashSet::new(),
            duration_versions: HashMap::new(),
            duration_cache,
            duration_cache_file,
            clip_info_cache,
            clip_info_cache_file,
            clip_infos: HashMap::new(),
            duration_cache_dirty: false,
            duration_cache_dirty_since: None,
            duration_cache_changed_at: None,
            duration_cache_persisted_at: None,
            scanned: false,
            scan: None,
            scan_cancel: Arc::new(AtomicBool::new(false)),
            ctx: ctx.clone(),
            open_on_scan: false,
            assign_on_scan: false,
            play_on_probe: false,
            rename: None,
            delete: None,
            assign: None,
            edit_request: None,
            edit_position: 0.0,
            highlight: None,
            focused_clip: None,
            highlight_y: None,
            highlight_scroll: false,
            selected: None,
            frame_png: None,
            selected_info: None,
            marked: Vec::new(),
            mark_anchor: None,
            player: Player::new(ctx.clone()),
            keybinds: Keybinds::default(),
            preview_tex: None,
            playing: false,
            playback_rate: PlaybackRate::default(),
            preview_tracks: None,
            preview_track_gains: None,
            tracks_popover_open: false,
            tracks_button_rect: None,
            tracks_popover_rect: None,
            audio_merge_rx: None,
            audio_merging: false,
            replace_original_after_merge: false,
            discord_rx: None,
            discord_exporting: false,
            preview_press: widgets::PreviewPress::default(),
            rate_osd: None,
            rate_osd_held: false,
            zoom: None,
            card_rects: HashMap::new(),
            picture_rect: None,
            preview_reserve_below: 78.0,
            preview_header_h: 48.0,
            top_bar_bottom: 0.0,
            position: 0.0,
            duration: 0.0,
            seeking: false,
            seek_resume: false,
            flash: None,
            probe: None,
            still: StillPreview::new(ctx),
            scrub: ScrubCache::default(),
            preview_cached: None,
            last_frame_request: None,
            backdrop_rx: None,
            modal_opened_at: None,
            preview_fullscreen: false,
            autoscroll: None,
            pan: None,
            pan_glide: None,
            middle_press: None,
            chip_drag: None,
            chip_rects: Vec::new(),
            grid_offset: 0.0,
            slide_at: None,
            slide_dir: 1.0,
            fullscreen_bar: None,
            fullscreen_bar_shown: None,
            volume: Volume::default(),
            volume_change: None,
            storage_limit_gb: 0,
            storage_limit_action: ClipStorageLimitAction::default(),
            storage_limit_enabled: true,
            storage_clips_dir: String::new(),
            storage_snapshot: Vec::new(),
            storage_snapshot_used: 0,
            storage_snapshot_at: None,
            storage_snapshot_dirty: true,
            storage_alert_pending: false,
            storage_notify_pending: false,
            storage_silenced_at: None,
            storage_selected: HashSet::new(),
        }
    }

    /// Applies the persisted preview volume (0–100) to this gallery.
    pub fn set_volume(&mut self, percent: f32) {
        self.volume.set_percent(percent);
        self.player.set_volume(self.volume.percent());
    }

    /// Returns a volume the user just picked, so it can be saved.
    pub fn take_volume_change(&mut self) -> Option<f32> {
        self.volume_change.take()
    }

    /// Applies the System tab's storage, GPU and worker preferences. A lower
    /// thumbnail limit schedules maintenance on a worker instead of scanning
    /// and deleting files on the UI thread.
    pub fn set_system_settings(&mut self, system: SystemSettings) {
        let previous_cache_limit = self.thumb_cache_max_bytes;
        self.thumb_cache_max_bytes = system.thumbnail_cache_bytes();
        self.texture_budget_bytes = system.gpu_texture_budget_bytes();
        self.thumb_pool
            .set_active(system.gallery_workers.thumbnail_workers());
        self.duration_pool
            .set_active(system.gallery_workers.media_info_workers());
        if self.thumb_cache_max_bytes != previous_cache_limit
            && (self.cache_maintenance_rx.is_some()
                || self.thumb_cache_max_bytes < previous_cache_limit)
        {
            // Replace an older pending limit as well as starting cleanup for
            // a decrease. This keeps rapid 512 -> 128 -> 1024 changes correct.
            self.request_cache_maintenance(CacheMaintenanceRequest::Clean {
                max_bytes: self.thumb_cache_max_bytes,
                clear_all: false,
            });
        }
    }

    pub fn thumbnail_cache_usage(&self) -> Option<u64> {
        self.cache_usage_bytes
    }

    pub fn cache_maintenance_running(&self) -> bool {
        self.cache_maintenance_rx.is_some()
    }

    pub fn request_thumbnail_cache_measure(&mut self) {
        self.request_cache_maintenance(CacheMaintenanceRequest::Measure);
    }

    pub fn clear_thumbnail_cache(&mut self) {
        self.request_cache_maintenance(CacheMaintenanceRequest::Clean {
            max_bytes: 0,
            clear_all: true,
        });
    }

    fn request_cache_maintenance(&mut self, request: CacheMaintenanceRequest) {
        if self.cache_maintenance_rx.is_none() {
            self.start_cache_maintenance(request);
            return;
        }

        let active_clear = self
            .cache_maintenance_active
            .is_some_and(CacheMaintenanceRequest::is_clear_all);
        if active_clear {
            // A clear-all already satisfies every weaker request. Do not leave
            // a lesser pending cleanup behind it.
            self.cache_maintenance_pending = None;
            return;
        }
        if request.is_clear_all() {
            self.cache_maintenance_pending = Some(request);
            return;
        }
        let pending_clear = self
            .cache_maintenance_pending
            .is_some_and(CacheMaintenanceRequest::is_clear_all);
        if pending_clear || matches!(request, CacheMaintenanceRequest::Measure) {
            // The active/pending operation will publish a fresh counter too.
            return;
        }
        // The newest limit wins over an older pending limit-based cleanup.
        self.cache_maintenance_pending = Some(request);
    }

    fn start_cache_maintenance(&mut self, request: CacheMaintenanceRequest) {
        let (tx, rx) = mpsc::channel();
        self.cache_maintenance_rx = Some(rx);
        self.cache_maintenance_active = Some(request);
        let cache = self.thumb_cache_dir.clone();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let before = cache::thumbnail_cache_usage(&cache);
            let after = match request {
                CacheMaintenanceRequest::Measure => before,
                CacheMaintenanceRequest::Clean {
                    max_bytes,
                    clear_all,
                } => {
                    if clear_all {
                        let _ = cache::clear_thumbnail_cache(&cache);
                    } else {
                        let _ = cache::clean_thumbnail_cache_with_budget(&cache, max_bytes);
                    }
                    cache::thumbnail_cache_usage(&cache)
                }
            };
            let _ = tx.send(CacheMaintenanceResult { after_bytes: after });
            ctx.request_repaint();
        });
    }

    /// Receives cache measurements/cleanup results without doing filesystem
    /// work on the UI thread. The app calls this even while Settings is open
    /// over the editor, so the counter can finish updating in the background.
    pub fn poll_cache_maintenance(&mut self, ctx: &egui::Context) {
        let Some(rx) = &self.cache_maintenance_rx else {
            return;
        };
        match rx.try_recv() {
            Ok(result) => {
                self.cache_maintenance_rx = None;
                self.cache_maintenance_active = None;
                self.cache_usage_bytes = Some(result.after_bytes);
                if let Some(request) = self.cache_maintenance_pending.take() {
                    self.start_cache_maintenance(request);
                }
                ctx.request_repaint();
            }
            Err(TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(60));
            }
            Err(TryRecvError::Disconnected) => {
                self.cache_maintenance_rx = None;
                self.cache_maintenance_active = None;
                if let Some(request) = self.cache_maintenance_pending.take() {
                    self.start_cache_maintenance(request);
                }
            }
        }
    }

    /// Every folder the gallery scans; the first one is the primary folder.
    pub fn set_dirs(&mut self, dirs: Vec<String>) {
        let changed = self.dirs != dirs;
        self.dirs = dirs;
        self.sync_meta_roots();
        if changed || (!self.scanned && self.scan.is_none()) {
            self.reset_scroll = true;
            self.reload();
        }
    }

    pub fn set_output_dir(&mut self, dir: &str, show_output: bool) {
        let dir = PathBuf::from(dir);
        if self.output_dir != dir || self.show_output != show_output {
            self.output_dir = dir;
            self.show_output = show_output;
            self.sync_meta_roots();
            if !show_output && self.filter == Filter::Output {
                self.filter = Filter::All;
            }
            if !show_output && self.filter_before_group == Filter::Output {
                self.filter_before_group = Filter::All;
            }
            if self.scanned || self.scan.is_some() {
                self.reload();
            }
        }
    }

    pub fn source_game(&self, path: &Path) -> Option<String> {
        if let Some(game) = self.library.export_games.get(path) {
            return Some(game.clone());
        }
        if let Some(clip) = self
            .groups
            .iter()
            .flat_map(|(_, clips)| clips)
            .find(|clip| clip.path == path)
        {
            return (clip.group != OUTPUT_GROUP).then(|| clip.group.clone());
        }
        if let Some(folder) = self
            .dirs
            .iter()
            .find_map(|root| path.strip_prefix(root).ok()?.parent()?.iter().next())
        {
            return Some(game_icons::game_name(&folder.to_string_lossy()).to_owned());
        }
        let stem = path.file_stem()?.to_str()?;
        dated_name(stem).map(|(name, _)| game_icons::game_name(name).to_owned())
    }

    pub fn open_preview_path(&mut self, path: &Path) {
        let found = self.all_clips().find(|clip| clip.path == path).cloned();
        if let Some(clip) = found {
            self.open_clip(&clip);
        }
    }

    pub fn clip_info(&self, path: &Path) -> Option<media::ClipInfo> {
        self.clip_infos
            .get(path.to_string_lossy().as_ref())
            .cloned()
            .or_else(|| {
                self.clip_info_cache
                    .get(path)
                    .map(|(_, _, info)| info.clone())
            })
    }

    pub fn set_clip_info(&mut self, path: &Path, info: media::ClipInfo) {
        self.clip_infos
            .insert(path.to_string_lossy().into_owned(), info.clone());
        // mtime/size unknown here; best-effort cache update is skipped.
    }

    pub fn thumb_cache_path_for(&self, clip: &media::Clip) -> PathBuf {
        cache::thumb_cache_path(&self.thumb_cache_dir, clip)
    }

    pub fn export_finished(&mut self, path: PathBuf, game: Option<String>, lang: Lang) {
        // Keep the fresh export highlighted until the user opens it, and make
        // sure the current filter/search cannot hide it.
        if self.show_output {
            self.highlight = Some(path.clone());
            self.highlight_y = None;
            self.highlight_scroll = true;
            self.filter = Filter::All;
            self.search.clear();
        }
        if let Some(game) = game {
            let mut library = self.library.clone();
            library.export_games.insert(path, game);
            if !self.store_library(library.clone(), lang) {
                self.library = library;
            }
        }
        self.start_scan();
    }

    /// Test/screenshot helper: open the assignment dialog for the first clip
    /// once the scan lands. Not shown in the UI.
    pub fn set_assign_on_scan(&mut self) {
        self.assign_on_scan = true;
    }

    fn assign_first(&mut self) {
        let clip = self.all_clips().next().cloned();
        if let Some(clip) = clip {
            self.open_assign(&clip);
        }
    }

    /// Whether the folder scan has delivered its first full list.
    pub fn scan_done(&self) -> bool {
        self.scanned && self.scan.is_none()
    }

    pub fn open_first(&mut self) {
        if self.scan.is_some() {
            self.open_on_scan = true;
            return;
        }
        let clip = self
            .groups
            .first()
            .and_then(|(_, clips)| clips.first())
            .or_else(|| self.imported.first())
            .cloned();
        if let Some(clip) = clip {
            self.open_clip(&clip);
        }
    }

    pub fn play_selected(&mut self) {
        if self.scan.is_some() || self.probe.is_some() {
            self.play_on_probe = true;
        } else if self.selected_info.is_some() && !self.playing {
            self.toggle_play();
        }
    }

    /// The path the user asked to edit, plus the preview position (seconds) it
    /// was on, so the editor opens on the same frame.
    pub fn take_edit(&mut self) -> Option<(String, f64)> {
        let path = self.edit_request.take()?;
        Some((path, std::mem::take(&mut self.edit_position)))
    }

    pub fn take_notice(&mut self) -> Option<String> {
        self.notice.take()
    }

    pub fn import_dialog(&mut self, lang: Lang) {
        if let Some(paths) = rfd::FileDialog::new()
            .set_title(t(lang, "import_clips"))
            .add_filter(t(lang, "media_files"), media::VIDEO_EXTS)
            .pick_files()
        {
            self.import(paths, lang);
        }
    }

    pub fn import(&mut self, paths: Vec<PathBuf>, lang: Lang) {
        let scanned: std::collections::HashSet<_> = self
            .groups
            .iter()
            .flat_map(|(_, clips)| clips.iter().map(|clip| &clip.path))
            .collect();
        let mut library = self.library.clone();
        let mut added = false;
        for path in paths {
            if let Some(clip) = Clip::from_video_path(&path, "") {
                if !scanned.contains(&clip.path) {
                    added |= library.imported.insert(clip.path);
                }
            } else {
                self.notice = Some(format!(
                    "{} · {}",
                    t(lang, "import_problem"),
                    path.display()
                ));
            }
        }
        if added && self.store_library(library, lang) {
            self.filter = Filter::Imported;
            self.search.clear();
            self.reset_scroll = true;
            self.reload();
        }
    }

    fn store_library(&mut self, library: Library, lang: Lang) -> bool {
        if library.save().is_err() {
            self.notice = Some(t(lang, "library_problem").to_owned());
            return false;
        }
        self.library = library;
        true
    }

    fn toggle_favorite(&mut self, path: &Path, lang: Lang) {
        let mut library = self.library.clone();
        if !library.favorites.remove(path) {
            library.favorites.insert(path.to_path_buf());
        }
        self.store_library(library, lang);
    }

    pub fn marked_count(&self) -> usize {
        self.marked.len()
    }

    /// Drops the marks; returns `true` when there was something to clear, so the
    /// caller can let Escape clear a selection instead of leaving the gallery.
    pub fn clear_marks(&mut self) -> bool {
        let had = !self.marked.is_empty();
        self.marked.clear();
        self.mark_anchor = None;
        had
    }

    fn is_marked(&self, path: &Path) -> bool {
        self.marked.iter().any(|marked| marked == path)
    }

    fn toggle_mark(&mut self, path: &Path) {
        match self.marked.iter().position(|marked| marked == path) {
            Some(index) => {
                self.marked.remove(index);
            }
            None => self.marked.push(path.to_path_buf()),
        }
        self.mark_anchor = Some(path.to_path_buf());
    }

    /// Marks every clip between the anchor and `path`, in display order.
    fn mark_range(&mut self, path: &Path, lang: Lang) {
        let order: Vec<PathBuf> = self
            .sections(lang)
            .iter()
            .flat_map(|section| section.clips.iter().map(|clip| clip.path.clone()))
            .collect();
        let Some(target) = order.iter().position(|candidate| candidate == path) else {
            return;
        };
        let anchor = self
            .mark_anchor
            .as_ref()
            .and_then(|anchor| order.iter().position(|candidate| candidate == anchor))
            .unwrap_or(target);
        let (from, to) = if anchor <= target {
            (anchor, target)
        } else {
            (target, anchor)
        };
        self.marked = order[from..=to].to_vec();
        self.mark_anchor = Some(path.to_path_buf());
    }

    /// Ctrl+A: mark everything the current filter and search show.
    pub fn mark_all(&mut self, lang: Lang) {
        self.marked = self
            .sections(lang)
            .iter()
            .flat_map(|section| section.clips.iter().map(|clip| clip.path.clone()))
            .collect();
        self.mark_anchor = self.marked.first().cloned();
    }

    fn marked_clips(&self) -> Vec<Clip> {
        self.all_clips()
            .filter(|clip| self.is_marked(&clip.path))
            .cloned()
            .collect()
    }

    pub fn has_modal(&self) -> bool {
        self.selected.is_some()
            || self.rename.is_some()
            || self.delete.is_some()
            || self.assign.is_some()
            || self.tag_edit.is_some()
            || self.move_to.is_some()
            // The storage alert is a modal too: grid scrolling/keyboard
            // navigation stays out of the way while it is up.
            || self.storage_alert_pending
    }

    pub fn stop_all(&mut self) {
        self.stop_playback();
    }

    pub fn release_source(&mut self, path: &Path) {
        if self.selected.as_ref().is_some_and(|clip| clip.path == path) {
            self.close_modal();
        }
    }

    pub fn clip_removed(&mut self, path: &Path, lang: Lang) {
        self.clips_removed(&[path.to_path_buf()], lang);
    }

    /// Drops clips that are gone from disk - their library entries and the
    /// open preview - and rescans once for all of them.
    pub fn clips_removed(&mut self, paths: &[PathBuf], lang: Lang) {
        if paths.is_empty() {
            return;
        }
        for path in paths {
            if self.highlight.as_deref() == Some(path.as_path()) {
                self.highlight = None;
                self.highlight_y = None;
                self.highlight_scroll = false;
            }
            self.release_source(path);
        }
        if self
            .selected
            .as_ref()
            .is_some_and(|clip| paths.iter().any(|path| path == &clip.path))
        {
            self.close_modal();
        }
        let mut library = self.library.clone();
        for path in paths {
            library.replace_path(path, None);
        }
        if !self.store_library(library.clone(), lang) {
            self.library = library;
        }
        self.start_scan();
    }

    /// Whoever closed the preview (button, Escape, view switch), the window frame
    /// comes back once no clip is open any more. Called every frame by the app.
    pub fn sync_window(&mut self, ctx: &egui::Context) {
        if self.preview_fullscreen && self.selected.is_none() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
            self.preview_fullscreen = false;
        }
    }

    pub fn close_modal(&mut self) {
        if self.preview_press.cancel() {
            self.playback_rate = PlaybackRate::Normal;
        }
        self.stop_playback();
        self.selected = None;
        self.selected_info = None;
        self.preview_tex = None;
        self.backdrop = None;
        self.rename = None;
        self.delete = None;
        self.flash = None;
        self.rate_osd = None;
        self.rate_osd_held = false;
        self.tracks_popover_open = false;
        self.tracks_button_rect = None;
        self.tracks_popover_rect = None;
        self.probe = None;
        self.still.clear();
        self.scrub.clear();
        self.preview_cached = None;
        self.last_frame_request = None;
        self.backdrop_rx = None;
        self.modal_opened_at = None;
        self.slide_at = None;
        self.fullscreen_bar = None;
        self.fullscreen_bar_shown = None;
        self.open_on_scan = false;
        self.play_on_probe = false;
        self.zoom = None;
        self.picture_rect = None;
        self.card_rects.clear();
    }

    /// Saves the frame currently on screen as a PNG, reusing the same
    /// FFmpeg helper as the editor (no duplicated command).
    pub fn save_frame_png(&mut self, lang: Lang) {
        let Some(clip) = self.selected.clone() else {
            return;
        };
        if self.frame_png.is_some() {
            return;
        }
        let path = clip.path.clone();
        let time = self.current_position();
        let base = path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        let name = format!("{base} - {time:.2}s");
        let output_dir = self.output_dir.clone();
        let ctx = self.ctx.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        self.frame_png = Some(rx);
        std::thread::spawn(move || {
            let out = cutgut::media::generate_output_filepath(
                &output_dir.to_string_lossy(),
                &name,
                ".png",
            );
            let result = cutgut::media::extract_frame_png(
                &path.to_string_lossy(),
                time,
                &out.to_string_lossy(),
                None,
            );
            let _ = tx.send(result);
            ctx.request_repaint();
        });
        let _ = lang;
    }

    /// Polls the in-flight PNG capture and surfaces a toast like the editor.
    pub fn poll_frame_png(&mut self, lang: Lang) {
        let Some(rx) = &self.frame_png else { return };
        match rx.try_recv() {
            Ok(result) => {
                self.frame_png = None;
                match result {
                    Ok(path) => {
                        self.reload();
                        self.notice = Some(format!(
                            "{} · {}",
                            t(lang, "snapshot"),
                            path.file_name().unwrap_or_default().to_string_lossy()
                        ));
                    }
                    Err(error) => self.notice = Some(error),
                }
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
            Err(std::sync::mpsc::TryRecvError::Disconnected) => self.frame_png = None,
        }
    }

    /// Closing the preview flies the picture back into its card first; when the
    /// card is gone (scrolled away, fullscreen) it just shuts down.
    fn begin_close(&mut self) {
        let card = self
            .selected
            .as_ref()
            .and_then(|clip| self.card_rects.get(&clip.path).copied());
        let now = self.ctx.input(|input| input.time);
        let Some(picture) = self.picture_rect.filter(|_| !self.preview_fullscreen) else {
            self.close_modal();
            return;
        };
        // A clip reached with the arrow keys has no card of its own (it may be
        // scrolled out of view), and its opening morph is gone too — that used to
        // make Escape snap the panel shut. Collapse into the grid instead.
        let target =
            card.unwrap_or_else(|| Rect::from_center_size(picture.center(), picture.size() * 0.45));
        if let Some(zoom) = self.zoom.as_mut() {
            if zoom.closing.is_none() && zoom.texture.is_some() {
                zoom.to = target;
                zoom.closing = Some(now);
                self.ctx.request_repaint();
                return;
            }
        }
        let texture = self
            .preview_tex
            .clone()
            .or_else(|| self.zoom.as_ref().and_then(|zoom| zoom.texture.clone()));
        if let Some(texture) = texture {
            self.zoom = Some(ZoomAnim {
                from: picture,
                to: target,
                texture: Some(texture),
                opened_at: now,
                closing: Some(now),
                settled: true,
            });
            self.ctx.request_repaint();
            return;
        }
        self.close_modal();
    }

    /// Smoothly puts the preview away (fly-back into its card) from
    /// outside the gallery — e.g. clicking the Gallery tab while a
    /// preview is open. No-op when nothing is open or the fly-back is
    /// already playing.
    /// Records the top bar's bottom edge for this frame (see the
    /// `top_bar_bottom` field); called from `top_bar` before the
    /// gallery — and with it any open preview — is drawn.
    pub(crate) fn set_top_bar_bottom(&mut self, bottom: f32) {
        self.top_bar_bottom = bottom;
    }

    pub(crate) fn begin_close_preview(&mut self) {
        let closing = self
            .zoom
            .as_ref()
            .is_some_and(|zoom| zoom.closing.is_some());
        if self.selected.is_some() && !closing {
            self.begin_close();
        }
    }

    /// Draws the morphing thumbnail above the panel while it travels.
    fn paint_zoom(&mut self, ctx: &egui::Context, fullscreen: bool) {
        if fullscreen {
            return;
        }
        let Some(zoom) = self.zoom.as_ref() else {
            return;
        };
        let Some(texture) = zoom.texture.as_ref() else {
            return;
        };
        let target = self.picture_rect.unwrap_or(zoom.to);
        let now = ctx.input(|input| input.time);
        // While closing, re-resolve the destination every frame from the
        // grid's live card rects: the tile may only have scrolled into
        // view after navigation, or the window may have been resized
        // mid-animation. The captured `zoom.to` is only the fallback
        // until the tile is on screen.
        let closing_target = self
            .selected
            .as_ref()
            .and_then(|clip| self.card_rects.get(&clip.path))
            .copied()
            .unwrap_or(zoom.to);
        let (started, from, to, fading_out) = match zoom.closing {
            Some(at) => (at, target, closing_target, false),
            None => (zoom.opened_at, zoom.from, target, true),
        };
        let duration = if fading_out {
            ZOOM_TIME
        } else {
            ZOOM_BACK_TIME
        };
        let progress = (((now - started) as f32) / duration).clamp(0.0, 1.0);
        // The opening morph has landed: stop painting (and stop asking for
        // repaints) but keep the card rect for the way back.
        if progress >= 1.0 && zoom.closing.is_none() {
            if !zoom.settled {
                if let Some(zoom) = self.zoom.as_mut() {
                    zoom.settled = true;
                }
            }
            return;
        }
        let eased = if fading_out {
            1.0 - (1.0 - progress).powi(3)
        } else {
            // Smoothstep: it leaves the frame gently and lands just as gently.
            progress * progress * (3.0 - 2.0 * progress)
        };
        let rect = Rect::from_min_max(
            from.min + (to.min - from.min) * eased,
            from.max + (to.max - from.max) * eased,
        );
        // The hand-over happens while the thumbnail is still opaque, so the live
        // picture is already in place by the time this fades away.
        let alpha = if fading_out {
            1.0 - ((progress - 0.86) / 0.14).clamp(0.0, 1.0)
        } else {
            // The panel is already gone, so the picture can show up at once.
            (progress / 0.08).clamp(0.0, 1.0)
        };
        let painter = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Tooltip,
            egui::Id::new("preview_zoom"),
        ));
        theme::rounded_image_tinted(
            &painter,
            rect,
            CornerRadius::same(9),
            texture.id(),
            theme::cover_uv(texture.size_vec2(), rect.size()),
            Color32::WHITE.gamma_multiply(alpha),
        );
        ctx.request_repaint();
    }

    fn stop_playback(&mut self) {
        self.position = self.current_position();
        self.player.stop();
        self.playing = false;
        self.seeking = false;
        self.seek_resume = false;
    }

    /// Stops the preview's playback in place (the position is kept, so
    /// playback can resume from the same spot): used when the window
    /// hides to the tray or minimizes, so no clip keeps playing —
    /// audibly — in the background.
    pub(crate) fn stop_preview(&mut self) {
        self.stop_playback();
    }

    /// Position of the frame that is currently on screen.
    fn current_position(&self) -> f64 {
        if self.playing {
            if let Some(position) = self.player.position() {
                return position.clamp(0.0, self.duration.max(0.0));
            }
        }
        self.position
    }

    /// Tracks (with gains) the preview should mix for the opened clip:
    /// `None` for single-track files (the player's default pick),
    /// otherwise the checked tracks at their slider gains — possibly
    /// empty, which silences the preview.
    fn preview_track_ordinals(&self) -> Option<TrackMix> {
        let info = self.selected_info.as_ref()?;
        if info.audio_streams.is_empty() {
            return None;
        }
        let selection = self.preview_tracks.as_ref()?;
        let gains = self.preview_track_gains.as_ref();
        Some(
            info.audio_streams
                .iter()
                .zip(selection.iter())
                .enumerate()
                .filter(|(_, (_, on))| **on)
                .map(|(index, (stream, _))| {
                    (
                        stream.ordinal,
                        gains.and_then(|g| g.get(index)).copied().unwrap_or(100.0),
                    )
                })
                .collect(),
        )
    }

    /// The checked tracks with their gains, as a merge selection.
    fn preview_merge_tracks(&self) -> Vec<cutgut::clipcap::MergeTrack> {
        let Some(info) = self.selected_info.as_ref() else {
            return Vec::new();
        };
        let Some(selection) = self.preview_tracks.as_ref() else {
            return Vec::new();
        };
        let gains = self.preview_track_gains.as_ref();
        info.audio_streams
            .iter()
            .zip(selection.iter())
            .enumerate()
            .filter(|(_, (_, on))| **on)
            .map(|(index, (stream, _))| cutgut::clipcap::MergeTrack {
                ordinal: stream.ordinal,
                gain_percent: gains.and_then(|g| g.get(index)).copied().unwrap_or(100.0),
            })
            .collect()
    }

    /// Starts the quick merge on a side thread: the chosen tracks (at
    /// their preview gains) are summed into a single AAC track inside a
    /// copy of the clip, video untouched. The original is left alone unless
    /// the opt-in replacement option was checked when this method started.
    fn start_audio_merge(&mut self) {
        if self.audio_merging {
            return;
        }
        let Some(clip) = self.selected.clone() else {
            return;
        };
        let tracks = self.preview_merge_tracks();
        let output = cutgut::clipcap::merged_output_path(&clip.path);
        let Some(args) = cutgut::clipcap::merge_audio_args(&clip.path, &output, &tracks) else {
            return;
        };
        let original = clip.path.clone();
        let replace_original = self.replace_original_after_merge;
        // One checkbox applies to one merge only. In particular, a checked
        // box must not become a standing instruction to delete later clips.
        self.replace_original_after_merge = false;
        self.audio_merging = true;
        let (tx, rx) = mpsc::channel();
        self.audio_merge_rx = Some(rx);
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let result = match ffmpeg::command(&ffmpeg::ffmpeg_path()).args(&args).output() {
                Ok(merge) if merge.status.success() => {
                    match validate_merged_output(&output, replace_original) {
                        Ok(()) => Ok(AudioMergeOutcome {
                            original,
                            output,
                            replace_original,
                        }),
                        Err(error) => Err(error),
                    }
                }
                Ok(merge) => {
                    let stderr = String::from_utf8_lossy(&merge.stderr);
                    let tail: Vec<&str> = stderr
                        .lines()
                        .filter(|line| !line.trim().is_empty())
                        .collect();
                    Err(tail
                        .last()
                        .copied()
                        .unwrap_or("ffmpeg failed")
                        .trim()
                        .to_string())
                }
                Err(error) => Err(error.to_string()),
            };
            let _ = tx.send(result);
            ctx.request_repaint();
        });
    }

    fn poll_audio_merge(&mut self, lang: Lang) {
        let Some(rx) = self.audio_merge_rx.as_ref() else {
            return;
        };
        match rx.try_recv() {
            Ok(Ok(outcome)) => {
                self.audio_merge_rx = None;
                self.audio_merging = false;
                let AudioMergeOutcome {
                    original,
                    output,
                    replace_original,
                } = outcome;
                let original_clip = self.selected.clone().filter(|clip| clip.path == original);
                let group = self
                    .selected
                    .as_ref()
                    .map(|clip| clip.group.clone())
                    .unwrap_or_default();

                if replace_original {
                    // Windows cannot recycle a file while the preview's
                    // decoder still has it open. Release the old preview first.
                    self.release_source(&original);
                    if let Err(error) = replace_original_with_merged(&original, &output) {
                        self.notice = Some(format!("{}: {error}", t(lang, "preview_merge_failed")));
                        if let Some(clip) = original_clip {
                            self.open_clip(&clip);
                        }
                        return;
                    }
                    // Keep favorites, tags and game overrides attached to the
                    // replacement rather than dropping them with the old path.
                    let mut library = self.library.clone();
                    library.replace_path(&original, Some(&output));
                    if !self.store_library(library.clone(), lang) {
                        self.library = library;
                    }
                }

                let name = output
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                self.notice = Some(format!("{}: {name}", t(lang, "preview_merged_saved")));
                self.highlight = Some(output.clone());
                self.highlight_scroll = true;
                let (size, mtime) = std::fs::metadata(&output)
                    .map(|meta| {
                        (
                            meta.len(),
                            meta.modified()
                                .ok()
                                .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                                .map(|dur| dur.as_secs())
                                .unwrap_or(0),
                        )
                    })
                    .unwrap_or((0, 0));
                let merged = Clip {
                    path: output,
                    group,
                    size,
                    mtime,
                };
                // Hear the result at once; the scan below folds the new
                // file into the grid behind the modal.
                self.open_clip(&merged);
                self.start_scan();
            }
            Ok(Err(error)) => {
                self.audio_merge_rx = None;
                self.audio_merging = false;
                self.notice = Some(format!("{}: {error}", t(lang, "preview_merge_failed")));
            }
            Err(TryRecvError::Disconnected) => {
                self.audio_merge_rx = None;
                self.audio_merging = false;
            }
            Err(TryRecvError::Empty) => {}
        }
    }

    /// "Export for Discord (10 MB) & copy": a clip that already fits
    /// the cap goes straight to the clipboard; a bigger video is
    /// re-encoded to 10 MB on a side thread first (fast/hardware,
    /// mixed-down audio so Discord plays it everywhere), and the
    /// result is copied when the encode lands (`poll_discord_export`).
    #[allow(dead_code)]
    fn start_discord_export(&mut self, clip: &Clip, lang: Lang) {
        if self.discord_exporting {
            self.notice = Some(t(lang, "discord_exporting").to_owned());
            return;
        }
        if clip.size <= DISCORD_LIMIT_BYTES || media::is_gallery_image(&clip.path) {
            self.notice = Some(
                if crate::drag_out::copy_file_to_clipboard(&clip.path) {
                    t(lang, "copied_ready_paste")
                } else {
                    t(lang, "copy_failed")
                }
                .to_owned(),
            );
            return;
        }
        let source = clip.path.clone();
        let stem = source
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_else(|| "clip".to_owned());
        let dir = source
            .parent()
            .map(|parent| parent.to_string_lossy().into_owned())
            .unwrap_or_default();
        let date = self.recording_day(&source);
        let output = media::generate_output_filepath_dated(&dir, &stem, "mp4", &date);
        let game = if clip.group.is_empty() || clip.group == OUTPUT_GROUP {
            None
        } else {
            Some(clip.group.clone())
        };
        self.discord_exporting = true;
        self.notice = Some(t(lang, "discord_exporting").to_owned());
        let (tx, rx) = mpsc::channel();
        self.discord_rx = Some(rx);
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let result = (|| {
                let input = source.to_string_lossy().into_owned();
                let info = media::probe_video_strict(&input)?;
                if info.duration <= 0.0 {
                    return Err("clip duration unknown".to_string());
                }
                let mut progress = |_: &ffmpeg::ProgressUpdate| {};
                let cancel = ffmpeg::CancellationToken::new();
                ffmpeg::encode_video_with_game_mode(
                    &input,
                    &output.to_string_lossy(),
                    0.0,
                    info.duration,
                    10.0,
                    cutgut::plan::SizeUnit::Megabyte,
                    "auto",
                    None,
                    "fast",
                    Some(true),
                    None,
                    game.as_deref(),
                    None,
                    None,
                    cutgut::plan::AudioTrackMode::Mix,
                    &mut progress,
                    &cancel,
                )
            })();
            let _ = tx.send(result);
            ctx.request_repaint();
        });
    }

    /// Lands a finished Discord-fit export: the 10 MB file goes to the
    /// clipboard (ready to paste with Ctrl+V) and into the grid,
    /// highlighted like any fresh export.
    fn poll_discord_export(&mut self, lang: Lang) {
        let Some(rx) = self.discord_rx.as_ref() else {
            return;
        };
        match rx.try_recv() {
            Ok(Ok(path)) => {
                self.discord_rx = None;
                self.discord_exporting = false;
                if crate::drag_out::copy_file_to_clipboard(&path) {
                    self.notice = Some(t(lang, "copied_ready_paste").to_owned());
                    self.highlight = Some(path);
                    self.highlight_scroll = true;
                    self.start_scan();
                } else {
                    self.notice = Some(t(lang, "copy_failed").to_owned());
                }
            }
            Ok(Err(error)) => {
                self.discord_rx = None;
                self.discord_exporting = false;
                self.notice = Some(format!("{}: {error}", t(lang, "discord_export_failed")));
            }
            Err(TryRecvError::Disconnected) => {
                self.discord_rx = None;
                self.discord_exporting = false;
            }
            Err(TryRecvError::Empty) => {}
        }
    }

    fn start_playback(&mut self, from: f64) {
        let (Some(clip), Some(info)) = (&self.selected, &self.selected_info) else {
            return;
        };
        self.still.clear();
        self.player.set_volume(self.volume.percent());
        let tracks = self.preview_track_ordinals();
        if media::is_gallery_audio(&clip.path) {
            self.player.start_audio(
                &clip.path.to_string_lossy(),
                from,
                self.duration,
                self.playback_rate,
                tracks,
            );
        } else {
            self.player.start(
                &clip.path.to_string_lossy(),
                info,
                from,
                self.duration,
                self.playback_rate,
                tracks,
            );
        }
        self.position = from;
        self.playing = true;
    }

    fn request_frame(&mut self, immediate: bool) {
        let (Some(clip), Some(info)) = (&self.selected, &self.selected_info) else {
            return;
        };
        if media::is_gallery_audio(&clip.path) {
            return;
        }
        let last_frame = (info.duration - 1.0 / info.fps.max(1.0)).max(0.0);
        let time = self.position.min(last_frame).max(0.0);

        // The cached frame is what makes a drag feel instant: it is already
        // decoded, so the picture follows the seek bar at screen rate. Only the
        // moment the user actually stops on is worth a fresh decoder, and even
        // then the cached frame stays up until the sharp one arrives.
        if let Some((index, image)) = self.scrub.frame_at(time) {
            if self.preview_cached != Some(index) {
                player::upload_arc(&self.ctx, &mut self.preview_tex, "gallery_preview", &image);
                self.preview_cached = Some(index);
            }
            if !immediate {
                return;
            }
        }

        let debounce = if immediate {
            std::time::Duration::ZERO
        } else {
            std::time::Duration::from_millis(120)
        };
        if let Some((when, previous)) = self.last_frame_request {
            if (previous - time).abs() < 0.005 || when.elapsed() < debounce {
                return;
            }
        }
        self.last_frame_request = Some((Instant::now(), time));
        self.preview_cached = None;
        self.still
            .request(&clip.path.to_string_lossy(), time, PreviewSize::still(info));
    }

    fn poll_probe(&mut self, lang: Lang) {
        let Some(result) = &self.probe else { return };
        match result.try_recv() {
            Ok(Ok(info)) => {
                self.probe = None;
                self.duration = info.duration.max(0.01);
                self.selected_info = Some(info.clone());
                // The clip is decoded once into the same scrub cache the editor
                // uses, so dragging the seek bar follows the mouse frame by
                // frame instead of waiting for a decoder per request.
                if let Some(clip) = &self.selected {
                    if !media::is_gallery_audio(&clip.path) {
                        let path = clip.path.to_string_lossy().into_owned();
                        self.scrub.open(&self.ctx, &path, &info);
                    }
                }
                if std::mem::take(&mut self.play_on_probe) {
                    self.toggle_play();
                } else {
                    self.request_frame(true);
                }
            }
            Ok(Err(_)) | Err(TryRecvError::Disconnected) => {
                self.probe = None;
                self.notice = Some(t(lang, "media_missing").to_owned());
            }
            Err(TryRecvError::Empty) => {}
        }
    }

    pub fn reload(&mut self) {
        self.close_modal();
        self.thumb_versions
            .retain(|path, _| self.textures.contains_key(path));
        self.start_scan();
    }

    fn start_scan(&mut self) {
        // Stop the previous scan: its threads would otherwise keep probing files
        // of the folder the user already left.
        self.scan_cancel.store(true, Ordering::Relaxed);
        self.scan_cancel = Arc::new(AtomicBool::new(false));
        let cancel = Arc::clone(&self.scan_cancel);
        let roots: Vec<PathBuf> = self.dirs.iter().map(PathBuf::from).collect();
        let output_dir = if self.show_output {
            self.output_dir.clone()
        } else {
            PathBuf::new()
        };
        let export_games = self.library.export_games.clone();
        let cache_dir = self.thumb_cache_dir.clone();
        let ctx = self.ctx.clone();
        let (tx, rx) = mpsc::channel();
        self.scan = Some(rx);
        std::thread::spawn(move || {
            scan_gallery(
                &roots,
                &output_dir,
                &export_games,
                &cache_dir,
                &cancel,
                |result, finished| {
                    let delivered = tx.send(ScanUpdate { result, finished }).is_ok();
                    if delivered {
                        ctx.request_repaint();
                    }
                    delivered && !cancel.load(Ordering::Relaxed)
                },
            );
        });
    }

    fn poll_scan(&mut self) {
        let Some(scan) = &self.scan else { return };
        let mut update = match scan.try_recv() {
            Ok(update) => update,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                self.scan = None;
                self.scanned = true;
                return;
            }
        };
        while let Ok(newer) = scan.try_recv() {
            update = newer;
        }
        if update.finished {
            self.scan = None;
        }
        let (groups, output_paths) = update.result;
        self.groups = apply_game_overrides(groups, &self.library.game_overrides);
        apply_category_order(&mut self.groups, &self.library.category_order);
        // A library with dozens of categories pushes the grid off the screen,
        // so the chips start folded until the user asks for them.
        if !self.groups_touched
            && self
                .groups
                .iter()
                .filter(|(name, _)| name != OUTPUT_GROUP)
                .take(7)
                .count()
                > 6
        {
            self.groups_collapsed = true;
        }
        self.sort_dirty = true;
        self.output_paths = output_paths;
        self.game_icons.request_steam(
            self.groups
                .iter()
                .map(|(name, _)| name.as_str())
                .filter(|name| *name != OUTPUT_GROUP),
        );
        if let Filter::Group(group) = &self.filter {
            if update.finished && !self.groups.iter().any(|(name, _)| name == group) {
                self.filter = Filter::All;
            }
        }
        let scanned: std::collections::HashSet<_> = self
            .groups
            .iter()
            .flat_map(|(_, clips)| clips.iter().map(|clip| &clip.path))
            .collect();
        self.imported = self
            .library
            .imported
            .iter()
            .filter(|path| !scanned.contains(*path))
            .filter_map(|path| Clip::from_video_path(path, ""))
            .collect();
        self.imported
            .sort_by_key(|clip| std::cmp::Reverse(clip.mtime));
        for clip in &mut self.imported {
            if let Some(game) = self.library.game_overrides.get(&clip.path) {
                clip.group = game.clone();
            }
        }
        self.scanned = true;
        if update.finished && std::mem::take(&mut self.assign_on_scan) {
            self.assign_first();
        }
        if update.finished && std::mem::take(&mut self.open_on_scan) {
            // `open_first`/`open_clip` start playback on their own now.
            self.open_first();
        }

        let current: HashMap<_, _> = self
            .all_clips()
            .map(|clip| {
                (
                    clip.path.to_string_lossy().into_owned(),
                    (clip.mtime, clip.size),
                )
            })
            .collect();
        self.textures.retain(|path, _| {
            current
                .get(path)
                .is_some_and(|version| Some(version) == self.thumb_versions.get(path))
        });
        self.texture_sizes
            .retain(|path, _| self.textures.contains_key(path));
        self.texture_bytes_total = self.texture_sizes.values().sum();
        self.thumb_versions
            .retain(|path, version| current.get(path) == Some(version));
        self.durations.retain(|path, _| {
            current
                .get(path)
                .is_some_and(|version| Some(version) == self.duration_versions.get(path))
        });
        self.duration_versions
            .retain(|path, version| current.get(path) == Some(version));
        // Drop cache entries for files that are gone or changed, and surface
        // cached durations for the clips that are still here.
        let cache_len = self.duration_cache.len();
        self.duration_cache.retain(|path, (mtime, size, _)| {
            current.get(&path.to_string_lossy().into_owned()) == Some(&(*mtime, *size))
        });
        let clip_cache_len = self.clip_info_cache.len();
        self.clip_info_cache.retain(|path, (mtime, size, _)| {
            current.get(&path.to_string_lossy().into_owned()) == Some(&(*mtime, *size))
        });
        if self.duration_cache.len() != cache_len || self.clip_info_cache.len() != clip_cache_len {
            self.mark_duration_cache_dirty();
        }
        let mut cached = Vec::new();
        for clip in self.all_clips() {
            let key = clip.path.to_string_lossy().into_owned();
            if self.duration_versions.contains_key(&key) {
                continue;
            }
            if let Some((mtime, size, duration)) = self.duration_cache.get(&clip.path) {
                if (*mtime, *size) == (clip.mtime, clip.size) {
                    cached.push((key, (*mtime, *size), *duration));
                }
            }
        }
        for (key, version, duration) in cached {
            self.duration_versions.insert(key.clone(), version);
            self.durations.insert(key, duration);
        }
        let mut cached_info = Vec::new();
        for clip in self.all_clips() {
            let key = clip.path.to_string_lossy().into_owned();
            if self.clip_infos.contains_key(&key) {
                continue;
            }
            if let Some((mtime, size, info)) = self.clip_info_cache.get(&clip.path) {
                if (*mtime, *size) == (clip.mtime, clip.size) {
                    cached_info.push((key, (*mtime, *size), info.clone()));
                }
            }
        }
        for (key, version, info) in cached_info {
            self.duration_versions.entry(key.clone()).or_insert(version);
            self.clip_infos.insert(key, info);
        }
        if update.finished {
            if self.thumb_pending.is_empty() {
                self.request_cache_maintenance(CacheMaintenanceRequest::Clean {
                    max_bytes: self.thumb_cache_max_bytes,
                    clear_all: false,
                });
            }
            if self.duration_cache_dirty {
                // Scan completion is a persistence boundary: do not leave
                // cache removals stranded behind the burst throttle.
                let _ = self.persist_duration_cache();
            }
        }
    }

    fn poll_clip_infos(&mut self, ctx: &egui::Context) {
        let mut queue_drained = false;
        for _ in 0..24 {
            let Ok(ClipInfoMsg { clip, info }) = self.duration_pool.results.try_recv() else {
                queue_drained = true;
                break;
            };
            self.duration_pending
                .remove(&(clip.path.clone(), clip.mtime, clip.size));
            if !self.all_clips().any(|current| {
                current.path == clip.path
                    && current.mtime == clip.mtime
                    && current.size == clip.size
            }) {
                continue;
            }
            let key = clip.path.to_string_lossy().into_owned();
            self.duration_versions
                .insert(key.clone(), (clip.mtime, clip.size));
            if let Some(info) = info {
                self.durations.insert(key.clone(), info.duration);
                self.clip_infos.insert(key.clone(), info.clone());
                let duration_entry = (clip.mtime, clip.size, info.duration);
                let info_entry = (clip.mtime, clip.size, info);
                let cache_changed = self.duration_cache.get(&clip.path) != Some(&duration_entry)
                    || self.clip_info_cache.get(&clip.path) != Some(&info_entry);
                self.duration_cache
                    .insert(clip.path.clone(), duration_entry);
                self.clip_info_cache.insert(clip.path.clone(), info_entry);
                if cache_changed {
                    self.mark_duration_cache_dirty();
                }
                self.sort_dirty |= self.sort_by == SortBy::Duration;
            }
        }
        if self.duration_cache_dirty {
            let now = Instant::now();
            let queue_empty = queue_drained;
            let waited_for_write = self
                .duration_cache_dirty_since
                .is_some_and(|since| now.duration_since(since) >= DURATION_CACHE_MIN_INTERVAL);
            let changed_and_settled = queue_empty
                && self
                    .duration_cache_changed_at
                    .is_some_and(|changed| now.duration_since(changed) >= DURATION_CACHE_SETTLE);
            // Once scanning and all duration requests are done, flush the
            // final state even if the previous write was less than 30 s ago.
            // During an active burst the normal interval still applies.
            let final_flush =
                changed_and_settled && self.scan.is_none() && self.duration_pending.is_empty();
            let throttled_settle = changed_and_settled
                && self.duration_cache_persisted_at.is_none_or(|persisted| {
                    now.duration_since(persisted) >= DURATION_CACHE_MIN_INTERVAL
                });
            if waited_for_write || final_flush || throttled_settle {
                if self.persist_duration_cache() {
                    ctx.request_repaint();
                } else {
                    ctx.request_repaint_after(DURATION_CACHE_MIN_INTERVAL);
                }
            } else {
                ctx.request_repaint_after(DURATION_CACHE_SETTLE);
            }
        }
    }

    fn mark_duration_cache_dirty(&mut self) {
        let now = Instant::now();
        self.duration_cache_dirty = true;
        self.duration_cache_dirty_since.get_or_insert(now);
        self.duration_cache_changed_at = Some(now);
    }

    /// Persists both cache documents, skipping bytes that are already on disk.
    /// Returns `false` on I/O failure and keeps the dirty state for a later
    /// retry instead of forgetting changes that never reached disk.
    fn persist_duration_cache(&mut self) -> bool {
        if !self.duration_cache_dirty {
            return true;
        }
        let result = (|| -> std::io::Result<()> {
            std::fs::create_dir_all(&self.thumb_cache_dir)?;
            write_json_cache_if_changed(&self.duration_cache_file, &self.duration_cache)?;
            write_json_cache_if_changed(&self.clip_info_cache_file, &self.clip_info_cache)?;
            Ok(())
        })();
        match result {
            Ok(()) => {
                self.duration_cache_dirty = false;
                self.duration_cache_dirty_since = None;
                self.duration_cache_changed_at = None;
                self.duration_cache_persisted_at = Some(Instant::now());
                true
            }
            Err(error) => {
                crate::log::write(
                    "gallery",
                    format!("could not persist gallery caches: {error}"),
                );
                let now = Instant::now();
                self.duration_cache_dirty_since = Some(now);
                self.duration_cache_changed_at = Some(now);
                false
            }
        }
    }

    fn poll_thumbnails(&mut self, ctx: &egui::Context) {
        let mut received = false;
        for _ in 0..24 {
            let Ok(ThumbMsg { clip, image }) = self.thumb_pool.results.try_recv() else {
                break;
            };
            received = true;
            self.thumb_pending
                .remove(&(clip.path.clone(), clip.mtime, clip.size));
            if !self.all_clips().any(|current| {
                current.path == clip.path
                    && current.mtime == clip.mtime
                    && current.size == clip.size
            }) {
                continue;
            }
            let path = clip.path.to_string_lossy().into_owned();
            self.thumb_versions
                .insert(path.clone(), (clip.mtime, clip.size));
            if let Some(image) = image {
                let bytes = image.size[0] * image.size[1] * 4;
                let texture = ctx.load_texture(&path, image, egui::TextureOptions::LINEAR);
                self.insert_texture(path, texture, bytes);
            }
        }
        if received && self.thumb_pending.is_empty() {
            // Workers publish a thumbnail before sending its result, so an
            // empty pending set means cleanup cannot race an active write.
            // The actual scan/delete still happens on the maintenance thread.
            self.request_cache_maintenance(CacheMaintenanceRequest::Clean {
                max_bytes: self.thumb_cache_max_bytes,
                clear_all: false,
            });
        }
        ctx.request_repaint();
    }

    /// Inserts (or replaces) a thumbnail, recording its byte size and marking
    /// it most recently used.
    fn insert_texture(&mut self, key: String, texture: TextureHandle, bytes: usize) {
        if let Some(old) = self.texture_sizes.insert(key.clone(), bytes) {
            self.texture_bytes_total = self.texture_bytes_total.saturating_sub(old);
        }
        self.texture_bytes_total += bytes;
        self.textures.insert(key.clone(), texture);
        if let Some(pos) = self.texture_order.iter().position(|entry| entry == &key) {
            self.texture_order.remove(pos);
        }
        self.texture_order.push_back(key);
    }

    /// Marks a thumbnail as just used, moving it to the most-recent end.
    fn touch_texture(&mut self, key: &str) {
        if let Some(pos) = self.texture_order.iter().position(|entry| entry == key) {
            if let Some(entry) = self.texture_order.remove(pos) {
                self.texture_order.push_back(entry);
            }
        }
    }

    /// Keeps the GPU texture set within the byte budget while never dropping a
    /// thumbnail that is on screen this frame, evicting least recently used
    /// entries first. Evicted entries forget their version too, so the card
    /// asks for the thumbnail again and it is reloaded from the JPG cache.
    fn trim_textures(&mut self, visible: &[String]) {
        // Drop order entries whose texture is already gone (renames, retains).
        self.texture_order
            .retain(|key| self.textures.contains_key(key));
        // Steady state: within budget and the order list has no stale entries.
        if self.texture_order.len() == self.textures.len()
            && self.texture_bytes_total <= self.texture_budget_bytes
        {
            return;
        }
        let visible: HashSet<&str> = visible.iter().map(String::as_str).collect();
        let mut kept = VecDeque::with_capacity(self.texture_order.len());
        for key in std::mem::take(&mut self.texture_order) {
            if self.texture_bytes_total > self.texture_budget_bytes
                && !visible.contains(key.as_str())
            {
                self.textures.remove(&key);
                if let Some(bytes) = self.texture_sizes.remove(&key) {
                    self.texture_bytes_total = self.texture_bytes_total.saturating_sub(bytes);
                }
                self.thumb_versions.remove(&key);
            } else {
                kept.push_back(key);
            }
        }
        self.texture_order = kept;
    }

    fn poll_player(&mut self, ctx: &egui::Context) {
        if self.playing {
            if let Some(frame) = self.player.poll() {
                self.position = frame.time;
                self.preview_cached = None;
                player::upload(ctx, &mut self.preview_tex, "gallery_preview", frame.image);
            }
            if let Some(position) = self.player.position() {
                self.position = position;
            }
            if !self.player.is_active() {
                self.playing = false;
                if self.duration - self.position <= 0.12 {
                    self.position = self.duration;
                }
            }
        }
        if let Some(image) = self.still.poll() {
            self.preview_cached = None;
            player::upload(ctx, &mut self.preview_tex, "gallery_preview", image);
        }
        if let Some(rx) = &self.backdrop_rx {
            match rx.try_recv() {
                Ok(image) => {
                    self.backdrop_rx = None;
                    if let Some(image) = image {
                        if self
                            .selected
                            .as_ref()
                            .is_some_and(|clip| media::is_gallery_image(&clip.path))
                        {
                            player::upload(ctx, &mut self.preview_tex, "gallery_image", image);
                            return;
                        }
                        self.backdrop = Some(ctx.load_texture(
                            "blurred_clip_backdrop",
                            image,
                            egui::TextureOptions::LINEAR,
                        ));
                    }
                }
                Err(TryRecvError::Disconnected) => self.backdrop_rx = None,
                Err(TryRecvError::Empty) => {}
            }
        }
    }

    pub fn set_keybinds(&mut self, keybinds: Keybinds) {
        self.keybinds = keybinds;
    }

    fn toggle_play(&mut self) {
        if self.selected_info.is_none() {
            if self.probe.is_some() {
                self.play_on_probe = !self.play_on_probe;
            }
            return;
        }
        if self.playing {
            // Paused: brief (||) feedback.
            self.flash = Some((true, Instant::now()));
            self.stop_playback();
            return;
        }
        let from = if self.position >= self.duration - 0.1 {
            0.0
        } else {
            self.position
        };
        self.start_playback(from);
        // Resumed: brief (>) feedback.
        self.flash = Some((false, Instant::now()));
    }

    /// Points the grid's keyboard focus at `path` and arms the one-shot
    /// highlight scroll (the grid locates the tile's content Y from its
    /// section/row layout over the next frames and jumps there), so the
    /// tile is on screen even when it sits many screens away. Used when
    /// the preview navigates to a neighbour: the grid behind the
    /// preview must follow, or the closing fly-back has no tile to
    /// land on.
    fn focus_and_scroll_to(&mut self, path: &Path) {
        self.focused_clip = Some(path.to_owned());
        self.highlight = Some(path.to_owned());
        self.highlight_y = None;
        self.highlight_scroll = true;
    }

    fn neighbors(&self, path: &Path, lang: Lang) -> (Option<Clip>, Option<Clip>) {
        let mut clips = self
            .sections(lang)
            .into_iter()
            .flat_map(|section| section.clips);
        let mut previous: Option<&Clip> = None;
        while let Some(clip) = clips.next() {
            if clip.path == path {
                return (previous.cloned(), clips.next().cloned());
            }
            previous = Some(clip);
        }
        (None, None)
    }

    /// Paints a game/category icon (used by the storage bar legend).
    pub fn paint_game_icon(&self, painter: &egui::Painter, name: &str, rect: Rect) {
        if name == OUTPUT_GROUP {
            icons::paint(
                painter,
                Icon::Folder,
                rect,
                self.ctx.style().visuals.text_color(),
                1.4,
            );
        } else {
            self.game_icons.paint(painter, name, rect);
        }
    }

    /// `YYYY-MM-DD` of the recording behind `path`, falling back to today.
    ///
    /// Exports inherit this date so a clip cut from a 2025 recording is still
    /// dated 2025 instead of the day the cut happened.
    pub fn recording_day(&self, path: &Path) -> String {
        if let Some(clip) = self.all_clips().find(|clip| clip.path.as_path() == path) {
            if let Some(date) = recording_datetime(clip) {
                return date.format("%Y-%m-%d").to_string();
            }
            if let Some(date) = chrono::Local
                .timestamp_opt(clip.mtime as i64, 0)
                .single()
                .map(|date| date.naive_local())
            {
                return date.format("%Y-%m-%d").to_string();
            }
        }
        media::today_string()
    }

    /// Filter to switch to when a game chip is clicked.
    ///
    /// The chips behave like a toggle: clicking the active one returns to whatever
    /// was selected before (All, Favorites, ...) instead of trapping the user in
    /// the category.
    fn chip_filter(&self, name: &str, selected: bool) -> Filter {
        if selected {
            self.filter_before_group.clone()
        } else {
            Filter::Group(name.to_owned())
        }
    }

    fn perform_rename(
        &mut self,
        old: &str,
        new_name: &str,
        lang: Lang,
    ) -> Result<(), &'static str> {
        let old_path = Path::new(old);
        let name = new_name.trim();
        // Reject names Windows can never create (`* ? " < > |`, `CON`, `NUL`,
        // trailing dot...) before touching the filesystem: retrying those would
        // just freeze the UI for nothing.
        if media::check_file_name(name).is_err() {
            return Err("invalid_name");
        }
        let requested = Path::new(name);
        let rename = Path::new(name);
        let explicit_extension = media::is_video_file(name)
            || media::is_gallery_audio(rename)
            || media::is_gallery_image(rename);
        let (stem, extension) = if explicit_extension {
            (
                requested
                    .file_stem()
                    .unwrap_or(requested.as_os_str())
                    .to_string_lossy(),
                requested.extension(),
            )
        } else {
            (name.into(), old_path.extension())
        };
        let suffix = extension
            .map(|ext| format!(".{}", ext.to_string_lossy()))
            .unwrap_or_default();
        let mut target = old_path.with_file_name(format!("{stem}{suffix}"));
        if target == old_path {
            return Ok(());
        }
        let mut counter = 2;
        while target.exists() {
            target = old_path.with_file_name(format!("{stem} ({counter}){suffix}"));
            counter += 1;
        }

        // Windows refuses to rename a file that FFmpeg still has open, so the
        // decoder is released for the few milliseconds the rename needs and
        // playback resumes at the same position right afterwards. Nothing else
        // about the open clip is torn down.
        let resume_at = self.current_position();
        let was_playing = self.playing;
        if was_playing {
            self.player.stop();
            self.playing = false;
        }
        let mut renamed = false;
        for _ in 0..RENAME_RETRIES {
            if std::fs::rename(old_path, &target).is_ok() {
                renamed = true;
                break;
            }
            std::thread::sleep(RENAME_RETRY_DELAY);
        }
        if !renamed {
            if was_playing {
                self.start_playback(resume_at);
            }
            return Err("rename_failed");
        }

        let mut library = self.library.clone();
        library.replace_path(old_path, Some(&target));
        if !self.store_library(library.clone(), lang) {
            // Keep the in-memory gallery pointed at the renamed file if the preference write failed.
            self.library = library;
        }
        // Update the open view in place instead of reloading the whole gallery:
        // the preview modal, the playing clip and its thumbnail stay intact.
        self.apply_renamed_path(old_path, &target);
        if was_playing {
            self.start_playback(resume_at);
        } else {
            self.request_frame(true);
        }
        Ok(())
    }

    /// Retargets the in-memory gallery (groups, imported clips, textures and the
    /// open clip) after a file was renamed on disk.
    fn apply_renamed_path(&mut self, old: &Path, new: &Path) {
        self.sort_dirty = true;
        let target = new.to_path_buf();
        let mut retarget = |clip: &mut Clip| {
            if clip.path == old {
                clip.path = target.clone();
            }
        };
        for (_, clips) in &mut self.groups {
            clips.iter_mut().for_each(&mut retarget);
        }
        self.imported.iter_mut().for_each(&mut retarget);
        if let Some(clip) = self.selected.as_mut() {
            retarget(clip);
        }
        if let Some(highlight) = self.highlight.as_mut() {
            if highlight == old {
                *highlight = target.clone();
            }
        }
        let old_key = old.to_string_lossy().to_string();
        let new_key = new.to_string_lossy().to_string();
        if self.output_paths.remove(old) {
            self.output_paths.insert(new.to_path_buf());
        }
        if let Some(version) = self.thumb_versions.remove(&old_key) {
            self.thumb_versions.insert(new_key.clone(), version);
        }
        if let Some(texture) = self.textures.remove(&old_key) {
            self.textures.insert(new_key.clone(), texture);
            if let Some(bytes) = self.texture_sizes.remove(&old_key) {
                self.texture_sizes.insert(new_key.clone(), bytes);
            }
            // Keep the eviction order pointing at the texture under its new name.
            if let Some(entry) = self.texture_order.iter_mut().find(|key| **key == old_key) {
                *entry = new_key.clone();
            } else {
                self.texture_order.push_back(new_key.clone());
            }
        }
        if let Some(duration) = self.durations.remove(&old_key) {
            self.durations.insert(new_key.clone(), duration);
        }
        if let Some(version) = self.duration_versions.remove(&old_key) {
            self.duration_versions.insert(new_key.clone(), version);
        }
        if let Some(entry) = self.duration_cache.remove(old) {
            self.duration_cache.insert(new.to_path_buf(), entry);
            self.mark_duration_cache_dirty();
        }
        if let Some(entry) = self.clip_info_cache.remove(old) {
            self.clip_info_cache.insert(new.to_path_buf(), entry);
            self.mark_duration_cache_dirty();
        }
        if let Some(info) = self.clip_infos.remove(&old_key) {
            self.clip_infos.insert(new_key.clone(), info);
        }
        if self.scan.is_some() {
            self.start_scan();
        }
    }

    /// Keeps `clip_meta.json` keys resolvable against every folder a clip
    /// can live in: the gallery folders, the output folder and the clips
    /// folder. Called whenever one of them changes.
    fn sync_meta_roots(&mut self) {
        let mut roots: Vec<PathBuf> = self.dirs.iter().map(PathBuf::from).collect();
        if self.show_output && !self.output_dir.as_os_str().is_empty() {
            roots.push(self.output_dir.clone());
        }
        if !self.storage_clips_dir.trim().is_empty() {
            roots.push(PathBuf::from(&self.storage_clips_dir));
        }
        self.library.set_roots(roots);
    }

    /// Moves clips into `dest` ("Move to…" / bulk move), releasing the
    /// preview decoder first, moving each sidecar alongside its video and
    /// retargeting every path-keyed store. Returns the number moved.
    fn move_clips(&mut self, paths: Vec<PathBuf>, dest: PathBuf, lang: Lang) -> usize {
        if paths.is_empty() {
            return 0;
        }
        if std::fs::create_dir_all(&dest).is_err() {
            self.notice = Some(t(lang, "move_failed").to_owned());
            return 0;
        }
        let open_is_moving = self
            .selected
            .as_ref()
            .is_some_and(|clip| paths.iter().any(|path| path == &clip.path));
        let was_playing = self.playing;
        let resume_at = self.current_position();
        if open_is_moving {
            self.stop_playback();
        }
        let mut library = self.library.clone();
        let mut moved = 0_usize;
        let mut failed = false;
        for path in &paths {
            let Some(target) = move_clip_with_sidecar(path, &dest) else {
                failed = true;
                continue;
            };
            library.replace_path(path, Some(&target));
            self.apply_moved_path(path, &target);
            moved += 1;
        }
        if !self.store_library(library, lang) {
            // The in-memory library was already replaced by the fallback in
            // `store_library`, which keeps the moved clips reachable.
        }
        self.groups = group_games(self.groups.clone());
        apply_category_order(&mut self.groups, &self.library.category_order);
        self.sort_dirty = true;
        self.marked.clear();
        self.mark_anchor = None;
        if moved > 0 {
            self.notice = Some(
                t(lang, "moved_clips")
                    .replace("{count}", &moved.to_string())
                    .replace("{folder}", &dest.to_string_lossy()),
            );
            self.start_scan();
        }
        if failed {
            self.notice = Some(t(lang, "move_failed").to_owned());
        }
        if open_is_moving {
            let new_path = self
                .selected
                .as_ref()
                .map(|clip| clip.path.clone())
                .or_else(|| paths.first().cloned());
            if let Some(path) = new_path {
                if path.is_file() {
                    let group = self
                        .all_clips()
                        .find(|clip| clip.path == path)
                        .map(|clip| clip.group.clone())
                        .unwrap_or_default();
                    self.open_clip(&Clip {
                        path,
                        group,
                        size: 0,
                        mtime: 0,
                    });
                    if was_playing {
                        self.play_on_probe = true;
                    }
                }
            }
            let _ = resume_at;
        }
        moved
    }

    /// Retargets the in-memory gallery after a file was moved to a new
    /// folder: every path-keyed store follows, the clip's game follows the
    /// destination folder (unless an explicit override already won), and
    /// the thumbnail/duration versions are re-read from the moved file so a
    /// cross-volume copy's fresh `mtime` does not keep a stale cache hit.
    fn apply_moved_path(&mut self, old: &Path, new: &Path) {
        let (mtime, size) = std::fs::metadata(new)
            .map(|meta| {
                (
                    meta.modified()
                        .ok()
                        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                        .map(|dur| dur.as_secs())
                        .unwrap_or(0),
                    meta.len(),
                )
            })
            .unwrap_or((0, 0));
        let folder_game = new
            .parent()
            .and_then(Path::file_name)
            .map(|name| game_icons::game_name(&name.to_string_lossy()).to_owned());
        let override_game = self
            .library
            .game_overrides
            .get(new)
            .or_else(|| self.library.game_overrides.get(old))
            .cloned();
        let retarget = |clip: &mut Clip| {
            if clip.path != old {
                return;
            }
            clip.path = new.to_path_buf();
            clip.mtime = mtime;
            clip.size = size;
            if clip.group != OUTPUT_GROUP {
                if let Some(game) = override_game.clone().or_else(|| folder_game.clone()) {
                    clip.group = game;
                }
            }
        };
        for (_, clips) in &mut self.groups {
            clips.iter_mut().for_each(retarget);
        }
        self.imported.iter_mut().for_each(retarget);
        if let Some(clip) = self.selected.as_mut() {
            retarget(clip);
        }
        if let Some(highlight) = self.highlight.as_mut() {
            if highlight == old {
                *highlight = new.to_path_buf();
            }
        }
        if let Some(focused) = self.focused_clip.as_mut() {
            if focused == old {
                *focused = new.to_path_buf();
            }
        }
        if let Some(anchor) = self.mark_anchor.as_mut() {
            if anchor == old {
                *anchor = new.to_path_buf();
            }
        }
        for marked in &mut self.marked {
            if marked == old {
                *marked = new.to_path_buf();
            }
        }
        let old_key = old.to_string_lossy().to_string();
        let new_key = new.to_string_lossy().to_string();
        let version = (mtime, size);
        if self.output_paths.remove(old) {
            self.output_paths.insert(new.to_path_buf());
        }
        self.thumb_versions.remove(&old_key);
        self.duration_versions.remove(&old_key);
        if let Some(texture) = self.textures.remove(&old_key) {
            self.textures.insert(new_key.clone(), texture);
            if let Some(bytes) = self.texture_sizes.remove(&old_key) {
                self.texture_sizes.insert(new_key.clone(), bytes);
            }
            if let Some(entry) = self.texture_order.iter_mut().find(|key| **key == old_key) {
                *entry = new_key.clone();
            } else {
                self.texture_order.push_back(new_key.clone());
            }
        }
        if let Some(duration) = self.durations.remove(&old_key) {
            self.durations.insert(new_key.clone(), duration);
        }
        if let Some((_, _, duration)) = self.duration_cache.remove(old) {
            self.duration_cache
                .insert(new.to_path_buf(), (version.0, version.1, duration));
            self.mark_duration_cache_dirty();
        }
        if let Some((_, _, info)) = self.clip_info_cache.remove(old) {
            self.clip_info_cache
                .insert(new.to_path_buf(), (version.0, version.1, info));
            self.mark_duration_cache_dirty();
        }
    }
}

type Bucket<'a, 'b> = (std::borrow::Cow<'a, str>, bool, Option<Icon>, Vec<&'b Clip>);

struct Section<'a> {
    name: std::borrow::Cow<'a, str>,
    clips: Vec<&'a Clip>,
    imported: bool,
    /// Generic heading icon; `None` means "use the game icon of `name`".
    icon: Option<Icon>,
}

const OUTPUT_GROUP: &str = "\0output";

/// Windows briefly refuses to rename a file that a decoder still holds open, so
/// the rename is retried — but only for a bounded time (~250 ms), because this
/// runs on the UI thread.
const RENAME_RETRIES: usize = 10;
const RENAME_RETRY_DELAY: std::time::Duration = std::time::Duration::from_millis(25);

/// Right-click on a card: everything about that one clip, nothing else.
/// Actions offered by the right-click menu of a card.
#[derive(Clone, Copy, PartialEq)]
enum ClipCommand {
    Preview,
    Edit,
    AssignGame,
    EditTags,
    MoveTo,
    ShowInFolder,
    CopyPath,
    CopyFile,
    ToggleFavorite,
    Delete,
}

/// Discord's free upload cap (decimal MB, matching the export size
/// limits): a clip at or under it is copied as-is, a bigger one is
/// re-encoded to fit before it reaches the clipboard.
#[allow(dead_code)]
const DISCORD_LIMIT_BYTES: u64 = 10_000_000;

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

/// Copies the chosen image into the config directory and downsizes it to the
/// size of the embedded game art, so the gallery does not keep a 4K poster in
/// memory just to draw a 64 px chip.
fn store_custom_icon(name: &str, source: &Path) -> Result<PathBuf, String> {
    let directory = crate::settings::config_dir().join("game-icons");
    std::fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
    let image = image::open(source).map_err(|error| error.to_string())?;
    let image = image
        .resize(128, 128, image::imageops::FilterType::Lanczos3)
        .to_rgba8();
    let mut hasher = DefaultHasher::new();
    name.hash(&mut hasher);
    let slug: String = name
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() {
                character.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let slug = slug.trim_matches('-');
    let slug = if slug.is_empty() { "game" } else { slug };
    let path = directory.join(format!("{slug}-{:08x}.png", hasher.finish() as u32));
    image.save(&path).map_err(|error| error.to_string())?;
    Ok(path)
}

/// Width of the clip sheet. Wide enough for the longest game name beside
/// "Assign to game" while every icon column keeps its centre on one axis.
const CLIP_MENU_WIDTH: f32 = 312.0;
/// The top bar fills the sheet edge to edge with seven equal cells.
const CLIP_MENU_ACTIONS: usize = 7;
const CLIP_MENU_CELL: f32 = CLIP_MENU_WIDTH / CLIP_MENU_ACTIONS as f32;
const CLIP_MENU_BAR_H: f32 = 36.0;
const CLIP_MENU_ROW_H: f32 = 32.0;
/// Outer corner of the sheet and of the corners that touch it.
const OUTER_PX: u8 = 7;
/// Inner corner for every edge that meets another cell or row.
const INNER_PX: u8 = 0;
/// Left axis shared by every leading icon: the centre of the first cell.
const ICON_AXIS: f32 = CLIP_MENU_CELL * 0.5;

fn clip_menu(
    response: &egui::Response,
    clip: &Clip,
    category: &str,
    gallery: &Gallery,
    lang: Lang,
) -> Option<ClipCommand> {
    let mut chosen = None;
    let popup = egui::Popup::context_menu(response).width(CLIP_MENU_WIDTH);
    widgets::glass_menu_padded(popup, 0, |ui| {
        chosen = clip_menu_body(ui, clip, category, gallery, lang);
    });
    chosen
}

/// One borderless icon cell of the top bar. Returns whether it was clicked.
fn clip_menu_cell(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    icon: Icon,
    tint: Color32,
    radius: egui::CornerRadius,
    tip: &str,
) -> bool {
    let palette = Palette::get(ui);
    let id = ui.make_persistent_id(("clip_menu_cell", rect.min.x as i32));
    let response = ui.interact(rect, id, egui::Sense::click());
    if response.hovered() {
        ui.painter()
            .rect_filled(rect, radius, clip_menu_hover(tint, palette));
    }
    // The bin glyph only fills ~60% of its slot, so it gets a slightly
    // larger slot to sit at the same visual weight as its neighbours.
    let visual = if matches!(icon, Icon::Trash) {
        21.0
    } else {
        18.0
    };
    let icon_rect = egui::Rect::from_center_size(rect.center(), egui::vec2(visual, visual));
    // Hover animation only while the pointer is over the cell: in rest the
    // value is already settled, so nothing asks for another repaint.
    let hover = ui
        .ctx()
        .animate_bool_responsive(response.id.with("icon_hover"), response.hovered());
    let color = icons::lerp_color(tint, palette.text, hover * 0.18);
    icons::paint_animated(ui.painter(), icon, icon_rect, color, 1.5, hover);
    let clicked = response.clicked();
    clip_menu_tooltip(ui, &response, tip);
    clicked
}

/// A tinted wash for an icon cell, keyed to that action's own colour.
fn clip_menu_hover(tint: Color32, palette: Palette) -> Color32 {
    let alpha = if palette.dark { 44 } else { 32 };
    Color32::from_rgba_unmultiplied(tint.r(), tint.g(), tint.b(), alpha)
}

/// Icon-only hints sit above their cell with a small pointer aimed at it.
fn clip_menu_tooltip(ui: &egui::Ui, response: &egui::Response, tip: &str) {
    const DELAY: f64 = 0.4;
    let started = response.id.with("tip_started");
    if !response.hovered() {
        ui.ctx().data_mut(|data| data.remove_temp::<f64>(started));
        return;
    }
    let now = ui.input(|input| input.time);
    let start = ui.ctx().data(|data| data.get_temp::<f64>(started));
    let start = match start {
        Some(start) => start,
        None => {
            ui.ctx().data_mut(|data| data.insert_temp(started, now));
            now
        }
    };
    let elapsed = now - start;
    if elapsed < DELAY {
        // Wake once when the hint is due; while the pointer rests here there
        // is no continuous repaint.
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_secs_f64(DELAY - elapsed));
        return;
    }

    let palette = Palette::get(ui);
    let galley = ui.painter().layout_no_wrap(
        tip.to_owned(),
        egui::FontId::proportional(11.0),
        palette.text,
    );
    let text_size = galley.size();
    let pad_x = 7.0;
    let pad_top = 5.0;
    let pad_bottom = 3.0;
    let arrow_h = 5.0;
    let width = text_size.x + pad_x * 2.0;
    let mut tooltip = egui::Tooltip::for_widget(response);
    tooltip.popup = tooltip
        .popup
        .align(egui::RectAlign::TOP)
        .align_alternatives(&[])
        .gap(7.0)
        .width(width)
        .frame(egui::Frame::NONE);
    tooltip.show(|ui| {
        ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
        let (rect, _) = ui.allocate_exact_size(
            egui::vec2(width, pad_top + text_size.y + pad_bottom + arrow_h),
            egui::Sense::hover(),
        );
        let fill = theme::glass_menu(palette);
        let bubble =
            egui::Rect::from_min_max(rect.min, egui::pos2(rect.right(), rect.bottom() - arrow_h));
        ui.painter()
            .add(theme::glass_menu_surface(bubble, 7, palette));
        ui.painter().galley(
            egui::pos2(rect.left() + pad_x, rect.top() + pad_top),
            galley,
            palette.text,
        );
        let cx = rect.center().x;
        let base = bubble.bottom() - 1.0;
        ui.painter().add(egui::Shape::convex_polygon(
            vec![
                egui::pos2(cx - 4.0, base),
                egui::pos2(cx + 4.0, base),
                egui::pos2(cx, rect.bottom()),
            ],
            fill,
            egui::Stroke::NONE,
        ));
    });
}

/// Leading icon and label shared by the rows under the bar. The icon centre
/// sits on the same axis as the first toolbar cell.
fn clip_menu_lead(
    ui: &egui::Ui,
    rect: egui::Rect,
    icon: Icon,
    label: &str,
    palette: Palette,
    hovered: bool,
    id: egui::Id,
) {
    let icon_rect = egui::Rect::from_center_size(
        egui::pos2(rect.left() + ICON_AXIS, rect.center().y),
        egui::vec2(16.0, 16.0),
    );
    let hover = ui
        .ctx()
        .animate_bool_responsive(id.with("lead_hover"), hovered);
    let color = icons::lerp_color(palette.muted, palette.accent, hover * 0.45);
    icons::paint_animated(ui.painter(), icon, icon_rect, color, 1.45, hover);
    let galley = ui.painter().layout_no_wrap(
        label.to_owned(),
        egui::FontId::proportional(13.0),
        palette.text,
    );
    ui.painter().galley(
        egui::pos2(
            rect.left() + CLIP_MENU_CELL,
            rect.center().y - galley.size().y * 0.5,
        ),
        galley,
        palette.text,
    );
}

/// Right-hand chevron, drawn as a thin vector stroke on one fixed vertical
/// axis so every row lines up exactly.
fn clip_menu_arrow(ui: &egui::Ui, rect: egui::Rect, palette: Palette) {
    let slot = egui::Rect::from_center_size(
        egui::pos2(rect.right() - 16.0, rect.center().y),
        egui::vec2(14.0, 14.0),
    );
    icons::paint(ui.painter(), Icon::ChevronRight, slot, palette.muted, 1.4);
}

/// Lays `text` out on one line, dropping characters until it fits `max_width`.
fn clip_menu_fit(
    ui: &egui::Ui,
    text: &str,
    max_width: f32,
    font: egui::FontId,
    color: Color32,
) -> std::sync::Arc<egui::Galley> {
    let painter = ui.painter();
    let full = painter.layout_no_wrap(text.to_owned(), font.clone(), color);
    if full.size().x <= max_width {
        return full;
    }
    let mut cut = text.to_owned();
    while !cut.is_empty() {
        cut.pop();
        let candidate = format!("{cut}…");
        let galley = painter.layout_no_wrap(candidate, font.clone(), color);
        if galley.size().x <= max_width {
            return galley;
        }
    }
    painter.layout_no_wrap("…".to_owned(), font, color)
}

/// Compact clip sheet: a toolbar of icon actions and three rows below.
fn clip_menu_body(
    ui: &mut egui::Ui,
    clip: &Clip,
    category: &str,
    gallery: &Gallery,
    lang: Lang,
) -> Option<ClipCommand> {
    let palette = Palette::get(ui);
    let mut chosen = None;
    ui.style_mut().interaction.tooltip_delay = 0.4;
    ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
    widgets::animate_menu(ui);

    let favorite = gallery.library.favorites.contains(&clip.path);
    let tag_count = gallery
        .library
        .tags
        .get(&clip.path)
        .map(|tags| tags.len())
        .unwrap_or(0);

    let total_h = CLIP_MENU_BAR_H + 3.0 * CLIP_MENU_ROW_H;
    let (menu_rect, _) =
        ui.allocate_exact_size(egui::vec2(CLIP_MENU_WIDTH, total_h), egui::Sense::hover());
    let bar =
        egui::Rect::from_min_size(menu_rect.min, egui::vec2(CLIP_MENU_WIDTH, CLIP_MENU_BAR_H));
    // The action bar is a touch lighter than the rows below it at the same
    // glass strength, so it reads as a toolbar without any border.
    let lift = |channel: u8| (channel as f32 * 1.3).round().min(255.0) as u8;
    let bar_bg = Color32::from_rgba_unmultiplied(
        lift(palette.panel.r()),
        lift(palette.panel.g()),
        lift(palette.panel.b()),
        214,
    );
    ui.painter().rect_filled(
        bar,
        egui::CornerRadius {
            nw: OUTER_PX,
            ne: OUTER_PX,
            sw: INNER_PX,
            se: INNER_PX,
        },
        bar_bg,
    );

    let heart = if favorite {
        Icon::Heart
    } else {
        Icon::HeartOutline
    };
    let heart_tip = t(
        lang,
        if favorite {
            "remove_favorite"
        } else {
            "add_favorite"
        },
    );
    let actions = [
        (
            Icon::Play,
            palette.good,
            ClipCommand::Preview,
            t(lang, "preview_clip"),
        ),
        (
            Icon::Scissors,
            palette.accent,
            ClipCommand::Edit,
            t(lang, "edit_clip"),
        ),
        (
            heart,
            palette.accent,
            ClipCommand::ToggleFavorite,
            heart_tip,
        ),
        (
            Icon::Copy,
            palette.text,
            ClipCommand::CopyFile,
            t(lang, "copy_file"),
        ),
        (
            Icon::Link,
            palette.text,
            ClipCommand::CopyPath,
            t(lang, "copy_path"),
        ),
        (
            Icon::Folder,
            palette.text,
            ClipCommand::ShowInFolder,
            t(lang, "open_folder"),
        ),
        (
            Icon::Trash,
            palette.danger,
            ClipCommand::Delete,
            t(lang, "delete"),
        ),
    ];
    let mut x = bar.left();
    debug_assert_eq!(actions.len(), CLIP_MENU_ACTIONS);
    for (index, (icon, tint, command, tip)) in actions.iter().enumerate() {
        let rect = egui::Rect::from_min_size(
            egui::pos2(x, bar.top()),
            egui::vec2(CLIP_MENU_CELL, CLIP_MENU_BAR_H),
        );
        x += CLIP_MENU_CELL;
        let radius = egui::CornerRadius {
            nw: if index == 0 { OUTER_PX } else { INNER_PX },
            ne: if index == actions.len() - 1 {
                OUTER_PX
            } else {
                INNER_PX
            },
            sw: INNER_PX,
            se: INNER_PX,
        };
        if clip_menu_cell(ui, rect, *icon, *tint, radius, tip) {
            chosen = Some(*command);
            ui.close();
        }
    }

    let mut top = bar.bottom();

    // Assign to game: the game icon and its plain name sit inline on the right.
    let rect = egui::Rect::from_min_size(
        egui::pos2(menu_rect.left(), top),
        egui::vec2(CLIP_MENU_WIDTH, CLIP_MENU_ROW_H),
    );
    top += CLIP_MENU_ROW_H;
    let response = ui.interact(
        rect,
        ui.make_persistent_id("clip_menu_assign"),
        egui::Sense::click(),
    );
    if response.hovered() {
        ui.painter().rect_filled(
            rect,
            egui::CornerRadius::same(INNER_PX),
            widgets::menu_hover(palette),
        );
    }
    clip_menu_lead(
        ui,
        rect,
        Icon::Gamepad,
        t(lang, "assign_game"),
        palette,
        response.hovered(),
        response.id,
    );
    let arrow_x = rect.right() - 16.0;
    let text_right = arrow_x - 8.0;
    let text_max = (text_right - (rect.left() + CLIP_MENU_CELL + 4.0 + 14.0)).max(24.0);
    let category_ink = if response.hovered() {
        palette.text
    } else {
        palette.muted
    };
    let galley = clip_menu_fit(
        ui,
        category,
        text_max,
        egui::FontId::proportional(12.0),
        category_ink,
    );
    let text_left = text_right - galley.size().x;
    ui.painter().galley(
        egui::pos2(text_left, rect.center().y - galley.size().y * 0.5),
        galley,
        category_ink,
    );
    let game_slot = egui::Rect::from_center_size(
        egui::pos2(text_left - 4.0 - 7.0, rect.center().y),
        egui::vec2(14.0, 14.0),
    );
    gallery.paint_game_icon(ui.painter(), category, game_slot);
    clip_menu_arrow(ui, rect, palette);
    if response.clicked() {
        chosen = Some(ClipCommand::AssignGame);
        ui.close();
    }

    // Clip tags: only the bare number on the right.
    let rect = egui::Rect::from_min_size(
        egui::pos2(menu_rect.left(), top),
        egui::vec2(CLIP_MENU_WIDTH, CLIP_MENU_ROW_H),
    );
    top += CLIP_MENU_ROW_H;
    let response = ui.interact(
        rect,
        ui.make_persistent_id("clip_menu_tags"),
        egui::Sense::click(),
    );
    if response.hovered() {
        ui.painter().rect_filled(
            rect,
            egui::CornerRadius::same(INNER_PX),
            widgets::menu_hover(palette),
        );
    }
    clip_menu_lead(
        ui,
        rect,
        Icon::Tag,
        t(lang, "edit_tags"),
        palette,
        response.hovered(),
        response.id,
    );
    if tag_count > 0 {
        let count = ui.painter().layout_no_wrap(
            tag_count.to_string(),
            egui::FontId::proportional(11.0),
            palette.text,
        );
        let pill = egui::Rect::from_center_size(
            egui::pos2(rect.right() - 30.0 - count.size().x * 0.5, rect.center().y),
            egui::vec2(count.size().x + 12.0, 17.0),
        );
        ui.painter()
            .rect_filled(pill, egui::CornerRadius::same(7), palette.raised);
        ui.painter().galley(
            egui::pos2(
                pill.center().x - count.size().x * 0.5,
                rect.center().y - count.size().y * 0.5,
            ),
            count,
            palette.text,
        );
    }
    clip_menu_arrow(ui, rect, palette);
    if response.clicked() {
        chosen = Some(ClipCommand::EditTags);
        ui.close();
    }

    // Move to…: last row, so its hover squares off the bottom of the sheet.
    let rect = egui::Rect::from_min_size(
        egui::pos2(menu_rect.left(), top),
        egui::vec2(CLIP_MENU_WIDTH, CLIP_MENU_ROW_H),
    );
    let response = ui.interact(
        rect,
        ui.make_persistent_id("clip_menu_move"),
        egui::Sense::click(),
    );
    if response.hovered() {
        ui.painter().rect_filled(
            rect,
            egui::CornerRadius {
                nw: INNER_PX,
                ne: INNER_PX,
                sw: OUTER_PX,
                se: OUTER_PX,
            },
            widgets::menu_hover(palette),
        );
    }
    clip_menu_lead(
        ui,
        rect,
        Icon::MoveFolder,
        t(lang, "move_to"),
        palette,
        response.hovered(),
        response.id,
    );
    clip_menu_arrow(ui, rect, palette);
    if response.clicked() {
        chosen = Some(ClipCommand::MoveTo);
        ui.close();
    }

    chosen
}

/// Runs a right-click menu command on the clip it was opened for.
impl Gallery {
    fn run_clip_command(&mut self, command: ClipCommand, clip: &Clip, lang: Lang) {
        match command {
            ClipCommand::Preview => {
                self.marked.clear();
                self.open_clip(clip);
            }
            ClipCommand::Edit => {
                self.stop_playback();
                // When the menu is for the clip that is open in the preview,
                // the editor starts on the frame the user was looking at.
                self.edit_position = if self
                    .selected
                    .as_ref()
                    .is_some_and(|open| open.path == clip.path)
                {
                    self.current_position()
                } else {
                    0.0
                };
                self.edit_request = Some(clip.path.to_string_lossy().into_owned());
            }
            ClipCommand::AssignGame => self.open_assign(clip),
            ClipCommand::EditTags => self.open_tag_edit(clip),
            ClipCommand::MoveTo => self.open_move_to(clip),
            ClipCommand::ShowInFolder => {
                reveal_path(&clip.path.to_string_lossy());
            }
            ClipCommand::CopyPath => {
                self.ctx.copy_text(clip.path.to_string_lossy().into_owned());
                self.notice = Some(t(lang, "path_copied").to_owned());
            }
            ClipCommand::CopyFile => {
                if crate::drag_out::copy_file_to_clipboard(&clip.path) {
                    self.notice = Some(t(lang, "file_copied").to_owned());
                } else {
                    self.notice = Some(t(lang, "copy_failed").to_owned());
                }
            }
            ClipCommand::ToggleFavorite => self.toggle_favorite(&clip.path, lang),
            ClipCommand::Delete => {
                self.stop_playback();
                self.delete = Some(vec![clip.path.to_string_lossy().into_owned()]);
            }
        }
    }
}

/// Short human description of the file, e.g. "MP4 (Video)" or "PNG (Image)".
#[allow(dead_code)]
fn clip_kind(clip: &Clip, lang: Lang) -> String {
    let extension = clip
        .path
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_uppercase();
    let kind = if media::is_gallery_image(&clip.path) {
        t(lang, "kind_image")
    } else {
        t(lang, "kind_video")
    };
    if extension.is_empty() {
        kind.to_owned()
    } else {
        format!("{extension} ({kind})")
    }
}

fn dated_name(stem: &str) -> Option<(&str, chrono::NaiveDateTime)> {
    let stem = stem.strip_suffix(".DVR").unwrap_or(stem);
    let (prefix, time) = stem.rsplit_once(" - ")?;
    let (name, date) = prefix.rsplit_once(' ')?;
    let mut clock = time.split('.');
    let hours = clock.next()?;
    let minutes = clock.next()?;
    let seconds = clock.next()?;
    if let Some(frames) = clock.next() {
        if frames.len() != 2 || !frames.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
    }
    if clock.next().is_some() {
        return None;
    }
    let timestamp = chrono::NaiveDateTime::parse_from_str(
        &format!("{date} {hours}:{minutes}:{seconds}"),
        "%Y.%m.%d %H:%M:%S",
    )
    .ok()?;
    Some((name, timestamp))
}

fn original_export_name(stem: &str) -> &str {
    if let Some((base, _)) = stem.rsplit_once(" - CG ") {
        return base;
    }
    if let Some(legacy) = stem.strip_prefix("CutGut_") {
        if let Some((base, _)) = legacy.rsplit_once(".DVR_") {
            return base;
        }
    }
    stem
}

fn recording_date(clip: &Clip) -> Option<String> {
    recording_datetime(clip).map(|date| date.format("%Y-%m-%d %H:%M").to_string())
}

/// CutGut's own recorder names: `<label>_<YYYYMMDD-HHMMSS>_<n>s`.
fn cutgut_stamp(stem: &str) -> Option<chrono::NaiveDateTime> {
    let (head, seconds) = stem.rsplit_once('_')?;
    let (_, stamp) = head.rsplit_once('_')?;
    let digits = seconds.strip_suffix('s')?;
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    chrono::NaiveDateTime::parse_from_str(stamp, "%Y%m%d-%H%M%S").ok()
}

fn recording_datetime(clip: &Clip) -> Option<chrono::NaiveDateTime> {
    let stem = clip.path.file_stem()?.to_str()?;
    let stem = original_export_name(stem);
    if let Some(date) = cutgut_stamp(stem) {
        return Some(date);
    }
    let (name, date) = dated_name(stem)?;
    let folder = clip.path.parent()?.file_name()?.to_str()?;
    if game_icons::game_name(name).eq_ignore_ascii_case(&clip.group)
        || name.eq_ignore_ascii_case(folder)
    {
        Some(date)
    } else {
        None
    }
}

impl Drop for Gallery {
    fn drop(&mut self) {
        // Closing the window must stop the scan workers instead of letting them
        // finish probing a gallery nobody will see.
        self.scan_cancel.store(true, Ordering::Relaxed);
        self.thumb_pool.shutdown();
        self.duration_pool.shutdown();
    }
}

impl Gallery {
    /// Section name for the "by folder" grouping: the game folder inside a root,
    /// the root's own name for clips that sit directly in it.
    fn folder_label(&self, clip: &Clip, lang: Lang) -> String {
        if clip.group == OUTPUT_GROUP {
            return t(lang, "cutgut_output").to_owned();
        }
        for root in &self.dirs {
            if let Ok(relative) = clip.path.strip_prefix(root) {
                let mut parts = relative.components();
                if let (Some(first), Some(_)) = (parts.next(), parts.next()) {
                    return first.as_os_str().to_string_lossy().into_owned();
                }
                return Path::new(root)
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| root.clone());
            }
        }
        clip.path
            .parent()
            .and_then(Path::file_name)
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()
    }
}

/// Recording day of a clip, used as a section name when grouping by date.
fn date_label(clip: &Clip) -> String {
    recording_datetime(clip)
        .map(|date| date.format("%Y-%m-%d").to_string())
        .or_else(|| {
            chrono::Local
                .timestamp_opt(clip.mtime as i64, 0)
                .single()
                .map(|date| date.format("%Y-%m-%d").to_string())
        })
        .unwrap_or_default()
}

fn section_heading(ui: &egui::Ui, section: &Section<'_>, rect: Rect, game_icons: &GameIcons) {
    let palette = Palette::get(ui);
    let painter = ui.painter();
    let icon_rect = Rect::from_center_size(
        egui::pos2(rect.left() + 12.0, rect.center().y),
        Vec2::splat(24.0),
    );
    match section.icon {
        Some(icon) => icons::paint(painter, icon, icon_rect, palette.accent, 1.6),
        None if section.imported => {
            icons::paint(painter, Icon::Upload, icon_rect, palette.accent, 1.6)
        }
        None => game_icons.paint(painter, section.name.as_ref(), icon_rect),
    }
    let text = painter.layout_no_wrap(
        section.name.to_string(),
        FontId::proportional(15.0),
        palette.text,
    );
    let left = icon_rect.right() + 5.0;
    let right = left + text.size().x;
    painter.galley(
        egui::pos2(left, rect.center().y - text.size().y * 0.5),
        text,
        palette.text,
    );
    let count = painter.layout_no_wrap(
        section.clips.len().to_string(),
        FontId::monospace(10.5),
        palette.muted,
    );
    painter.galley(
        egui::pos2(right + 5.0, rect.center().y - count.size().y * 0.5),
        count,
        palette.muted,
    );
}

fn blurred_backdrop(path: &Path) -> Option<egui::ColorImage> {
    let image = image::open(path).ok()?.thumbnail(144, 90).to_rgba8();
    let blurred = image::imageops::blur(&image, 9.0);
    Some(egui::ColorImage::from_rgba_unmultiplied(
        [blurred.width() as usize, blurred.height() as usize],
        blurred.as_raw(),
    ))
}

fn format_time(seconds: f64) -> String {
    let total = seconds.max(0.0).round() as u64;
    format!("{}:{:02}", total / 60, total % 60)
}

/// Time under a scrubber drag, with tenths (`1:23.4`): the bubble has to
/// read exactly where the playhead is, not just the second it falls in.
fn format_time_precise(seconds: f64) -> String {
    let tenths = (seconds.max(0.0) * 10.0).round() as u64;
    format!("{}:{:02}.{}", tenths / 600, tenths / 10 % 60, tenths % 10)
}

/// Gallery duration badge: `30s`, `1m 30s`, or `1h 2m 3s` over an hour.
/// Gallery duration badge: `30s`, `1m 30s`, or `1h 2m 3s` over an hour.
/// Zero trailing units are omitted, so exactly a minute is just `1m`.
fn format_duration(seconds: f64) -> String {
    let total = seconds.max(0.0).round() as u64;
    if total < 60 {
        format!("{total}s")
    } else if total < 3600 {
        let (minutes, secs) = (total / 60, total % 60);
        if secs == 0 {
            format!("{minutes}m")
        } else {
            format!("{minutes}m {secs}s")
        }
    } else {
        let (hours, minutes, secs) = (total / 3600, (total % 3600) / 60, total % 60);
        if minutes == 0 && secs == 0 {
            format!("{hours}h")
        } else if secs == 0 {
            format!("{hours}h {minutes}m")
        } else {
            format!("{hours}h {minutes}m {secs}s")
        }
    }
}

fn format_clip_date(epoch_secs: u64) -> String {
    chrono::Local
        .timestamp_opt(epoch_secs as i64, 0)
        .single()
        .map(|dt| dt.format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_else(|| media::format_date_time(epoch_secs))
}

fn truncate_middle(text: &str, max: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= max {
        return text.to_string();
    }
    let head = max / 2 - 1;
    let tail = max - head - 1;
    let start: String = chars.iter().take(head).collect();
    let end: String = chars.iter().skip(chars.len() - tail).collect();
    format!("{start}…{end}")
}

pub(crate) fn open_folder(path: &str) -> bool {
    let folder = Path::new(path);
    folder.is_dir() && crate::shell::open_folder(folder).is_ok()
}

/// One clip action: a labelled button, or a plain square icon when the panel is
/// too narrow for labels. Returns whether it was clicked.
fn action_button(ui: &mut egui::Ui, icon: Icon, label: &str, kind: BtnKind, compact: bool) -> bool {
    if compact {
        widgets::icon_square(ui, icon, label, 34.0).clicked()
    } else {
        widgets::glass_action_button(ui, icon, label, kind).clicked()
    }
}

/// Width the preview's labelled actions need on one row: their text plus the
/// fixed padding of `glass_action_button`, and the gaps between them.
fn actions_width(ui: &egui::Ui, lang: Lang) -> f32 {
    let font = FontId::proportional(13.0);
    let labelled: f32 = ["delete", "open_folder", "rename", "edit"]
        .iter()
        .map(|key| {
            ui.painter()
                .layout_no_wrap(t(lang, key).to_owned(), font.clone(), Color32::WHITE)
                .size()
                .x
                + 53.0
        })
        .sum();
    // Snapshot and Copy stay icon-only squares, hint or no hint.
    labelled + 2.0 * widgets::TOOLBAR_HEIGHT + ui.spacing().item_spacing.x * 5.0
}

fn reveal_path(path: &str) {
    let _ = crate::shell::reveal_file(Path::new(path));
}
