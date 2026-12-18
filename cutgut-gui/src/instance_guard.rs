//! One CutGut at a time.
//!
//! The first launch binds a Unix socket in the config directory and listens on
//! it. A later launch finds the name taken, asks the instance behind it to
//! bring its window forward and leaves before it creates a window or a
//! recorder — otherwise the start menu would stack a second GUI and a second
//! capture on top of the running ones.

use std::sync::atomic::{AtomicBool, Ordering};

static SHOW_REQUESTED: AtomicBool = AtomicBool::new(false);

/// Whether a second launch asked this instance to come forward since the last
/// call.
pub fn take_show_request() -> bool {
    SHOW_REQUESTED.swap(false, Ordering::Relaxed)
}

/// Owns the socket name for as long as the app runs; dropping it frees the
/// name so the next launch can take it.
pub struct Guard {
    #[cfg(target_os = "linux")]
    path: std::path::PathBuf,
}

#[cfg(target_os = "linux")]
impl Drop for Guard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// `None` when another instance already runs and has been asked to come
/// forward: the caller must leave without starting anything.
pub fn acquire() -> Option<Guard> {
    #[cfg(target_os = "linux")]
    {
        acquire_at(&socket_path())
    }
    #[cfg(not(target_os = "linux"))]
    {
        Some(Guard {})
    }
}

#[cfg(target_os = "linux")]
fn socket_path() -> std::path::PathBuf {
    crate::settings::config_dir().join("instance.sock")
}

#[cfg(target_os = "linux")]
fn acquire_at(path: &std::path::Path) -> Option<Guard> {
    use std::os::unix::net::UnixListener;

    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let listener = match UnixListener::bind(path) {
        Ok(listener) => listener,
        // Taken: either a live instance answers, or a crash left the socket
        // behind and nothing does.
        Err(_) if ask(path) => return None,
        Err(_) => {
            let _ = std::fs::remove_file(path);
            UnixListener::bind(path).ok()?
        }
    };
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            if stream.is_err() {
                continue;
            }
            SHOW_REQUESTED.store(true, Ordering::Relaxed);
            crate::tray::wake_main_window();
        }
    });
    Some(Guard {
        path: path.to_owned(),
    })
}

/// Tells the instance behind `path` to come forward; `false` when nothing
/// answers, which is what a stale socket looks like.
#[cfg(target_os = "linux")]
fn ask(path: &std::path::Path) -> bool {
    use std::io::Write;
    use std::os::unix::net::UnixStream;

    let Ok(mut stream) = UnixStream::connect(path) else {
        return false;
    };
    stream.write_all(b"show\n").is_ok()
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn a_second_launch_hands_over_to_the_running_instance() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("instance.sock");
        let first = acquire_at(&path).expect("the first launch owns the socket");
        assert!(
            acquire_at(&path).is_none(),
            "a second launch must not start a second instance"
        );
        drop(first);
        assert!(
            acquire_at(&path).is_some(),
            "a socket left behind by a crash must not block a launch"
        );
    }
}
