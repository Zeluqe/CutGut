//! Detail frames for the filmstrip, DaVinci-style.
//!
//! The strip is cut into slots: every slot is as wide as the strip is tall times
//! the clip's own shape, so frames touch edge to edge, never overlap and are
//! never stretched. Each slot names an exact moment of the clip, and the frame
//! drawn in it is the frame decoded for that moment.
//!
//! The scrub cache decodes a handful of frames per second, which is plenty while
//! the whole clip is on screen but a smear once the timeline is zoomed in. So the
//! visible span is decoded again, slot by slot, at exactly the times the slots
//! ask for: one `ffmpeg` seek per frame, a few decoders at a time, kept in one
//! budgeted cache so a zoom step back and forth is instant.
//!
//! While the zoom or the scroll is still moving, nothing is decoded: the strip
//! shows the nearest base frame it already has. Decoding only starts once the
//! view has been still for [`SETTLE`], only for the slots actually on screen, and
//! a new view cancels the job of the old one — so a fast wheel turns into a
//! single settled pass. When every visible slot is cached the cache is idle.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use eframe::egui::{self, ColorImage, Context, TextureHandle, TextureOptions};

use crate::process::Process;

/// How long the zoom/scroll must be still before decoding starts.
const SETTLE: Duration = Duration::from_millis(150);
/// Cells one view may decode. A wider window than this shows the nearest
/// decoded cell for the extra slots instead of paying for a decoder each.
const MAX_CELLS: usize = 32;
/// Decoders running at once while a view is built.
const PARALLEL: usize = 3;
/// Memory the sharp frames may hold, in RGBA bytes.
const BUDGET_BYTES: usize = 64_000_000;

/// Width one slot occupies at a given strip height, keeping the clip's own
/// shape: `tile_w = strip_height * aspect`. A slot is never wider or narrower
/// than this, so a frame is drawn at its native proportions.
pub fn slot_width(strip_height: f32, aspect: f32) -> f32 {
    (strip_height * aspect.clamp(0.05, 20.0)).clamp(1.0, 8192.0)
}

/// How many slots of [`slot_width`] fit across the strip: `ceil(w / tile_w)`.
/// The last one is clipped by the strip, never stretched into it.
pub fn slot_count(strip_width: f32, slot_w: f32) -> usize {
    let count = (strip_width.max(1.0) / slot_w.max(0.5)).ceil();
    (count.max(1.0) as usize).min(4096)
}

/// One slot: where it starts (relative to the strip's left edge), how wide it
/// is, and the exact moment it covers.
///
/// `t = view_start + (x / strip_width) * view_duration`, measured at the slot's
/// centre, which is the moment a frame drawn in it should show.
pub fn slot_at(
    view_start: f64,
    view_span: f64,
    strip_width: f32,
    slot_w: f32,
    index: usize,
) -> (f32, f32, f64) {
    let left = index as f32 * slot_w;
    let width = slot_w.min((strip_width - left).max(0.0));
    let center = left + width * 0.5;
    let time = view_start + f64::from(center / strip_width.max(1.0)) * view_span;
    (left, width, time)
}

/// A sharp frame as it sits in the cache: the moment it was decoded for and the
/// texture holding it.
pub struct StripView {
    /// Slot times and the texture of their own cell, when it has one.
    cells: Vec<(f64, Option<egui::TextureId>)>,
}

impl StripView {
    /// The sharpest frame for a slot at `time`: its own cell when that cell has
    /// arrived, otherwise the nearest cell that has. `None` means nothing is
    /// ready yet and the caller should keep drawing the base frame.
    pub fn frame(&self, time: f64) -> Option<(egui::TextureId, f64)> {
        let index = match self
            .cells
            .binary_search_by(|(at, _)| at.partial_cmp(&time).unwrap_or(std::cmp::Ordering::Equal))
        {
            Ok(index) => index,
            Err(index) => index.min(self.cells.len().saturating_sub(1)),
        };
        if self.cells.is_empty() {
            return None;
        }
        // Walk outwards from the slot's own cell, so a hole in the strip is
        // bridged by the nearest frame the decoders have finished.
        for step in 0..self.cells.len() {
            for side in [index.checked_sub(step), Some(index + step)] {
                let Some(at) = side.filter(|at| *at < self.cells.len()) else {
                    continue;
                };
                let (time, texture) = self.cells[at];
                if let Some(texture) = texture {
                    return Some((texture, time));
                }
            }
        }
        None
    }
}

