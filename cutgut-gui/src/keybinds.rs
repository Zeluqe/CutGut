//! Remappable shortcuts.
//!
//! The settings grid and the handlers that act on a key press read the same
//! table, so a remap cannot drift out of sync with what the editor does.

use eframe::egui;
use std::collections::BTreeMap;

/// Where a shortcut applies. Two contexts may share a combination (Ctrl+O
/// opens a video in the editor and imports one in the gallery).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Context {
    Preview,
    Editor,
    Gallery,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Hash)]
pub enum Action {
    PlayPause,
    Fullscreen,
    OpenVideo,
    TrimIn,
    TrimOut,
    StepBack,
    StepForward,
    FrameBack,
    FrameForward,
    JumpStart,
    JumpEnd,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    Snapshot,
    GalleryBack,
    GalleryImport,
    GalleryPrev,
    GalleryNext,
    GallerySelectAll,
}

impl Action {
    /// Order matters: it is the priority list when two actions end up on the
    /// same keys, and the order the grid is drawn in.
    pub const ALL: [Self; 20] = [
        Self::PlayPause,
        Self::Fullscreen,
        Self::OpenVideo,
        Self::TrimIn,
        Self::TrimOut,
        Self::StepBack,
        Self::StepForward,
        Self::FrameBack,
        Self::FrameForward,
        Self::JumpStart,
        Self::JumpEnd,
        Self::ZoomIn,
        Self::ZoomOut,
        Self::ZoomReset,
        Self::Snapshot,
        Self::GalleryBack,
        Self::GalleryImport,
        Self::GalleryPrev,
        Self::GalleryNext,
        Self::GallerySelectAll,
    ];

    pub fn context(self) -> Context {
        match self {
            Self::PlayPause | Self::Fullscreen => Context::Preview,
            Self::OpenVideo
            | Self::TrimIn
            | Self::TrimOut
            | Self::StepBack
            | Self::StepForward
            | Self::FrameBack
            | Self::FrameForward
            | Self::JumpStart
            | Self::JumpEnd
            | Self::ZoomIn
            | Self::ZoomOut
            | Self::ZoomReset
            | Self::Snapshot => Context::Editor,
            Self::GalleryBack
            | Self::GalleryImport
            | Self::GalleryPrev
            | Self::GalleryNext
            | Self::GallerySelectAll => Context::Gallery,
        }
    }

    pub fn in_context(context: Context) -> impl Iterator<Item = Self> {
        Self::ALL
            .into_iter()
            .filter(move |action| action.context() == context)
    }

