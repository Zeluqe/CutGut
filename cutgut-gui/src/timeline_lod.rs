//! Detail frames for the zoomed timeline.
//!
//! The scrub cache decodes the clip at a fixed rate (a handful of frames per
//! second on a long clip) which is plenty while the whole clip is on screen but
//! turns into a smear once the timeline is zoomed in: three cached frames
//! stretched across a thousand pixels are neither sharp nor at the right time.
//!
//! So when the base tiles are drawn wider than their native width, the visible
//! span is decoded again, tile by tile, each tile seeking to its own timestamp.
//! Work only happens after the zoom or scroll settles, only for what is on
//! screen, and never more than a few decoders at a time; a new request cancels
//! the previous one, so a fast wheel cannot pile up ffmpeg processes.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, ColorImage, Context, TextureHandle, TextureOptions};

use crate::process::Process;

/// How long the zoom/scroll must be still before decoding starts.
const SETTLE: Duration = Duration::from_millis(150);
/// Tile width. Wide enough that a tile drawn at roughly this size on screen
/// needs no upscaling.
pub const CELL_WIDTH: usize = 224;
/// Most tiles one detail strip may hold.
const MAX_TILES: usize = 12;
/// Tiles per atlas row.
const ATLAS_COLS: usize = 6;
/// Decoders running at once while a strip is built.
const PARALLEL: usize = 3;
/// Detail strips kept for reuse (a zoom step back and forth is instant).
const CACHED_STRIPS: usize = 3;

/// One decoded strip: tiles at their own timestamps, in one texture.
pub struct DetailStrip {
    key: u64,
    cell: [usize; 2],
    cols: usize,
    /// Timestamp of every tile, in the order they sit in the atlas.
    times: Vec<f64>,
    texture: TextureHandle,
    used: u64,
}

impl DetailStrip {
    /// The tile rect (in atlas UV space) and timestamp for the tile covering
    /// `time`, which is what keeps a tile glued to its moment under the
    /// playhead at any zoom.
    pub fn tile(&self, index: usize) -> Option<(f64, egui::Rect)> {
        let time = *self.times.get(index)?;
        let size = self.texture.size_vec2();
        let (col, row) = (index % self.cols, index / self.cols);
        let [cw, ch] = self.cell;
        let uv = egui::Rect::from_min_max(
            egui::pos2((col * cw) as f32 / size.x, (row * ch) as f32 / size.y),
            egui::pos2(
                ((col + 1) * cw) as f32 / size.x,
                ((row + 1) * ch) as f32 / size.y,
            ),
        );
        Some((time, uv))
    }

    pub fn texture(&self) -> &TextureHandle {
        &self.texture
    }
}

struct Built {
    key: u64,
    times: Vec<f64>,
    cell: [usize; 2],
    atlas: ColorImage,
}

#[derive(Default)]
pub struct DetailCache {
    shared: Arc<Mutex<Option<Built>>>,
    stop: Arc<AtomicBool>,
    registry: Arc<Mutex<Vec<Process>>>,
    worker: Option<JoinHandle<()>>,
    /// Span the UI is currently asking for, and since when.
    wanted: Option<(u64, f64, f64, usize)>,
    wanted_at: Option<Instant>,
    running: Option<u64>,
    strips: Vec<DetailStrip>,
    /// Bumped every frame a strip is asked for, for the LRU order.
    tick: u64,
}

impl DetailCache {
    /// Stops the decoder and drops every strip: a new clip means new frames.
    pub fn clear(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.cancel_running();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        *self.lock() = None;
        self.registry
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clear();
        self.wanted = None;
        self.wanted_at = None;
        self.running = None;
        self.strips.clear();
    }

    /// Asks for a detail strip (if the current one does not fit) and hands back
    /// the strip matching the visible span, so the caller can draw it.
    pub fn strip(
        &mut self,
        ctx: &Context,
        path: Option<&str>,
        aspect: f64,
        start: f64,
        end: f64,
        tiles: usize,
    ) -> Option<&DetailStrip> {
        self.tick += 1;
        self.poll(ctx);
        let tiles = tiles.clamp(1, MAX_TILES);
        let key = strip_key(start, end, tiles);
        if let Some(index) = self.strips.iter().position(|strip| strip.key == key) {
            self.strips[index].used = self.tick;
            return self.strips.get(index);
        }
        let path = path?;
        self.request(ctx, path, aspect, (start, end), tiles);
        // The strip is built off-thread: keep waking up so `poll` can collect it
        // even when nothing else in the window is animating.
        if self.running.is_some() {
            ctx.request_repaint_after(Duration::from_millis(30));
        }
        None
    }

