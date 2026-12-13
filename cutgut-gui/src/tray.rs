//! System-tray (notification area) icon shown while the recorder runs.
//!
//! The icon lives in the overflow area behind the taskbar chevron until the
//! user pins it visible. Left-click brings CutGut to the front; the
//! right-click menu offers opening the app, saving a clip now and turning
//! the recorder off. All window work happens on the GUI thread (a hidden
//! message-only window pumped by the same message loop egui uses), and user
//! actions are handed back over a channel polled by the app.

use std::sync::{mpsc::Sender, Mutex, Once};

use eframe::egui;

use windows::Win32::Foundation::{HINSTANCE, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::HBRUSH;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    ExtractIconExW, Shell_NotifyIconW, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIF_ICON, NIF_MESSAGE,
    NIF_TIP, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    GetCursorPos, GetWindowLongPtrW, LoadIconW, PostMessageW, RegisterClassExW,
    RegisterWindowMessageW, SetForegroundWindow, SetWindowLongPtrW, TrackPopupMenu,
    FindWindowW, GWLP_USERDATA, HICON, HWND_MESSAGE, IDI_APPLICATION, MF_STRING, TPM_NONOTIFY,
    TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_APP, WM_CONTEXTMENU, WM_DESTROY, WM_LBUTTONDBLCLK,
    WM_LBUTTONUP, WM_NULL, WM_PAINT, WM_RBUTTONUP,
    WNDCLASSEXW, WS_OVERLAPPED,
};
use windows::core::PCWSTR;

const WM_TRAYICON: u32 = WM_APP + 1;
const MENU_OPEN: usize = 1001;
const MENU_SAVE_CLIP: usize = 1002;
const MENU_DISABLE: usize = 1003;
const MENU_EXIT: usize = 1004;
const ICON_ID: u32 = 1;

#[derive(Debug)]
pub enum TrayEvent {
    Open,
    SaveClip,
    /// Enable clips when they are off, disable them when recording.
    ToggleRecorder,
    /// Quit CutGut for real (also stops the recorder process).
    ExitApp,
}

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
}

pub struct TrayIcon {
    hwnd: windows::Win32::Foundation::HWND,
    state: Box<TrayState>,
    visible: bool,
    tip: String,
}

static CLASS_ONCE: Once = Once::new();
static mut TASKBAR_CREATED: u32 = 0;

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
        if unsafe { RegisterClassExW(&wc) } == 0 {
            result = Err("RegisterClassExW failed".to_string());
        }
        let created = wide("TaskbarCreated");
        unsafe {
            TASKBAR_CREATED = RegisterWindowMessageW(PCWSTR(created.as_ptr()));
        }
    });
    result
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn load_app_icon() -> HICON {
    // The exe embeds cutgut.ico (see assets/cutgut.rc), so its first icon is
    // the app icon; fall back to the generic application icon otherwise.
    if let Ok(exe) = std::env::current_exe() {
        let path = wide(&exe.to_string_lossy());
        let mut large = HICON::default();
        let count = unsafe {
            ExtractIconExW(PCWSTR(path.as_ptr()), 0, Some(&mut large), None, 1)
        };
        if count > 0 && !large.is_invalid() {
            return large;
        }
    }
    unsafe { LoadIconW(None, IDI_APPLICATION) }.unwrap_or_default()
}

fn build_data(
    hwnd: windows::Win32::Foundation::HWND,
    icon: HICON,
    tip: &str,
) -> NOTIFYICONDATAW {
    let mut data: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    data.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    data.hWnd = hwnd;
    data.uID = ICON_ID;
    data.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    data.uCallbackMessage = WM_TRAYICON;
    data.hIcon = icon;
    let mut units = tip.encode_utf16().take(data.szTip.len() - 1);
    for slot in data.szTip.iter_mut() {
        *slot = units.next().unwrap_or(0);
    }
    data
}

impl TrayIcon {
    pub fn new(tx: Sender<TrayEvent>, ctx: egui::Context) -> Result<Self, String> {
        ensure_class()?;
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
            icon: load_app_icon(),
        });
        let class_name = wide("CutGutTrayWindow");
        let title = wide("CutGut");
        let instance = unsafe { GetModuleHandleW(PCWSTR::null()) }
            .map(|h| HINSTANCE(h.0))
            .unwrap_or_default();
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
        unsafe {
            Shell_NotifyIconW(NIM_MODIFY, std::ptr::addr_of!(data));
        }
    }

    pub fn hide(&mut self) {
        if !self.visible {
            return;
        }
        let data = build_data(self.hwnd, self.state.icon, &self.tip);
        unsafe {
            Shell_NotifyIconW(NIM_DELETE, std::ptr::addr_of!(data));
        }
        self.visible = false;
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        self.hide();
        unsafe {
            let _ = DestroyWindow(self.hwnd);
            if !self.state.icon.is_invalid() {
                let _ = windows::Win32::UI::WindowsAndMessaging::DestroyIcon(self.state.icon);
            }
        }
    }
}

fn state_of(hwnd: windows::Win32::Foundation::HWND) -> Option<&'static TrayState> {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const TrayState;
    if ptr.is_null() {
        None
    } else {
        Some(unsafe { &*ptr })
    }
}

fn default_labels() -> [String; 4] {
    [
        "Otwórz CutGut".to_string(),
        "Zapisz klip teraz".to_string(),
        "Wyłącz nagrywanie".to_string(),
        "Zamknij CutGut".to_string(),
    ]
}

fn show_menu(hwnd: windows::Win32::Foundation::HWND, state: &TrayState) {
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
pub fn wake_main_window() {
    let class_name = wide("Window Class");
    let title = wide("CutGut");
    if let Ok(main) = unsafe { FindWindowW(PCWSTR(class_name.as_ptr()), PCWSTR(title.as_ptr())) } {
        let _ = unsafe { PostMessageW(Some(main), WM_PAINT, WPARAM(0), LPARAM(0)) };
    }
}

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
            unsafe {
                Shell_NotifyIconW(NIM_ADD, std::ptr::addr_of!(data));
            }
        }
        return LRESULT(0);
    }
    if msg == WM_DESTROY {
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}
