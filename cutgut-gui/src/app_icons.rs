//! Native application icons, extracted from each app's `.exe` (or the
//! shortcut that launches it) on Windows and cached as PNGs under
//! `%APPDATA%\CutGut\app-icons\`.
//!
//! Two ways an icon is learned:
//! - the recorder knows the exe of the process it captures (audio
//!   session scan / foreground window) and calls [`ensure_cached`];
//! - the gallery only knows a name, so [`request`] hands it to a
//!   background worker that matches it against the Start Menu and
//!   Desktop shortcuts (`.lnk` and `.url`), reads the exe or icon file
//!   they point at and extracts the largest icon the file carries.
//!
//! The gallery then paints the cached PNG wherever the app appears
//! (track rows, gallery tiles, recording settings). Extraction is
//! best-effort: any failure leaves the caller with the previous
//! glyph/fallback art, and a failed slug is not retried again within
//! the process (the list is rescanned continuously).

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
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

#[allow(dead_code)]
pub fn cache_path(name: &str) -> PathBuf {
    cache_dir().join(format!("{}.png", slug(name)))
}

/// Counts the PNGs written to the cache: readers rescan the directory
/// only when this moved, so a still cache costs one atomic load.
static GENERATION: AtomicU64 = AtomicU64::new(0);

pub fn generation() -> u64 {
    GENERATION.load(Ordering::Relaxed)
}

