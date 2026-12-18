//! Global clip hotkey through the XDG GlobalShortcuts portal.
//!
//! There is no portable call that registers a system-wide key on Linux:
//! Wayland compositors never hand raw key events to a client, so the shortcut
//! goes through the desktop portal, which is what it exists for. Binding may
//! show a one-time confirmation dialog, and until it is answered the thread
//! simply waits. When no portal is reachable — or the binding has no keysym
//! the shortcuts specification can express — only the hotkey is lost, so every
//! failure is reported as a warning and recording carries on.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ashpd::desktop::global_shortcuts::{BindShortcutsOptions, GlobalShortcuts, NewShortcut};
use ashpd::desktop::CreateSessionOptions;
use futures_util::future::{select, Either};
use futures_util::StreamExt;

/// Id of the single shortcut this process binds.
const SHORTCUT_ID: &str = "clip";
/// How often a bound session looks for a rebind or a shutdown.
const POLL_INTERVAL: Duration = Duration::from_millis(300);
/// How long an unbound hotkey sleeps before looking at the control again.
const IDLE_TICKS: u32 = 60;

/// Handle the engine keeps to rebind or drop the shortcut.
pub struct HotkeyControl {
    stop: Arc<AtomicBool>,
    pending: Arc<Mutex<Option<String>>>,
}

