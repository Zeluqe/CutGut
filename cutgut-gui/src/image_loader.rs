//! Bounded image decoding shared by the theme, gallery and icon loaders.
//!
//! Every file that reaches a decoder is user-controlled (a picked background,
//! a gallery photo, a dropped icon), so each decode goes through
//! `image::Limits` first: without them a small crafted file can claim a huge
//! canvas and force a multi-gigabyte allocation on the UI thread.

use std::io;
use std::path::Path;

/// Full-size photos and custom backgrounds: a 4096x4096 RGB frame is 48 MiB.
pub const LARGE_MAX_SIDE: u32 = 4096;
pub const LARGE_MAX_ALLOC: u64 = 64 * 1024 * 1024;
/// Generated thumbnails, which the app itself writes at a few hundred pixels.
pub const SMALL_MAX_SIDE: u32 = 512;
pub const SMALL_MAX_ALLOC: u64 = 16 * 1024 * 1024;
/// Game cover art: displayed in small chips, but source art is often 1024px.
pub const ICON_MAX_SIDE: u32 = 1024;
pub const ICON_MAX_ALLOC: u64 = 32 * 1024 * 1024;

fn bounded_reader(
    path: &Path,
    max_side: u32,
    max_alloc: u64,
) -> io::Result<image::ImageReader<io::BufReader<std::fs::File>>> {
    let mut reader = image::ImageReader::open(path)?.with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(max_side);
    limits.max_image_height = Some(max_side);
    limits.max_alloc = Some(max_alloc);
    reader.limits(limits);
    Ok(reader)
}

/// Decodes an image with its canvas and allocation capped at the given bounds.
pub fn load_image_bounded(
    path: &Path,
    max_side: u32,
    max_alloc: u64,
) -> io::Result<image::DynamicImage> {
    bounded_reader(path, max_side, max_alloc)?
        .decode()
        .map_err(io::Error::other)
}

/// Like [`load_image_bounded`], but also applies the EXIF orientation tag.
pub fn load_image_bounded_oriented(
    path: &Path,
    max_side: u32,
    max_alloc: u64,
) -> io::Result<image::DynamicImage> {
    use image::ImageDecoder;
    let mut decoder = bounded_reader(path, max_side, max_alloc)?
        .into_decoder()
        .map_err(io::Error::other)?;
    let orientation = decoder.orientation().map_err(io::Error::other)?;
    let mut image = image::DynamicImage::from_decoder(decoder).map_err(io::Error::other)?;
    image.apply_orientation(orientation);
    Ok(image)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn images_over_the_side_limit_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let small = dir.path().join("small.png");
        image::DynamicImage::new_rgb8(8, 8).save(&small).unwrap();
        let loaded = load_image_bounded(&small, SMALL_MAX_SIDE, SMALL_MAX_ALLOC).unwrap();
        assert_eq!((loaded.width(), loaded.height()), (8, 8));

        let big = dir.path().join("big.png");
        image::DynamicImage::new_rgb8(64, 64).save(&big).unwrap();
        assert!(load_image_bounded(&big, 16, SMALL_MAX_ALLOC).is_err());
        assert!(load_image_bounded_oriented(&big, 16, SMALL_MAX_ALLOC).is_err());
        assert!(load_image_bounded(&big, SMALL_MAX_SIDE, SMALL_MAX_ALLOC).is_ok());
    }
}