    /// Stable id used in settings.ini; never renamed once shipped.
    pub fn id(self) -> &'static str {
        match self {
            Self::PlayPause => "preview.play",
            Self::Fullscreen => "preview.fullscreen",
            Self::OpenVideo => "editor.open",
            Self::TrimIn => "editor.trim_in",
            Self::TrimOut => "editor.trim_out",
            Self::StepBack => "editor.step_back",
            Self::StepForward => "editor.step_forward",
            Self::FrameBack => "editor.frame_back",
            Self::FrameForward => "editor.frame_forward",
            Self::JumpStart => "editor.jump_start",
            Self::JumpEnd => "editor.jump_end",
            Self::ZoomIn => "editor.zoom_in",
            Self::ZoomOut => "editor.zoom_out",
            Self::ZoomReset => "editor.zoom_reset",
            Self::Snapshot => "editor.snapshot",
            Self::GalleryBack => "gallery.back",
            Self::GalleryImport => "gallery.import",
            Self::GalleryPrev => "gallery.previous",
            Self::GalleryNext => "gallery.next",
            Self::GallerySelectAll => "gallery.select_all",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|action| action.id() == id)
    }

    /// Name shown on the keyboard sheet and in its function list.
    pub fn label(self) -> &'static str {
        match self {
            Self::PlayPause => "kb_act_play",
            Self::Fullscreen => "kb_act_fullscreen",
            Self::OpenVideo => "kb_act_open",
            Self::TrimIn => "kb_act_trim_in",
            Self::TrimOut => "kb_act_trim_out",
            Self::StepBack => "kb_act_step_back",
            Self::StepForward => "kb_act_step_forward",
            Self::FrameBack => "kb_act_frame_back",
            Self::FrameForward => "kb_act_frame_forward",
            Self::JumpStart => "kb_act_jump_start",
            Self::JumpEnd => "kb_act_jump_end",
            Self::ZoomIn => "kb_act_zoom_in",
            Self::ZoomOut => "kb_act_zoom_out",
            Self::ZoomReset => "kb_act_zoom_reset",
            Self::Snapshot => "kb_act_snapshot",
            Self::GalleryBack => "kb_act_gallery_back",
            Self::GalleryImport => "kb_act_import",
            Self::GalleryPrev => "kb_act_prev",
            Self::GalleryNext => "kb_act_next",
            Self::GallerySelectAll => "kb_act_select_all",
        }
    }
    pub fn default_binding(self) -> Binding {
        match self {
            Self::PlayPause => Binding::plain(Key::Space),
            Self::Fullscreen => Binding::plain(Key::F),
            Self::OpenVideo | Self::GalleryImport => Binding::with_ctrl(Key::O),
            Self::TrimIn => Binding::plain(Key::I),
            Self::TrimOut => Binding::plain(Key::O),
            Self::StepBack => Binding::plain(Key::ArrowLeft),
            Self::StepForward => Binding::plain(Key::ArrowRight),
            Self::FrameBack => Binding::plain(Key::OpenBracket),
            Self::FrameForward => Binding::plain(Key::CloseBracket),
            Self::JumpStart => Binding::plain(Key::Home),
            Self::JumpEnd => Binding::plain(Key::End),
            Self::ZoomIn => Binding::plain(Key::Plus),
            Self::ZoomOut => Binding::plain(Key::Minus),
            Self::ZoomReset => Binding::plain(Key::Num0),
            Self::Snapshot => Binding::plain(Key::S),
            Self::GalleryBack => Binding::plain(Key::G),
            Self::GalleryPrev => Binding::plain(Key::ArrowLeft),
            Self::GalleryNext => Binding::plain(Key::ArrowRight),
            Self::GallerySelectAll => Binding::with_ctrl(Key::A),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct Binding {
    pub key: Key,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    /// Detached from every key: matches nothing until bound again. The
    /// key and modifiers stay as the last-used combination.
    pub unbound: bool,
}

impl Binding {
    pub const fn plain(key: Key) -> Self {
        Self {
            key,
            ctrl: false,
            shift: false,
            alt: false,
            unbound: false,
        }
    }

    pub const fn with_ctrl(key: Key) -> Self {
        Self {
            key,
            ctrl: true,
            shift: false,
            alt: false,
            unbound: false,
        }
    }

    /// Exact comparison: a plain `F` must not fire while Shift is held. `+` is
    /// the exception, because reaching it takes Shift on most layouts.
    pub fn matches(self, modifiers: egui::Modifiers) -> bool {
        if self.unbound {
            return false;
        }
        let shift = if self.key == Key::Plus {
            modifiers.shift
        } else {
            self.shift
        };
        (modifiers.ctrl || modifiers.command) == self.ctrl
            && modifiers.shift == shift
            && modifiers.alt == self.alt
    }

    /// The modifiers the key event itself carries.
    pub fn consume_modifiers(self, current: egui::Modifiers) -> egui::Modifiers {
        let mut modifiers = self.egui_modifiers();
        if self.key == Key::Plus {
            modifiers.shift = current.shift;
        }
        modifiers
    }

    pub fn egui_modifiers(self) -> egui::Modifiers {
        egui::Modifiers {
            alt: self.alt,
            ctrl: self.ctrl,
            shift: self.shift,
            mac_cmd: self.ctrl,
            command: self.ctrl,
        }
    }

    /// What the key cap reads: `CTRL + O`, `SPACE`, `←`. The `+` is
    /// spaced out so a modifier and its key read as separate caps.
    pub fn label(self) -> String {
        if self.unbound {
            return "Not Bound".to_owned();
        }
        let mut parts: Vec<&str> = Vec::new();
        if self.ctrl {
            parts.push("CTRL");
        }
        if self.shift {
            parts.push("SHIFT");
        }
        if self.alt {
            parts.push("ALT");
        }
        parts.push(self.key.label());
        parts.join(" + ")
    }

    pub fn encode(self) -> String {
        if self.unbound {
            return "none".to_owned();
        }
        let mut text = String::new();
        if self.ctrl {
            text.push_str("ctrl+");
        }
        if self.shift {
            text.push_str("shift+");
        }
        if self.alt {
            text.push_str("alt+");
        }
        text.push_str(self.key.id());
        text
    }

    pub fn decode(text: &str) -> Option<Self> {
        let mut binding = Self::plain(Key::Space);
        let mut saw_key = false;
        for part in text.trim().to_lowercase().split('+') {
            match part {
                "ctrl" | "cmd" | "command" => binding.ctrl = true,
                "shift" => binding.shift = true,
                "alt" => binding.alt = true,
                "none" => {
                    binding.unbound = true;
                    saw_key = true;
                }
                "" => {}
                other => {
                    binding.key = Key::from_id(other)?;
                    saw_key = true;
                }
            }
        }
        saw_key.then_some(binding)
    }
}

/// Windows virtual-key code for `RegisterHotKey`, with the recorder's
/// modifier flags (MOD_ALT=1, MOD_CONTROL=2, MOD_SHIFT=4). `None` for keys
/// the recorder cannot register (arrows, punctuation, …). Shared by the
/// recorder engine (registration) and the settings UI (capture validation).
pub fn vk_for_binding(binding: Binding) -> Option<(u32, u32)> {
    let mut modifiers = 0u32;
    if binding.ctrl {
        modifiers |= 0x0002; // MOD_CONTROL
    }
    if binding.alt {
        modifiers |= 0x0001; // MOD_ALT
    }
    if binding.shift {
        modifiers |= 0x0004; // MOD_SHIFT
    }
    let vk = match binding.key {
        Key::A => 0x41,
        Key::B => 0x42,
        Key::C => 0x43,
        Key::D => 0x44,
        Key::E => 0x45,
        Key::F => 0x46,
        Key::G => 0x47,
        Key::H => 0x48,
        Key::I => 0x49,
        Key::J => 0x4A,
        Key::K => 0x4B,
        Key::L => 0x4C,
        Key::M => 0x4D,
        Key::N => 0x4E,
        Key::O => 0x4F,
        Key::P => 0x50,
        Key::Q => 0x51,
        Key::R => 0x52,
        Key::S => 0x53,
        Key::T => 0x54,
        Key::U => 0x55,
        Key::V => 0x56,
        Key::W => 0x57,
        Key::X => 0x58,
        Key::Y => 0x59,
        Key::Z => 0x5A,
        Key::Num0 => 0x30,
        Key::Num1 => 0x31,
        Key::Num2 => 0x32,
        Key::Num3 => 0x33,
        Key::Num4 => 0x34,
        Key::Num5 => 0x35,
        Key::Num6 => 0x36,
        Key::Num7 => 0x37,
        Key::Num8 => 0x38,
        Key::Num9 => 0x39,
        Key::F1 => 0x70,
        Key::F2 => 0x71,
        Key::F3 => 0x72,
        Key::F4 => 0x73,
        Key::F5 => 0x74,
        Key::F6 => 0x75,
        Key::F7 => 0x76,
        Key::F8 => 0x77,
        Key::F9 => 0x78,
        Key::F10 => 0x79,
        Key::F11 => 0x7A,
        Key::F12 => 0x7B,
        Key::Space => 0x20,
        _ => return None,
    };
    Some((modifiers, vk))
}

// Keys that can be bound, with the ids written to settings.ini, the label
// painted on the cap and the egui key they come from.
macro_rules! keys {
    ($($variant:ident => $id:literal, $label:literal, $egui:ident;)*) => {
        #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Hash)]
        pub enum Key {
            $($variant,)*
        }

        impl Key {
            pub fn id(self) -> &'static str {
                match self {
                    $(Self::$variant => $id,)*
                }
            }

            pub fn from_id(id: &str) -> Option<Self> {
                Some(match id {
                    $($id => Self::$variant,)*
                    _ => return None,
                })
            }

            pub fn label(self) -> &'static str {
                match self {
                    $(Self::$variant => $label,)*
                }
            }

            pub fn egui(self) -> egui::Key {
                match self {
                    $(Self::$variant => egui::Key::$egui,)*
                }
            }

            /// The key the user physically pressed, if it can be bound.
            pub fn from_egui(key: egui::Key) -> Option<Self> {
                #[allow(unreachable_patterns)]
                match key {
                    $(egui::Key::$egui => Some(Self::$variant),)*
                    _ => None,
                }
            }


        }
    };
}

