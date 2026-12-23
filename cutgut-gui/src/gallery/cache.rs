//! Thumbnail and duration background workers for the gallery.
//!
//! Extracted from `gallery/mod.rs`: the off-UI-thread producers behind the
//! thumbnail textures and duration badges. The message types stay in the
//! parent module, which owns the receiving end.

use std::collections::{hash_map::DefaultHasher, VecDeque};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Condvar, Mutex};
use std::time::SystemTime;

use cutgut::media::{self, Clip};
use eframe::egui;

use super::{ClipInfoMsg, ThumbMsg};

const MAX_THUMBNAIL_WORKERS: usize = 6;
const MAX_MEDIA_INFO_WORKERS: usize = 4;

struct WorkerState<T> {
    queue: VecDeque<T>,
    active: usize,
    max_workers: usize,
    shutdown: bool,
}

struct WorkerShared<T> {
    state: Mutex<WorkerState<T>>,
    wake: Condvar,
}

impl<T> WorkerShared<T> {
    fn new(max_workers: usize, active: usize) -> Self {
        Self {
            state: Mutex::new(WorkerState {
                queue: VecDeque::new(),
                active: active.max(1).min(max_workers),
                max_workers,
                shutdown: false,
            }),
            wake: Condvar::new(),
        }
    }
}

/// A sending half of a dynamically sized worker pool. It deliberately keeps
/// the same `.send()` call shape as `mpsc::Sender`, so gallery request code
/// does not need to know about the pool implementation.
pub(super) struct WorkerSender<T> {
    shared: Arc<WorkerShared<T>>,
}

impl<T> Clone for WorkerSender<T> {
    fn clone(&self) -> Self {
        Self {
            shared: Arc::clone(&self.shared),
        }
    }
}

impl<T> WorkerSender<T> {
    pub(super) fn send(&self, value: T) -> Result<(), mpsc::SendError<T>> {
        let mut state = self
            .shared
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if state.shutdown {
            return Err(mpsc::SendError(value));
        }
        state.queue.push_back(value);
        // notify_all is intentional: the awakened thread may have an index
        // above the current active count and go straight back to sleep.
        self.shared.wake.notify_all();
        Ok(())
    }
}

/// Owns the request sender, result receiver and dynamic worker control for one
/// gallery job type.
pub(super) struct WorkerPool<T, R> {
    pub(super) sender: WorkerSender<T>,
    pub(super) results: Receiver<R>,
    shared: Arc<WorkerShared<T>>,
}

impl<T, R> WorkerPool<T, R> {
    pub(super) fn set_active(&self, active: usize) {
        let mut state = self
            .shared
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        state.active = active.max(1).min(state.max_workers);
        self.shared.wake.notify_all();
    }

    pub(super) fn shutdown(&self) {
        let mut state = self
            .shared
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        state.shutdown = true;
        self.shared.wake.notify_all();
    }
}

impl<T, R> Drop for WorkerPool<T, R> {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Spawns the maximum number of threads up front, but only the first `active`
/// indices may dequeue work. Changing the profile therefore does not restart
/// channels or lose queued clips; workers above the new limit finish their
/// current job and then wait.
fn spawn_worker_pool<T, R, F>(
    shared: Arc<WorkerShared<T>>,
    ctx: egui::Context,
    process: F,
) -> WorkerPool<T, R>
where
    T: Send + 'static,
    R: Send + 'static,
    F: Fn(T) -> R + Send + Sync + 'static,
{
    let (results_tx, results_rx) = mpsc::channel();
    let max_workers = shared
        .state
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .max_workers;
    let process = Arc::new(process);
    for index in 0..max_workers {
        let shared = Arc::clone(&shared);
        let results = results_tx.clone();
        let ctx = ctx.clone();
        let process = Arc::clone(&process);
        std::thread::spawn(move || loop {
            let item = {
                let mut state = shared
                    .state
                    .lock()
                    .unwrap_or_else(|error| error.into_inner());
                loop {
                    if state.shutdown {
                        return;
                    }
                    if !state.queue.is_empty() && index < state.active {
                        break state.queue.pop_front().expect("queue was checked");
                    }
                    state = shared
                        .wake
                        .wait(state)
                        .unwrap_or_else(|error| error.into_inner());
                }
            };
            // A malformed clip or a third-party decoder must not kill the
            // worker: the item has already been dequeued and the queue lock is
            // released, so this worker can continue with the next request.
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| process(item)));
            let result = match result {
                Ok(result) => result,
                Err(payload) => {
                    let message = if let Some(message) = payload.downcast_ref::<&str>() {
                        (*message).to_string()
                    } else if let Some(message) = payload.downcast_ref::<String>() {
                        message.clone()
                    } else {
                        "non-string panic payload".to_string()
                    };
                    crate::log::write(
                        "gallery-workers",
                        format!("worker task panicked; skipping it: {message}"),
                    );
                    continue;
                }
            };
            if results.send(result).is_err() {
                return;
            }
            ctx.request_repaint();
        });
    }
    drop(results_tx);
    WorkerPool {
        sender: WorkerSender {
            shared: Arc::clone(&shared),
        },
        results: results_rx,
        shared,
    }
}