/// Extracts `exe`'s icon into the cache (once per name) and returns
/// whether a PNG is available afterwards. Cheap when already cached:
/// a single `is_file` check, which is what makes it safe to call from
/// the recorder's continuous scans.
#[allow(dead_code)]
pub fn ensure_cached(name: &str, exe: &Path) -> bool {
    let path = cache_path(name);
    if path.is_file() {
        return true;
    }
    static FAILED: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    let failed = FAILED.get_or_init(Mutex::default);
    let key = slug(name);
    if failed.lock().is_ok_and(|set| set.contains(&key)) {
        return false;
    }
    let extracted = save_icon_png(exe, 0, &path);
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

/// Asks the background worker to find `name`'s icon among the Windows
/// shortcuts and cache it, and returns whether one is cached already.
/// Never touches the disk on the caller's thread, and a name is queued
/// at most once per process.
pub fn request(name: &str) -> bool {
    if cache_path(name).is_file() {
        return true;
    }
    #[cfg(windows)]
    shortcuts::request(name);
    #[cfg(not(windows))]
    {
        // No shortcut index off Windows: the recorder's known exe path
        // ([`ensure_cached`]) is the only source there.
        let _ = name;
    }
    false
}

#[allow(dead_code)]
fn save_icon_png(source: &Path, icon_index: i32, path: &Path) -> bool {
    #[cfg(windows)]
    {
        let Some((width, height, rgba)) = platform::largest_rgba(source, icon_index) else {
            return false;
        };
        save_rgba_png(width, height, rgba, path)
    }
    #[cfg(not(windows))]
    {
        let _ = (source, icon_index, path);
        false
    }
}

/// Writes RGBA pixels to `path` as a PNG, beside it first and renamed
/// after, so a reader never sees a half-written file.
#[cfg(windows)]
fn save_rgba_png(width: u32, height: u32, rgba: Vec<u8>, path: &Path) -> bool {
    let Some(image) = image::RgbaImage::from_raw(width, height, rgba) else {
        return false;
    };
    if std::fs::create_dir_all(cache_dir()).is_err() {
        return false;
    }
    let tmp = path.with_extension("png.tmp");
    let saved = image
        .save_with_format(&tmp, image::ImageFormat::Png)
        .is_ok();
    if saved && std::fs::rename(&tmp, path).is_ok() {
        GENERATION.fetch_add(1, Ordering::Relaxed);
        true
    } else {
        let _ = std::fs::remove_file(&tmp);
        false
    }
}

/// Shortcut matching, shared by the worker below: pure name/path
/// helpers live here (and are unit-tested everywhere), while the COM
/// and WinAPI work is Windows-only.
#[cfg(any(windows, test))]
mod shortcut {
    use std::path::{Path, PathBuf};

    /// One `.lnk`/`.url` file under a searched root.
    pub(super) struct Entry {
        /// Normalized file stem, see [`key`].
        pub(super) key: String,
        #[cfg_attr(not(windows), allow(dead_code))]
        pub(super) path: PathBuf,
    }

    /// Stems that never name the app itself.
    const NOISE: &[&str] = &[
        "uninstall",
        "odinstaluj",
        "readme",
        "license",
        "licence",
        "changelog",
        "documentation",
        "manual",
        "website",
        "help",
        "update",
        "repair",
    ];

    /// Matching key for a name or shortcut stem: lowercase
    /// alphanumerics only, a trailing `.exe` dropped, so `Chrome.exe`,
    /// `Google Chrome` and `chrome` all reduce to comparable text.
    pub(super) fn key(name: &str) -> String {
        let name = name.trim();
        let stem = name
            .rsplit_once('.')
            .filter(|(_, ext)| ext.eq_ignore_ascii_case("exe"))
            .map_or(name, |(stem, _)| stem);
        stem.chars()
            .filter(|ch| ch.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect()
    }

    /// How well a shortcut stem answers to a name: exact `3`, prefix
    /// `2`, substring `1`. Single letters and short fragments never
    /// match, so `Discord` does not claim `Discord Canary`'s icon.
    pub(super) fn match_score(name: &str, shortcut: &str) -> Option<u8> {
        if name.is_empty() || shortcut.is_empty() {
            return None;
        }
        if name == shortcut {
            return Some(3);
        }
        let (shorter, longer) = if name.len() <= shortcut.len() {
            (name, shortcut)
        } else {
            (shortcut, name)
        };
        if shorter.len() < 4 {
            return None;
        }
        if longer.starts_with(shorter) {
            return Some(2);
        }
        longer.contains(shorter).then_some(1)
    }

    /// Recursively collects shortcut files under `dir`; vendor folders
    /// nest a few levels at most, so the walk stops early.
    pub(super) fn collect(dir: &Path, depth: usize, into: &mut Vec<Entry>) {
        if depth > 4 {
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                collect(&path, depth + 1, into);
                continue;
            }
            let Some(extension) = path.extension() else {
                continue;
            };
            if !extension.eq_ignore_ascii_case("lnk") && !extension.eq_ignore_ascii_case("url") {
                continue;
            }
            let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
                continue;
            };
            let lowered = stem.to_lowercase();
            if NOISE.iter().any(|noise| lowered.contains(noise)) {
                continue;
            }
            let key = key(stem);
            if key.is_empty() {
                continue;
            }
            into.push(Entry { key, path });
        }
    }

    /// `IconFile`/`IconIndex` of a `.url` file's text, unquoted. Empty
    /// when the shortcut carries no icon of its own.
    pub(super) fn url_icon(text: &str) -> (Option<String>, i32) {
        let mut icon = None;
        let mut index = 0;
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let value = value.trim().trim_matches('"');
            match key.trim().to_ascii_lowercase().as_str() {
                "iconfile" if !value.is_empty() => icon = Some(value.to_owned()),
                "iconindex" => index = value.parse().unwrap_or(0),
                _ => {}
            }
        }
        (icon, index)
    }

    /// Expands `%VAR%` references (`%SystemRoot%\...` appears in icon
    /// locations); unknown names are left as they are.
    pub(super) fn expand_env(text: &str) -> String {
        let mut out = String::new();
        let mut rest = text;
        while let Some(start) = rest.find('%') {
            let Some(len) = rest[start + 1..].find('%') else {
                break;
            };
            let name = &rest[start + 1..start + 1 + len];
            out.push_str(&rest[..start]);
            match std::env::var(name) {
                Ok(value) => out.push_str(&value),
                Err(_) => out.push_str(&rest[start..start + len + 2]),
            }
            rest = &rest[start + len + 2..];
        }
        out.push_str(rest);
        out
    }
}

