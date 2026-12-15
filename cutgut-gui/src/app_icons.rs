//! Native application icons, extracted from each app's `.exe` on
//! Windows and cached as PNGs under `%APPDATA%\CutGut\app-icons\`.
//!
//! The recorder learns an app's exe path when it first sees the process
//! (audio session scan / foreground window) and calls [`ensure_cached`];
//! the gallery then paints the cached PNG wherever the app appears
//! (track rows, gallery tiles, recording settings). Extraction is
//! best-effort: any failure leaves the caller with the previous
//! glyph/fallback art, and a failed slug is not retried again within
//! the process (the recorder scans continuously).

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

/// Lowercase slug for an app name or exe stem: alphanumerics kept,
/// everything else becomes `-`. Empty results fall back to `app`.
pub fn slug(name: &str) -> String {
    let mut out = String::new();
    for ch in name.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    let out = out.trim_matches('-').to_owned();
    if out.is_empty() {
        "app".to_owned()
    } else {
        out
    }
}

pub fn cache_dir() -> PathBuf {
    crate::settings::config_dir().join("app-icons")
}

pub fn cache_path(name: &str) -> PathBuf {
    cache_dir().join(format!("{}.png", slug(name)))
}

/// The cached PNG for `name`, when one has been extracted already.
pub fn cached_path(name: &str) -> Option<PathBuf> {
    let path = cache_path(name);
    path.is_file().then_some(path)
}

/// Extracts `exe`'s icon into the cache (once per name) and returns
/// whether a PNG is available afterwards. Cheap when already cached:
/// a single `is_file` check, which is what makes it safe to call from
/// the recorder's continuous scans.
pub fn ensure_cached(name: &str, exe: &Path) -> bool {
    let path = cache_path(name);
    if path.is_file() {
        return true;
    }
    static FAILED: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    let failed = FAILED.get_or_init(|| Mutex::default());
    let key = slug(name);
    if failed.lock().is_ok_and(|set| set.contains(&key)) {
        return false;
    }
    let extracted = save_icon_png(exe, &path);
    if !extracted {
        if let Ok(mut set) = failed.lock() {
            set.insert(key);
        }
        crate::log::write(
            "app-icons",
            format!("extraction failed for {}", exe.display()),
        );
    }
    extracted
}

fn save_icon_png(exe: &Path, path: &Path) -> bool {
    #[cfg(windows)]
    {
        let Some((width, height, rgba)) = platform::extract_rgba(exe, 64) else {
            return false;
        };
        let Some(image) = image::RgbaImage::from_raw(width, height, rgba) else {
            return false;
        };
        if std::fs::create_dir_all(cache_dir()).is_err() {
            return false;
        }
        // Write beside the target and rename, so a reader never sees a
        // half-written PNG.
        let tmp = path.with_extension("png.tmp");
        image.save(&tmp).is_ok() && std::fs::rename(&tmp, path).is_ok()
    }
    #[cfg(not(windows))]
    {
        let _ = (exe, path);
        false
    }
}

#[cfg(windows)]
mod platform {
    use std::path::Path;

    use windows::Win32::Graphics::Gdi::{
        CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits, GetObjectW, BITMAP, BITMAPINFO,
        DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        DestroyIcon, GetIconInfo, PrivateExtractIconsW, HICON, ICONINFO,
    };

    /// The exe's first icon at (about) `size` px, as straight RGBA.
    /// The returned icon handle is always destroyed; both bitmaps from
    /// `GetIconInfo` are deleted before returning.
    pub(super) fn extract_rgba(exe: &Path, size: i32) -> Option<(u32, u32, Vec<u8>)> {
        // The API takes a fixed 260-u16 buffer (MAX_PATH), zero-padded.
        let mut path_buf = [0u16; 260];
        for (i, unit) in exe.to_string_lossy().encode_utf16().enumerate() {
            if i >= path_buf.len() - 1 {
                break;
            }
            path_buf[i] = unit;
        }
        let mut icons = [HICON::default()];
        // SAFETY: `path_buf` is NUL-padded and lives for the call;
        // `icons` is a valid one-element out-param receiving an owned
        // handle on success.
        let count =
            unsafe { PrivateExtractIconsW(&path_buf, 0, size, size, Some(&mut icons), None, 0) };
        if count == 0 || icons[0].is_invalid() {
            return None;
        }
        let icon = icons[0];
        let rgba = icon_to_rgba(icon);
        // SAFETY: `icon` came from PrivateExtractIconsW, so ownership
        // is ours and it must be destroyed exactly once — here.
        unsafe {
            let _ = DestroyIcon(icon);
        }
        rgba
    }

