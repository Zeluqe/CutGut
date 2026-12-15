//! The keyboard sheet.
//!
//! Remapping starts from the key, not from the shortcut: pick a key on a
//! drawn keyboard, then pick the function it should run. Nothing has to be
//! typed blind, and a key that is already taken swaps places instead of
//! silently failing.

use eframe::egui::{
    self, Align, Align2, Color32, FontId, Layout, Rect, RichText, Sense, Stroke, StrokeKind, Vec2,
    WidgetInfo, WidgetType,
};

use crate::i18n::{t, Lang};
use crate::icons::{self, Icon};
use crate::keybinds as kb;
use crate::theme::{self, Palette};
use crate::widgets::{self, BtnKind};

/// Width of the board in key units: the alphanumeric block, the
/// Insert/Home cluster, a gap, then the numpad.
const COLS: f32 = 23.0;
/// Where the numpad block starts, in key units from the board's left edge.
const NUMPAD_X: f32 = 19.0;
const KEY_HEIGHT: f32 = 40.0;
const ROW_GAP: f32 = 5.0;
const CAP_GAP: f32 = 4.0;
const BOARD_HEIGHT: f32 = 6.0 * KEY_HEIGHT + 5.0 * ROW_GAP;
const PANEL_HEIGHT: f32 = 404.0;
/// One function row: the 27px keycap/trash boxes plus 2px of padding
/// above and below them, so the boxes never touch the row edges.
const ROW_HEIGHT: f32 = 31.0;
/// Keycap (and trash box) height, top to bottom — the row's 31px
/// minus its 2px top/bottom padding.
const KEYCAP_HEIGHT: f32 = 27.0;
/// Vertical gap between function-row pairs: a single pixel on top of
/// each row's own 2px inner padding.
const FUNCTION_ROW_GAP: f32 = 1.0;
/// The sheet is laid out at a fixed size so it lands dead centre on the first
/// frame instead of growing towards it.
const CONTENT_HEIGHT: f32 = 30.0 + 4.0 + BOARD_HEIGHT + 2.0 + 17.0 + 4.0 + PANEL_HEIGHT;

#[derive(Clone, Copy, PartialEq, Eq)]
enum ModKey {
    Ctrl,
    Shift,
    Alt,
}

#[derive(Clone, Copy)]
struct Cap {
    key: Option<kb::Key>,
    label: &'static str,
    units: f32,
    /// Height in rows (numpad `+` and Enter span two).
    rows: f32,
    modifier: Option<ModKey>,
}

const fn k(key: kb::Key, label: &'static str) -> Cap {
    Cap {
        key: Some(key),
        label,
        units: 1.0,
        rows: 1.0,
        modifier: None,
    }
}

const fn ku(key: kb::Key, label: &'static str, units: f32) -> Cap {
    Cap {
        key: Some(key),
        label,
        units,
        rows: 1.0,
        modifier: None,
    }
}

const fn kt(key: kb::Key, label: &'static str, units: f32, rows: f32) -> Cap {
    Cap {
        key: Some(key),
        label,
        units,
        rows,
        modifier: None,
    }
}

const fn pad(units: f32) -> Cap {
    Cap {
        key: None,
        label: "",
        units,
        rows: 1.0,
        modifier: None,
    }
}

const fn deco(label: &'static str, units: f32) -> Cap {
    Cap {
        key: None,
        label,
        units,
        rows: 1.0,
        modifier: None,
    }
}

const fn mod_cap(label: &'static str, units: f32, modifier: ModKey) -> Cap {
    Cap {
        key: None,
        label,
        units,
        rows: 1.0,
        modifier: Some(modifier),
    }
}

const ROW_F: &[Cap] = &[
    deco("ESC", 1.0),
    pad(0.3),
    k(kb::Key::F1, "F1"),
    k(kb::Key::F2, "F2"),
    k(kb::Key::F3, "F3"),
    k(kb::Key::F4, "F4"),
    pad(0.3),
    k(kb::Key::F5, "F5"),
    k(kb::Key::F6, "F6"),
    k(kb::Key::F7, "F7"),
    k(kb::Key::F8, "F8"),
    pad(0.3),
    k(kb::Key::F9, "F9"),
    k(kb::Key::F10, "F10"),
    k(kb::Key::F11, "F11"),
    k(kb::Key::F12, "F12"),
    pad(1.1),
];

const ROW_DIGITS: &[Cap] = &[
    k(kb::Key::Backtick, "`"),
    k(kb::Key::Num1, "1"),
    k(kb::Key::Num2, "2"),
    k(kb::Key::Num3, "3"),
    k(kb::Key::Num4, "4"),
    k(kb::Key::Num5, "5"),
    k(kb::Key::Num6, "6"),
    k(kb::Key::Num7, "7"),
    k(kb::Key::Num8, "8"),
    k(kb::Key::Num9, "9"),
    k(kb::Key::Num0, "0"),
    k(kb::Key::Minus, "-"),
    k(kb::Key::Plus, "+/="),
    ku(kb::Key::Backspace, "BKSP", 2.0),
];

const ROW_Q: &[Cap] = &[
    ku(kb::Key::Tab, "TAB", 1.5),
    k(kb::Key::Q, "Q"),
    k(kb::Key::W, "W"),
    k(kb::Key::E, "E"),
    k(kb::Key::R, "R"),
    k(kb::Key::T, "T"),
    k(kb::Key::Y, "Y"),
    k(kb::Key::U, "U"),
    k(kb::Key::I, "I"),
    k(kb::Key::O, "O"),
    k(kb::Key::P, "P"),
    k(kb::Key::OpenBracket, "["),
    k(kb::Key::CloseBracket, "]"),
    ku(kb::Key::Backslash, "\\", 1.5),
];

const ROW_A: &[Cap] = &[
    deco("CAPS", 1.75),
    k(kb::Key::A, "A"),
    k(kb::Key::S, "S"),
    k(kb::Key::D, "D"),
    k(kb::Key::F, "F"),
    k(kb::Key::G, "G"),
    k(kb::Key::H, "H"),
    k(kb::Key::J, "J"),
    k(kb::Key::K, "K"),
    k(kb::Key::L, "L"),
    k(kb::Key::Semicolon, ";"),
    k(kb::Key::Quote, "'"),
    ku(kb::Key::Enter, "ENTER", 2.25),
];

const ROW_Z: &[Cap] = &[
    mod_cap("SHIFT", 2.25, ModKey::Shift),
    k(kb::Key::Z, "Z"),
    k(kb::Key::X, "X"),
    k(kb::Key::C, "C"),
    k(kb::Key::V, "V"),
    k(kb::Key::B, "B"),
    k(kb::Key::N, "N"),
    k(kb::Key::M, "M"),
    k(kb::Key::Comma, ","),
    k(kb::Key::Period, "."),
    k(kb::Key::Slash, "/"),
    mod_cap("SHIFT", 2.75, ModKey::Shift),
];

const ROW_BOTTOM: &[Cap] = &[
    mod_cap("CTRL", 1.25, ModKey::Ctrl),
    mod_cap("ALT", 1.25, ModKey::Alt),
    ku(kb::Key::Space, "SPACE", 10.0),
    mod_cap("ALT", 1.25, ModKey::Alt),
    mod_cap("CTRL", 1.25, ModKey::Ctrl),
];

const ROW_MAIN: [&[Cap]; 6] = [ROW_F, ROW_DIGITS, ROW_Q, ROW_A, ROW_Z, ROW_BOTTOM];