struct Frame {
    /// Decoded pixels, held only until the texture exists: a frame arrives on a
    /// worker thread, and textures can only be made on the UI thread.
    image: Option<Arc<ColorImage>>,
    texture: Option<TextureHandle>,
    used: u64,
}

#[derive(Default)]
struct Db {
    /// One entry per decoded moment, keyed by its millisecond.
    frames: HashMap<u64, Frame>,
    /// Moments the view on screen still needs: never evicted.
    pinned: Vec<u64>,
}

impl Db {
    fn holds(&self, ms: u64) -> bool {
        self.frames.contains_key(&ms)
    }

    fn touch(&mut self, ms: u64, tick: u64) -> Option<&Frame> {
        let frame = self.frames.get_mut(&ms)?;
        frame.used = tick;
        Some(frame)
    }

    fn bytes(&self) -> usize {
        self.frames
            .values()
            .map(|frame| {
                frame
                    .texture
                    .as_ref()
                    .map_or(0, |texture| texture.size().iter().product::<usize>() * 4)
            })
            .sum()
    }

    /// Drops the least recently shown frames until the cache fits its budget
    /// again, never touching one the visible strip is waiting for.
    fn trim(&mut self) {
        if self.bytes() <= BUDGET_BYTES {
            return;
        }
        let mut order: Vec<(u64, u64)> = self
            .frames
            .iter()
            .map(|(ms, frame)| (frame.used, *ms))
            .collect();
        order.sort_unstable();
        for (_, ms) in order {
            if self.bytes() <= BUDGET_BYTES {
                break;
            }
            if self.pinned.contains(&ms) {
                continue;
            }
            self.frames.remove(&ms);
        }
    }
}

/// Sharp frames for the slots under the filmstrip.
#[derive(Default)]
pub struct DetailCache {
    shared: Arc<Mutex<Db>>,
    stop: Arc<AtomicBool>,
    registry: Arc<Mutex<Vec<Process>>>,
    worker: Option<JoinHandle<()>>,
    /// View the UI is currently asking for, since when, and for which cells.
    wanted: Option<(u64, Vec<u64>)>,
    wanted_at: Option<Instant>,
    running: Option<u64>,
    /// Bumped every frame a view is asked for, for the LRU order.
    tick: u64,
}

impl DetailCache {
    /// Stops the decoders and drops every frame: a new clip means new pictures.
    pub fn clear(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.cancel_running();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        let mut db = self.lock();
        db.frames.clear();
        db.pinned.clear();
        drop(db);
        self.registry
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clear();
        self.wanted = None;
        self.wanted_at = None;
        self.running = None;
    }

    /// The sharp frames for the slot times in `times` (left to right), decoding
    /// whatever is missing once the view has been still for [`SETTLE`].
    ///
    /// `cell_px` is the width one frame should be decoded at: the slot width in
    /// physical pixels, so a frame is never upscaled into its slot.
    pub fn strip(
        &mut self,
        ctx: &Context,
        path: Option<&str>,
        aspect: f64,
        times: &[f64],
        cell_px: usize,
    ) -> StripView {
        self.tick += 1;
        self.collect(ctx);
        if times.is_empty() {
            return StripView { cells: Vec::new() };
        }
        // Extra slots beyond the budget borrow the nearest decoded cell, so the
        // strip covers its width evenly instead of only the left half.
        let picks: Vec<usize> = if times.len() <= MAX_CELLS {
            (0..times.len()).collect()
        } else {
            (0..MAX_CELLS)
                .map(|index| index * times.len() / MAX_CELLS)
                .collect()
        };
        let mut wanted: Vec<(usize, u64, f64)> = picks
            .iter()
            .map(|&index| (index, ms(times[index]), times[index]))
            .collect();
        wanted.sort_by_key(|(_, key, _)| *key);
        wanted.dedup_by_key(|(_, key, _)| *key);
        let cell = [
            cell_px.clamp(96, 384),
            even_height(cell_px.clamp(96, 384), aspect),
        ];
        let key = view_key(start_of(&wanted), &wanted, cell);

        {
            let mut db = self.lock();
            db.pinned = wanted.iter().map(|(_, key, _)| *key).collect();
        }
        self.sync(ctx, &wanted);

        // A view with every cell in the cache asks for nothing at all: no
        // decoder, no wake-up, no work while the timeline sits still.
        let missing: Vec<u64> = {
            let db = self.lock();
            wanted
                .iter()
                .map(|(_, key, _)| *key)
                .filter(|key| !db.holds(*key))
                .collect()
        };
        if !missing.is_empty() {
            if let Some(path) = path {
                self.request(ctx, path, cell, key, &wanted);
            }
        } else if self.wanted.as_ref().map(|(wanted, _)| *wanted) != Some(key) {
            self.wanted = Some((key, Vec::new()));
            self.wanted_at = None;
        }

        let view = {
            let mut db = self.lock();
            let tick = self.tick;
            let cells = wanted
                .iter()
                .map(|(_, key, time)| {
                    let texture = db
                        .touch(*key, tick)
                        .and_then(|frame| frame.texture.as_ref().map(|texture| texture.id()));
                    (*time, texture)
                })
                .collect();
            StripView { cells }
        };
        // Frames land one by one; keep the window awake until they are all in.
        if self.running.is_some() {
            ctx.request_repaint_after(Duration::from_millis(30));
        }
        view
    }