#[cfg(windows)]
mod shortcuts {
    use std::collections::HashSet;
    use std::path::{Path, PathBuf};
    use std::sync::mpsc::{self, Receiver, Sender};
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};

    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, IPersistFile, CLSCTX_INPROC_SERVER,
        COINIT_APARTMENTTHREADED, STGM_READ,
    };
    use windows::Win32::UI::Shell::IShellLinkW;
    use windows_core::{Interface, GUID, PCWSTR};

    /// `CLSID_ShellLink`: the shell link coclass (not generated by the
    /// windows crate, so spelled out like the other COM class ids).
    const CLSID_SHELL_LINK: GUID = GUID::from_u128(0x00021401_0000_0000_c000_000000000046);

    use super::shortcut::{self, Entry};

    /// How stale the shortcut listing may get before a miss rebuilds
    /// it: names only arrive when the game list changed, so a still
    /// list never scans.
    const RESCAN_AFTER: Duration = Duration::from_secs(120);

    static SENDER: OnceLock<Option<Sender<String>>> = OnceLock::new();
    static REQUESTED: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();

    /// Queues `name` for the worker unless it was queued (or failed)
    /// before, so the same name never costs a second lookup.
    pub(super) fn request(name: &str) {
        let requested = REQUESTED.get_or_init(Mutex::default);
        let Ok(mut requested) = requested.lock() else {
            return;
        };
        if !requested.insert(super::slug(name)) {
            return;
        }
        drop(requested);
        if let Some(sender) = sender() {
            let _ = sender.send(name.to_owned());
        }
    }

    fn sender() -> Option<&'static Sender<String>> {
        SENDER
            .get_or_init(|| {
                let (sender, queued) = mpsc::channel();
                std::thread::Builder::new()
                    .name("app-icons".into())
                    .spawn(move || serve(queued))
                    .ok()?;
                Some(sender)
            })
            .as_ref()
    }

    /// The one worker: builds the shortcut index on first use (and when
    /// it went stale), resolves each queued name and writes the PNG into
    /// the cache the gallery reads.
    fn serve(queued: Receiver<String>) {
        // The worker lives as long as the process, so the apartment is
        // never closed; STA is what the shell link object expects.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        let mut index: Option<Index> = None;
        for name in queued {
            let path = super::cache_path(&name);
            if path.is_file() {
                continue;
            }
            if index
                .as_ref()
                .is_none_or(|index| index.scanned.elapsed() >= RESCAN_AFTER)
            {
                index = Some(Index::scan());
            }
            let saved = index
                .as_ref()
                .and_then(|index| index.best(&name))
                .and_then(resolve)
                .is_some_and(|source| save(&source, &path));
            if !saved {
                crate::log::write("app-icons", format!("no shortcut icon for {name}"));
            }
        }
    }

    fn save(source: &Source, path: &Path) -> bool {
        let Some((width, height, rgba)) = source.rgba() else {
            return false;
        };
        super::save_rgba_png(width, height, rgba, path)
    }

    struct Index {
        entries: Vec<Entry>,
        scanned: Instant,
    }

    impl Index {
        fn scan() -> Self {
            let mut entries = Vec::new();
            for root in roots() {
                shortcut::collect(&root, 0, &mut entries);
            }
            Self {
                entries,
                scanned: Instant::now(),
            }
        }

        /// Best shortcut for `name`: exact stem matches beat prefix
        /// matches, which beat a plain substring; a shorter stem wins
        /// ties so `Discord` beats `Discord Canary`.
        fn best(&self, name: &str) -> Option<&Path> {
            let key = shortcut::key(name);
            self.entries
                .iter()
                .filter_map(|entry| {
                    shortcut::match_score(&key, &entry.key)
                        .map(|score| (score, entry.key.len(), &entry.path))
                })
                .max_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)))
                .map(|(_, _, path)| path.as_path())
        }
    }

    /// Where Windows keeps one shortcut per installed app and game.
    fn roots() -> Vec<PathBuf> {
        let mut roots = Vec::new();
        for (variable, relative) in [
            ("APPDATA", r"Microsoft\Windows\Start Menu\Programs"),
            ("PROGRAMDATA", r"Microsoft\Windows\Start Menu\Programs"),
            ("USERPROFILE", "Desktop"),
            ("PUBLIC", "Desktop"),
        ] {
            if let Some(base) = std::env::var_os(variable) {
                roots.push(PathBuf::from(base).join(relative));
            }
        }
        roots
    }

    /// What a shortcut points at, in the order the icon should be read.
    enum Source {
        /// An icon-capable file (exe, dll, ico, png) and its icon index.
        File { path: PathBuf, index: i32 },
        /// Nothing readable: let the shell draw the shortcut's own icon.
        Shell(PathBuf),
    }

    impl Source {
        fn rgba(&self) -> Option<(u32, u32, Vec<u8>)> {
            match self {
                Self::File { path, index } => {
                    let extension = path.extension().and_then(|ext| ext.to_str());
                    let bitmap = extension.is_some_and(|ext| {
                        ["png", "jpg", "jpeg", "webp"]
                            .iter()
                            .any(|known| ext.eq_ignore_ascii_case(known))
                    });
                    if bitmap {
                        // Icon files are rarely plain images, but a PNG
                        // icon location cannot go through the icon APIs.
                        let image = image::open(path).ok()?.to_rgba8();
                        Some((image.width(), image.height(), image.into_raw()))
                    } else {
                        super::platform::largest_rgba(path, *index)
                    }
                }
                Self::Shell(path) => super::platform::shell_rgba(path),
            }
        }
    }

    fn resolve(path: &Path) -> Option<Source> {
        match path.extension().and_then(|ext| ext.to_str()) {
            Some(ext) if ext.eq_ignore_ascii_case("lnk") => resolve_link(path),
            Some(ext) if ext.eq_ignore_ascii_case("url") => resolve_url(path),
            _ => None,
        }
    }

    /// A `.lnk`: the icon location it names, else the exe it launches,
    /// else whatever icon the shell shows for the shortcut itself.
    fn resolve_link(path: &Path) -> Option<Source> {
        let (target, icon, icon_index) = link_fields(path)?;
        let icon = shortcut::expand_env(icon.trim().trim_matches('"'));
        if !icon.is_empty() {
            return Some(Source::File {
                path: icon.into(),
                index: icon_index,
            });
        }
        if target.to_ascii_lowercase().ends_with(".exe") && !is_shell_host(&target) {
            return Some(Source::File {
                path: target.into(),
                index: 0,
            });
        }
        Some(Source::Shell(path.to_path_buf()))
    }

    /// A `.url`: its `IconFile` (a local exe, dll or ico; remote
    /// favicons cannot be fetched offline).
    fn resolve_url(path: &Path) -> Option<Source> {
        let text = read_text(path)?;
        let (icon, index) = shortcut::url_icon(&text);
        let icon = shortcut::expand_env(icon?.trim().trim_matches('"'));
        if icon.is_empty() || icon.contains("://") {
            return None;
        }
        Some(Source::File {
            path: icon.into(),
            index,
        })
    }

    /// Target path, icon path and icon index of a shell link.
    fn link_fields(path: &Path) -> Option<(String, String, i32)> {
        let wide = wide_path(path);
        unsafe {
            let link: IShellLinkW =
                CoCreateInstance(&CLSID_SHELL_LINK, None, CLSCTX_INPROC_SERVER).ok()?;
            let file: IPersistFile = link.cast().ok()?;
            file.Load(PCWSTR(wide.as_ptr()), STGM_READ).ok()?;
            let mut target = [0u16; 260];
            // The find-data out-param is optional in the C API.
            let _ = link.GetPath(&mut target, std::ptr::null_mut(), 0);
            let mut icon = [0u16; 260];
            let mut icon_index = 0i32;
            let _ = link.GetIconLocation(&mut icon, &mut icon_index);
            Some((wide_string(&target), wide_string(&icon), icon_index))
        }
    }

    /// `explorer.exe` shortcuts are UWP stubs: their icon lives in the
    /// app manifest, not in explorer, so the shell is asked instead.
    fn is_shell_host(target: &str) -> bool {
        Path::new(target)
            .file_name()
            .is_some_and(|file| file.eq_ignore_ascii_case("explorer.exe"))
    }

    fn read_text(path: &Path) -> Option<String> {
        let bytes = std::fs::read(path).ok()?;
        // `.url` files are ANSI, but the shell also writes UTF-16 LE.
        if bytes.starts_with(&[0xff, 0xfe]) {
            let units: Vec<u16> = bytes[2..]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| u16::from_le_bytes(*pair))
                .collect();
            Some(String::from_utf16_lossy(&units))
        } else {
            Some(String::from_utf8_lossy(&bytes).into_owned())
        }
    }

    /// NUL-terminated path in the fixed `MAX_PATH` buffer the Win32
    /// APIs here take.
    fn wide_path(path: &Path) -> [u16; 260] {
        use std::os::windows::ffi::OsStrExt;
        let mut wide = [0u16; 260];
        for (slot, unit) in wide
            .iter_mut()
            .zip(path.as_os_str().encode_wide().take(259))
        {
            *slot = unit;
        }
        wide
    }

    fn wide_string(buffer: &[u16]) -> String {
        let len = buffer
            .iter()
            .position(|unit| *unit == 0)
            .unwrap_or(buffer.len());
        String::from_utf16_lossy(&buffer[..len])
    }
}