/// The numpad, aligned with the digit/Q/A/Z/bottom rows. egui reports
/// numpad digits and operators as the main-row keys, so these caps bind the
/// same keys; `*` has no egui key at all and stays a printed deco cap.
const NUMPAD: &[(usize, f32, Cap)] = &[
    (1, NUMPAD_X, deco("NLOCK", 1.0)),
    (1, NUMPAD_X + 1.0, k(kb::Key::Slash, "/")),
    (1, NUMPAD_X + 2.0, deco("*", 1.0)),
    (1, NUMPAD_X + 3.0, k(kb::Key::Minus, "-")),
    (2, NUMPAD_X, k(kb::Key::Num7, "7")),
    (2, NUMPAD_X + 1.0, k(kb::Key::Num8, "8")),
    (2, NUMPAD_X + 2.0, k(kb::Key::Num9, "9")),
    (2, NUMPAD_X + 3.0, kt(kb::Key::Plus, "+", 1.0, 2.0)),
    (3, NUMPAD_X, k(kb::Key::Num4, "4")),
    (3, NUMPAD_X + 1.0, k(kb::Key::Num5, "5")),
    (3, NUMPAD_X + 2.0, k(kb::Key::Num6, "6")),
    (4, NUMPAD_X, k(kb::Key::Num1, "1")),
    (4, NUMPAD_X + 1.0, k(kb::Key::Num2, "2")),
    (4, NUMPAD_X + 2.0, k(kb::Key::Num3, "3")),
    (4, NUMPAD_X + 3.0, kt(kb::Key::Enter, "ENTER", 1.0, 2.0)),
    (5, NUMPAD_X, ku(kb::Key::Num0, "0", 2.0)),
    (5, NUMPAD_X + 2.0, k(kb::Key::Period, ".")),
];

/// Insert / Home / Page Up and the arrows, off to the right of the main block.
const CLUSTER: &[(usize, f32, Cap)] = &[
    (1, 15.5, k(kb::Key::Insert, "INS")),
    (1, 16.5, k(kb::Key::Home, "HOME")),
    (1, 17.5, k(kb::Key::PageUp, "PGUP")),
    (2, 15.5, k(kb::Key::Delete, "DEL")),
    (2, 16.5, k(kb::Key::End, "END")),
    (2, 17.5, k(kb::Key::PageDown, "PGDN")),
    (4, 16.5, k(kb::Key::ArrowUp, "↑")),
    (5, 15.5, k(kb::Key::ArrowLeft, "←")),
    (5, 16.5, k(kb::Key::ArrowDown, "↓")),
    (5, 17.5, k(kb::Key::ArrowRight, "→")),
];

/// What a capture is listening for: a remappable editor/gallery/preview
/// action, or the Clips section's global recorder hotkey.
#[derive(Clone, Copy, PartialEq, Eq)]
enum CaptureTarget {
    Action(kb::Action),
    ClipsHotkey,
}

pub(super) struct KeyboardEditor {
    open: bool,
    context: kb::Context,
    selected: Option<kb::Key>,
    ctrl: bool,
    shift: bool,
    alt: bool,
    status: String,
    /// The target waiting for the user to press its new shortcut.
    capturing: Option<CaptureTarget>,
    /// Highlight keys no action in the current context uses, in green.
    show_free: bool,
    /// The Clips tab (header chip) is up instead of a context's list.
    clips_tab: bool,
    /// The action the list should scroll to on the next frame.
    focus: Option<kb::Action>,
}

impl Default for KeyboardEditor {
    fn default() -> Self {
        Self {
            open: false,
            context: kb::Context::Editor,
            selected: None,
            ctrl: false,
            shift: false,
            alt: false,
            status: String::new(),
            capturing: None,
            show_free: false,
            clips_tab: false,
            focus: None,
        }
    }
}

impl KeyboardEditor {
    pub(super) fn open(&mut self, action: Option<kb::Action>, keybinds: &kb::Keybinds) {
        self.open = true;
        self.status.clear();
        self.capturing = None;
        self.focus = None;
        self.selected = None;
        self.ctrl = false;
        self.shift = false;
        self.alt = false;
        if let Some(action) = action {
            let binding = keybinds.get(action);
            self.context = action.context();
            self.selected = Some(binding.key);
            self.ctrl = binding.ctrl;
            self.shift = binding.shift;
            self.alt = binding.alt;
        }
    }

    /// Screenshot hook: opens the list already listening for a key.
    pub(super) fn arm_capture(&mut self, action: kb::Action) {
        self.selected = None;
        self.capturing = Some(CaptureTarget::Action(action));
    }

    fn combo(&self) -> kb::Binding {
        kb::Binding {
            key: kb::Key::Space,
            ctrl: self.ctrl,
            shift: self.shift,
            alt: self.alt,
            unbound: false,
        }
    }

    fn with_key(&self, key: kb::Key) -> kb::Binding {
        kb::Binding {
            key,
            ..self.combo()
        }
    }

    /// Gives the board's current combo (picked key + modifier toggles) to
    /// `action`; with no key picked, listens for a fresh shortcut instead.
    /// Shared by the inspector list and the function list.
    fn assign_combo(
        &mut self,
        ctx: &egui::Context,
        lang: Lang,
        action: kb::Action,
        keybinds: &mut kb::Keybinds,
        changed: &mut bool,
    ) {
        if let Some(key) = self.selected {
            let combo = self.with_key(key);
            let swapped = keybinds.assign(action, combo);
            *changed = true;
            self.status = match swapped {
                Some(other) => {
                    format!("{} {}", t(lang, "kb_swapped"), t(lang, other.label()))
                }
                None => format!("{} \u{2192} {}", t(lang, action.label()), combo.label()),
            };
        } else {
            self.capturing = Some(CaptureTarget::Action(action));
            self.status.clear();
            ctx.request_repaint();
        }
    }
}
impl KeyboardEditor {
    pub(super) fn is_open(&self) -> bool {
        self.open
    }