    /// Asks the decoder for the cells a settled view is missing.
    fn request(
        &mut self,
        ctx: &Context,
        path: &str,
        cell: [usize; 2],
        key: u64,
        wanted: &[(usize, u64, f64)],
    ) {
        if self.wanted.as_ref().map(|(wanted, _)| *wanted) != Some(key) {
            // Fast zooming replaces the target long before it settles: kill the
            // decoder now so it cannot compete with the next one.
            self.stop_and_kill();
            self.wanted = Some((key, wanted.iter().map(|(_, key, _)| *key).collect()));
            self.wanted_at = Some(Instant::now());
            ctx.request_repaint_after(SETTLE);
            return;
        }
        let Some(wanted_at) = self.wanted_at else {
            return;
        };
        let waited = wanted_at.elapsed();
        if waited < SETTLE {
            ctx.request_repaint_after(SETTLE - waited);
            return;
        }
        if self.running == Some(key) {
            return;
        }
        // A cancelled worker takes a moment to die; start once it is gone.
        if self.worker.is_some() {
            ctx.request_repaint_after(Duration::from_millis(16));
            return;
        }
        let missing: Vec<u64> = {
            let db = self.lock();
            wanted
                .iter()
                .map(|(_, key, _)| *key)
                .filter(|key| !db.holds(*key))
                .collect()
        };
        if missing.is_empty() {
            return;
        }
        self.stop = Arc::new(AtomicBool::new(false));
        self.running = Some(key);
        let shared = self.shared.clone();
        let stop = self.stop.clone();
        let registry = self.registry.clone();
        let path = path.to_owned();
        let aspect = cell[0] as f64 / cell[1].max(1) as f64;
        // A window that is otherwise idle would never wake up to collect the
        // finished frames, so the decoder asks for that repaint itself.
        let wake = ctx.clone();
        self.worker = Some(std::thread::spawn(move || {
            let job = Job {
                path,
                aspect,
                cell,
                shared,
                stop,
                registry,
            };
            job.run(&missing);
            wake.request_repaint();
        }));
    }

    /// Creates the textures the visible strip needs; frames already textured are
    /// reused, so a cell costs GPU memory once however often it is shown.
    fn sync(&mut self, ctx: &Context, wanted: &[(usize, u64, f64)]) {
        let mut db = self.lock();
        for (_, key, _) in wanted {
            let Some(frame) = db.frames.get_mut(key) else {
                continue;
            };
            if frame.texture.is_some() {
                continue;
            }
            let Some(image) = frame.image.take() else {
                continue;
            };
            frame.texture = Some(ctx.load_texture(
                format!("timeline-cell-{key}"),
                image.as_ref().clone(),
                TextureOptions::LINEAR,
            ));
        }
        db.trim();
    }

    /// Reaps a finished worker.
    fn collect(&mut self, ctx: &Context) {
        if let Some(worker) = &self.worker {
            if !worker.is_finished() {
                return;
            }
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
            self.running = None;
            ctx.request_repaint();
        }
    }

