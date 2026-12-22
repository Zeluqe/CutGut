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

#[cfg(windows)]
fn explorer_select_argument(path: &Path) -> String {
    format!("/select,\"{}\"", path.display())
}

/// Opens the folder holding `path`. Windows can also select the file itself;
/// the XDG handler only ever opens the folder.
pub(crate) fn reveal_file(path: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;

        // Explorer expects one raw `/select,"full path"` argument. Using
        // `.arg()` here lets Rust re-quote the whole string and can make
        // Explorer open Documents instead of selecting the clip.
        Command::new("explorer.exe")
            .raw_arg(explorer_select_argument(path))
            .spawn()
            .map(|_| ())
    }
    #[cfg(not(windows))]
    {
        open_folder(path.parent().unwrap_or(path))
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn explorer_select_argument_keeps_the_full_path_quoted() {
        let path = Path::new(r"C:\Clips\My Game\clip.mp4");
        assert_eq!(
            explorer_select_argument(path),
            r#"/select,"C:\Clips\My Game\clip.mp4""#
        );
    }
}