    /// Draws the sheet and reports whether a binding changed.
    pub(super) fn show(
        &mut self,
        ctx: &egui::Context,
        lang: Lang,
        settings: &mut crate::settings::Settings,
        recorder: &mut crate::recorder_service::RecorderService,
    ) -> bool {
        if !self.open {
            return false;
        }
        let screen = ctx.content_rect();
        let escape =
            ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        // Escape leaves the listening mode first and the sheet second.
        let mut close = escape && self.capturing.is_none();
        if escape && self.capturing.is_some() {
            self.capturing = None;
        }
        let mut changed = false;
        if let Some(target) = self.capturing {
            let pressed = ctx.input(|input| {
                let modifiers = input.modifiers;
                input.events.iter().find_map(|event| {
                    if let egui::Event::Key {
                        key,
                        pressed: true,
                        repeat: false,
                        ..
                    } = event
                    {
                        kb::Key::from_egui(*key).map(|key| (key, modifiers))
                    } else {
                        None
                    }
                })
            });
            if let Some((key, modifiers)) = pressed {
                let binding = kb::Binding {
                    key,
                    ctrl: modifiers.ctrl,
                    shift: modifiers.shift,
                    alt: modifiers.alt,
                    unbound: false,
                };
                match target {
                    CaptureTarget::Action(action) => {
                        let swapped = settings.keybinds.assign(action, binding);
                        changed = true;
                        self.selected = Some(key);
                        self.ctrl = binding.ctrl;
                        self.shift = binding.shift;
                        self.alt = binding.alt;
                        self.capturing = None;
                        self.focus = Some(action);
                        self.status = match swapped {
                            Some(other) => {
                                format!("{} {}", t(lang, "kb_swapped"), t(lang, other.label()))
                            }
                            None => {
                                format!("{} → {}", t(lang, action.label()), binding.label())
                            }
                        };
                    }
                    CaptureTarget::ClipsHotkey => {
                        if kb::vk_for_binding(binding).is_some() {
                            settings.recorder.hotkey = binding.encode();
                            changed = true;
                            self.selected = Some(key);
                            self.ctrl = binding.ctrl;
                            self.shift = binding.shift;
                            self.alt = binding.alt;
                            self.capturing = None;
                            self.status =
                                format!("{} → {}", t(lang, "recorder_hotkey"), binding.label());
                        } else {
                            // Keep listening: the recorder can only register
                            // keys with a virtual-key code.
                            self.status = t(lang, "kb_clip_unregistrable").to_owned();
                        }
                    }
                }
            }
        }
        // Full-screen pointer blocker behind the sheet: clicks on the
        // dimmed backdrop are swallowed here instead of falling through
        // to whatever page sits underneath (a gallery thumbnail would
        // open its preview and throw the sheet away).
        egui::Area::new(egui::Id::new("keyboard_sheet_blocker"))
            .order(egui::Order::Middle)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                let _ = ui.allocate_exact_size(screen.size(), Sense::click());
            });
        egui::Area::new(egui::Id::new("keyboard_sheet"))
            .order(egui::Order::Foreground)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                let palette = Palette::get(ui);
                ui.painter().rect_filled(
                    screen,
                    0,
                    Color32::from_black_alpha(if palette.dark { 178 } else { 122 }),
                );
                // Clicking the dimmed backdrop must not dismiss the sheet:
                // the board has empty gaps (between Ctrl and the arrows,
                // right of the F-row) and a misclick there used to throw
                // the whole editor away. Esc / X / Back leave it.
                let sheet_width = (screen.width() * 0.9).clamp(700.0, 1180.0);
                let content_height = CONTENT_HEIGHT.min(screen.height() - 48.0).max(430.0);
                let inner = egui::Frame::new()
                    .inner_margin(egui::Margin::symmetric(20, 18))
                    .corner_radius(16)
                    .fill(sheet_fill(palette))
                    .show(ui, |ui| {
                        ui.set_width(sheet_width);
                        ui.allocate_ui_with_layout(
                            Vec2::new(sheet_width, content_height),
                            Layout::top_down(Align::Min),
                            |ui| {
                                ui.set_width(sheet_width);
                                ui.spacing_mut().item_spacing = Vec2::new(8.0, 6.0);
                                self.header(
                                    ui,
                                    lang,
                                    &mut settings.keybinds,
                                    &mut changed,
                                    &mut close,
                                );
                                ui.add_space(4.0);
                                let clips_binding = kb::Binding::decode(&settings.recorder.hotkey);
                                self.board(ui, lang, &settings.keybinds, clips_binding, palette);
                                ui.add_space(2.0);
                                ui.label(
                                    RichText::new(t(lang, "keyboard_hint"))
                                        .size(11.0)
                                        .color(palette.muted),
                                );
                                ui.add_space(4.0);
                                self.panel(ui, lang, settings, recorder, palette, &mut changed);
                            },
                        );
                    });
                theme::paint_glass_rim(ui.painter(), inner.response.rect, 16, palette);
            });
        if close {
            self.open = false;
        }
        changed
    }

    fn header(
        &mut self,
        ui: &mut egui::Ui,
        lang: Lang,
        keybinds: &mut kb::Keybinds,
        changed: &mut bool,
        close: &mut bool,
    ) {
        let palette = Palette::get(ui);
        // The header strip is the window's drag handle, registered before
        // its contents so the buttons on top still receive their clicks —
        // grabbing the top of the sheet moves the whole app window.
        let (rect, drag) = ui.allocate_exact_size(
            Vec2::new(ui.available_width(), 30.0),
            Sense::click_and_drag(),
        );
        ui.scope_builder(
            egui::UiBuilder::new()
                .id_salt("keyboard_header")
                .max_rect(rect)
                .layout(Layout::left_to_right(Align::Center)),
            |ui| {
                // The sheet covers the whole window, so it carries its own way
                // back to the settings pages.
                if widgets::icon_button_sized(
                    ui,
                    Icon::Previous,
                    t(lang, "settings_title"),
                    BtnKind::Ghost,
                    0.0,
                    30.0,
                )
                .clicked()
                {
                    *close = true;
                }
                ui.add_space(2.0);
                ui.label(RichText::new(t(lang, "keyboard_title")).size(19.0).strong());
                ui.add_space(6.0);
                for (context, key) in [
                    (kb::Context::Preview, "preview"),
                    (kb::Context::Editor, "editor"),
                    (kb::Context::Gallery, "gallery"),
                ] {
                    let selected = self.context == context && !self.clips_tab;
                    if context_chip(ui, t(lang, key), selected, palette) {
                        self.context = context;
                        self.clips_tab = false;
                    }
                }
                if context_chip(ui, t(lang, "kb_clips"), self.clips_tab, palette) {
                    self.clips_tab = true;
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if widgets::icon_square(ui, Icon::Close, t(lang, "kb_esc_hint"), 28.0).clicked()
                    {
                        *close = true;
                    }
                    let reset = widgets::icon_button_sized(
                        ui,
                        Icon::Refresh,
                        t(lang, "reset_all_keybinds"),
                        BtnKind::Ghost,
                        0.0,
                        30.0,
                    );
                    if reset.clicked() && !keybinds.is_all_default() {
                        keybinds.reset_all();
                        *changed = true;
                    }
                    // Left of Reset: lights every key that does nothing in this
                    // context, so a free key for a new shortcut is easy to spot.
                    show_free_chip(ui, t(lang, "kb_show_free"), &mut self.show_free, palette);
                });
            },
        );
        if drag.double_clicked() {
            let maximized = ui.input(|input| input.viewport().maximized.unwrap_or(false));
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
        } else if drag.drag_started() {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
        }
    }

    fn board(
        &mut self,
        ui: &mut egui::Ui,
        lang: Lang,
        keybinds: &kb::Keybinds,
        clips_binding: Option<kb::Binding>,
        palette: Palette,
    ) {
        let width = ui.available_width();
        let rows = ROW_MAIN.len() as f32;
        let height = rows * KEY_HEIGHT + (rows - 1.0) * ROW_GAP;
        let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
        let unit = width / COLS;
        let mut caps: Vec<(Rect, Cap)> = Vec::new();
        for (row, cells) in ROW_MAIN.iter().enumerate() {
            let y = rect.top() + row as f32 * (KEY_HEIGHT + ROW_GAP);
            let mut x = rect.left();
            for cell in cells.iter() {
                let w = cell.units * unit;
                if cell.key.is_some() || !cell.label.is_empty() {
                    caps.push((
                        Rect::from_min_size(egui::pos2(x, y), Vec2::new(w - CAP_GAP, KEY_HEIGHT)),
                        *cell,
                    ));
                }
                x += w;
            }
        }
        for (row, col, cap) in CLUSTER.iter() {
            let y = rect.top() + *row as f32 * (KEY_HEIGHT + ROW_GAP);
            let x = rect.left() + col * unit;
            caps.push((
                Rect::from_min_size(egui::pos2(x, y), Vec2::new(unit - CAP_GAP, KEY_HEIGHT)),
                *cap,
            ));
        }
        for (row, col, cap) in NUMPAD.iter() {
            let y = rect.top() + *row as f32 * (KEY_HEIGHT + ROW_GAP);
            let x = rect.left() + col * unit;
            let h = cap.rows * KEY_HEIGHT + (cap.rows - 1.0) * ROW_GAP;
            caps.push((
                Rect::from_min_size(egui::pos2(x, y), Vec2::new(cap.units * unit - CAP_GAP, h)),
                *cap,
            ));
        }
        // How many actions of this context sit on each physical key: two or
        // more is a duplicate (shown red), zero is free (shown green when
        // the user asked for free keys).
        let mut key_counts: std::collections::BTreeMap<kb::Key, usize> =
            std::collections::BTreeMap::new();
        for action in kb::Action::in_context(self.context) {
            let binding = keybinds.get(action);
            if !binding.unbound {
                *key_counts.entry(binding.key).or_default() += 1;
            }
        }
        let mut picked: Option<Cap> = None;
        let painter = ui.painter();
        for (index, (cap_rect, cap)) in caps.iter().enumerate() {
            let interactive = cap.key.is_some() || cap.modifier.is_some();
            let response = if interactive {
                Some(ui.interact(*cap_rect, ui.id().with(("kb_cap", index)), Sense::click()))
            } else {
                None
            };
            let lit = response.as_ref().map_or(0.0, |response| {
                ui.ctx()
                    .animate_bool(response.id.with("hover"), response.hovered())
            });
            let active_mod = match cap.modifier {
                Some(ModKey::Ctrl) => self.ctrl,
                Some(ModKey::Shift) => self.shift,
                Some(ModKey::Alt) => self.alt,
                None => false,
            };
            let bound = cap
                .key
                .and_then(|key| keybinds.action_at(self.context, self.with_key(key)));
            let clips_bound = cap.key.is_some()
                && clips_binding == Some(self.with_key(cap.key.unwrap_or(kb::Key::Space)));
            let duplicate = cap
                .key
                .is_some_and(|key| key_counts.get(&key).copied().unwrap_or(0) >= 2);
            let free = cap.key.is_some_and(|key| !key_counts.contains_key(&key));
            let selected = cap.key.is_some() && self.selected == cap.key;
            // In the free-keys view every key that is not free (and not a
            // duplicate, the pick, or a lit modifier) sinks into the
            // background so the green keys stand alone.
            let dimmed = self.show_free && !free && !duplicate && !selected && !active_mod;
            let accent_wash = Color32::from_rgba_unmultiplied(
                palette.accent.r(),
                palette.accent.g(),
                palette.accent.b(),
                if palette.dark { 35 } else { 26 },
            );
            let hot_wash = Color32::from_rgba_unmultiplied(
                palette.accent.r(),
                palette.accent.g(),
                palette.accent.b(),
                if palette.dark { 62 } else { 46 },
            );
            // In the free-keys view the red sinks too (45% dimmer), so
            // only the green keys shout.
            let red_wash = Color32::from_rgba_unmultiplied(
                248,
                113,
                113,
                if selected {
                    92
                } else if self.show_free {
                    if palette.dark {
                        34
                    } else {
                        24
                    }
                } else if palette.dark {
                    62
                } else {
                    44
                },
            );
            let green_wash =
                Color32::from_rgba_unmultiplied(74, 222, 128, if palette.dark { 46 } else { 36 });
            // No outline on the caps: a darker key with one bright pixel
            // along its top edge reads as glass, an outline reads as a box.
            // A duplicated key stays red even while selected; a free key
            // only turns green while the free-keys view is on.
            let fill = if duplicate {
                red_wash
            } else if selected {
                hot_wash
            } else if self.show_free && free && !clips_bound {
                green_wash
            } else if dimmed {
                // Taken keys stay blue in the free-keys view, just with
                // 45% less brightness; keyless caps fade right out.
                if bound.is_some() {
                    Color32::from_rgba_unmultiplied(
                        palette.accent.r(),
                        palette.accent.g(),
                        palette.accent.b(),
                        if palette.dark { 19 } else { 14 },
                    )
                } else if palette.dark {
                    Color32::from_white_alpha(3)
                } else {
                    Color32::from_black_alpha(3)
                }
            } else if bound.is_some() || clips_bound || active_mod {
                accent_wash
            } else if self.show_free && free {
                green_wash
            } else if palette.dark {
                Color32::from_white_alpha((10.0 + 7.0 * lit) as u8)
            } else {
                Color32::from_black_alpha((9.0 + 5.0 * lit) as u8)
            };
            // Slightly rounded caps.
            painter.rect_filled(*cap_rect, 4, fill);
            top_light(painter, *cap_rect, 4.0, if palette.dark { 28 } else { 120 });
            let inert = cap.key.is_none() && cap.modifier.is_none();
            let ink = if duplicate {
                if palette.dark {
                    Color32::from_rgb(254, 202, 202)
                } else {
                    Color32::from_rgb(185, 28, 28)
                }
            } else if self.show_free && free {
                icons::lerp_color(palette.text, palette.good, 0.55)
            } else if dimmed && bound.is_some() {
                palette.text.gamma_multiply(0.55)
            } else if dimmed {
                palette.text.gamma_multiply(0.3)
            } else if inert {
                palette.muted.gamma_multiply(0.7)
            } else if bound.is_some() || clips_bound || selected || active_mod {
                palette.text
            } else {
                palette.text.gamma_multiply(0.85)
            };
            // Every cap's label sits dead centre, wide ones a touch
            // smaller so BKSP/ENTER keep their air.
            let label_font = FontId::proportional(if cap.units >= 2.0 || cap.rows > 1.0 {
                11.5
            } else {
                13.0
            });
            let galley = painter.layout_no_wrap(cap.label.to_owned(), label_font, ink);
            painter.galley(cap_rect.center() - galley.size() * 0.5, galley, ink);
            if (bound.is_some() || clips_bound) && !selected && !dimmed {
                painter.circle_filled(
                    egui::pos2(cap_rect.right() - 7.0, cap_rect.top() + 7.0),
                    2.6,
                    if duplicate {
                        Color32::from_rgb(248, 113, 113)
                    } else if clips_bound && bound.is_none() {
                        palette.good
                    } else {
                        palette.accent
                    },
                );
            }
            if let Some(response) = response {
                if response.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                let hint = if let Some(action) = bound {
                    format!(
                        "{} — {}",
                        self.with_key(cap.key.unwrap_or(kb::Key::Space)).label(),
                        t(lang, action.label())
                    )
                } else if cap.modifier.is_some() {
                    t(lang, "kb_modifier_hint").to_owned()
                } else if let Some(key) = cap.key {
                    format!("{} · {}", key.label(), t(lang, "kb_pick_key"))
                } else {
                    String::new()
                };
                if response.clicked() {
                    picked = Some(*cap);
                }
                if !hint.is_empty() {
                    response.on_hover_text(hint);
                }
            }
        }
        if let Some(cap) = picked {
            match cap.modifier {
                Some(ModKey::Ctrl) => self.ctrl = !self.ctrl,
                Some(ModKey::Shift) => self.shift = !self.shift,
                Some(ModKey::Alt) => self.alt = !self.alt,
                None => {
                    if let Some(key) = cap.key {
                        self.selected = if self.selected == Some(key) {
                            None
                        } else {
                            Some(key)
                        };
                        self.capturing = None;
                        // The list jumps to whatever this key does now.
                        self.focus = self
                            .selected
                            .and_then(|key| keybinds.action_at(self.context, self.with_key(key)));
                    }
                }
            }
        }
    }

    fn panel(
        &mut self,
        ui: &mut egui::Ui,
        lang: Lang,
        settings: &mut crate::settings::Settings,
        recorder: &mut crate::recorder_service::RecorderService,
        palette: Palette,
        changed: &mut bool,
    ) {
        let width = ui.available_width();
        let panel_height = ui.available_height();
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(10.0, 6.0);
            ui.vertical(|ui| {
                ui.set_width(286.0);
                let clips_binding = kb::Binding::decode(&settings.recorder.hotkey);
                self.inspector(
                    ui,
                    lang,
                    &mut settings.keybinds,
                    clips_binding,
                    palette,
                    changed,
                    panel_height,
                );
            });
            ui.vertical(|ui| {
                ui.set_width((width - 296.0).max(280.0));
                if self.clips_tab {
                    self.clips_section(ui, lang, settings, recorder, palette, changed);
                } else {
                    self.functions(ui, lang, &mut settings.keybinds, palette, changed);
                }
            });
        });
    }

    fn inspector(
        &mut self,
        ui: &mut egui::Ui,
        lang: Lang,
        keybinds: &mut kb::Keybinds,
        clips_binding: Option<kb::Binding>,
        palette: Palette,
        changed: &mut bool,
        panel_height: f32,
    ) {
        let card = egui::Frame::new()
            .inner_margin(egui::Margin::symmetric(12, 10))
            .corner_radius(10)
            .fill(card_fill(palette));
        card.show(ui, |ui| {
            ui.set_width(262.0);
            ui.set_min_height(panel_height - 20.0);
            ui.spacing_mut().item_spacing = Vec2::new(6.0, 7.0);
            if let Some(target) = self.capturing {
                let name = match target {
                    CaptureTarget::Action(action) => t(lang, action.label()).to_owned(),
                    CaptureTarget::ClipsHotkey => t(lang, "recorder_hotkey").to_owned(),
                };
                ui.add_space(3.0);
                ui.label(
                    RichText::new(t(lang, "kb_press_shortcut"))
                        .size(13.0)
                        .color(palette.accent),
                );
                ui.label(RichText::new(name).size(12.0).color(palette.text));
                if !self.status.is_empty() {
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(self.status.clone())
                            .size(11.0)
                            .color(palette.danger),
                    );
                }
                ui.add_space(4.0);
                ui.label(
                    RichText::new(t(lang, "kb_esc_cancel"))
                        .size(11.0)
                        .color(palette.muted),
                );
                return;
            }
            let Some(key) = self.selected else {
                // Nothing picked yet: the hint sits in the middle of the
                // card instead of hugging its top edge.
                ui.vertical_centered(|ui| {
                    ui.add_space((panel_height - 40.0) * 0.42);
                    ui.label(
                        RichText::new(t(lang, "kb_pick_hint"))
                            .size(12.0)
                            .color(palette.muted),
                    );
                });
                return;
            };
            // Every bind sitting on this key (whatever its modifiers),
            // plus the global clips hotkey when it is the one.
            let used: Vec<kb::Action> = kb::Action::in_context(self.context)
                .filter(|action| {
                    let binding = keybinds.get(*action);
                    !binding.unbound && binding.key == key
                })
                .collect();
            let clips_here =
                clips_binding.is_some_and(|binding| !binding.unbound && binding.key == key);
            let count = used.len() + usize::from(clips_here);
            let duplicate = count >= 2;
            // Header: a small accent keycap and how many binds use it.
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(9.0, 4.0);
                // The chip widens to its label: a fixed 27px square made
                // SPACE/BKSP spill out of the box and into the text after it.
                let galley = ui.painter().layout_no_wrap(
                    key.label().to_owned(),
                    FontId::proportional(13.0),
                    Color32::WHITE,
                );
                let chip_w = (galley.size().x + 20.0).max(27.0);
                let (chip, _) = ui.allocate_exact_size(Vec2::new(chip_w, 27.0), Sense::hover());
                let painter = ui.painter();
                painter.rect_filled(chip, 6, palette.accent);
                painter.galley(chip.center() - galley.size() * 0.5, galley, Color32::WHITE);
                let text = if count == 0 {
                    t(lang, "kb_no_function").to_owned()
                } else if count == 1 {
                    t(lang, "kb_used_by_one").to_owned()
                } else {
                    t(lang, "kb_used_by").replace("{}", &count.to_string())
                };
                ui.label(RichText::new(text).size(12.5).color(palette.text));
            });
            ui.separator();
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(5.0, 4.0);
                toggle_chip(ui, "CTRL", &mut self.ctrl, palette);
                toggle_chip(ui, "SHIFT", &mut self.shift, palette);
                toggle_chip(ui, "ALT", &mut self.alt, palette);
            });
            let combo = self.with_key(key);
            if let Some(action) = keybinds.action_at(self.context, combo) {
                if !keybinds.is_default(action)
                    && widgets::icon_button_sized(
                        ui,
                        Icon::Refresh,
                        t(lang, "reset_keybind"),
                        BtnKind::Ghost,
                        0.0,
                        28.0,
                    )
                    .clicked()
                {
                    keybinds.reset(action);
                    *changed = true;
                    self.status = t(lang, "reset_keybind").to_owned();
                }
            }
            if duplicate {
                ui.label(
                    RichText::new(t(lang, "kb_duplicate_hint"))
                        .size(11.0)
                        .color(palette.danger),
                );
            }
            ui.add_space(2.0);
            let mut picked: Option<kb::Action> = None;
            let mut clips_picked = false;
            if clips_here {
                if let Some(binding) = clips_binding {
                    if inspector_row(ui, t(lang, "recorder_hotkey"), &binding.label(), palette) {
                        clips_picked = true;
                    }
                }
            }
            for action in used {
                let binding = keybinds.get(action);
                if inspector_row(ui, t(lang, action.label()), &binding.label(), palette) {
                    picked = Some(action);
                }
            }
            if clips_picked {
                self.capturing = Some(CaptureTarget::ClipsHotkey);
                self.status.clear();
                ui.ctx().request_repaint();
            }
            if let Some(action) = picked {
                self.assign_combo(ui.ctx(), lang, action, keybinds, changed);
            }
            // Bottom: the status line, then the way back to every bind.
            let rest = ui.available_height();
            ui.add_space((rest - 52.0).max(6.0));
            ui.label(
                RichText::new(if self.status.is_empty() {
                    t(lang, "kb_assign_hint")
                } else {
                    self.status.as_str()
                })
                .size(11.0)
                .color(if self.status.is_empty() {
                    palette.muted
                } else {
                    palette.accent
                }),
            );
            ui.add_space(4.0);
            let show_all = ui.add(
                egui::Label::new(
                    RichText::new(t(lang, "kb_show_every_again"))
                        .size(11.5)
                        .color(palette.muted),
                )
                .sense(Sense::click()),
            );
            if show_all
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                self.selected = None;
            }
        });
    }

    fn functions(
        &mut self,
        ui: &mut egui::Ui,
        lang: Lang,
        keybinds: &mut kb::Keybinds,
        palette: Palette,
        changed: &mut bool,
    ) {
        let card = egui::Frame::new()
            .inner_margin(egui::Margin::symmetric(12, 10))
            .corner_radius(10)
            .fill(card_fill(palette));
        card.show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                theme::mono(t(lang, "kb_functions").to_uppercase())
                    .size(10.5)
                    .extra_letter_spacing(0.35)
                    .color(palette.muted),
            );
            let mut chip_clicked: Option<kb::Action> = None;
            let mut unbind_clicked: Option<kb::Action> = None;
            // A hovered bin's "Unbind" label, painted after the list so
            // no later row can paint over it. (rect, text, border colour)
            let mut pending_tip: Option<(Rect, String, Color32)> = None;
            if let Some(key) = self.selected {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(8.0, 4.0);
                    ui.label(
                        RichText::new(t(lang, "kb_showing_on"))
                            .size(12.0)
                            .color(palette.muted),
                    );
                    let font = FontId::proportional(11.5);
                    let galley =
                        ui.painter()
                            .layout_no_wrap(key.label().to_owned(), font, palette.text);
                    let w = galley.size().x + 14.0;
                    let (chip_rect, _) = ui.allocate_exact_size(Vec2::new(w, 22.0), Sense::hover());
                    let painter = ui.painter();
                    painter.rect_filled(
                        chip_rect,
                        5,
                        if palette.dark {
                            Color32::from_white_alpha(16)
                        } else {
                            Color32::from_black_alpha(10)
                        },
                    );
                    top_light(painter, chip_rect, 5.0, if palette.dark { 48 } else { 110 });
                    painter.galley(
                        chip_rect.center() - galley.size() * 0.5,
                        galley,
                        palette.text,
                    );
                    let show_all = ui.add(
                        egui::Label::new(
                            RichText::new(t(lang, "kb_show_all"))
                                .size(12.0)
                                .color(palette.muted),
                        )
                        .sense(Sense::click()),
                    );
                    if show_all
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        self.selected = None;
                    }
                });
                ui.add_space(4.0);
            }
            egui::ScrollArea::vertical()
                .id_salt(("kb_functions", self.context as u8))
                .max_height((ui.available_height() - 2.0).max(120.0))
                // The list is short enough to fit; a reserved gutter only
                // left a band down the right side.
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = FUNCTION_ROW_GAP;
                    // Two columns in a checkerboard shade: the shortcut
                    // chips sit right beside their labels instead of at
                    // the far edge of a wide row, so no row is lost across
                    // a long empty gap.
                    let actions: Vec<kb::Action> = kb::Action::in_context(self.context)
                        .filter(|action| match self.selected {
                            // A picked key narrows the list to its binds.
                            Some(key) => {
                                let binding = keybinds.get(*action);
                                !binding.unbound && binding.key == key
                            }
                            None => true,
                        })
                        .collect();
                    let gap = 8.0;
                    let cell_w = ((ui.available_width() - gap) / 2.0).max(220.0);
                    for (row_index, pair) in actions.chunks(2).enumerate() {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing = Vec2::new(gap, 0.0);
                            for (col_index, action) in pair.iter().enumerate() {
                                let action = *action;
                                let binding = keybinds.get(action);
                                let current =
                                    self.selected.map(|key| self.with_key(key)) == Some(binding);
                                let listening =
                                    self.capturing == Some(CaptureTarget::Action(action));
                                let shaded = (row_index + col_index) % 2 == 0;
                                let (rect, response) = ui.allocate_exact_size(
                                    Vec2::new(cell_w, ROW_HEIGHT),
                                    Sense::click(),
                                );
                                if self.focus == Some(action) {
                                    ui.scroll_to_rect(rect, Some(Align::Center));
                                    self.focus = None;
                                }
                                let lit = ui
                                    .ctx()
                                    .animate_bool(response.id.with("hover"), response.hovered());
                                let painter = ui.painter();
                                if current || listening {
                                    painter.rect_filled(rect, 7, palette.accent_tint);
                                } else if lit > 0.01 {
                                    // Accent wash, deliberately unlike the
                                    // pale checkerboard shade beside it.
                                    painter.rect_filled(
                                        rect,
                                        7,
                                        Color32::from_rgba_unmultiplied(
                                            palette.accent.r(),
                                            palette.accent.g(),
                                            palette.accent.b(),
                                            (30.0 * lit) as u8,
                                        ),
                                    );
                                } else if shaded {
                                    painter.rect_filled(
                                        rect,
                                        7,
                                        if palette.dark {
                                            Color32::from_white_alpha(7)
                                        } else {
                                            Color32::from_black_alpha(6)
                                        },
                                    );
                                }
                                // The shortcut reads as one keycap
                                // ([ Ctrl + O ]) that turns red when the same
                                // key carries another action in this context.
                                // Painted before the label so the label can
                                // be clipped clear of it.
                                let duplicate = kb::Action::in_context(self.context)
                                    .filter(|other| keybinds.get(*other).key == binding.key)
                                    .count()
                                    >= 2;
                                let conflicts = keybinds.conflicts(action);
                                let chips_width = if listening {
                                    let font = FontId::proportional(11.5);
                                    let text = t(lang, "kb_press_shortcut").to_owned();
                                    let galley = painter.layout_no_wrap(text, font, palette.accent);
                                    let w = galley.size().x + 16.0;
                                    let chip = Rect::from_min_size(
                                        egui::pos2(rect.right() - 16.0 - w, rect.center().y - 13.5),
                                        Vec2::new(w, 27.0),
                                    );
                                    painter.rect_filled(chip, 3, palette.accent_tint);
                                    painter.galley(
                                        chip.center() - galley.size() * 0.5,
                                        galley,
                                        palette.accent,
                                    );
                                    w
                                } else {
                                    let (keycap, width) =
                                        paint_keycap(painter, rect, binding, palette, duplicate);
                                    let cap = ui.interact(
                                        keycap,
                                        response.id.with("chip"),
                                        Sense::click(),
                                    );
                                    cap.widget_info(|| {
                                        WidgetInfo::labeled(
                                            WidgetType::Button,
                                            cap.enabled(),
                                            binding.label(),
                                        )
                                    });
                                    if cap
                                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                                        .clicked()
                                    {
                                        chip_clicked = Some(action);
                                    }
                                    width
                                };
                                if !conflicts.is_empty() {
                                    let warning = Rect::from_center_size(
                                        egui::pos2(
                                            rect.right() - 16.0 - chips_width - 14.0,
                                            rect.center().y,
                                        ),
                                        Vec2::splat(13.0),
                                    );
                                    icons::paint(painter, Icon::Warning, warning, WARN, 1.2);
                                }
                                // A trash bin stands left of the keycap on
                                // bound rows. It used to fade in only while
                                // the row was lit, so the pointer that lit
                                // the row happened to land on the bin, have
                                // it removed under itself, put the row back
                                // to rest, and the bin returned: a loop of
                                // appearing and vanishing bins (and cursors).
                                // Two overlapping hit areas with it and the
                                // chips did the same. The bin now has one
                                // fixed slot of its own that never moves, and
                                // a press there is followed through rather
                                // than dropped when the pointer drifts out.
                                let mut left = rect.right() - 16.0 - chips_width;
                                if !conflicts.is_empty() {
                                    left -= 20.0;
                                }
                                if !binding.unbound {
                                    // Slightly rounded box around the glyph,
                                    // 27px tall like the keycap beside it
                                    // (2px of row padding above and below).
                                    // The centre is shifted left so the hit
                                    // area clears the keycap.
                                    let trash = Rect::from_center_size(
                                        egui::pos2(left - 19.0, rect.center().y),
                                        Vec2::splat(15.0),
                                    );
                                    let trash_box = trash.expand(6.0);
                                    // The hit area exists every frame even
                                    // while the icon is hidden; the icon is
                                    // only painted while the row (or the bin
                                    // itself) is hovered. Keeping the widget
                                    // registered is what stops the old loop:
                                    // pointer on the bin -> row unhovered ->
                                    // bin removed -> row hovered again.
                                    let bin = ui.interact(
                                        trash_box,
                                        response.id.with("unbind"),
                                        Sense::click(),
                                    );
                                    let trash_hot = bin.hovered();
                                    let press_here = bin.is_pointer_button_down_on();
                                    let show_bin = lit > 0.5 || trash_hot || press_here;
                                    if show_bin {
                                        let box_fill = if press_here {
                                            Color32::from_rgb(248, 113, 113).gamma_multiply(0.30)
                                        } else if trash_hot {
                                            if palette.dark {
                                                Color32::from_white_alpha(20)
                                            } else {
                                                Color32::from_black_alpha(13)
                                            }
                                        } else {
                                            Color32::TRANSPARENT
                                        };
                                        let box_stroke = if press_here {
                                            Color32::from_rgb(248, 113, 113)
                                        } else if trash_hot {
                                            if palette.dark {
                                                Color32::WHITE.gamma_multiply(0.30)
                                            } else {
                                                Color32::from_black_alpha(64)
                                            }
                                        } else {
                                            Color32::TRANSPARENT
                                        };
                                        painter.rect_filled(trash_box, 3, box_fill);
                                        painter.rect_stroke(
                                            trash_box,
                                            3,
                                            Stroke::new(2.0_f32, box_stroke),
                                            StrokeKind::Inside,
                                        );
                                        // At rest the bin keeps the row's own
                                        // text colour; hovering it turns it red,
                                        // the one colour that says "delete".
                                        let ink = if press_here {
                                            palette.danger
                                        } else if trash_hot {
                                            Color32::from_rgb(248, 113, 113)
                                        } else {
                                            palette.muted
                                        };
                                        icons::paint_animated(
                                            painter,
                                            Icon::Trash,
                                            trash,
                                            ink,
                                            1.1,
                                            if trash_hot { 1.0 } else { lit },
                                        );
                                        // Queue the "Unbind" label for a
                                        // deferred paint after the whole list
                                        // (see below), centred under the bin.
                                        if trash_hot {
                                            let galley = painter.layout_no_wrap(
                                                t(lang, "kb_unbind").to_owned(),
                                                FontId::proportional(11.5),
                                                palette.text,
                                            );
                                            let tip = Rect::from_min_size(
                                                egui::pos2(
                                                    trash_box.center().x
                                                        - galley.size().x * 0.5
                                                        - 10.0,
                                                    trash_box.bottom() + 4.0,
                                                ),
                                                Vec2::new(
                                                    galley.size().x + 20.0,
                                                    galley.size().y + 14.0,
                                                ),
                                            );
                                            pending_tip = Some((
                                                tip,
                                                t(lang, "kb_unbind").to_owned(),
                                                box_stroke,
                                            ));
                                        }
                                    }
                                    if bin
                                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                                        .clicked()
                                    {
                                        unbind_clicked = Some(action);
                                    }
                                }
                                let ink = if current || listening {
                                    palette.text
                                } else {
                                    palette.text.gamma_multiply(0.88)
                                };
                                let label_right = (rect.right()
                                    - 16.0
                                    - chips_width
                                    - if conflicts.is_empty() { 10.0 } else { 32.0 }
                                    - if binding.unbound { 0.0 } else { 34.0 })
                                .max(rect.left() + 30.0);
                                painter
                                    .with_clip_rect(Rect::from_min_max(
                                        egui::pos2(rect.left(), rect.top()),
                                        egui::pos2(label_right, rect.bottom()),
                                    ))
                                    .text(
                                        egui::pos2(rect.left() + 9.0, rect.center().y),
                                        Align2::LEFT_CENTER,
                                        t(lang, action.label()),
                                        FontId::proportional(12.5),
                                        ink,
                                    );
                            }
                        });
                    }
                });
            // The hovered bin's "Unbind" label goes on last, in front of
            // every row, on a fully opaque card background with the bin
            // box's 2px border — rows painted later in the list must not
            // cover it, and the row beneath must not show through it.
            if let Some((tip, text, tip_stroke)) = pending_tip {
                let tip_painter = ui.painter().with_clip_rect(ui.ctx().content_rect());
                let card = card_fill(palette);
                let tip_fill = Color32::from_rgba_unmultiplied(card.r(), card.g(), card.b(), 255);
                tip_painter.rect_filled(tip, 3, tip_fill);
                tip_painter.rect_stroke(
                    tip,
                    3,
                    Stroke::new(2.0_f32, tip_stroke),
                    StrokeKind::Inside,
                );
                let galley =
                    tip_painter.layout_no_wrap(text, FontId::proportional(11.5), palette.text);
                tip_painter.galley(tip.center() - galley.size() * 0.5, galley, palette.text);
            }
            if let Some(action) = unbind_clicked {
                keybinds.unbind(action);
                *changed = true;
                self.status = format!(
                    "{} \u{2014} {}",
                    t(lang, action.label()),
                    t(lang, "kb_unbound")
                );
                ui.ctx().request_repaint();
            } else if let Some(action) = chip_clicked {
                // Only the keycap button starts picking a new shortcut:
                // with a board key selected it takes that combo, otherwise
                // it listens for the next keypress. Clicking the row body
                // does nothing.
                self.assign_combo(ui.ctx(), lang, action, keybinds, changed);
            }
        });
    }

    /// The Clips shortcuts, in their own card on the Clips tab: the
    /// global recorder hotkey (edited here like any other binding, but it
    /// must be a registrable combination), a save-now trigger and the
    /// master enable switch.
    fn clips_section(
        &mut self,
        ui: &mut egui::Ui,
        lang: Lang,
        settings: &mut crate::settings::Settings,
        recorder: &mut crate::recorder_service::RecorderService,
        palette: Palette,
        changed: &mut bool,
    ) {
        let card = egui::Frame::new()
            .inner_margin(egui::Margin::symmetric(12, 10))
            .corner_radius(10)
            .fill(card_fill(palette));
        card.show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                theme::mono(t(lang, "kb_clips").to_uppercase())
                    .size(10.5)
                    .extra_letter_spacing(0.35)
                    .color(palette.muted),
            );
            ui.add_space(4.0);
            // Clip hotkey row: only its keycap button assigns the board's
            // selected key or listens for the combination directly;
            // clicking the row body does nothing.
            let binding = kb::Binding::decode(&settings.recorder.hotkey);
            let listening = self.capturing == Some(CaptureTarget::ClipsHotkey);
            let (rect, response) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), ROW_HEIGHT), Sense::click());
            let lit = ui
                .ctx()
                .animate_bool(response.id.with("hover"), response.hovered());
            let painter = ui.painter();
            if listening {
                painter.rect_filled(rect, 7, palette.accent_tint);
            } else if lit > 0.01 {
                painter.rect_filled(
                    rect,
                    7,
                    if palette.dark {
                        Color32::from_white_alpha((8.0 * lit) as u8)
                    } else {
                        Color32::from_black_alpha((7.0 * lit) as u8)
                    },
                );
            }
            painter.text(
                egui::pos2(rect.left() + 9.0, rect.center().y),
                Align2::LEFT_CENTER,
                t(lang, "recorder_hotkey"),
                FontId::proportional(12.5),
                if listening {
                    palette.text
                } else {
                    palette.text.gamma_multiply(0.88)
                },
            );
            if listening {
                let font = FontId::proportional(11.5);
                let galley = painter.layout_no_wrap(
                    t(lang, "kb_press_shortcut").to_owned(),
                    font,
                    palette.accent,
                );
                let w = galley.size().x + 16.0;
                let chip = Rect::from_min_size(
                    egui::pos2(rect.right() - 16.0 - w, rect.center().y - 13.5),
                    Vec2::new(w, 27.0),
                );
                painter.rect_filled(chip, 3, palette.accent_tint);
                painter.galley(chip.center() - galley.size() * 0.5, galley, palette.accent);
            } else if let Some(binding) = binding {
                let (keycap, _) = paint_keycap(painter, rect, binding, palette, false);
                let cap = ui.interact(keycap, response.id.with("clip_chip"), Sense::click());
                cap.widget_info(|| {
                    WidgetInfo::labeled(WidgetType::Button, cap.enabled(), binding.label())
                });
                if cap
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                {
                    if let Some(key) = self.selected {
                        let combo = self.with_key(key);
                        if kb::vk_for_binding(combo).is_some() {
                            settings.recorder.hotkey = combo.encode();
                            *changed = true;
                            self.capturing = None;
                            self.status =
                                format!("{} → {}", t(lang, "recorder_hotkey"), combo.label());
                        } else {
                            self.capturing = Some(CaptureTarget::ClipsHotkey);
                            self.status.clear();
                        }
                    } else {
                        self.capturing = Some(CaptureTarget::ClipsHotkey);
                        self.status.clear();
                    }
                    ui.ctx().request_repaint();
                }
            }
            // Save a clip right now.
            let (rect, response) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), ROW_HEIGHT), Sense::click());
            let lit = ui
                .ctx()
                .animate_bool(response.id.with("hover"), response.hovered());
            let painter = ui.painter();
            if lit > 0.01 {
                painter.rect_filled(
                    rect,
                    7,
                    if palette.dark {
                        Color32::from_white_alpha((8.0 * lit) as u8)
                    } else {
                        Color32::from_black_alpha((7.0 * lit) as u8)
                    },
                );
            }
            painter.text(
                egui::pos2(rect.left() + 9.0, rect.center().y),
                Align2::LEFT_CENTER,
                t(lang, "recorder_clip_now"),
                FontId::proportional(12.5),
                palette.text.gamma_multiply(0.88),
            );
            // Not a bindable shortcut — clicking the row saves a clip
            // right away — but like every unbound thing it says so on the
            // right instead of leaving the slot empty.
            let mut not_bound = kb::Binding::plain(kb::Key::Space);
            not_bound.unbound = true;
            paint_keycap(painter, rect, not_bound, palette, false);
            if response
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                recorder.clip_now();
            }
            // Master switch, same lifecycle as the Clips settings page.
            let mut enabled = settings.recorder.enabled;
            if widgets::switch_row(ui, &mut enabled, t(lang, "recorder_enable")).changed() {
                settings.recorder.enabled = enabled;
                *changed = true;
            }
        });
    }
}

