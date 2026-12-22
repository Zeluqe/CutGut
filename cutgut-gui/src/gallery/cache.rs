//! Thumbnail and duration background workers for the gallery.
//!
//! Extracted from `gallery/mod.rs`: the off-UI-thread producers behind the
//! thumbnail textures and duration badges. The message types stay in the
//! parent module, which owns the receiving end.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use cutgut::media::{self, Clip};
use eframe::egui;

use super::{ClipInfoMsg, ThumbMsg};

/// Disk cache is deliberately larger than the GPU texture budget: a few
/// hundred clips can share it without turning gallery scrolling into disk
/// thrashing, while still having a hard upper bound.
const THUMB_CACHE_MAX_BYTES: u64 = 512 * 1024 * 1024;

/// Removes least-recently-written JPGs only when the cache exceeds its byte
/// budget. Age alone never causes deletion, and reading a thumbnail never
/// writes an LRU timestamp. JSON duration/info files and worker temp
/// directories are intentionally not touched.
pub(super) fn clean_thumbnail_cache(cache: &Path) -> usize {
    clean_thumbnail_cache_with_budget(cache, THUMB_CACHE_MAX_BYTES)
}

fn clean_thumbnail_cache_with_budget(cache: &Path, max_bytes: u64) -> usize {
    let Ok(entries) = std::fs::read_dir(cache) else {
        return 0;
    };
    let mut files = Vec::new();
    let mut total = 0_u64;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|extension| extension != "jpg") || !path.is_file() {
            continue;
        }
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        let modified = metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        total = total.saturating_add(metadata.len());
        files.push((path, metadata.len(), modified));
    }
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

pub(super) fn thumbnail_workers(
    cache: &Path,
    ctx: &egui::Context,
) -> (mpsc::Sender<Clip>, Receiver<ThumbMsg>) {
    let (requests, pending) = mpsc::channel::<Clip>();
    let (results, received) = mpsc::channel();
    let pending = Arc::new(Mutex::new(pending));
    for _ in 0..3 {
        let pending = pending.clone();
        let results = results.clone();
        let cache = cache.to_path_buf();
        let ctx = ctx.clone();
        std::thread::spawn(move || loop {
            let Ok(clip) = pending.lock().unwrap().recv() else {
                break;
            };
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
            if results.send(ThumbMsg { clip, image }).is_err() {
                break;
            }
            ctx.request_repaint();
        });
    }
    (requests, received)
}

pub(super) fn clip_info_workers(
    ctx: &egui::Context,
) -> (mpsc::Sender<Clip>, Receiver<ClipInfoMsg>) {
    let (requests, pending) = mpsc::channel::<Clip>();
    let (results, received) = mpsc::channel();
    let pending = Arc::new(Mutex::new(pending));
    for _ in 0..2 {
        let pending = pending.clone();
        let results = results.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || loop {
            let Ok(clip) = pending.lock().unwrap().recv() else {
                break;
            };
            let info = media::probe_clip_info(&clip.path);
            if results.send(ClipInfoMsg { clip, info }).is_err() {
                break;
            }
            ctx.request_repaint();
        });
    }
    (requests, received)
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
}