keys! {
    A => "a", "A", A;
    B => "b", "B", B;
    C => "c", "C", C;
    D => "d", "D", D;
    E => "e", "E", E;
    F => "f", "F", F;
    G => "g", "G", G;
    H => "h", "H", H;
    I => "i", "I", I;
    J => "j", "J", J;
    K => "k", "K", K;
    L => "l", "L", L;
    M => "m", "M", M;
    N => "n", "N", N;
    O => "o", "O", O;
    P => "p", "P", P;
    Q => "q", "Q", Q;
    R => "r", "R", R;
    S => "s", "S", S;
    T => "t", "T", T;
    U => "u", "U", U;
    V => "v", "V", V;
    W => "w", "W", W;
    X => "x", "X", X;
    Y => "y", "Y", Y;
    Z => "z", "Z", Z;
    F1 => "f1", "F1", F1;
    F2 => "f2", "F2", F2;
    F3 => "f3", "F3", F3;
    F4 => "f4", "F4", F4;
    F5 => "f5", "F5", F5;
    F6 => "f6", "F6", F6;
    F7 => "f7", "F7", F7;
    F8 => "f8", "F8", F8;
    F9 => "f9", "F9", F9;
    F10 => "f10", "F10", F10;
    F11 => "f11", "F11", F11;
    F12 => "f12", "F12", F12;
    ArrowDown => "down", "↓", ArrowDown;
    ArrowLeft => "left", "←", ArrowLeft;
    ArrowRight => "right", "→", ArrowRight;
    ArrowUp => "up", "↑", ArrowUp;
    Tab => "tab", "TAB", Tab;
    Backspace => "backspace", "BKSP", Backspace;
    Enter => "enter", "ENTER", Enter;
    Space => "space", "SPACE", Space;
    Insert => "insert", "INS", Insert;
    Delete => "delete", "DEL", Delete;
    Home => "home", "HOME", Home;
    End => "end", "END", End;
    PageUp => "page_up", "PGUP", PageUp;
    PageDown => "page_down", "PGDN", PageDown;
    Comma => "comma", ",", Comma;
    Period => "period", ".", Period;
    Slash => "slash", "/", Slash;
    Backslash => "backslash", "\\", Backslash;
    Semicolon => "semicolon", ";", Semicolon;
    Quote => "quote", "'", Quote;
    Backtick => "backtick", "`", Backtick;
    OpenBracket => "bracket_left", "[", OpenBracket;
    CloseBracket => "bracket_right", "]", CloseBracket;
    Minus => "minus", "-", Minus;
    Plus => "plus", "+", Plus;
    Num0 => "0", "0", Num0;
    Num1 => "1", "1", Num1;
    Num2 => "2", "2", Num2;
    Num3 => "3", "3", Num3;
    Num4 => "4", "4", Num4;
    Num5 => "5", "5", Num5;
    Num6 => "6", "6", Num6;
    Num7 => "7", "7", Num7;
    Num8 => "8", "8", Num8;
    Num9 => "9", "9", Num9;
}