#[cfg(windows)]
mod platform {
    use std::path::Path;

    use windows::Win32::Graphics::Gdi::{
        CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits, GetObjectW, BITMAP, BITMAPINFO,
        DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ,
    };
    use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_NORMAL;
    use windows::Win32::UI::Shell::{SHGetFileInfoW, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON};
    use windows::Win32::UI::WindowsAndMessaging::{
        DestroyIcon, GetIconInfo, PrivateExtractIconsW, HICON, ICONINFO,
    };
    use windows_core::PCWSTR;

    /// The largest icon `source` really carries, as straight RGBA.
    /// `PrivateExtractIconsW` scales whatever it finds up to the size it
    /// is asked for, so the ladder goes top-down and the first hit wins:
    /// 48, 64 and 32 only matter for files without a big icon.
    pub(super) fn largest_rgba(source: &Path, icon_index: i32) -> Option<(u32, u32, Vec<u8>)> {
        [256, 64, 48, 32]
            .into_iter()
            .find_map(|size| extract_rgba(source, icon_index, size))
    }

    /// The shell's icon for a file (the shortcut's own icon), as RGBA.
    pub(super) fn shell_rgba(path: &Path) -> Option<(u32, u32, Vec<u8>)> {
        let wide = wide_path(path);
        let mut info = SHFILEINFOW::default();
        let size = std::mem::size_of::<SHFILEINFOW>() as u32;
        // SAFETY: `wide` is NUL-terminated and lives for the call; `info`
        // is a valid out-param of the size passed.
        let found = unsafe {
            SHGetFileInfoW(
                PCWSTR(wide.as_ptr()),
                FILE_ATTRIBUTE_NORMAL,
                Some(&mut info),
                size,
                SHGFI_ICON | SHGFI_LARGEICON,
            )
        };
        if found == 0 || info.hIcon.is_invalid() {
            return None;
        }
        let rgba = icon_to_rgba(info.hIcon);
        // SAFETY: the handle was returned by SHGetFileInfoW and is ours.
        unsafe {
            let _ = DestroyIcon(info.hIcon);
        }
        rgba
    }