    fn stop_and_kill(&mut self) {
        if self.running.is_some() {
            self.stop.store(true, Ordering::Relaxed);
            self.cancel_running();
            self.running = None;
        }
    }

    fn cancel_running(&self) {
        for process in self
            .registry
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .iter()
        {
            process.cancel();
        }
    }

    fn lock(&self) -> MutexGuard<'_, Db> {
        self.shared
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }
}

impl Drop for DetailCache {
    fn drop(&mut self) {
        self.clear();
    }
}

/// One decode pass over the cells a view is missing.
struct Job {
    path: String,
    aspect: f64,
    cell: [usize; 2],
    shared: Arc<Mutex<Db>>,
    stop: Arc<AtomicBool>,
    registry: Arc<Mutex<Vec<Process>>>,
}

impl Job {
    fn run(&self, cells: &[u64]) {
        for wave in cells.chunks(PARALLEL) {
            if self.stop.load(Ordering::Relaxed) {
                return;
            }
            let mut decoders = Vec::new();
            for &key in wave {
                let process = Process::default();
                self.registry
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .push(process.clone());
                let path = self.path.clone();
                let aspect = self.aspect;
                let cell = self.cell;
                decoders.push(std::thread::spawn(move || {
                    let image = grab(&process, &path, key as f64 / 1000.0, cell, aspect)?;
                    Some((key, image))
                }));
            }
            for decoder in decoders {
                let Ok(Some((key, image))) = decoder.join().map_err(|_| ()) else {
                    continue;
                };
                if self.stop.load(Ordering::Relaxed) {
                    return;
                }
                let mut db = self
                    .shared
                    .lock()
                    .unwrap_or_else(|error| error.into_inner());
                db.frames.entry(key).or_insert(Frame {
                    image: Some(Arc::new(image)),
                    texture: None,
                    used: 0,
                });
            }
        }
    }
}

/// One frame at `key`, scaled to the cell and centre-cropped, so the clip keeps
/// the shape the slot was cut for instead of being squashed into it.
fn grab(
    process: &Process,
    path: &str,
    time: f64,
    cell: [usize; 2],
    aspect: f64,
) -> Option<ColorImage> {
    let [width, _] = cell;
    let height = cell[1].max(1);
    // Cut to the slot's shape, not the clip's: a slot is the clip's shape
    // already, so the frame fills its cell exactly with no letterbox.
    let tall = (width as f64 / aspect.max(0.05)).round() as usize;
    let tall = tall.max(2) & !1;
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
            "-frames:v",
            "1",
            "-filter_threads",
            "1",
            "-vf",
            &format!(
                "scale={width}:{tall}:force_original_aspect_ratio=increase:flags=bilinear,crop={width}:{tall}"
            ),
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgba",
            "pipe:1",
        ])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    if process.spawn(&mut command).is_err() {
        return None;
    }
    let mut reader = process.stdout()?;
    let mut buffer = vec![0u8; width * height * 4];
    std::io::Read::read_exact(&mut reader, &mut buffer).ok()?;
    process.finish();
    Some(ColorImage::from_rgba_unmultiplied([width, height], &buffer))
}

/// Identity of a view: the same slots reuse the same frames, and a millisecond
/// of drift does not throw the cache away.
fn view_key(start: u64, cells: &[(usize, u64, f64)], cell: [usize; 2]) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    start.hash(&mut hasher);
    cell.hash(&mut hasher);
    for (_, key, _) in cells {
        key.hash(&mut hasher);
    }
    hasher.finish()
}

fn start_of(cells: &[(usize, u64, f64)]) -> u64 {
    cells.first().map_or(0, |(_, key, _)| *key)
}

/// Clip time as whole milliseconds: the cache keys and the decoders both use it,
/// so a slot always asks for the same frame.
fn ms(time: f64) -> u64 {
    (time.max(0.0) * 1000.0).round() as u64
}

/// Even height for a cell of `width`, so scalers and textures stay happy.
fn even_height(width: usize, aspect: f64) -> usize {
    let height = (width as f64 / aspect.clamp(0.05, 20.0) / 2.0).round() as usize * 2;
    height.clamp(2, 4320)
}