/// One bind row in the inspector list: the action name over its
/// shortcut, washed on hover. Returns true when clicked.
fn inspector_row(ui: &mut egui::Ui, name: &str, sublabel: &str, palette: Palette) -> bool {
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 34.0), Sense::click());
    let lit = ui
        .ctx()
        .animate_bool(response.id.with("hover"), response.hovered());
    let painter = ui.painter();
    if lit > 0.01 {
        painter.rect_filled(
            rect,
            7,
            if palette.dark {
                Color32::from_white_alpha((8.0 * lit) as u8)
            } else {
                Color32::from_black_alpha((7.0 * lit) as u8)
            },
        );
    }
    painter.text(
        egui::pos2(rect.left() + 4.0, rect.top() + 10.0),
        Align2::LEFT_CENTER,
        name,
        FontId::proportional(12.5),
        palette.text,
    );
    painter.text(
        egui::pos2(rect.left() + 4.0, rect.top() + 25.0),
        Align2::LEFT_CENTER,
        sublabel,
        FontId::proportional(10.5),
        palette.muted,
    );
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

/// The shortcut as one keycap, [ Ctrl + O ], flush right inside `row`.
/// Returns the cap's rect and width. Red when `danger`. It is drawn the
/// height of the trash bin's box beside it, so the two read as one row.
/// In the normal state it has no fill of its own, so the row's background
/// shows through; only the duplicate-danger wash stays.
fn paint_keycap(
    painter: &egui::Painter,
    row: Rect,
    binding: kb::Binding,
    palette: Palette,
    danger: bool,
) -> (Rect, f32) {
    let (ink, fill) = if danger {
        (
            if palette.dark {
                Color32::from_rgb(254, 202, 202)
            } else {
                Color32::from_rgb(185, 28, 28)
            },
            Color32::from_rgba_unmultiplied(248, 113, 113, if palette.dark { 70 } else { 46 }),
        )
    } else {
        (
            palette.text,
            // Transparent: the row's own background (checkerboard shade,
            // hover wash or card) is the cap's background too.
            Color32::TRANSPARENT,
        )
    };
    // Slightly rounded keycap with 9px of padding a side: single-glyph
    // shortcuts like `→` or `]` otherwise squeeze into a sliver.
    // Same height (top to bottom) as the trash bin's box beside it:
    // both 27px, centred in the 31px row (2px of padding above/below).
    let (chip_h, pad, radius) = (KEYCAP_HEIGHT, 9.0, 3);
    let font = FontId::new(10.0, egui::FontFamily::Name("Geist Mono".into()));
    let text = binding.label();
    let galley = painter.layout_no_wrap(text, font, ink);
    let w = galley.size().x + pad * 2.0;
    let chip = Rect::from_min_size(
        egui::pos2(row.right() - 16.0 - w, row.center().y - chip_h / 2.0),
        Vec2::new(w, chip_h),
    );
    painter.rect_filled(chip, radius, fill);
    // Keycap bottom edge instead of an outline: a soft shadow line
    // along the inside of the lower edge (in the normal state the
    // fill stays transparent, so the row background shows through
    // and only the edge reads as the cap).
    painter.line_segment(
        [
            egui::pos2(chip.left() + 3.0, chip.bottom() - 1.5),
            egui::pos2(chip.right() - 3.0, chip.bottom() - 1.5),
        ],
        Stroke::new(
            2.0_f32,
            Color32::from_black_alpha(if danger { 60 } else { 45 }),
        ),
    );
    top_light(
        painter,
        chip,
        radius as f32,
        if palette.dark { 28 } else { 110 },
    );
    painter.galley(chip.center() - galley.size() * 0.5, galley, ink);
    (chip, w)
}