#[derive(Clone, Debug)]
pub struct Keybinds {
    bindings: BTreeMap<Action, Binding>,
}

impl Default for Keybinds {
    fn default() -> Self {
        Self {
            bindings: Action::ALL
                .into_iter()
                .map(|action| (action, action.default_binding()))
                .collect(),
        }
    }
}

impl PartialEq for Keybinds {
    fn eq(&self, other: &Self) -> bool {
        Action::ALL
            .into_iter()
            .all(|action| self.get(action) == other.get(action))
    }
}

impl Keybinds {
    pub fn get(&self, action: Action) -> Binding {
        self.bindings
            .get(&action)
            .copied()
            .unwrap_or_else(|| action.default_binding())
    }

    pub fn set(&mut self, action: Action, binding: Binding) {
        self.bindings.insert(action, binding);
    }

    /// Detaches `action` from any key: it keeps its last key for
    /// reference but matches nothing until it is bound again.
    pub fn unbind(&mut self, action: Action) {
        let mut binding = self.get(action);
        binding.unbound = true;
        binding.ctrl = false;
        binding.shift = false;
        binding.alt = false;
        self.bindings.insert(action, binding);
    }

    pub fn reset(&mut self, action: Action) {
        self.bindings.remove(&action);
    }

    pub fn reset_all(&mut self) {
        self.bindings.clear();
    }

