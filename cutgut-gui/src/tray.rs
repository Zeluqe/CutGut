//! Tray icon surface for the app.
//!
//! The Windows build owns a notification-area icon (a hidden message-only
//! window pumped by the same message loop egui uses, with `Shell_NotifyIconW`
//! for the icon itself and its balloons); on Linux the same four actions live
//! in a StatusNotifierItem (ksni), which every desktop that implements the
//! spec shows in its own tray. The icon is present for as long as the app
//! runs, so closing the window only hides it and the tray menu is the way
//! back in.

#[cfg(windows)]
use std::sync::{mpsc::Sender, Mutex, Once};

#[cfg(not(windows))]
use std::process::Command;
#[cfg(not(windows))]
use std::sync::mpsc::Sender;
#[cfg(not(windows))]
use std::sync::OnceLock;

use eframe::egui;

#[cfg(windows)]
use windows::core::PCWSTR;
#[cfg(windows)]
use windows::Win32::Foundation::{HINSTANCE, LPARAM, LRESULT, POINT, WPARAM};
#[cfg(windows)]
use windows::Win32::Graphics::Gdi::HBRUSH;
#[cfg(windows)]
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
#[cfg(windows)]
use windows::Win32::UI::Shell::{
    ExtractIconExW, Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIM_ADD,
    NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
};
#[cfg(windows)]
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    FindWindowW, GetCursorPos, GetWindowLongPtrW, LoadIconW, PostMessageW, RegisterClassExW,
    RegisterWindowMessageW, SetForegroundWindow, SetWindowLongPtrW, TrackPopupMenu, GWLP_USERDATA,
    HICON, HWND_MESSAGE, IDI_APPLICATION, MF_STRING, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON,
    WM_APP, WM_CONTEXTMENU, WM_DESTROY, WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_NULL, WM_PAINT,
    WM_RBUTTONUP, WNDCLASSEXW, WS_OVERLAPPED,
};

#[cfg(not(windows))]
use ksni::blocking::{Handle, TrayMethods};
#[cfg(not(windows))]
use ksni::menu::{MenuItem, StandardItem};

#[derive(Debug)]
pub enum TrayEvent {
    Open,
    SaveClip,
    /// Enable clips when they are off, disable them when recording.
    ToggleRecorder,
    /// Quit CutGut for real (also stops the recorder process).
    ExitApp,
}

// ---------------------------------------------------------------------------
// Windows: notification-area icon (`Shell_NotifyIconW`).
// ---------------------------------------------------------------------------

#[cfg(windows)]
const WM_TRAYICON: u32 = WM_APP + 1;
#[cfg(windows)]
const MENU_OPEN: usize = 1001;
#[cfg(windows)]
const MENU_SAVE_CLIP: usize = 1002;
#[cfg(windows)]
const MENU_DISABLE: usize = 1003;
#[cfg(windows)]
const MENU_EXIT: usize = 1004;
#[cfg(windows)]
const ICON_ID: u32 = 1;

#[cfg(windows)]
struct TrayState {
    tx: Sender<TrayEvent>,
    /// Woken on every tray interaction so the app polls the channel even
    /// while its window is hidden to the tray (when egui stops receiving
    /// redraw requests on its own).
    ctx: egui::Context,
    /// Menu captions: [open, save clip, toggle recording, exit].
    labels: Mutex<[String; 4]>,
    /// Current tooltip, kept here so the icon can be re-added after an
    /// Explorer restart (TaskbarCreated broadcast) from the window proc.
    tip: Mutex<String>,
    icon: HICON,
    /// True only for the ExtractIconExW icon (see load_app_icon); the
    /// shared LoadIconW fallback must not be DestroyIcon'd.
    icon_owned: bool,
}

#[cfg(windows)]
pub struct TrayIcon {
    hwnd: windows::Win32::Foundation::HWND,
    state: Box<TrayState>,
    visible: bool,
    tip: String,
}