/// One bright pixel along the top edge of a rounded surface. It reads as
/// light falling on glass, where a stroke would read as a box.
fn top_light(painter: &egui::Painter, rect: Rect, radius: f32, alpha: u8) {
    let inset = radius * 0.7;
    let line = Rect::from_min_max(
        egui::pos2(rect.left() + inset, rect.top() + 0.5),
        egui::pos2(rect.right() - inset, rect.top() + 1.5),
    );
    painter.rect_filled(line, 0.5, Color32::from_white_alpha(alpha));
}

const WARN: Color32 = Color32::from_rgb(251, 146, 60);

/// The sheet is more opaque than the settings dialog: it is laid over a sharp
/// gallery, not a blurred one.
fn sheet_fill(palette: Palette) -> Color32 {
    if palette.dark {
        Color32::from_rgba_unmultiplied(16, 19, 26, 226)
    } else {
        Color32::from_rgba_unmultiplied(250, 251, 253, 242)
    }
}

fn card_fill(palette: Palette) -> Color32 {
    if palette.dark {
        Color32::from_rgba_unmultiplied(30, 34, 44, 196)
    } else {
        Color32::from_rgba_unmultiplied(236, 239, 246, 252)
    }
}

/// A small pill that selects which context's shortcuts are shown.
fn context_chip(ui: &mut egui::Ui, label: &str, selected: bool, palette: Palette) -> bool {
    let font = FontId::proportional(12.5);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font, palette.text);
    let width = galley.size().x + 22.0;
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 26.0), Sense::click());
    let lit = ui
        .ctx()
        .animate_bool(response.id.with("hover"), response.hovered());
    let painter = ui.painter();
    let fill = if selected {
        palette.accent_tint
    } else if palette.dark {
        Color32::from_white_alpha((8.0 + 8.0 * lit) as u8)
    } else {
        Color32::from_black_alpha((6.0 + 7.0 * lit) as u8)
    };
    // No border on the selected chip: the tint alone marks the context.
    painter.rect_filled(rect, 6, fill);
    painter.galley(
        rect.center() - galley.size() * 0.5,
        galley,
        if selected {
            palette.text
        } else {
            palette.muted
        },
    );
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

