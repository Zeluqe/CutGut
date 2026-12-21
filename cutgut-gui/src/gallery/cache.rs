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

use cutgut::media::{self, Clip};
use eframe::egui;

use super::{ClipInfoMsg, ThumbMsg};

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