fn thumbnail_files(cache: &Path) -> Vec<(PathBuf, u64, SystemTime)> {
    let Ok(entries) = std::fs::read_dir(cache) else {
        return Vec::new();
    };
    let mut files = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|extension| extension != "jpg") || !path.is_file() {
            continue;
        }
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        let modified = metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        files.push((path, metadata.len(), modified));
    }
    files
}

/// Current bytes occupied by cached JPG thumbnails. JSON duration/info files
/// and worker scratch directories are deliberately excluded.
pub(super) fn thumbnail_cache_usage(cache: &Path) -> u64 {
    thumbnail_files(cache)
        .into_iter()
        .fold(0_u64, |total, (_, len, _)| total.saturating_add(len))
}

/// Removes least-recently-written JPGs only when the cache exceeds its byte
/// budget. Age alone never causes deletion, and reading a thumbnail never
/// writes an LRU timestamp. JSON duration/info files and worker temp
/// directories are intentionally not touched.
pub(super) fn clean_thumbnail_cache_with_budget(cache: &Path, max_bytes: u64) -> usize {
    let mut files = thumbnail_files(cache);
    let mut total = files
        .iter()
        .fold(0_u64, |total, (_, len, _)| total.saturating_add(*len));
    if total <= max_bytes {
        return 0;
    }
    files.sort_by(|left, right| left.2.cmp(&right.2).then_with(|| left.0.cmp(&right.0)));

    let mut removed = 0;
    for (path, len, _) in files {
        if total <= max_bytes {
            break;
        }
        if std::fs::remove_file(&path).is_ok() {
            total = total.saturating_sub(len);
            removed += 1;
        }
    }
    removed
}

/// Removes every cached JPG, including zero-byte files, while preserving
/// duration/info metadata and active worker scratch directories.
pub(super) fn clear_thumbnail_cache(cache: &Path) -> usize {
    let mut removed = 0;
    for (path, _, _) in thumbnail_files(cache) {
        if std::fs::remove_file(path).is_ok() {
            removed += 1;
        }
    }
    removed
}

pub(super) fn thumbnail_workers(
    cache: &Path,
    ctx: &egui::Context,
    active: usize,
) -> WorkerPool<Clip, ThumbMsg> {
    let shared = Arc::new(WorkerShared::new(MAX_THUMBNAIL_WORKERS, active));
    let cache = cache.to_path_buf();
    spawn_worker_pool(shared, ctx.clone(), move |clip| {
        let path = thumb_cache_path(&cache, &clip);
        let image = if media::is_gallery_image(&clip.path) {
            load_gallery_image(&clip.path, 320)
        } else {
            read_thumbnail(&path).or_else(|| {
                std::fs::create_dir_all(&cache).ok()?;
                let scratch = tempfile::tempdir_in(&cache).ok()?;
                let thumbnail = scratch.path().join("thumbnail.jpg");
                let source = clip.path.to_string_lossy();
                let target = thumbnail.to_string_lossy();
                media::generate_thumbnail(&source, &target, Some(0.8))
                    .or_else(|_| media::generate_thumbnail(&source, &target, Some(0.0)))
                    .ok()?;
                let image = read_thumbnail(&thumbnail)?;
                let _ = std::fs::rename(thumbnail, path);
                Some(image)
            })
        };
        ThumbMsg { clip, image }
    })
}

pub(super) fn clip_info_workers(
    ctx: &egui::Context,
    active: usize,
) -> WorkerPool<Clip, ClipInfoMsg> {
    let shared = Arc::new(WorkerShared::new(MAX_MEDIA_INFO_WORKERS, active));
    spawn_worker_pool(shared, ctx.clone(), |clip| ClipInfoMsg {
        info: media::probe_clip_info(&clip.path),
        clip,
    })
}

pub(super) fn load_gallery_image(path: &Path, max_side: u32) -> Option<egui::ColorImage> {
    // A gallery photo is user-controlled and can be tens of megapixels; bound
    // the decode before downscaling to the thumbnail size.
    let mut image = crate::image_loader::load_image_bounded(
        path,
        crate::image_loader::LARGE_MAX_SIDE,
        crate::image_loader::LARGE_MAX_ALLOC,
    )
    .ok()?;
    if image.width().max(image.height()) > max_side {
        image = image.thumbnail(max_side, max_side);
    }
    let rgba = image.into_rgba8();
    Some(egui::ColorImage::from_rgba_unmultiplied(
        [rgba.width() as usize, rgba.height() as usize],
        rgba.as_raw(),
    ))
}