impl HotkeyControl {
    pub fn rebind(&self, binding: String) {
        *self.pending.lock().unwrap_or_else(|e| e.into_inner()) = Some(binding);
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Translates a CutGut binding (`ctrl+alt+f9`) into the trigger form of the
/// XDG shortcuts specification (`CTRL+ALT+F9`). `None` when the binding is
/// detached or its key has no keysym the portal can express.
pub fn portal_trigger(binding: &str) -> Option<String> {
    let binding = crate::keybinds::Binding::decode(binding)?;
    if binding.unbound {
        return None;
    }
    let mut parts = Vec::new();
    if binding.ctrl {
        parts.push("CTRL".to_owned());
    }
    if binding.alt {
        parts.push("ALT".to_owned());
    }
    if binding.shift {
        parts.push("SHIFT".to_owned());
    }
    parts.push(keysym(binding.key.id())?);
    Some(parts.join("+"))
}

/// Keysym name (without the `XKB_KEY_` prefix) the portal expects for a
/// CutGut key id.
fn keysym(id: &str) -> Option<String> {
    if id.len() == 1 && id.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Some(id.to_owned());
    }
    if let Some(number) = id.strip_prefix('f').and_then(|n| n.parse::<u8>().ok()) {
        if (1..=12).contains(&number) {
            return Some(format!("F{number}"));
        }
    }
    let name = match id {
        "space" => "space",
        "enter" => "Return",
        "tab" => "Tab",
        "backspace" => "BackSpace",
        "insert" => "Insert",
        "delete" => "Delete",
        "home" => "Home",
        "end" => "End",
        "page_up" => "Prior",
        "page_down" => "Next",
        "up" => "Up",
        "down" => "Down",
        "left" => "Left",
        "right" => "Right",
        "comma" => "comma",
        "period" => "period",
        "slash" => "slash",
        "backslash" => "backslash",
        "semicolon" => "semicolon",
        "quote" => "apostrophe",
        "backtick" => "grave",
        "bracket_left" => "bracketleft",
        "bracket_right" => "bracketright",
        "minus" => "minus",
        "plus" => "plus",
        _ => return None,
    };
    Some(name.to_owned())
}

/// Starts the hotkey thread. Returns `None` only when the thread itself
/// cannot be spawned; every portal problem is reported through `warn`.
/// `on_bound` receives the trigger the desktop really bound (empty when there
/// is none), which is not always the one that was asked for.
pub fn spawn<F, W, B>(binding: String, on_clip: F, warn: W, on_bound: B) -> Option<HotkeyControl>
where
    F: Fn() + Send + Sync + 'static,
    W: Fn(String) + Send + Sync + 'static,
    B: Fn(String) + Send + Sync + 'static,
{
    let control = HotkeyControl {
        stop: Arc::new(AtomicBool::new(false)),
        pending: Arc::new(Mutex::new(None)),
    };
    let stop = control.stop.clone();
    let pending = control.pending.clone();
    let on_clip = Arc::new(on_clip);
    let warn = Arc::new(warn);
    let on_bound = Arc::new(on_bound);
    std::thread::Builder::new()
        .name("cutgut-hotkey".to_owned())
        .spawn(move || {
            let mut binding = binding;
            let mut reported = false;
            loop {
                if stop.load(Ordering::Relaxed) {
                    return;
                }
                if let Some(next) = pending.lock().unwrap_or_else(|e| e.into_inner()).take() {
                    binding = next;
                    reported = false;
                }
                let Some(trigger) = portal_trigger(&binding) else {
                    if !reported {
                        reported = true;
                        warn(format!(
                            "hotkey \"{binding}\" cannot be registered here; save clips from the CutGut window"
                        ));
                        on_bound(String::new());
                    }
                    idle(&stop, &pending);
                    continue;
                };
                match listen(
                    &trigger,
                    &stop,
                    &pending,
                    on_clip.as_ref(),
                    on_bound.as_ref(),
                ) {
                    Ok(()) => {}
                    Err(error) => {
                        if !reported {
                            reported = true;
                            warn(format!(
                                "global hotkey unavailable ({error}); save clips from the CutGut window"
                            ));
                            on_bound(String::new());
                        }
                        idle(&stop, &pending);
                    }
                }
            }
        })
        .ok()?;
    Some(control)
}

/// Waits for a rebind or a shutdown without a bound session to listen on.
fn idle(stop: &AtomicBool, pending: &Mutex<Option<String>>) {
    for _ in 0..IDLE_TICKS {
        if stop.load(Ordering::Relaxed)
            || pending.lock().unwrap_or_else(|e| e.into_inner()).is_some()
        {
            return;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// Binds the shortcut and calls `on_clip` for every activation until the
/// session is dropped by a rebind or a shutdown. `on_bound` gets the trigger
/// the desktop reports for the bound shortcut.
fn listen(
    trigger: &str,
    stop: &AtomicBool,
    pending: &Mutex<Option<String>>,
    on_clip: &(dyn Fn() + Send + Sync),
    on_bound: &(dyn Fn(String) + Send + Sync),
) -> Result<(), String> {
    async_io::block_on(async move {
        let portal = GlobalShortcuts::new().await.map_err(|e| e.to_string())?;
        let session = portal
            .create_session(CreateSessionOptions::default())
            .await
            .map_err(|e| e.to_string())?;
        let shortcut = NewShortcut::new(SHORTCUT_ID, "Save an instant-replay clip")
            .preferred_trigger(Some(trigger));
        let request = portal
            .bind_shortcuts(&session, &[shortcut], None, BindShortcutsOptions::default())
            .await
            .map_err(|e| e.to_string())?;
        let bound = {
            let response = request.response().map_err(|e| e.to_string())?;
            response
                .shortcuts()
                .first()
                .map(|shortcut| shortcut.trigger_description().to_owned())
        };
        let Some(bound) = bound else {
            return Err("the desktop did not bind the shortcut".to_owned());
        };
        on_bound(bound);
        let mut activated = Box::pin(
            portal
                .receive_activated()
                .await
                .map_err(|e| e.to_string())?,
        );
        loop {
            if stop.load(Ordering::Relaxed)
                || pending.lock().unwrap_or_else(|e| e.into_inner()).is_some()
            {
                return Ok(());
            }
            match select(activated.next(), async_io::Timer::after(POLL_INTERVAL)).await {
                Either::Left((Some(signal), _)) => {
                    if signal.shortcut_id() == SHORTCUT_ID {
                        on_clip();
                    }
                }
                Either::Left((None, _)) => return Err("the shortcut stream ended".to_owned()),
                Either::Right((_, _)) => {}
            }
        }
    })
}