#[cfg(windows)]
static CLASS_ONCE: Once = Once::new();
/// Registered Explorer broadcast ("TaskbarCreated"). Written once inside
/// `ensure_class`'s Once — always before the tray window is created — and
/// read only from `wnd_proc` on the window-creating (GUI) thread after
/// that, so the plain static is never raced in practice. A failed
/// registration leaves 0, which the `msg != 0` guard in `wnd_proc`
/// neutralizes (the icon then just is not re-added after Explorer restarts).
#[cfg(windows)]
static mut TASKBAR_CREATED: u32 = 0;

#[cfg(windows)]
fn ensure_class() -> Result<(), String> {
    let mut result = Ok(());
    CLASS_ONCE.call_once(|| {
        let class_name = wide("CutGutTrayWindow");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: Default::default(),
            lpfnWndProc: Some(wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: HINSTANCE::default(),
            hIcon: HICON::default(),
            hCursor: Default::default(),
            hbrBackground: HBRUSH::default(),
            lpszMenuName: PCWSTR::null(),
            lpszClassName: PCWSTR(class_name.as_ptr()),
            hIconSm: HICON::default(),
        };
        // SAFETY: `wc` is fully initialized above with cbSize set to
        // size_of::<WNDCLASSEXW>() as the API requires, and `class_name`
        // (NUL-terminated) lives for the call; the return is checked.
        if unsafe { RegisterClassExW(&wc) } == 0 {
            result = Err("RegisterClassExW failed".to_string());
        }
        let created = wide("TaskbarCreated");
        // SAFETY: `created` is NUL-terminated and lives for the call. A 0
        // return (registration failure) is benign: see the guard noted on
        // the TASKBAR_CREATED declaration.
        unsafe {
            TASKBAR_CREATED = RegisterWindowMessageW(PCWSTR(created.as_ptr()));
        }
    });
    result
}

#[cfg(windows)]
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// The returned bool marks ownership: icons from `ExtractIconExW` are ours
/// to `DestroyIcon`; the `LoadIconW` fallback is a shared system icon that
/// must never be destroyed.
#[cfg(windows)]
fn load_app_icon() -> (HICON, bool) {
    // The exe embeds cutgut.ico (see assets/cutgut.rc), so its first icon is
    // the app icon; fall back to the generic application icon otherwise.
    if let Ok(exe) = std::env::current_exe() {
        let path = wide(&exe.to_string_lossy());
        let mut large = HICON::default();
        // SAFETY: `path` is NUL-terminated and lives for the call; `large`
        // is a valid out-param. A positive count with a valid handle means
        // ownership of that icon passed to us.
        let count = unsafe { ExtractIconExW(PCWSTR(path.as_ptr()), 0, Some(&mut large), None, 1) };
        if count > 0 && !large.is_invalid() {
            return (large, true);
        }
    }
    // SAFETY: IDI_APPLICATION is a system icon identifier, not a buffer;
    // failure falls back to a null (invalid) handle, which callers check.
    let icon = unsafe { LoadIconW(None, IDI_APPLICATION) }.unwrap_or_default();
    (icon, false)
}

/// Copies `text` into a fixed UTF-16 field, NUL-padded (and truncated
/// with the terminator always preserved).
#[cfg(windows)]
fn fill_wide(field: &mut [u16], text: &str) {
    let mut units = text.encode_utf16().take(field.len().saturating_sub(1));
    for slot in field.iter_mut() {
        *slot = units.next().unwrap_or(0);
    }
}

#[cfg(windows)]
fn build_data(hwnd: windows::Win32::Foundation::HWND, icon: HICON, tip: &str) -> NOTIFYICONDATAW {
    // SAFETY: NOTIFYICONDATAW is a plain-old-data struct (handles, ints,
    // fixed arrays) for which the all-zeroes pattern is valid; cbSize is
    // set immediately below as the API requires.
    let mut data: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    data.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    data.hWnd = hwnd;
    data.uID = ICON_ID;
    data.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    data.uCallbackMessage = WM_TRAYICON;
    data.hIcon = icon;
    fill_wide(&mut data.szTip, tip);
    data
}