    fn icon_to_rgba(icon: HICON) -> Option<(u32, u32, Vec<u8>)> {
        unsafe {
            let mut info = ICONINFO::default();
            // SAFETY: `info` is a valid out-param; checked before use.
            if GetIconInfo(icon, &mut info).is_err() {
                let _ = DeleteObject(HGDIOBJ(info.hbmMask.0));
                let _ = DeleteObject(HGDIOBJ(info.hbmColor.0));
                return None;
            }
            let rgba = read_color_bitmap(info.hbmColor);
            let _ = DeleteObject(HGDIOBJ(info.hbmColor.0));
            let _ = DeleteObject(HGDIOBJ(info.hbmMask.0));
            rgba
        }
    }

    fn read_color_bitmap(bitmap: HBITMAP) -> Option<(u32, u32, Vec<u8>)> {
        unsafe {
            let mut bmp = BITMAP::default();
            // SAFETY: `bmp` is a valid out-param for the bitmap's dims.
            let got = GetObjectW(
                HGDIOBJ(bitmap.0),
                std::mem::size_of::<BITMAP>() as i32,
                Some(&mut bmp as *mut BITMAP as *mut std::ffi::c_void),
            );
            if got == 0 || bmp.bmWidth <= 0 || bmp.bmHeight <= 0 {
                return None;
            }
            // A colour bitmap is square; a legacy combined bitmap is
            // twice as tall (colour XOR on top, mask below). Reading
            // `bmWidth` top-down rows gets the colour part either way.
            let side = bmp.bmWidth.min(bmp.bmHeight).min(256) as u32;
            let hdc: HDC = CreateCompatibleDC(None);
            let mut bmi = BITMAPINFO::default();
            bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFO>() as u32;
            bmi.bmiHeader.biWidth = side as i32;
            bmi.bmiHeader.biHeight = -(side as i32);
            bmi.bmiHeader.biPlanes = 1;
            bmi.bmiHeader.biBitCount = 32;
            let mut bgra = vec![0u8; (side * side * 4) as usize];
            // SAFETY: the buffer is exactly side×side×32bpp and the
            // request asks GetDIBits for those rows only.
            let lines = GetDIBits(
                hdc,
                bitmap,
                0,
                side,
                Some(bgra.as_mut_ptr() as *mut std::ffi::c_void),
                &mut bmi,
                DIB_RGB_COLORS,
            );
            let _ = DeleteDC(hdc);
            if lines == 0 {
                return None;
            }
            // BGRA (straight alpha) -> RGBA; a fully transparent pixel
            // with colour bits is a legacy icon without an alpha
            // channel, so treat its colour as opaque.
            let mut rgba = Vec::with_capacity(bgra.len());
            for px in bgra.chunks_exact(4) {
                let (b, g, r, a) = (px[0], px[1], px[2], px[3]);
                let a = if a == 0 && (r | g | b) != 0 { 255 } else { a };
                rgba.extend_from_slice(&[r, g, b, a]);
            }
            Some((side, side, rgba))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs_are_stable_and_safe() {
        assert_eq!(slug("Discord"), "discord");
        assert_eq!(slug("Counter-Strike 2"), "counter-strike-2");
        assert_eq!(slug("Overwatch.exe"), "overwatch-exe");
        assert_eq!(slug("  Mic (MCHOSE V9 PRO) "), "mic-mchose-v9-pro");
        assert_eq!(slug(""), "app");
        assert_eq!(slug("---"), "app");
    }

    #[cfg(windows)]
    #[test]
    fn extracts_our_own_icon() {
        // The dev exe embeds cutgut.ico, so extraction must succeed.
        let exe = std::env::current_exe().expect("current exe");
        let (w, h, rgba) = platform::extract_rgba(&exe, 64).expect("icon extraction");
        assert!((w, h) == (64, 64) || (w, h) == (32, 32), "got {w}x{h}");
        assert_eq!(rgba.len(), (w * h * 4) as usize);
        assert!(
            rgba.chunks(4).any(|px| px[3] > 0),
            "icon is fully transparent"
        );
    }
}