/// Nothing to draw yet: a view that knows no cells.
impl Default for StripView {
    fn default() -> Self {
        Self { cells: Vec::new() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The slot width comes from the strip height and the clip shape, so a
    /// 16:9 clip in an 85 px strip gives 151 px slots — seven of them across a
    /// 1080 px strip, the last one clipped.
    #[test]
    fn slots_follow_the_strip_height_and_the_clip_shape() {
        let width = slot_width(85.0, 16.0 / 9.0);
        assert!((width - 151.111).abs() < 0.01, "{width}");
        assert_eq!(slot_count(1080.0, width), 8);
        assert_eq!(slot_count(1080.0, 216.0), 5);
        assert_eq!(slot_count(0.0, 216.0), 1, "a strip never has zero slots");
    }

    /// Slots touch: no gap, no overlap, and the last one ends exactly at the
    /// strip's right edge.
    #[test]
    fn slots_touch_edge_to_edge() {
        let width = slot_width(85.0, 16.0 / 9.0);
        let count = slot_count(1000.0, width);
        let mut right = 0.0;
        for index in 0..count {
            let (left, slot, _) = slot_at(0.0, 10.0, 1000.0, width, index);
            assert!((left - right).abs() < 1e-4, "slot {index} leaves a gap");
            assert!(slot <= width + 1e-4);
            right = left + slot;
        }
        assert!(
            (right - 1000.0).abs() < 1e-3,
            "{right} does not reach the edge"
        );
    }

    /// Every slot names the moment it covers: `t = start + (x / width) * span`,
    /// so the frame under the playhead is the frame at that moment.
    #[test]
    fn a_slot_names_the_moment_it_covers() {
        let width = slot_width(85.0, 16.0 / 9.0);
        let (_, _, first) = slot_at(2.0, 4.0, 1000.0, width, 0);
        let (_, _, last) = slot_at(2.0, 4.0, 1000.0, width, slot_count(1000.0, width) - 1);
        let step = f64::from(width) / 1000.0 * 4.0;
        assert!((first - (2.0 + step * 0.5)).abs() < 1e-6, "{first}");
        assert!(last < 6.0 && last > 5.5, "{last}");
        // Zooming in narrows the span and every slot moves with it: the same
        // pixel now names a moment much closer to the view's left edge.
        let (_, _, zoomed) = slot_at(2.0, 0.5, 1000.0, width, 0);
        assert!(zoomed < first, "a shorter span must narrow the step");
        assert!((zoomed - 2.0).abs() < (first - 2.0).abs());
    }

    /// A view with holes still answers: the nearest decoded cell covers the
    /// slot, which is what keeps a half-decoded strip from flashing.
    #[test]
    fn a_hole_in_the_strip_is_bridged_by_the_nearest_cell() {
        let view = StripView {
            cells: vec![
                (1.0, None),
                (2.0, Some(egui::TextureId::User(7))),
                (3.0, None),
            ],
        };
        assert_eq!(view.frame(2.0), Some((egui::TextureId::User(7), 2.0)));
        assert_eq!(view.frame(1.0), Some((egui::TextureId::User(7), 2.0)));
        assert_eq!(view.frame(3.0), Some((egui::TextureId::User(7), 2.0)));
        assert_eq!(StripView::default().frame(1.0), None);
    }

    #[test]
    fn a_view_key_follows_its_slots() {
        let cells = vec![(0, 1000, 1.0), (1, 2000, 2.0)];
        let moved = vec![(0, 1000, 1.0), (1, 2001, 2.0)];
        assert_eq!(
            view_key(1000, &cells, [224, 126]),
            view_key(1000, &cells, [224, 126])
        );
        assert_ne!(
            view_key(1000, &cells, [224, 126]),
            view_key(1000, &moved, [224, 126])
        );
        assert_ne!(
            view_key(1000, &cells, [224, 126]),
            view_key(1000, &cells, [320, 180])
        );
    }

    #[test]
    fn tiles_keep_the_clip_shape() {
        assert_eq!(even_height(224, 16.0 / 9.0), 126);
        let portrait = even_height(224, 9.0 / 16.0);
        assert!(portrait > 224 && portrait.is_multiple_of(2), "{portrait}");
    }

    #[test]
    fn a_strip_leaves_the_decoder_stopped() {
        let cache = DetailCache::default();
        assert!(cache.shared.lock().unwrap().frames.is_empty());
        assert!(cache.worker.is_none());
        assert!(cache.running.is_none());
    }
}