/// A balloon (system notification) variant of `build_data`: same icon
/// and tooltip, plus the `NIF_INFO` title/body and a display timeout.
#[cfg(windows)]
fn build_info_data(
    hwnd: windows::Win32::Foundation::HWND,
    icon: HICON,
    tip: &str,
    title: &str,
    body: &str,
) -> NOTIFYICONDATAW {
    let mut data = build_data(hwnd, icon, tip);
    data.uFlags |= NIF_INFO;
    data.Anonymous.uTimeout = 15_000;
    fill_wide(&mut data.szInfoTitle, title);
    fill_wide(&mut data.szInfo, body);
    data
}

#[cfg(windows)]
impl TrayIcon {
    pub fn new(tx: Sender<TrayEvent>, ctx: egui::Context) -> Result<Self, String> {
        ensure_class()?;
        let icon = load_app_icon();
        let state = Box::new(TrayState {
            tx,
            ctx,
            labels: Mutex::new([
                "Otwórz CutGut".to_string(),
                "Zapisz klip teraz".to_string(),
                "Wyłącz nagrywanie".to_string(),
                "Zamknij CutGut".to_string(),
            ]),
            tip: Mutex::new(String::new()),
            icon: icon.0,
            icon_owned: icon.1,
        });
        let class_name = wide("CutGutTrayWindow");
        let title = wide("CutGut");
        let instance = unsafe { GetModuleHandleW(PCWSTR::null()) }
            .map(|h| HINSTANCE(h.0))
            .unwrap_or_default();
        // SAFETY: class/title buffers are NUL-terminated (wide()) and live
        // for the call; HWND_MESSAGE gives the window no on-screen
        // presence. Failure is mapped to Err below.
        let hwnd = unsafe {
            CreateWindowExW(
                Default::default(),
                PCWSTR(class_name.as_ptr()),
                PCWSTR(title.as_ptr()),
                WS_OVERLAPPED,
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                Some(instance),
                None,
            )
        }
        .map_err(|e| format!("tray window: {e}"))?;
        // SAFETY: the Box<TrayState> is moved into `self.state` below and
        // outlives the window: TrayIcon::drop destroys the window before
        // any field drops, and DestroyWindow discards queued messages, so
        // `state_of` can never dereference a freed state. The userdata
        // write itself is on the creating thread, before any message can
        // be dispatched to the window.
        unsafe {
            SetWindowLongPtrW(
                hwnd,
                GWLP_USERDATA,
                Box::as_ref(&state) as *const TrayState as isize,
            );
        }
        Ok(Self {
            hwnd,
            state,
            visible: false,
            tip: String::new(),
        })
    }

    pub fn set_labels(&self, labels: [String; 4]) {
        if let Ok(mut slot) = self.state.labels.lock() {
            *slot = labels;
        }
    }

    pub fn show(&mut self, tip: &str) {
        self.tip = tip.to_string();
        if let Ok(mut slot) = self.state.tip.lock() {
            *slot = tip.to_string();
        }
        let data = build_data(self.hwnd, self.state.icon, &self.tip);
        // SAFETY: `data` is a fully initialized NOTIFYICONDATAW (cbSize
        // preset in build_data) passed by pointer for the call; the BOOL
        // result is checked into `visible`.
        let ok = unsafe { Shell_NotifyIconW(NIM_ADD, std::ptr::addr_of!(data)) };
        self.visible = ok.as_bool();
    }

    pub fn set_tip(&mut self, tip: &str) {
        if !self.visible || tip == self.tip {
            return;
        }
        self.tip = tip.to_string();
        if let Ok(mut slot) = self.state.tip.lock() {
            *slot = tip.to_string();
        }
        let data = build_data(self.hwnd, self.state.icon, &self.tip);
        // SAFETY: same initialized NOTIFYICONDATAW contract as show();
        // the BOOL is checked and a failure logged (the shell keeps the
        // old tooltip; the next set_tip retries with fresh text).
        let modified = unsafe { Shell_NotifyIconW(NIM_MODIFY, std::ptr::addr_of!(data)) };
        if !modified.as_bool() {
            crate::log::write("tray", "Shell_NotifyIconW(NIM_MODIFY) failed");
        }
    }

