//! Handing a clip to another app: putting it on the clipboard as a file.
//!
//! Dragging a clip out of the window is a Windows-only OLE drag, so it stays
//! a no-op here; copying works through the desktop's own clipboard helpers:
//! `wl-copy` on Wayland and `xclip` on X11, both fed a `text/uri-list` so a
//! file manager or chat app pastes the file itself.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

pub fn started(_response: &eframe::egui::Response) -> bool {
    false
}

/// Puts the file on the clipboard as a file drop, so it can be pasted in a
/// file manager or attached in another app. Returns `false` when that
/// failed.
pub fn copy_file_to_clipboard(path: &Path) -> bool {
    let Some(uri) = file_uri(path) else {
        return false;
    };
    let payload = format!("{uri}\r\n");
    let copied = put_on_clipboard("wl-copy", &["--type", "text/uri-list"], &payload)
        || put_on_clipboard(
            "xclip",
            &["-selection", "clipboard", "-t", "text/uri-list"],
            &payload,
        );
    if !copied {
        crate::log::write(
            "clipboard",
            format!(
                "no clipboard helper could take {} (tried wl-copy, xclip)",
                path.display()
            ),
        );
    }
    copied
}

pub fn drag_file_out(_path: &Path) {}

fn file_uri(path: &Path) -> Option<String> {
    let absolute = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let text = absolute.to_str()?;
    let mut uri = String::from("file://");
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'-' | b'.' | b'_' | b'~') {
            uri.push(char::from(byte));
        } else {
            uri.push_str(&format!("%{byte:02X}"));
        }
    }
    Some(uri)
}

/// Feeds `payload` to a clipboard helper. The helper keeps running to own
/// the selection, so only an immediate failure counts as one.
fn put_on_clipboard(program: &str, args: &[&str], payload: &str) -> bool {
    let mut child = match Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(child) => child,
        Err(_) => return false,
    };
    if let Some(mut stdin) = child.stdin.take() {
        if stdin.write_all(payload.as_bytes()).is_err() {
            let _ = child.kill();
            return false;
        }
    }
    for _ in 0..20 {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Err(_) => return false,
        }
    }
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    true
}