    pub fn is_default(&self, action: Action) -> bool {
        self.get(action) == action.default_binding()
    }

    pub fn is_all_default(&self) -> bool {
        Action::ALL
            .into_iter()
            .all(|action| self.is_default(action))
    }

    /// The action of this context that already answers to these keys.
    pub fn action_at(&self, context: Context, binding: Binding) -> Option<Action> {
        Action::in_context(context).find(|action| self.get(*action) == binding)
    }

    /// Gives the keys to `action`. When another action of the same context
    /// already answers to them the two swap, so a key never ends up doing two
    /// things at once. Returns the action it swapped with.
    pub fn assign(&mut self, action: Action, binding: Binding) -> Option<Action> {
        let previous = self.get(action);
        if previous == binding {
            return None;
        }
        let swapped = Action::in_context(action.context())
            .find(|other| *other != action && self.get(*other) == binding);
        if let Some(other) = swapped {
            self.set(other, previous);
        }
        self.set(action, binding);
        swapped
    }

    /// The other actions in the same context that answer to the same keys.
    pub fn conflicts(&self, action: Action) -> Vec<Action> {
        let binding = self.get(action);
        if binding.unbound {
            return Vec::new();
        }
        Action::in_context(action.context())
            .filter(|other| {
                *other != action && !self.get(*other).unbound && self.get(*other) == binding
            })
            .collect()
    }

    /// Pressed and taken out of the event queue, so a second action bound to
    /// the same key cannot fire in the same frame.
    pub fn consume(&self, input: &mut egui::InputState, action: Action) -> bool {
        let binding = self.get(action);
        if !binding.matches(input.modifiers) {
            return false;
        }
        let modifiers = binding.consume_modifiers(input.modifiers);
        if input.consume_key(modifiers, binding.key.egui()) {
            return true;
        }
        // `+` shares its key with `=`, and which of the two egui reports
        // depends on the layout.
        binding.key == Key::Plus && input.consume_key(modifiers, egui::Key::Equals)
    }

    /// The remappable binding plus the fixed alternatives that always work
    /// (`,` `.` `[` `]` and Shift + arrows for frame stepping). An alternative
    /// only fires when no other action already took the key.
    pub fn consume_with_extras(&self, input: &mut egui::InputState, action: Action) -> bool {
        if self.consume(input, action) {
            return true;
        }
        let plain = egui::Modifiers::NONE;
        match action {
            Action::FrameBack => {
                (input.modifiers.shift
                    && !input.modifiers.ctrl
                    && input.consume_key(egui::Modifiers::SHIFT, egui::Key::ArrowLeft))
                    || input.consume_key(plain, egui::Key::Comma)
                    || input.consume_key(plain, egui::Key::OpenBracket)
            }
            Action::FrameForward => {
                (input.modifiers.shift
                    && !input.modifiers.ctrl
                    && input.consume_key(egui::Modifiers::SHIFT, egui::Key::ArrowRight))
                    || input.consume_key(plain, egui::Key::Period)
                    || input.consume_key(plain, egui::Key::CloseBracket)
            }
            _ => false,
        }
    }