    /// Shows a system notification (balloon) from the tray icon, e.g.
    /// the clips-folder storage alert while the window is hidden in the
    /// tray or a game has focus. Clicking the balloon is reported back
    /// like an icon click (`TrayEvent::Open`, see `wnd_proc`), so the
    /// user lands on the alert itself. The icon is (re-)added first
    /// when it is not currently visible: a balloon needs a live icon.
    pub fn notify(&mut self, title: &str, body: &str) {
        if !self.visible {
            self.show("CutGut");
        }
        let data = build_info_data(self.hwnd, self.state.icon, &self.tip, title, body);
        // SAFETY: same initialized NOTIFYICONDATAW contract as show();
        // the szInfo/szInfoTitle fields are filled by build_info_data.
        // A failed balloon is logged — the in-window alert flag is
        // already raised, so the user still meets the alert on return.
        let shown = unsafe { Shell_NotifyIconW(NIM_MODIFY, std::ptr::addr_of!(data)) };
        if !shown.as_bool() {
            crate::log::write("tray", "Shell_NotifyIconW(NIM_MODIFY | NIF_INFO) failed");
        }
    }

    pub fn hide(&mut self) {
        if !self.visible {
            return;
        }
        let data = build_data(self.hwnd, self.state.icon, &self.tip);
        // SAFETY: same NOTIFYICONDATAW contract as show(). A failed delete
        // is logged; `visible` clears regardless so state stays consistent
        // (a ghost icon is removed by Explorer on its own schedule).
        let deleted = unsafe { Shell_NotifyIconW(NIM_DELETE, std::ptr::addr_of!(data)) };
        if !deleted.as_bool() {
            crate::log::write("tray", "Shell_NotifyIconW(NIM_DELETE) failed");
        }
        self.visible = false;
    }
}

#[cfg(windows)]
impl Drop for TrayIcon {
    fn drop(&mut self) {
        self.hide();
        // SAFETY: cleanup path — exactly-once teardown. DestroyWindow runs
        // before the Box<TrayState> field drops (and discards queued
        // messages), so wnd_proc can never touch freed state afterwards.
        // The icon is destroyed only when ExtractIconExW gave us ownership
        // (see load_app_icon); the shared system icon must not be.
        unsafe {
            let _ = DestroyWindow(self.hwnd);
            if self.state.icon_owned && !self.state.icon.is_invalid() {
                let _ = windows::Win32::UI::WindowsAndMessaging::DestroyIcon(self.state.icon);
            }
        }
    }
}

#[cfg(windows)]
fn state_of(hwnd: windows::Win32::Foundation::HWND) -> Option<&'static TrayState> {
    // SAFETY: the pointer is the Box<TrayState> address stored by
    // TrayIcon::new before the window was created; the null check covers
    // windows that never got one, and the Box outlives the window (see
    // the SetWindowLongPtrW note in TrayIcon::new / Drop).
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const TrayState;
    if ptr.is_null() {
        None
    } else {
        // SAFETY: see above — the stored pointer is valid and uniquely
        // owned by TrayIcon.state for the window's lifetime.
        Some(unsafe { &*ptr })
    }
}

#[cfg(windows)]
fn default_labels() -> [String; 4] {
    [
        "Otwórz CutGut".to_string(),
        "Zapisz klip teraz".to_string(),
        "Wyłącz nagrywanie".to_string(),
        "Zamknij CutGut".to_string(),
    ]
}

