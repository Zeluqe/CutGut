//! Handing a path to the desktop's file manager.

use std::path::Path;
use std::process::Command;

/// Opens a folder in the desktop's file manager.
pub(crate) fn open_folder(path: &Path) -> std::io::Result<()> {
    let program = if cfg!(windows) {
        "explorer"
    } else {
        "xdg-open"
    };
    Command::new(program).arg(path).spawn().map(|_| ())
}

/// Opens the folder holding `path`. Windows can also select the file itself;
/// the XDG handler only ever opens the folder.
pub(crate) fn reveal_file(path: &Path) -> std::io::Result<()> {
    if cfg!(windows) {
        Command::new("explorer")
            .arg(format!("/select,{}", path.display()))
            .spawn()
            .map(|_| ())
    } else {
        open_folder(path.parent().unwrap_or(path))
    }
}