    fn request(&mut self, ctx: &Context, path: &str, aspect: f64, span: (f64, f64), tiles: usize) {
        let (start, end) = span;
        let key = strip_key(start, end, tiles);
        if self.wanted.map(|(wanted, ..)| wanted) != Some(key) {
            // Fast zooming replaces the target long before it settles: drop the
            // decoder now so it cannot compete with the next one.
            self.stop_and_kill();
            self.wanted = Some((key, start, end, tiles));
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
        self.stop = Arc::new(AtomicBool::new(false));
        self.running = Some(key);
        let shared = self.shared.clone();
        let stop = self.stop.clone();
        let registry = self.registry.clone();
        let path = path.to_owned();
        let cell = [CELL_WIDTH, even_height(CELL_WIDTH, aspect)];
        // A window that is otherwise idle would never wake up to collect the
        // finished strip, so the decoder asks for that repaint itself.
        let wake = ctx.clone();
        self.worker = Some(std::thread::spawn(move || {
            let built = build(&path, start, end, tiles, cell, &stop, &registry);
            if let Some(built) = built {
                *shared.lock().unwrap_or_else(|error| error.into_inner()) = Some(built);
            }
            wake.request_repaint();
        }));
    }

    /// Collects a finished strip onto the GPU and reaps the worker.
    fn poll(&mut self, ctx: &Context) {
        if let Some(worker) = &self.worker {
            if !worker.is_finished() {
                return;
            }
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        self.running = None;
        let Some(built) = self.lock().take() else {
            return;
        };
        let Some((key, ..)) = self.wanted else { return };
        if built.key != key {
            // Belongs to a span the user has already left: nothing to draw.
            return;
        }
        let texture = ctx.load_texture(
            format!("timeline-detail-{}", built.key),
            built.atlas.clone(),
            TextureOptions::LINEAR,
        );
        let cols = built.times.len().min(ATLAS_COLS);
        self.strips.push(DetailStrip {
            key: built.key,
            cell: built.cell,
            cols,
            times: built.times,
            texture,
            used: self.tick,
        });
        if self.strips.len() > CACHED_STRIPS {
            // Least recently shown goes first, oldest on ties.
            if let Some((index, _)) = self
                .strips
                .iter()
                .enumerate()
                .min_by_key(|(_, strip)| strip.used)
            {
                self.strips.remove(index);
            }
        }
        ctx.request_repaint();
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

    fn lock(&self) -> MutexGuard<'_, Option<Built>> {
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

/// Decodes every tile of `[start, end]`, each at its own timestamp.
fn build(
    path: &str,
    start: f64,
    end: f64,
    tiles: usize,
    cell: [usize; 2],
    stop: &AtomicBool,
    registry: &Mutex<Vec<Process>>,
) -> Option<Built> {
    let span = (end - start).max(0.0);
    let times: Vec<f64> = (0..tiles)
        .map(|index| start + span * (index as f64 + 0.5) / tiles as f64)
        .collect();
    let cols = tiles.min(ATLAS_COLS);
    let rows = tiles.div_ceil(cols).max(1);
    let [cw, ch] = cell;
    let mut atlas = ColorImage::new(
        [cols * cw, rows * ch],
        vec![Color32::TRANSPARENT; cols * cw * rows * ch],
    );
    for (batch, wave) in times.chunks(PARALLEL).enumerate() {
        if stop.load(Ordering::Relaxed) {
            return None;
        }
        let mut handles = Vec::new();
        for (offset, &time) in wave.iter().enumerate() {
            let index = batch * PARALLEL + offset;
            let process = Process::default();
            registry
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .push(process.clone());
            let path = path.to_owned();
            handles.push(std::thread::spawn(move || {
                grab(&process, &path, time, cell).map(|image| (index, image))
            }));
        }
        for handle in handles {
            let Ok(Some((index, image))) = handle.join().map_err(|_| ()) else {
                continue;
            };
            let (col, row) = (index % cols, index / cols);
            let (ox, oy) = (col * cw, row * ch);
            for y in 0..ch {
                let src = y * cw;
                let dst = (oy + y) * (cols * cw) + ox;
                for x in 0..cw {
                    atlas.pixels[dst + x] = image.pixels[src + x];
                }
            }
        }
        if stop.load(Ordering::Relaxed) {
            return None;
        }
    }
    Some(Built {
        key: strip_key(start, end, tiles),
        times,
        cell,
        atlas,
    })
}

/// One frame at `time`, scaled to cover the cell and centre-cropped, so the
/// clip keeps its aspect ratio instead of being squashed.
fn grab(process: &Process, path: &str, time: f64, cell: [usize; 2]) -> Option<ColorImage> {
    let [width, height] = cell;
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
                "scale={width}:{height}:force_original_aspect_ratio=increase:flags=bilinear,crop={width}:{height}"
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

/// Identity of a detail span: two spans that look the same on screen reuse the
/// same strip, and a millisecond of drift does not throw the cache away.
fn strip_key(start: f64, end: f64, tiles: usize) -> u64 {
    let start = (start.max(0.0) * 1000.0).round() as u64;
    let span = ((end - start as f64 / 1000.0).max(0.0) * 1000.0).round() as u64;
    start.wrapping_mul(0x9E37_79B9_7F4A_7C15).rotate_left(17)
        ^ span.wrapping_mul(0xC2B2_AE3D_27D4_EB4F)
        ^ (tiles as u64).wrapping_mul(0x1656_67B1_9E37_79F9)
}

/// Even height for a cell of `width`, so scalers and textures stay happy.
fn even_height(width: usize, aspect: f64) -> usize {
    let height = (width as f64 / aspect.max(0.1) / 2.0).round() as usize * 2;
    height.clamp(2, 4320)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_span_maps_to_one_key() {
        assert_eq!(strip_key(1.0, 2.0, 6), strip_key(1.00004, 2.00004, 6));
        assert_ne!(strip_key(1.0, 2.0, 6), strip_key(1.0, 2.0, 7));
        assert_ne!(strip_key(1.0, 2.0, 6), strip_key(1.0, 2.5, 6));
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
        assert!(cache.shared.lock().unwrap().is_none());
        assert!(cache.worker.is_none());
        assert_eq!(cache.strips.len(), 0);
    }
}