#[cfg(windows)]
fn show_menu(hwnd: windows::Win32::Foundation::HWND, state: &TrayState) {
    // SAFETY: the popup menu is created here and destroyed exactly once on
    // every path below (the early return is only when creation itself
    // failed). Each AppendMenuW label buffer (wide()) lives for its call.
    // GetCursorPos/SetForegroundWindow/AppendMenuW results are
    // best-effort by design (a missing item or point degrades the menu,
    // never crashes); TrackPopupMenu's return is consumed below per the
    // TPM_RETURNCMD note. state.tx.send failure only means the app is
    // shutting down.
    unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            return;
        };
        let labels = state
            .labels
            .lock()
            .map(|labels| labels.clone())
            .unwrap_or_else(|_| default_labels());
        let ids = [MENU_OPEN, MENU_SAVE_CLIP, MENU_DISABLE, MENU_EXIT];
        for (label, id) in labels.iter().zip(ids) {
            let text = wide(label);
            let _ = AppendMenuW(menu, MF_STRING, id, PCWSTR(text.as_ptr()));
        }
        let mut point = POINT::default();
        let _ = GetCursorPos(&mut point);
        let _ = SetForegroundWindow(hwnd);
        let choice = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
            point.x,
            point.y,
            Some(0),
            hwnd,
            None,
        );
        let _ = DestroyMenu(menu);
        // Required so the popup dismisses cleanly on menu loss.
        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        // The crate types the return as BOOL, but with TPM_RETURNCMD the
        // same register carries the chosen menu ID.
        let event = match choice.0 as u32 as usize {
            MENU_OPEN => Some(TrayEvent::Open),
            MENU_SAVE_CLIP => Some(TrayEvent::SaveClip),
            MENU_DISABLE => Some(TrayEvent::ToggleRecorder),
            MENU_EXIT => Some(TrayEvent::ExitApp),
            _ => None,
        };
        if let Some(event) = event {
            let _ = state.tx.send(event);
            state.ctx.request_repaint();
        }
    }
}

/// Posts a paint message to the main window so winit delivers a redraw and
/// egui runs a frame that polls the tray channel. Needed because repaint
/// requests made while the modal tray menu was open get dropped, which
/// would otherwise stall tray actions until the next unrelated wake.
#[cfg(windows)]
pub fn wake_main_window() {
    let class_name = wide("Window Class");
    let title = wide("CutGut");
    // SAFETY: name buffers are NUL-terminated and live for the call; the
    // found HWND is only posted to (best-effort repaint wake — a failed
    // post just delays the next natural repaint).
    if let Ok(main) = unsafe { FindWindowW(PCWSTR(class_name.as_ptr()), PCWSTR(title.as_ptr())) } {
        let _ = unsafe { PostMessageW(Some(main), WM_PAINT, WPARAM(0), LPARAM(0)) };
    }
}