    /// NUL-terminated path in the fixed `MAX_PATH` buffer Win32 takes.
    fn wide_path(path: &Path) -> [u16; 260] {
        use std::os::windows::ffi::OsStrExt;
        let mut wide = [0u16; 260];
        for (slot, unit) in wide
            .iter_mut()
            .zip(path.as_os_str().encode_wide().take(259))
        {
            *slot = unit;
        }
        wide
    }

    /// `source`'s icon `icon_index` at (about) `size` px, as straight
    /// RGBA. The returned icon handle is always destroyed; both bitmaps
    /// from `GetIconInfo` are deleted before returning.
    fn extract_rgba(source: &Path, icon_index: i32, size: i32) -> Option<(u32, u32, Vec<u8>)> {
        // The API takes a fixed 260-u16 buffer (MAX_PATH), zero-padded.
        let wide = wide_path(source);
        let mut icons = [HICON::default()];
        // SAFETY: `wide` is NUL-terminated and lives for the call;
        // `icons` is a valid one-element out-param receiving an owned
        // handle on success.
        let count = unsafe {
            PrivateExtractIconsW(&wide, icon_index, size, size, Some(&mut icons), None, 0)
        };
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
            for px in bgra.as_chunks::<4>().0 {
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

    #[test]
    fn shortcut_keys_drop_exe_and_punctuation() {
        use shortcut::key;
        assert_eq!(key("Counter-Strike 2"), "counterstrike2");
        assert_eq!(key("Chrome.exe"), "chrome");
        assert_eq!(key("  Discord Canary "), "discordcanary");
        assert_eq!(key("RV There Yet?"), "rvthereyet");
        assert_eq!(key("Apex.EXE"), "apex");
    }

    #[test]
    fn matches_prefer_exact_then_prefix_then_substring() {
        use shortcut::match_score;
        assert_eq!(match_score("discord", "discord"), Some(3));
        assert_eq!(match_score("discord", "discordcanary"), Some(2));
        assert_eq!(match_score("chrome", "googlechrome"), Some(1));
        assert_eq!(match_score("cs2", "counterstrike2"), None);
        assert_eq!(match_score("", "discord"), None);
    }

    #[test]
    fn url_icons_read_iconfile_and_index() {
        use shortcut::url_icon;
        let (icon, index) = url_icon(
            "[InternetShortcut]\nURL=steam://rungameid/1\nIconFile=C:\\Games\\Among Us.exe\nIconIndex=0",
        );
        assert_eq!(icon.as_deref(), Some(r"C:\Games\Among Us.exe"));
        assert_eq!(index, 0);
        let (icon, index) = url_icon("iconfile=\"C:\\x\\steam.ico\"\niconindex=3\n");
        assert_eq!(icon.as_deref(), Some(r"C:\x\steam.ico"));
        assert_eq!(index, 3);
        assert_eq!(
            url_icon("[InternetShortcut]\nURL=https://example.com").0,
            None
        );
    }

    #[test]
    fn env_refs_expand_and_unknown_ones_stay() {
        use shortcut::expand_env;
        std::env::set_var("CUTGUT_TEST_ICON_DIR", r"C:\icons");
        assert_eq!(
            expand_env(r"%CUTGUT_TEST_ICON_DIR%\game.ico"),
            r"C:\icons\game.ico"
        );
        assert_eq!(
            expand_env(r"%NOPE_NOT_SET%\game.ico"),
            r"%NOPE_NOT_SET%\game.ico"
        );
        assert_eq!(expand_env("plain.ico"), "plain.ico");
    }

    #[test]
    fn shortcut_walk_keeps_links_and_skips_noise() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path();
        std::fs::create_dir_all(root.join("Vendor")).expect("nested dir");
        for name in [
            "Counter-Strike 2.lnk",
            "Among Us.url",
            "notes.txt",
            "Uninstall Discord.lnk",
        ] {
            std::fs::write(root.join(name), b"").expect("shortcut file");
        }
        std::fs::write(root.join("Vendor/Game.lnk"), b"").expect("nested shortcut");
        let mut entries = Vec::new();
        shortcut::collect(root, 0, &mut entries);
        let mut keys: Vec<&str> = entries.iter().map(|entry| entry.key.as_str()).collect();
        keys.sort_unstable();
        assert_eq!(keys, ["amongus", "counterstrike2", "game"]);
    }

    #[cfg(windows)]
    #[test]
    fn extracts_our_own_icon() {
        // The dev exe embeds cutgut.ico, so extraction must succeed.
        let exe = std::env::current_exe().expect("current exe");
        let (w, h, rgba) = platform::largest_rgba(&exe, 0).expect("icon extraction");
        assert!(matches!(w, 256 | 64 | 48 | 32), "got {w}x{h}");
        assert_eq!((w, h), (w, w));
        assert_eq!(rgba.len(), (w * h * 4) as usize);
        assert!(
            rgba.chunks(4).any(|px| px[3] > 0),
            "icon is fully transparent"
        );
    }
}