/// The selected key, drawn once at a readable size. Borderless: a hot wash
/// (red when the key is duplicated) plus the top light, no outline.
fn big_cap(ui: &mut egui::Ui, key: kb::Key, palette: Palette, danger: bool) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(52.0, 42.0), Sense::hover());
    let painter = ui.painter();
    let fill = if danger {
        Color32::from_rgba_unmultiplied(248, 113, 113, if palette.dark { 70 } else { 48 })
    } else {
        Color32::from_rgba_unmultiplied(
            palette.accent.r(),
            palette.accent.g(),
            palette.accent.b(),
            if palette.dark { 52 } else { 34 },
        )
    };
    painter.rect_filled(rect, 7, fill);
    top_light(painter, rect, 7.0, if palette.dark { 48 } else { 120 });
    let ink = if danger && !palette.dark {
        Color32::from_rgb(185, 28, 28)
    } else {
        palette.text
    };
    let font = FontId::proportional(14.0);
    let galley = painter.layout_no_wrap(key.label().to_owned(), font, ink);
    painter.galley(rect.center() - galley.size() * 0.5, galley, ink);
}

/// Borderless on/off chip in the header: a green dot and wash while the
/// free-keys view is on, a quiet ghost label while it is off.
fn show_free_chip(ui: &mut egui::Ui, label: &str, value: &mut bool, palette: Palette) -> bool {
    let font = FontId::proportional(12.0);
    let ink = if *value { palette.text } else { palette.muted };
    let galley = ui.painter().layout_no_wrap(label.to_owned(), font, ink);
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(galley.size().x + 32.0, 26.0), Sense::click());
    let lit = ui
        .ctx()
        .animate_bool(response.id.with("hover"), response.hovered());
    let painter = ui.painter();
    let fill = if *value {
        Color32::from_rgba_unmultiplied(74, 222, 128, if palette.dark { 34 } else { 28 })
    } else if palette.dark {
        Color32::from_white_alpha((8.0 + 8.0 * lit) as u8)
    } else {
        Color32::from_black_alpha((6.0 + 7.0 * lit) as u8)
    };
    painter.rect_filled(rect, 6, fill);
    painter.circle_filled(
        egui::pos2(rect.left() + 11.0, rect.center().y),
        3.2,
        if *value {
            palette.good
        } else {
            palette.muted.gamma_multiply(0.65)
        },
    );
    painter.galley(
        egui::pos2(rect.left() + 19.0, rect.center().y - galley.size().y * 0.5),
        galley,
        ink,
    );
    if response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
    {
        *value = !*value;
        true
    } else {
        false
    }
}

/// On/off chip for a modifier in the combination being edited.
fn toggle_chip(ui: &mut egui::Ui, label: &str, value: &mut bool, palette: Palette) -> bool {
    let font = FontId::new(10.0, egui::FontFamily::Name("Geist Mono".into()));
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font, palette.text);
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(galley.size().x + 16.0, 24.0), Sense::click());
    let hovered = response.hovered();
    let painter = ui.painter();
    let fill = if *value {
        palette.accent_tint
    } else if palette.dark {
        Color32::from_white_alpha(if hovered { 14 } else { 8 })
    } else {
        Color32::from_black_alpha(if hovered { 12 } else { 7 })
    };
    // Borderless: the on-chip reads from its stronger accent wash and the
    // off-chip from its faint one.
    painter.rect_filled(rect, 5, fill);
    top_light(painter, rect, 5.0, if palette.dark { 40 } else { 110 });
    painter.galley(
        rect.center() - galley.size() * 0.5,
        galley,
        if *value {
            palette.accent
        } else {
            palette.muted
        },
    );
    if response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
    {
        *value = !*value;
        true
    } else {
        false
    }
}