/// SAFETY: plain OS callback, dispatched on the GUI thread that created
/// the window. `state_of` validity is covered there; TASKBAR_CREATED is
/// covered at its declaration. Anything not handled falls through to
/// DefWindowProcW.
#[cfg(windows)]
unsafe extern "system" fn wnd_proc(
    hwnd: windows::Win32::Foundation::HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_TRAYICON {
        if let Some(state) = state_of(hwnd) {
            state.ctx.request_repaint();
            let mouse = (lparam.0 & 0xffff) as u32;
            match mouse {
                WM_LBUTTONUP | WM_LBUTTONDBLCLK => {
                    let _ = state.tx.send(TrayEvent::Open);
                }
                // A click on a balloon notification reports NIF_INFO in
                // the low word instead of a mouse message: treat it like
                // clicking the icon itself (open the window, where the
                // underlying alert is waiting).
                x if x == NIF_INFO.0 => {
                    let _ = state.tx.send(TrayEvent::Open);
                }
                WM_RBUTTONUP | WM_CONTEXTMENU => show_menu(hwnd, state),
                _ => {}
            }
            wake_main_window();
        }
        return LRESULT(0);
    }
    if msg != 0 && msg == TASKBAR_CREATED {
        // Explorer restarted and dropped every tray icon: re-add ours.
        if let Some(state) = state_of(hwnd) {
            let tip = state.tip.lock().map(|tip| tip.clone()).unwrap_or_default();
            let data = build_data(hwnd, state.icon, &tip);
            // SAFETY: same NOTIFYICONDATAW contract as TrayIcon::show; the
            // BOOL is checked — a failed re-add after an Explorer restart
            // leaves no icon (logged), rather than pretending otherwise.
            let added = unsafe { Shell_NotifyIconW(NIM_ADD, std::ptr::addr_of!(data)) };
            if !added.as_bool() {
                crate::log::write(
                    "tray",
                    "Shell_NotifyIconW(NIM_ADD) failed after Explorer restart",
                );
            }
        }
        return LRESULT(0);
    }
    if msg == WM_DESTROY {
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;

    #[test]
    fn fill_wide_truncates_and_keeps_the_terminator() {
        let mut field = [0u16; 4];
        fill_wide(&mut field, "abcdef");
        assert_eq!(
            field,
            [u16::from(b'a'), u16::from(b'b'), u16::from(b'c'), 0]
        );
        fill_wide(&mut field, "xy");
        assert_eq!(field, [u16::from(b'x'), u16::from(b'y'), 0, 0]);
        // A multibyte char that does not fit whole is dropped, not split.
        fill_wide(&mut field, "ab\u{1F600}cd");
        assert_eq!(field[0], u16::from(b'a'));
        assert_eq!(field[3], 0);
    }

    #[test]
    fn balloon_data_carries_title_and_body_within_the_field_limits() {
        let data = build_info_data(
            windows::Win32::Foundation::HWND::default(),
            HICON::default(),
            "CutGut",
            "Limit przekroczony",
            &"x".repeat(500),
        );
        assert_eq!(data.uFlags & NIF_INFO, NIF_INFO);
        let title: String = data
            .szInfoTitle
            .iter()
            .take_while(|&&unit| unit != 0)
            .map(|&unit| char::from_u32(u32::from(unit)).unwrap_or('?'))
            .collect();
        assert_eq!(title, "Limit przekroczony");
        // The 500-char body is truncated to the field, still terminated.
        assert_eq!(data.szInfo[data.szInfo.len() - 1], 0);
        assert!(data.szInfo[..data.szInfo.len() - 1]
            .iter()
            .all(|&unit| unit == u16::from(b'x')));
        assert!(unsafe { data.Anonymous.uTimeout } > 0);
    }
}

// ---------------------------------------------------------------------------
// Linux: StatusNotifierItem over D-Bus (ksni).
// ---------------------------------------------------------------------------

#[cfg(not(windows))]
#[derive(Clone, Copy)]
enum Action {
    Open,
    SaveClip,
    ToggleRecorder,
    ExitApp,
}

#[cfg(not(windows))]
impl Action {
    fn event(self) -> TrayEvent {
        match self {
            Self::Open => TrayEvent::Open,
            Self::SaveClip => TrayEvent::SaveClip,
            Self::ToggleRecorder => TrayEvent::ToggleRecorder,
            Self::ExitApp => TrayEvent::ExitApp,
        }
    }
}

/// Repaint hook for `wake_main_window`; the tray thread is the only place
/// that can reach egui while the window is hidden.
#[cfg(not(windows))]
static CONTEXT: OnceLock<egui::Context> = OnceLock::new();

#[cfg(not(windows))]
struct Tray {
    tx: Sender<TrayEvent>,
    labels: [String; 4],
    tip: String,
    icons: Vec<ksni::Icon>,
}

#[cfg(not(windows))]
impl Tray {
    fn send(&self, action: Action) {
        if self.tx.send(action.event()).is_ok() {
            wake_main_window();
        }
    }
}

#[cfg(not(windows))]
impl ksni::Tray for Tray {
    fn id(&self) -> String {
        "cutgut".to_owned()
    }

    fn title(&self) -> String {
        "CutGut".to_owned()
    }

    fn icon_name(&self) -> String {
        "cutgut".to_owned()
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        self.icons.clone()
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            icon_name: "cutgut".to_owned(),
            icon_pixmap: self.icons.clone(),
            title: "CutGut".to_owned(),
            description: self.tip.clone(),
        }
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        self.send(Action::Open);
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let actions = [
            Action::Open,
            Action::SaveClip,
            Action::ToggleRecorder,
            Action::ExitApp,
        ];
        let mut items = Vec::with_capacity(actions.len() + 1);
        for (index, action) in actions.into_iter().enumerate() {
            if index == actions.len() - 1 {
                items.push(MenuItem::Separator);
            }
            items.push(MenuItem::Standard(StandardItem {
                label: self.labels[index].clone(),
                activate: Box::new(move |tray: &mut Tray| tray.send(action)),
                ..Default::default()
            }));
        }
        items
    }
}