fn read_thumbnail(path: &Path) -> Option<egui::ColorImage> {
    let image = crate::image_loader::load_image_bounded(
        path,
        crate::image_loader::SMALL_MAX_SIDE,
        crate::image_loader::SMALL_MAX_ALLOC,
    )
    .ok()?
    .to_rgba8();
    Some(egui::ColorImage::from_rgba_unmultiplied(
        [image.width() as usize, image.height() as usize],
        image.as_raw(),
    ))
}

pub(super) fn thumb_cache_path(cache_dir: &Path, clip: &Clip) -> PathBuf {
    let mut hasher = DefaultHasher::new();
    clip.path.to_string_lossy().hash(&mut hasher);
    clip.mtime.hash(&mut hasher);
    let key = format!("{:016x}", hasher.finish());
    cache_dir.join(format!("{key}.jpg"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disk_cleanup_keeps_old_files_under_budget() {
        let dir = tempfile::tempdir().unwrap();
        let jpg = dir.path().join("old.jpg");
        std::fs::write(&jpg, b"thumbnail").unwrap();
        let file = std::fs::OpenOptions::new().write(true).open(&jpg).unwrap();
        file.set_modified(SystemTime::now() - std::time::Duration::from_secs(365 * 24 * 60 * 60))
            .unwrap();

        let removed = clean_thumbnail_cache_with_budget(dir.path(), 1024);

        assert_eq!(removed, 0);
        assert!(jpg.exists());
    }

    #[test]
    fn disk_cleanup_removes_oldest_only_over_budget_and_preserves_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("a-old.jpg");
        let new = dir.path().join("z-new.jpg");
        std::fs::write(&old, vec![b'o'; 6]).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&new, vec![b'n'; 6]).unwrap();
        let metadata = dir.path().join("durations.json");
        std::fs::write(&metadata, b"{}").unwrap();

        assert_eq!(clean_thumbnail_cache_with_budget(dir.path(), 12), 0);
        assert!(old.exists());
        assert!(new.exists());

        assert_eq!(clean_thumbnail_cache_with_budget(dir.path(), 10), 1);
        assert!(!old.exists());
        assert!(new.exists());
        assert!(metadata.exists());
    }

    #[test]
    fn usage_and_clear_only_touch_thumbnail_jpgs() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.jpg"), vec![b'a'; 6]).unwrap();
        std::fs::write(dir.path().join("b.jpg"), vec![b'b'; 6]).unwrap();
        std::fs::write(dir.path().join("empty.jpg"), []).unwrap();
        let metadata = dir.path().join("clip_info.json");
        std::fs::write(&metadata, b"{}").unwrap();

        assert_eq!(thumbnail_cache_usage(dir.path()), 12);
        assert_eq!(clear_thumbnail_cache(dir.path()), 3);
        assert_eq!(thumbnail_cache_usage(dir.path()), 0);
        assert!(metadata.exists());
    }

    #[test]
    fn worker_pool_accepts_profile_changes_and_shutdown() {
        let shared = Arc::new(WorkerShared::new(2, 1));
        let pool = spawn_worker_pool(shared, egui::Context::default(), |value: usize| value * 2);
        for value in 0..4 {
            pool.sender.send(value).unwrap();
        }
        let mut values = Vec::new();
        for _ in 0..4 {
            values.push(
                pool.results
                    .recv_timeout(std::time::Duration::from_secs(2))
                    .unwrap(),
            );
        }
        values.sort_unstable();
        assert_eq!(values, [0, 2, 4, 6]);

        pool.set_active(2);
        pool.sender.send(4).unwrap();
        assert_eq!(
            pool.results
                .recv_timeout(std::time::Duration::from_secs(2))
                .unwrap(),
            8
        );
        pool.shutdown();
        assert!(pool.sender.send(5).is_err());
    }

    #[test]
    fn worker_pool_survives_a_panicking_task() {
        let shared = Arc::new(WorkerShared::new(1, 1));
        let pool = spawn_worker_pool(shared, egui::Context::default(), |value: usize| {
            if value == 0 {
                panic!("intentional worker failure");
            }
            value * 2
        });

        pool.sender.send(0).unwrap();
        pool.sender.send(1).unwrap();

        assert_eq!(
            pool.results
                .recv_timeout(std::time::Duration::from_secs(2))
                .unwrap(),
            2
        );
        pool.shutdown();
    }
}