    pub fn encode(&self) -> String {
        let mut map = serde_json::Map::new();
        for action in Action::ALL {
            if !self.is_default(action) {
                map.insert(
                    action.id().to_owned(),
                    serde_json::Value::String(self.get(action).encode()),
                );
            }
        }
        serde_json::Value::Object(map).to_string()
    }

    pub fn decode(text: &str) -> Self {
        let mut keybinds = Self::default();
        let Ok(serde_json::Value::Object(map)) = serde_json::from_str::<serde_json::Value>(text)
        else {
            return keybinds;
        };
        for (id, value) in map {
            let (Some(action), Some(value)) = (Action::from_id(&id), value.as_str()) else {
                continue;
            };
            if let Some(binding) = Binding::decode(value) {
                keybinds.set(action, binding);
            }
        }
        keybinds
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_action_has_a_stable_id() {
        let ids: Vec<&str> = Action::ALL.iter().map(|action| action.id()).collect();
        let mut unique = ids.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), ids.len(), "two actions share an id");
        for action in Action::ALL {
            assert_eq!(Action::from_id(action.id()), Some(action));
        }
    }

    #[test]
    fn bindings_survive_a_round_trip() {
        let mut keybinds = Keybinds::default();
        keybinds.set(
            Action::TrimIn,
            Binding {
                key: Key::ArrowLeft,
                ctrl: true,
                shift: true,
                alt: false,
                unbound: false,
            },
        );
        let text = keybinds.encode();
        let restored = Keybinds::decode(&text);
        assert_eq!(restored, keybinds);
        assert_eq!(restored.get(Action::TrimIn).label(), "CTRL + SHIFT + ←");
    }

    #[test]
    fn recorder_hotkey_bindings_map_to_virtual_keys() {
        // The settings capture builds a Binding, encodes it for the
        // recorder config, and the engine registers the decoded form:
        // the whole round trip must land on the same VK code.
        let captured = Binding {
            key: Key::F9,
            ctrl: true,
            shift: false,
            alt: true,
            unbound: false,
        };
        assert_eq!(captured.encode(), "ctrl+alt+f9");
        let decoded = Binding::decode("ctrl+alt+f9").unwrap();
        assert_eq!(decoded, captured);
        assert_eq!(vk_for_binding(decoded), Some((0x0003, 0x78)));
        assert_eq!(
            Binding::decode("ctrl+alt+f9").unwrap().label(),
            "CTRL + ALT + F9"
        );
        // Plain function keys and letters are registrable too; arrows are not.
        assert_eq!(vk_for_binding(Binding::plain(Key::F10)), Some((0, 0x79)));
        assert_eq!(
            vk_for_binding(Binding {
                key: Key::Q,
                ctrl: true,
                shift: true,
                alt: false,
                unbound: false
            }),
            Some((0x0006, 0x51))
        );
        assert_eq!(vk_for_binding(Binding::plain(Key::ArrowLeft)), None);
    }

    #[test]
    fn defaults_are_not_written_to_the_file() {
        assert_eq!(Keybinds::default().encode(), "{}");
    }

    #[test]
    fn a_conflict_is_reported_inside_the_same_context_only() {
        let mut keybinds = Keybinds::default();
        keybinds.set(Action::TrimIn, Binding::plain(Key::O));
        assert_eq!(keybinds.conflicts(Action::TrimIn), vec![Action::TrimOut]);
        // The gallery has its own Ctrl+O and does not collide with the editor.
        assert!(keybinds.conflicts(Action::GalleryImport).is_empty());
    }

    #[test]
    fn a_plain_key_does_not_fire_with_shift_held() {
        let binding = Binding::plain(Key::F);
        assert!(binding.matches(egui::Modifiers::NONE));
        assert!(!binding.matches(egui::Modifiers::SHIFT));
        assert!(Binding::with_ctrl(Key::O).matches(egui::Modifiers::CTRL));
    }
}