/// Tray icons at the sizes a panel picks from.
///
/// The asset is a white mark on an opaque black tile; a tray wants the mark
/// alone, so the tile's brightness becomes the alpha channel and every
/// pixel keeps the mark's white.
#[cfg(not(windows))]
fn icon_pixmaps() -> Vec<ksni::Icon> {
    let source = image::load_from_memory_with_format(
        include_bytes!("../assets/cutgut.png"),
        image::ImageFormat::Png,
    )
    .expect("embedded CutGut icon must be a valid PNG");
    [22u32, 32, 48, 64]
        .iter()
        .map(|size| {
            let image = source
                .resize(*size, *size, image::imageops::FilterType::Lanczos3)
                .into_rgba8();
            let (width, height) = image.dimensions();
            let mut data = image.into_vec();
            for pixel in data.as_chunks_mut::<4>().0 {
                let alpha = pixel[0].max(pixel[1]).max(pixel[2]);
                pixel.copy_from_slice(&[255, 255, 255, alpha]);
                // The spec wants ARGB32, the buffer is RGBA.
                pixel.rotate_right(1);
            }
            ksni::Icon {
                width: width as i32,
                height: height as i32,
                data,
            }
        })
        .collect()
}

#[cfg(not(windows))]
pub struct TrayIcon {
    handle: Handle<Tray>,
}

#[cfg(not(windows))]
impl TrayIcon {
    pub fn new(tx: Sender<TrayEvent>, ctx: egui::Context) -> Result<Self, String> {
        let _ = CONTEXT.set(ctx);
        let tray = Tray {
            tx,
            labels: std::array::from_fn(|_| String::new()),
            tip: "CutGut".to_owned(),
            icons: icon_pixmaps(),
        };
        let handle = tray.spawn().map_err(|error| error.to_string())?;
        Ok(Self { handle })
    }

    pub fn set_labels(&self, labels: [String; 4]) {
        self.handle.update(|tray| tray.labels = labels);
    }

    pub fn show(&mut self, tip: &str) {
        self.handle.update(|tray| tray.tip = tip.to_owned());
    }

    pub fn set_tip(&self, tip: &str) {
        self.handle.update(|tray| tray.tip = tip.to_owned());
    }

    /// Desktop notification through the freedesktop notifier; the tray item
    /// itself carries no balloon on this platform.
    pub fn notify(&mut self, title: &str, body: &str) {
        match Command::new("notify-send").arg(title).arg(body).spawn() {
            Ok(mut child) => {
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
            }
            Err(error) => crate::log::write("tray", format!("notify-send failed: {error}")),
        }
    }
}

/// Asks egui for a frame; used while the window is hidden to the tray.
/// A minimized Wayland surface gets no frame callbacks, so the repaint alone
/// cannot run the frame that would handle a queued tray event: the compositor
/// has to raise the window first, and only when it really is minimized, so a
/// tray action on a visible window does not steal focus.
#[cfg(not(windows))]
pub fn wake_main_window() {
    if let Some(ctx) = CONTEXT.get() {
        ctx.request_repaint();
    }
    crate::kwin::show_if_minimized();
}

#[cfg(all(test, not(windows)))]
mod tests {
    use super::*;

    #[test]
    fn tray_icons_ship_panel_sizes_with_the_mark_on_a_transparent_tile() {
        let icons = icon_pixmaps();
        let sizes: Vec<i32> = icons.iter().map(|icon| icon.width).collect();
        assert_eq!(sizes, [22, 32, 48, 64]);
        for icon in &icons {
            assert_eq!(icon.width, icon.height);
            assert_eq!(icon.data.len(), (icon.width * icon.height * 4) as usize);
            // ARGB: the corner is the tile, which must not paint anything.
            assert_eq!(icon.data[0], 0);
            // The mark itself stays opaque white.
            assert!(icon.data.as_chunks::<4>().0.contains(&[255, 255, 255, 255]));
        }
    }
}
