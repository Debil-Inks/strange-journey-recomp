//! DEMONICA-themed in-window Settings Overlay (Video, Audio, Controls) with
//! persistent `strange-journey.cfg` configuration and zero extra dependencies.

use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use winit::keyboard::KeyCode;

pub const KEY_A: u16 = 1 << 0;
pub const KEY_B: u16 = 1 << 1;
pub const KEY_SELECT: u16 = 1 << 2;
pub const KEY_START: u16 = 1 << 3;
pub const KEY_RIGHT: u16 = 1 << 4;
pub const KEY_LEFT: u16 = 1 << 5;
pub const KEY_UP: u16 = 1 << 6;
pub const KEY_DOWN: u16 = 1 << 7;
pub const KEY_R: u16 = 1 << 8;
pub const KEY_L: u16 = 1 << 9;

pub const EXT_X: u16 = 1 << 0;
pub const EXT_Y: u16 = 1 << 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpeedMode {
    Normal100,
    Fast150,
    Fast200,
    Uncapped,
}

impl SpeedMode {
    pub fn label(self) -> &'static str {
        match self {
            SpeedMode::Normal100 => "100%",
            SpeedMode::Fast150 => "150%",
            SpeedMode::Fast200 => "200%",
            SpeedMode::Uncapped => "Uncapped",
        }
    }

    pub fn frame_duration(self) -> Duration {
        match self {
            SpeedMode::Normal100 => Duration::from_nanos(16_688_154),
            SpeedMode::Fast150 => Duration::from_nanos(11_125_436),
            SpeedMode::Fast200 => Duration::from_nanos(8_344_077),
            SpeedMode::Uncapped => Duration::ZERO,
        }
    }

    /// Audio playback rate multiplier matching the speed mode (0.0 for Uncapped to mute/drop excess).
    pub fn audio_rate_multiplier(self) -> f64 {
        match self {
            SpeedMode::Normal100 => 1.0,
            SpeedMode::Fast150 => 1.5,
            SpeedMode::Fast200 => 2.0,
            SpeedMode::Uncapped => 0.0,
        }
    }

    pub fn next(self) -> Self {
        match self {
            SpeedMode::Normal100 => SpeedMode::Fast150,
            SpeedMode::Fast150 => SpeedMode::Fast200,
            SpeedMode::Fast200 => SpeedMode::Uncapped,
            SpeedMode::Uncapped => SpeedMode::Normal100,
        }
    }

    pub fn prev(self) -> Self {
        match self {
            SpeedMode::Normal100 => SpeedMode::Uncapped,
            SpeedMode::Fast150 => SpeedMode::Normal100,
            SpeedMode::Fast200 => SpeedMode::Fast150,
            SpeedMode::Uncapped => SpeedMode::Fast200,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            SpeedMode::Normal100 => "100",
            SpeedMode::Fast150 => "150",
            SpeedMode::Fast200 => "200",
            SpeedMode::Uncapped => "uncapped",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "100" | "normal" | "1.0" => Some(SpeedMode::Normal100),
            "150" | "1.5" => Some(SpeedMode::Fast150),
            "200" | "2.0" => Some(SpeedMode::Fast200),
            "uncapped" | "max" | "0" => Some(SpeedMode::Uncapped),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonId {
    Up,
    Down,
    Left,
    Right,
    A,
    B,
    X,
    Y,
    L,
    R,
    Start,
    Select,
}

impl ButtonId {
    pub const ALL: [ButtonId; 12] = [
        ButtonId::Up,
        ButtonId::Down,
        ButtonId::Left,
        ButtonId::Right,
        ButtonId::A,
        ButtonId::B,
        ButtonId::X,
        ButtonId::Y,
        ButtonId::L,
        ButtonId::R,
        ButtonId::Start,
        ButtonId::Select,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ButtonId::Up => "D-Pad Up",
            ButtonId::Down => "D-Pad Down",
            ButtonId::Left => "D-Pad Left",
            ButtonId::Right => "D-Pad Right",
            ButtonId::A => "Button A",
            ButtonId::B => "Button B",
            ButtonId::X => "Button X",
            ButtonId::Y => "Button Y",
            ButtonId::L => "Shoulder L",
            ButtonId::R => "Shoulder R",
            ButtonId::Start => "Start",
            ButtonId::Select => "Select",
        }
    }

    pub fn cfg_key(self) -> &'static str {
        match self {
            ButtonId::Up => "bind_up",
            ButtonId::Down => "bind_down",
            ButtonId::Left => "bind_left",
            ButtonId::Right => "bind_right",
            ButtonId::A => "bind_a",
            ButtonId::B => "bind_b",
            ButtonId::X => "bind_x",
            ButtonId::Y => "bind_y",
            ButtonId::L => "bind_l",
            ButtonId::R => "bind_r",
            ButtonId::Start => "bind_start",
            ButtonId::Select => "bind_select",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputBindings {
    pub up: KeyCode,
    pub down: KeyCode,
    pub left: KeyCode,
    pub right: KeyCode,
    pub a: KeyCode,
    pub b: KeyCode,
    pub x: KeyCode,
    pub y: KeyCode,
    pub l: KeyCode,
    pub r: KeyCode,
    pub start: KeyCode,
    pub select: KeyCode,
}

impl Default for InputBindings {
    fn default() -> Self {
        Self {
            up: KeyCode::ArrowUp,
            down: KeyCode::ArrowDown,
            left: KeyCode::ArrowLeft,
            right: KeyCode::ArrowRight,
            a: KeyCode::KeyZ,
            b: KeyCode::KeyX,
            x: KeyCode::KeyA,
            y: KeyCode::KeyS,
            l: KeyCode::KeyQ,
            r: KeyCode::KeyW,
            start: KeyCode::Enter,
            select: KeyCode::ShiftRight,
        }
    }
}

impl InputBindings {
    pub fn get(&self, btn: ButtonId) -> KeyCode {
        match btn {
            ButtonId::Up => self.up,
            ButtonId::Down => self.down,
            ButtonId::Left => self.left,
            ButtonId::Right => self.right,
            ButtonId::A => self.a,
            ButtonId::B => self.b,
            ButtonId::X => self.x,
            ButtonId::Y => self.y,
            ButtonId::L => self.l,
            ButtonId::R => self.r,
            ButtonId::Start => self.start,
            ButtonId::Select => self.select,
        }
    }

    pub fn set(&mut self, btn: ButtonId, code: KeyCode) {
        match btn {
            ButtonId::Up => self.up = code,
            ButtonId::Down => self.down = code,
            ButtonId::Left => self.left = code,
            ButtonId::Right => self.right = code,
            ButtonId::A => self.a = code,
            ButtonId::B => self.b = code,
            ButtonId::X => self.x = code,
            ButtonId::Y => self.y = code,
            ButtonId::L => self.l = code,
            ButtonId::R => self.r = code,
            ButtonId::Start => self.start = code,
            ButtonId::Select => self.select = code,
        }
    }

    /// Assigns `code` to `btn`; if another button already uses `code`, swaps their keys.
    pub fn rebind_swap(&mut self, btn: ButtonId, code: KeyCode) {
        let old = self.get(btn);
        if old == code {
            return;
        }
        for other in ButtonId::ALL {
            if other != btn && self.get(other) == code {
                self.set(other, old);
            }
        }
        self.set(btn, code);
    }

    pub fn mask_for_key(&self, code: KeyCode) -> (u16, u16) {
        let mut km = 0u16;
        let mut em = 0u16;
        if code == self.up {
            km |= KEY_UP;
        }
        if code == self.down {
            km |= KEY_DOWN;
        }
        if code == self.left {
            km |= KEY_LEFT;
        }
        if code == self.right {
            km |= KEY_RIGHT;
        }
        if code == self.a {
            km |= KEY_A;
        }
        if code == self.b {
            km |= KEY_B;
        }
        if code == self.x {
            em |= EXT_X;
        }
        if code == self.y {
            em |= EXT_Y;
        }
        if code == self.l {
            km |= KEY_L;
        }
        if code == self.r {
            km |= KEY_R;
        }
        if code == self.start {
            km |= KEY_START;
        }
        if code == self.select {
            km |= KEY_SELECT;
        }
        (km, em)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserSettings {
    pub scale: u32,
    pub res_3d: u8,
    pub fullscreen: bool,
    pub side_by_side: bool,
    pub keep_aspect: bool,
    pub bilinear: bool,
    pub show_fps: bool,
    pub volume: u8,
    pub muted: bool,
    pub spu_interp: bool,
    pub speed: SpeedMode,
    pub gamepad: bool,
    pub bindings: InputBindings,
}

impl Default for UserSettings {
    fn default() -> Self {
        Self {
            scale: 2,
            res_3d: 1,
            fullscreen: false,
            side_by_side: false,
            keep_aspect: true,
            bilinear: false,
            show_fps: false,
            volume: 100,
            muted: false,
            spu_interp: true,
            speed: SpeedMode::Normal100,
            gamepad: true,
            bindings: InputBindings::default(),
        }
    }
}

impl UserSettings {
    pub fn logical_dims(&self) -> (u32, u32) {
        let s = self.scale.clamp(1, 5);
        if self.side_by_side {
            (512 * s, 192 * s)
        } else {
            (256 * s, 384 * s)
        }
    }

    pub fn audio_gain(&self) -> f32 {
        if self.muted {
            0.0
        } else {
            (self.volume.min(100) as f32) / 100.0
        }
    }

    pub fn serialize(&self) -> String {
        let mut out = String::new();
        out.push_str("# Strange Journey Native Recomp Configuration\n");
        out.push_str(&format!("scale={}\n", self.scale.clamp(1, 5)));
        out.push_str(&format!("res_3d={}\n", self.res_3d.clamp(1, 4)));
        out.push_str(&format!("fullscreen={}\n", self.fullscreen));
        out.push_str(&format!("side_by_side={}\n", self.side_by_side));
        out.push_str(&format!("keep_aspect={}\n", self.keep_aspect));
        out.push_str(&format!("bilinear={}\n", self.bilinear));
        out.push_str(&format!("show_fps={}\n", self.show_fps));
        out.push_str(&format!("volume={}\n", self.volume.min(100)));
        out.push_str(&format!("muted={}\n", self.muted));
        out.push_str(&format!("spu_interp={}\n", self.spu_interp));
        out.push_str(&format!("speed={}\n", self.speed.as_str()));
        out.push_str(&format!("gamepad={}\n", self.gamepad));
        for btn in ButtonId::ALL {
            out.push_str(&format!(
                "{}={}\n",
                btn.cfg_key(),
                keycode_to_str(self.bindings.get(btn))
            ));
        }
        out
    }

    pub fn deserialize(text: &str) -> Self {
        let mut s = Self::default();
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let k = k.trim();
            let v = v.trim();
            let parse_bool = |raw: &str| match raw.to_ascii_lowercase().as_str() {
                "true" | "1" | "yes" | "on" => Some(true),
                "false" | "0" | "no" | "off" => Some(false),
                _ => None,
            };
            match k {
                "scale" => {
                    if let Ok(n) = v.parse::<u32>() {
                        s.scale = n.clamp(1, 5);
                    }
                }
                "res_3d" => {
                    if let Ok(n) = v.parse::<u8>() {
                        s.res_3d = n.clamp(1, 4);
                    }
                }
                "fullscreen" => {
                    if let Some(b) = parse_bool(v) {
                        s.fullscreen = b;
                    }
                }
                "side_by_side" => {
                    if let Some(b) = parse_bool(v) {
                        s.side_by_side = b;
                    }
                }
                "keep_aspect" => {
                    if let Some(b) = parse_bool(v) {
                        s.keep_aspect = b;
                    }
                }
                "bilinear" => {
                    if let Some(b) = parse_bool(v) {
                        s.bilinear = b;
                    }
                }
                "show_fps" => {
                    if let Some(b) = parse_bool(v) {
                        s.show_fps = b;
                    }
                }
                "volume" => {
                    if let Ok(n) = v.parse::<u8>() {
                        s.volume = n.min(100);
                    }
                }
                "muted" => {
                    if let Some(b) = parse_bool(v) {
                        s.muted = b;
                    }
                }
                "spu_interp" => {
                    if let Some(b) = parse_bool(v) {
                        s.spu_interp = b;
                    }
                }
                "speed" => {
                    if let Some(sp) = SpeedMode::parse(v) {
                        s.speed = sp;
                    }
                }
                "gamepad" => {
                    if let Some(b) = parse_bool(v) {
                        s.gamepad = b;
                    }
                }
                other => {
                    for btn in ButtonId::ALL {
                        if other == btn.cfg_key() {
                            if let Some(code) = str_to_keycode(v) {
                                s.bindings.set(btn, code);
                            }
                            break;
                        }
                    }
                }
            }
        }
        s
    }

    pub fn load(path: &Path) -> Option<Self> {
        let text = fs::read_to_string(path).ok()?;
        Some(Self::deserialize(&text))
    }

    pub fn save(&self, path: &Path) {
        let data = self.serialize();
        let mut tmp_os = path.as_os_str().to_os_string();
        tmp_os.push(".tmp");
        let tmp_path = std::path::PathBuf::from(tmp_os);
        if fs::write(&tmp_path, &data).is_ok() {
            if fs::rename(&tmp_path, path).is_err() {
                let _ = fs::write(path, &data);
                let _ = fs::remove_file(&tmp_path);
            }
        } else {
            let _ = fs::write(path, &data);
        }
    }
}

pub fn keycode_to_str(code: KeyCode) -> &'static str {
    match code {
        KeyCode::KeyA => "A",
        KeyCode::KeyB => "B",
        KeyCode::KeyC => "C",
        KeyCode::KeyD => "D",
        KeyCode::KeyE => "E",
        KeyCode::KeyF => "F",
        KeyCode::KeyG => "G",
        KeyCode::KeyH => "H",
        KeyCode::KeyI => "I",
        KeyCode::KeyJ => "J",
        KeyCode::KeyK => "K",
        KeyCode::KeyL => "L",
        KeyCode::KeyM => "M",
        KeyCode::KeyN => "N",
        KeyCode::KeyO => "O",
        KeyCode::KeyP => "P",
        KeyCode::KeyQ => "Q",
        KeyCode::KeyR => "R",
        KeyCode::KeyS => "S",
        KeyCode::KeyT => "T",
        KeyCode::KeyU => "U",
        KeyCode::KeyV => "V",
        KeyCode::KeyW => "W",
        KeyCode::KeyX => "X",
        KeyCode::KeyY => "Y",
        KeyCode::KeyZ => "Z",
        KeyCode::Digit0 => "0",
        KeyCode::Digit1 => "1",
        KeyCode::Digit2 => "2",
        KeyCode::Digit3 => "3",
        KeyCode::Digit4 => "4",
        KeyCode::Digit5 => "5",
        KeyCode::Digit6 => "6",
        KeyCode::Digit7 => "7",
        KeyCode::Digit8 => "8",
        KeyCode::Digit9 => "9",
        KeyCode::ArrowUp => "ArrowUp",
        KeyCode::ArrowDown => "ArrowDown",
        KeyCode::ArrowLeft => "ArrowLeft",
        KeyCode::ArrowRight => "ArrowRight",
        KeyCode::Enter => "Enter",
        KeyCode::Space => "Space",
        KeyCode::Backspace => "Backspace",
        KeyCode::Tab => "Tab",
        KeyCode::ShiftLeft => "ShiftLeft",
        KeyCode::ShiftRight => "ShiftRight",
        KeyCode::ControlLeft => "ControlLeft",
        KeyCode::ControlRight => "ControlRight",
        KeyCode::AltLeft => "AltLeft",
        KeyCode::AltRight => "AltRight",
        KeyCode::Comma => "Comma",
        KeyCode::Period => "Period",
        KeyCode::Slash => "Slash",
        KeyCode::Backslash => "Backslash",
        KeyCode::Semicolon => "Semicolon",
        KeyCode::Quote => "Quote",
        KeyCode::BracketLeft => "BracketLeft",
        KeyCode::BracketRight => "BracketRight",
        KeyCode::Minus => "Minus",
        KeyCode::Equal => "Equal",
        KeyCode::Backquote => "Backquote",
        KeyCode::Insert => "Insert",
        KeyCode::Delete => "Delete",
        KeyCode::Home => "Home",
        KeyCode::End => "End",
        KeyCode::PageUp => "PageUp",
        KeyCode::PageDown => "PageDown",
        KeyCode::Numpad0 => "Numpad0",
        KeyCode::Numpad1 => "Numpad1",
        KeyCode::Numpad2 => "Numpad2",
        KeyCode::Numpad3 => "Numpad3",
        KeyCode::Numpad4 => "Numpad4",
        KeyCode::Numpad5 => "Numpad5",
        KeyCode::Numpad6 => "Numpad6",
        KeyCode::Numpad7 => "Numpad7",
        KeyCode::Numpad8 => "Numpad8",
        KeyCode::Numpad9 => "Numpad9",
        KeyCode::NumpadAdd => "NumpadAdd",
        KeyCode::NumpadSubtract => "NumpadSub",
        KeyCode::NumpadMultiply => "NumpadMul",
        KeyCode::NumpadDivide => "NumpadDiv",
        KeyCode::NumpadDecimal => "NumpadDec",
        KeyCode::NumpadEnter => "NumpadEnter",
        KeyCode::F1 => "F1",
        KeyCode::F2 => "F2",
        KeyCode::F3 => "F3",
        KeyCode::F4 => "F4",
        KeyCode::F5 => "F5",
        KeyCode::F6 => "F6",
        KeyCode::F7 => "F7",
        KeyCode::F8 => "F8",
        KeyCode::F9 => "F9",
        KeyCode::F10 => "F10",
        KeyCode::F11 => "F11",
        KeyCode::F12 => "F12",
        _ => "Unknown",
    }
}

pub fn str_to_keycode(s: &str) -> Option<KeyCode> {
    Some(match s.trim() {
        "A" => KeyCode::KeyA,
        "B" => KeyCode::KeyB,
        "C" => KeyCode::KeyC,
        "D" => KeyCode::KeyD,
        "E" => KeyCode::KeyE,
        "F" => KeyCode::KeyF,
        "G" => KeyCode::KeyG,
        "H" => KeyCode::KeyH,
        "I" => KeyCode::KeyI,
        "J" => KeyCode::KeyJ,
        "K" => KeyCode::KeyK,
        "L" => KeyCode::KeyL,
        "M" => KeyCode::KeyM,
        "N" => KeyCode::KeyN,
        "O" => KeyCode::KeyO,
        "P" => KeyCode::KeyP,
        "Q" => KeyCode::KeyQ,
        "R" => KeyCode::KeyR,
        "S" => KeyCode::KeyS,
        "T" => KeyCode::KeyT,
        "U" => KeyCode::KeyU,
        "V" => KeyCode::KeyV,
        "W" => KeyCode::KeyW,
        "X" => KeyCode::KeyX,
        "Y" => KeyCode::KeyY,
        "Z" => KeyCode::KeyZ,
        "0" => KeyCode::Digit0,
        "1" => KeyCode::Digit1,
        "2" => KeyCode::Digit2,
        "3" => KeyCode::Digit3,
        "4" => KeyCode::Digit4,
        "5" => KeyCode::Digit5,
        "6" => KeyCode::Digit6,
        "7" => KeyCode::Digit7,
        "8" => KeyCode::Digit8,
        "9" => KeyCode::Digit9,
        "ArrowUp" => KeyCode::ArrowUp,
        "ArrowDown" => KeyCode::ArrowDown,
        "ArrowLeft" => KeyCode::ArrowLeft,
        "ArrowRight" => KeyCode::ArrowRight,
        "Enter" => KeyCode::Enter,
        "Space" => KeyCode::Space,
        "Backspace" => KeyCode::Backspace,
        "Tab" => KeyCode::Tab,
        "ShiftLeft" => KeyCode::ShiftLeft,
        "ShiftRight" => KeyCode::ShiftRight,
        "ControlLeft" => KeyCode::ControlLeft,
        "ControlRight" => KeyCode::ControlRight,
        "AltLeft" => KeyCode::AltLeft,
        "AltRight" => KeyCode::AltRight,
        "Comma" => KeyCode::Comma,
        "Period" => KeyCode::Period,
        "Slash" => KeyCode::Slash,
        "Backslash" => KeyCode::Backslash,
        "Semicolon" => KeyCode::Semicolon,
        "Quote" => KeyCode::Quote,
        "BracketLeft" => KeyCode::BracketLeft,
        "BracketRight" => KeyCode::BracketRight,
        "Minus" => KeyCode::Minus,
        "Equal" => KeyCode::Equal,
        "Backquote" => KeyCode::Backquote,
        "Insert" => KeyCode::Insert,
        "Delete" => KeyCode::Delete,
        "Home" => KeyCode::Home,
        "End" => KeyCode::End,
        "PageUp" => KeyCode::PageUp,
        "PageDown" => KeyCode::PageDown,
        "Numpad0" => KeyCode::Numpad0,
        "Numpad1" => KeyCode::Numpad1,
        "Numpad2" => KeyCode::Numpad2,
        "Numpad3" => KeyCode::Numpad3,
        "Numpad4" => KeyCode::Numpad4,
        "Numpad5" => KeyCode::Numpad5,
        "Numpad6" => KeyCode::Numpad6,
        "Numpad7" => KeyCode::Numpad7,
        "Numpad8" => KeyCode::Numpad8,
        "Numpad9" => KeyCode::Numpad9,
        "NumpadAdd" => KeyCode::NumpadAdd,
        "NumpadSub" => KeyCode::NumpadSubtract,
        "NumpadMul" => KeyCode::NumpadMultiply,
        "NumpadDiv" => KeyCode::NumpadDivide,
        "NumpadDec" => KeyCode::NumpadDecimal,
        "NumpadEnter" => KeyCode::NumpadEnter,
        "F1" => KeyCode::F1,
        "F2" => KeyCode::F2,
        "F3" => KeyCode::F3,
        "F4" => KeyCode::F4,
        "F5" => KeyCode::F5,
        "F6" => KeyCode::F6,
        "F7" => KeyCode::F7,
        "F8" => KeyCode::F8,
        "F9" => KeyCode::F9,
        "F10" => KeyCode::F10,
        "F11" => KeyCode::F11,
        "F12" => KeyCode::F12,
        _ => return None,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverlayTab {
    Video,
    Audio,
    Controls,
}

impl OverlayTab {
    pub const ALL: [OverlayTab; 3] = [OverlayTab::Video, OverlayTab::Audio, OverlayTab::Controls];

    pub fn label(self) -> &'static str {
        match self {
            OverlayTab::Video => "VIDEO",
            OverlayTab::Audio => "AUDIO",
            OverlayTab::Controls => "CONTROLS",
        }
    }

    pub fn index(self) -> usize {
        match self {
            OverlayTab::Video => 0,
            OverlayTab::Audio => 1,
            OverlayTab::Controls => 2,
        }
    }

    pub fn next(self) -> Self {
        match self {
            OverlayTab::Video => OverlayTab::Audio,
            OverlayTab::Audio => OverlayTab::Controls,
            OverlayTab::Controls => OverlayTab::Video,
        }
    }

    pub fn prev(self) -> Self {
        match self {
            OverlayTab::Video => OverlayTab::Controls,
            OverlayTab::Audio => OverlayTab::Video,
            OverlayTab::Controls => OverlayTab::Audio,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverlayAction {
    None,
    Close,
    ApplyVideo,
    ApplyAudio,
    FlushSave,
    QuickSave,
    QuickLoad,
    SoftReset,
    Screenshot,
    SettingsChanged,
}

#[derive(Clone, Copy, Debug, Default)]
struct Rect {
    x: usize,
    y: usize,
    w: usize,
    h: usize,
}

impl Rect {
    fn contains(&self, px: f64, py: f64) -> bool {
        px >= self.x as f64
            && px < (self.x + self.w) as f64
            && py >= self.y as f64
            && py < (self.y + self.h) as f64
    }
}

pub struct SettingsOverlay {
    pub open: bool,
    pub tab: OverlayTab,
    pub selected: usize,
    pub rebinding: Option<ButtonId>,
    pub status_msg: Option<(String, Instant)>,
    scroll_offset: usize,
    hovered_tab: Option<usize>,
    hovered_row: Option<usize>,
    panel_rect: Rect,
    tab_rects: [Rect; 3],
    row_rects: Vec<(usize, Rect)>,
}

impl Default for SettingsOverlay {
    fn default() -> Self {
        Self::new()
    }
}

impl SettingsOverlay {
    pub fn new() -> Self {
        Self {
            open: false,
            tab: OverlayTab::Video,
            selected: 0,
            rebinding: None,
            status_msg: None,
            scroll_offset: 0,
            hovered_tab: None,
            hovered_row: None,
            panel_rect: Rect::default(),
            tab_rects: [Rect::default(); 3],
            row_rects: Vec::new(),
        }
    }

    pub fn toggle(&mut self) {
        self.open = !self.open;
        self.rebinding = None;
        self.hovered_row = None;
        self.hovered_tab = None;
    }

    pub fn set_status(&mut self, msg: &str) {
        self.status_msg = Some((msg.to_string(), Instant::now()));
    }

    /// Clears expired status toast (> 3s) and returns true if a redraw is needed.
    pub fn tick_status(&mut self) -> bool {
        if let Some((_, when)) = self.status_msg {
            if when.elapsed() >= Duration::from_secs(3) {
                self.status_msg = None;
                return true;
            }
        }
        false
    }

    pub fn row_count(tab: OverlayTab) -> usize {
        match tab {
            OverlayTab::Video => 10,    // Scale, 3D Res, Mode, Layout, Aspect, Filter, FPS, Screenshot, Soft Reset, Resume
            OverlayTab::Audio => 8,     // Volume, Mute, Audio Filter, Speed, Quick Save, Quick Load, Flush Save, Resume
            OverlayTab::Controls => 15, // Gamepad + 12 buttons + Reset Defaults + Resume
        }
    }

    fn clamp_selection(&mut self) {
        let count = Self::row_count(self.tab);
        if self.selected >= count {
            self.selected = count.saturating_sub(1);
        }
        self.scroll_offset = 0;
    }

    pub fn handle_key(&mut self, code: KeyCode, settings: &mut UserSettings) -> OverlayAction {
        if let Some(btn) = self.rebinding {
            if code == KeyCode::Escape {
                self.rebinding = None;
                self.set_status("Rebind cancelled");
                return OverlayAction::None;
            }
            if matches!(
                code,
                KeyCode::Tab | KeyCode::F1 | KeyCode::F5 | KeyCode::F8 | KeyCode::F12 | KeyCode::Pause
            ) {
                self.set_status("Reserved hotkey");
                return OverlayAction::None;
            }
            if keycode_to_str(code) == "Unknown" {
                self.set_status("Unsupported key");
                return OverlayAction::None;
            }
            settings.bindings.rebind_swap(btn, code);
            self.rebinding = None;
            self.set_status(&format!("{} -> {}", btn.label(), keycode_to_str(code)));
            return OverlayAction::SettingsChanged;
        }

        match code {
            KeyCode::Escape | KeyCode::F1 => {
                self.open = false;
                OverlayAction::Close
            }
            KeyCode::Tab | KeyCode::KeyE => {
                self.tab = self.tab.next();
                self.clamp_selection();
                OverlayAction::None
            }
            KeyCode::KeyQ => {
                self.tab = self.tab.prev();
                self.clamp_selection();
                OverlayAction::None
            }
            KeyCode::ArrowUp => {
                let count = Self::row_count(self.tab);
                self.selected = if self.selected == 0 {
                    count - 1
                } else {
                    self.selected - 1
                };
                OverlayAction::None
            }
            KeyCode::ArrowDown => {
                let count = Self::row_count(self.tab);
                self.selected = (self.selected + 1) % count;
                OverlayAction::None
            }
            KeyCode::ArrowLeft => self.adjust_row(self.selected, -1, settings),
            KeyCode::ArrowRight => self.adjust_row(self.selected, 1, settings),
            KeyCode::Enter | KeyCode::Space => self.activate_row(self.selected, settings),
            _ => OverlayAction::None,
        }
    }

    pub fn handle_mouse_move(&mut self, px: f64, py: f64) -> bool {
        let mut h_tab = None;
        for (i, r) in self.tab_rects.iter().enumerate() {
            if r.contains(px, py) {
                h_tab = Some(i);
                break;
            }
        }
        let mut h_row = None;
        for &(row_idx, r) in &self.row_rects {
            if r.contains(px, py) {
                h_row = Some(row_idx);
                break;
            }
        }
        let changed = h_tab != self.hovered_tab || h_row != self.hovered_row;
        self.hovered_tab = h_tab;
        self.hovered_row = h_row;
        if let Some(row_idx) = h_row {
            self.selected = row_idx;
        }
        changed
    }

    pub fn handle_mouse_click(
        &mut self,
        px: f64,
        py: f64,
        settings: &mut UserSettings,
    ) -> OverlayAction {
        if self.rebinding.is_some() {
            self.rebinding = None;
            self.set_status("Rebind cancelled");
            return OverlayAction::None;
        }
        for (i, r) in self.tab_rects.iter().enumerate() {
            if r.contains(px, py) {
                self.tab = OverlayTab::ALL[i];
                self.clamp_selection();
                return OverlayAction::None;
            }
        }
        for &(row_idx, r) in &self.row_rects {
            if r.contains(px, py) {
                self.selected = row_idx;
                // Clicking left/right half of a value cell decrements/increments numeric/enum rows
                let rel_x = px - r.x as f64;
                let is_adjust_row = matches!(
                    (self.tab, row_idx),
                    (OverlayTab::Video, 0)
                        | (OverlayTab::Video, 1)
                        | (OverlayTab::Audio, 0)
                        | (OverlayTab::Audio, 3)
                );
                if is_adjust_row && rel_x > r.w as f64 * 0.52 {
                    let dir = if rel_x < r.w as f64 * 0.76 { -1 } else { 1 };
                    return self.adjust_row(row_idx, dir, settings);
                }
                return self.activate_row(row_idx, settings);
            }
        }
        if !self.panel_rect.contains(px, py) {
            self.open = false;
            return OverlayAction::Close;
        }
        OverlayAction::None
    }

    fn adjust_row(&mut self, row: usize, dir: i32, settings: &mut UserSettings) -> OverlayAction {
        match (self.tab, row) {
            (OverlayTab::Video, 0) => {
                let next = (settings.scale as i32 + dir).clamp(1, 5) as u32;
                if next != settings.scale {
                    settings.scale = next;
                    if settings.fullscreen {
                        self.set_status("Scale saved (applies when Windowed)");
                    } else {
                        let (w, h) = settings.logical_dims();
                        self.set_status(&format!("Resolution: {}x{}", w, h));
                    }
                    return OverlayAction::ApplyVideo;
                }
                OverlayAction::None
            }
            (OverlayTab::Video, 1) => {
                let next = (settings.res_3d as i32 + dir).clamp(1, 4) as u8;
                if next != settings.res_3d {
                    settings.res_3d = next;
                    self.set_status(&format!("3D Internal: {}x ({}x{})", next, 256 * next as u32, 192 * next as u32));
                    return OverlayAction::ApplyVideo;
                }
                OverlayAction::None
            }
            (OverlayTab::Video, 2) => {
                settings.fullscreen = !settings.fullscreen;
                OverlayAction::ApplyVideo
            }
            (OverlayTab::Video, 3) => {
                settings.side_by_side = !settings.side_by_side;
                OverlayAction::ApplyVideo
            }
            (OverlayTab::Video, 4) => {
                settings.keep_aspect = !settings.keep_aspect;
                OverlayAction::SettingsChanged
            }
            (OverlayTab::Video, 5) => {
                settings.bilinear = !settings.bilinear;
                OverlayAction::SettingsChanged
            }
            (OverlayTab::Video, 6) => {
                settings.show_fps = !settings.show_fps;
                OverlayAction::SettingsChanged
            }
            (OverlayTab::Audio, 0) => {
                let next = (settings.volume as i32 + dir * 5).clamp(0, 100) as u8;
                if next != settings.volume {
                    settings.volume = next;
                    return OverlayAction::SettingsChanged;
                }
                OverlayAction::None
            }
            (OverlayTab::Audio, 1) => {
                settings.muted = !settings.muted;
                OverlayAction::SettingsChanged
            }
            (OverlayTab::Audio, 2) => {
                settings.spu_interp = !settings.spu_interp;
                OverlayAction::ApplyAudio
            }
            (OverlayTab::Audio, 3) => {
                settings.speed = if dir >= 0 {
                    settings.speed.next()
                } else {
                    settings.speed.prev()
                };
                OverlayAction::SettingsChanged
            }
            (OverlayTab::Controls, 0) => {
                settings.gamepad = !settings.gamepad;
                OverlayAction::SettingsChanged
            }
            _ => OverlayAction::None,
        }
    }

    fn activate_row(&mut self, row: usize, settings: &mut UserSettings) -> OverlayAction {
        match (self.tab, row) {
            (OverlayTab::Video, 0) => {
                settings.scale = if settings.scale >= 5 { 1 } else { settings.scale + 1 };
                if settings.fullscreen {
                    self.set_status("Scale saved (applies when Windowed)");
                } else {
                    let (w, h) = settings.logical_dims();
                    self.set_status(&format!("Resolution: {}x{}", w, h));
                }
                OverlayAction::ApplyVideo
            }
            (OverlayTab::Video, 1) => {
                settings.res_3d = if settings.res_3d >= 4 { 1 } else { settings.res_3d + 1 };
                self.set_status(&format!(
                    "3D Internal: {}x ({}x{})",
                    settings.res_3d,
                    256 * settings.res_3d as u32,
                    192 * settings.res_3d as u32
                ));
                OverlayAction::ApplyVideo
            }
            (OverlayTab::Video, 2..=6) => self.adjust_row(row, 1, settings),
            (OverlayTab::Video, 7) => {
                self.set_status("Screenshot saved!");
                OverlayAction::Screenshot
            }
            (OverlayTab::Video, 8) => {
                self.open = false;
                OverlayAction::SoftReset
            }
            (OverlayTab::Video, 9) => {
                self.open = false;
                OverlayAction::Close
            }
            (OverlayTab::Audio, 0) => {
                settings.volume = if settings.volume >= 100 {
                    0
                } else {
                    (settings.volume + 10).min(100)
                };
                OverlayAction::SettingsChanged
            }
            (OverlayTab::Audio, 1..=3) => self.adjust_row(row, 1, settings),
            (OverlayTab::Audio, 4) => OverlayAction::QuickSave,
            (OverlayTab::Audio, 5) => OverlayAction::QuickLoad,
            (OverlayTab::Audio, 6) => {
                self.set_status("Save flushed to .sav");
                OverlayAction::FlushSave
            }
            (OverlayTab::Audio, 7) => {
                self.open = false;
                OverlayAction::Close
            }
            (OverlayTab::Controls, 0) => self.adjust_row(0, 1, settings),
            (OverlayTab::Controls, i) if i >= 1 && i <= ButtonId::ALL.len() => {
                let btn = ButtonId::ALL[i - 1];
                self.rebinding = Some(btn);
                self.set_status(&format!("Press key for {} (Esc cancels)", btn.label()));
                OverlayAction::None
            }
            (OverlayTab::Controls, 13) => {
                settings.bindings = InputBindings::default();
                self.set_status("Controls reset to defaults");
                OverlayAction::SettingsChanged
            }
            (OverlayTab::Controls, 14) => {
                self.open = false;
                OverlayAction::Close
            }
            _ => OverlayAction::None,
        }
    }

    pub fn draw_overlay(
        &mut self,
        buf: &mut [u32],
        w: usize,
        h: usize,
        settings: &UserSettings,
    ) {
        if w < 120 || h < 120 || buf.len() < w * h {
            return;
        }

        // Dim backdrop (45% original brightness with subtle navy tint)
        for px in buf[..w * h].iter_mut() {
            let r = ((*px >> 16) & 0xFF) * 2 / 7;
            let g = ((*px >> 8) & 0xFF) * 2 / 6;
            let b = ((*px & 0xFF) * 3 / 6).min(255);
            *px = (r << 16) | (g << 8) | b;
        }

        let ui_scale = (w.min(h) / 400).clamp(1, 2);
        let char_w = 8 * ui_scale;
        let char_h = 8 * ui_scale;

        let panel_w = w
            .saturating_sub(24 * ui_scale)
            .min(310 * ui_scale)
            .max(200)
            .min(w.saturating_sub(8));
        let header_h = 22 * ui_scale;
        let tab_h = 18 * ui_scale;
        let footer_h = 18 * ui_scale;
        let count = Self::row_count(self.tab);
        let row_h = if self.tab == OverlayTab::Controls {
            (13 * ui_scale)
                .min(h.saturating_sub(header_h + tab_h + footer_h + 44 * ui_scale) / count.max(1))
                .max(11)
        } else {
            (18 * ui_scale)
                .min(h.saturating_sub(header_h + tab_h + footer_h + 44 * ui_scale) / count.max(1))
                .max(14)
        };
        let body_pad = 6 * ui_scale;
        let status_h = 14 * ui_scale;
        let panel_h = (header_h + tab_h + body_pad * 2 + count * row_h + status_h + footer_h)
            .min(h.saturating_sub(8));
        let px0 = w.saturating_sub(panel_w) / 2;
        let py0 = h.saturating_sub(panel_h) / 2;
        self.panel_rect = Rect {
            x: px0,
            y: py0,
            w: panel_w,
            h: panel_h,
        };

        // Outer cyan glow border & dark navy fill
        fill_rect(buf, w, h, px0, py0, panel_w, panel_h, 0x0A1424, 240);
        stroke_rect(buf, w, h, px0, py0, panel_w, panel_h, ui_scale, 0x28A8E8);

        // Header bar
        fill_rect(buf, w, h, px0 + ui_scale, py0 + ui_scale, panel_w - 2 * ui_scale, header_h, 0x122846, 255);
        fill_rect(buf, w, h, px0 + ui_scale, py0 + header_h, panel_w - 2 * ui_scale, ui_scale, 0x28A8E8, 255);
        draw_text_centered(
            buf,
            w,
            h,
            px0,
            py0 + (header_h.saturating_sub(char_h)) / 2,
            panel_w,
            "SETTINGS",
            0x78ECFF,
            ui_scale,
        );

        // Tab bar
        let tab_y = py0 + header_h + ui_scale;
        let tab_w = (panel_w - 2 * ui_scale) / 3;
        for (i, tab) in OverlayTab::ALL.iter().enumerate() {
            let tx = px0 + ui_scale + i * tab_w;
            let tw = if i == 2 {
                panel_w - 2 * ui_scale - tab_w * 2
            } else {
                tab_w
            };
            self.tab_rects[i] = Rect {
                x: tx,
                y: tab_y,
                w: tw,
                h: tab_h,
            };
            let active = self.tab == *tab;
            let hovered = self.hovered_tab == Some(i);
            let bg = if active {
                0x1E4E7E
            } else if hovered {
                0x163458
            } else {
                0x0D1B30
            };
            let fg = if active { 0xFFFFFF } else { 0x8EB0D0 };
            fill_rect(buf, w, h, tx, tab_y, tw, tab_h, bg, 255);
            if active {
                fill_rect(buf, w, h, tx, tab_y + tab_h - 2 * ui_scale, tw, 2 * ui_scale, 0x66E0FF, 255);
            }
            if i > 0 {
                fill_rect(buf, w, h, tx, tab_y, ui_scale, tab_h, 0x1D4066, 255);
            }
            draw_text_centered(
                buf,
                w,
                h,
                tx,
                tab_y + (tab_h.saturating_sub(char_h)) / 2,
                tw,
                tab.label(),
                fg,
                ui_scale,
            );
        }
        fill_rect(
            buf,
            w,
            h,
            px0 + ui_scale,
            tab_y + tab_h,
            panel_w - 2 * ui_scale,
            ui_scale,
            0x286C9C,
            255,
        );

        // Body rows (with vertical scrolling when viewport height is tight, e.g. 512x192)
        let body_y = tab_y + tab_h + ui_scale + body_pad;
        let body_bottom = py0 + panel_h.saturating_sub(footer_h + status_h + ui_scale);
        let max_visible = (body_bottom.saturating_sub(body_y) / row_h.max(1)).max(1);
        if self.selected < self.scroll_offset {
            self.scroll_offset = self.selected;
        } else if self.selected >= self.scroll_offset + max_visible {
            self.scroll_offset = self.selected + 1 - max_visible;
        }
        let max_scroll = count.saturating_sub(max_visible);
        if self.scroll_offset > max_scroll {
            self.scroll_offset = max_scroll;
        }

        let row_x = px0 + 6 * ui_scale;
        let row_w = panel_w.saturating_sub(12 * ui_scale);
        self.row_rects.clear();

        let (lw, lh) = settings.logical_dims();
        let end_idx = (self.scroll_offset + max_visible).min(count);
        for (vis_idx, i) in (self.scroll_offset..end_idx).enumerate() {
            let ry = body_y + vis_idx * row_h;
            if ry + row_h > body_bottom {
                break;
            }
            self.row_rects.push((
                i,
                Rect {
                    x: row_x,
                    y: ry,
                    w: row_w,
                    h: row_h,
                },
            ));
            let sel = i == self.selected;
            let is_rebind = self.tab == OverlayTab::Controls
                && i >= 1
                && i <= ButtonId::ALL.len()
                && self.rebinding == Some(ButtonId::ALL[i - 1]);
            if is_rebind {
                fill_rect(buf, w, h, row_x, ry, row_w, row_h.saturating_sub(1), 0x6E3B0A, 255);
                stroke_rect(buf, w, h, row_x, ry, row_w, row_h.saturating_sub(1), 1, 0xFFB84D);
            } else if sel {
                fill_rect(buf, w, h, row_x, ry, row_w, row_h.saturating_sub(1), 0x1C4B7A, 255);
                fill_rect(buf, w, h, row_x, ry, 2 * ui_scale, row_h.saturating_sub(1), 0x66E0FF, 255);
            } else if i % 2 == 1 {
                fill_rect(buf, w, h, row_x, ry, row_w, row_h.saturating_sub(1), 0x0F1E34, 200);
            }

            let (label, value, is_action) = match (self.tab, i) {
                (OverlayTab::Video, 0) => (
                    "Resolution".to_string(),
                    format!("< {}x ({}x{}) >", settings.scale, lw, lh),
                    false,
                ),
                (OverlayTab::Video, 1) => (
                    "3D Internal".to_string(),
                    format!("< {}x >", settings.res_3d.clamp(1, 4)),
                    false,
                ),
                (OverlayTab::Video, 2) => (
                    "Display".to_string(),
                    if settings.fullscreen { "Fullscreen" } else { "Windowed" }.to_string(),
                    false,
                ),
                (OverlayTab::Video, 3) => (
                    "Layout".to_string(),
                    if settings.side_by_side { "Side-by-Side" } else { "Stacked" }.to_string(),
                    false,
                ),
                (OverlayTab::Video, 4) => (
                    "Aspect".to_string(),
                    if settings.keep_aspect { "Keep (Fit)" } else { "Stretch" }.to_string(),
                    false,
                ),
                (OverlayTab::Video, 5) => (
                    "Filter".to_string(),
                    if settings.bilinear { "Bilinear" } else { "Nearest" }.to_string(),
                    false,
                ),
                (OverlayTab::Video, 6) => (
                    "FPS Counter".to_string(),
                    if settings.show_fps { "On" } else { "Off" }.to_string(),
                    false,
                ),
                (OverlayTab::Video, 7) => ("Take Screenshot".to_string(), String::new(), true),
                (OverlayTab::Video, 8) => ("Soft Reset".to_string(), String::new(), true),
                (OverlayTab::Video, 9) => ("Resume Game".to_string(), String::new(), true),

                (OverlayTab::Audio, 0) => (
                    "Volume".to_string(),
                    format!("< {}% >", settings.volume),
                    false,
                ),
                (OverlayTab::Audio, 1) => (
                    "Mute Audio".to_string(),
                    if settings.muted { "Muted" } else { "Off" }.to_string(),
                    false,
                ),
                (OverlayTab::Audio, 2) => (
                    "Audio Filter".to_string(),
                    if settings.spu_interp { "Linear" } else { "Nearest" }.to_string(),
                    false,
                ),
                (OverlayTab::Audio, 3) => (
                    "Game Speed".to_string(),
                    format!("< {} >", settings.speed.label()),
                    false,
                ),
                (OverlayTab::Audio, 4) => ("Quick Save (F5)".to_string(), String::new(), true),
                (OverlayTab::Audio, 5) => ("Quick Load (F8)".to_string(), String::new(), true),
                (OverlayTab::Audio, 6) => ("Flush Save (.sav)".to_string(), String::new(), true),
                (OverlayTab::Audio, 7) => ("Resume Game".to_string(), String::new(), true),

                (OverlayTab::Controls, 0) => (
                    "Gamepad".to_string(),
                    if settings.gamepad { "Enabled" } else { "Disabled" }.to_string(),
                    false,
                ),
                (OverlayTab::Controls, idx) if idx >= 1 && idx <= ButtonId::ALL.len() => {
                    let btn = ButtonId::ALL[idx - 1];
                    let val = if self.rebinding == Some(btn) {
                        "[Press key...]".to_string()
                    } else {
                        keycode_to_str(settings.bindings.get(btn)).to_string()
                    };
                    (btn.label().to_string(), val, false)
                }
                (OverlayTab::Controls, 13) => ("Reset Defaults".to_string(), String::new(), true),
                (OverlayTab::Controls, 14) => ("Resume Game".to_string(), String::new(), true),
                _ => (String::new(), String::new(), false),
            };

            let ty = ry + (row_h.saturating_sub(char_h)) / 2;
            let text_col = if sel { 0xFFFFFF } else { 0xC8DCF0 };
            let val_col = if is_rebind {
                0xFFD470
            } else if sel {
                0x78ECFF
            } else {
                0x5CC4E8
            };
            if is_action {
                draw_text_centered(buf, w, h, row_x, ty, row_w, &label, val_col, ui_scale);
            } else {
                let lx = row_x + 5 * ui_scale;
                draw_text(buf, w, h, lx, ty, &label, text_col, ui_scale);
                let vw = value.len() * char_w;
                let vx = (row_x + row_w).saturating_sub(vw + 4 * ui_scale);
                draw_text(buf, w, h, vx, ty, &value, val_col, ui_scale);
            }
        }

        // Status toast line
        let status_y = py0 + panel_h.saturating_sub(footer_h + status_h);
        if let Some((ref msg, when)) = self.status_msg {
            if when.elapsed() < Duration::from_secs(3) {
                draw_text_centered(buf, w, h, px0, status_y + 2 * ui_scale, panel_w, msg, 0xFFD470, ui_scale);
            }
        }

        // Footer hint bar
        let foot_y = py0 + panel_h.saturating_sub(footer_h + ui_scale);
        fill_rect(buf, w, h, px0 + ui_scale, foot_y, panel_w - 2 * ui_scale, ui_scale, 0x1D4066, 255);
        fill_rect(buf, w, h, px0 + ui_scale, foot_y + ui_scale, panel_w - 2 * ui_scale, footer_h, 0x0C1A2E, 255);
        let hint = if self.rebinding.is_some() {
            "Press new key  |  Esc: Cancel"
        } else if w < 380 {
            "Arrows:Nav Enter:Set Esc:Exit"
        } else {
            "Arrows:Nav Enter:Set Q/E:Tab Esc:Close"
        };
        draw_text_centered(
            buf,
            w,
            h,
            px0,
            foot_y + ui_scale + (footer_h.saturating_sub(char_h)) / 2,
            panel_w,
            hint,
            0x7FA6C8,
            ui_scale,
        );
    }
}

pub fn draw_paused_badge(buf: &mut [u32], w: usize, h: usize) {
    if w < 120 || h < 48 || buf.len() < w * h {
        return;
    }
    let scale = (w.min(h) / 360).clamp(1, 2);
    let label = "PAUSED (P)";
    let pad = 6 * scale;
    let bw = label.len() * 8 * scale + pad * 2;
    let bh = 8 * scale + pad * 2;
    let x0 = w.saturating_sub(bw) / 2;
    let y0 = h.saturating_sub(bh) / 2;
    fill_rect(buf, w, h, x0, y0, bw, bh, 0x0A1424, 225);
    stroke_rect(buf, w, h, x0, y0, bw, bh, scale, 0x28A8E8);
    draw_text(buf, w, h, x0 + pad, y0 + pad, label, 0x78ECFF, scale);
}

pub fn draw_fps_badge(buf: &mut [u32], w: usize, h: usize, fps: f64) {
    if w < 80 || h < 24 || buf.len() < w * h {
        return;
    }
    let scale = (w.min(h) / 480).clamp(1, 2);
    let label = format!("{fps:.1} FPS");
    let pad = 3 * scale;
    let bw = label.len() * 8 * scale + pad * 2;
    let bh = 8 * scale + pad * 2;
    fill_rect(buf, w, h, 4, 4, bw, bh, 0x081220, 200);
    stroke_rect(buf, w, h, 4, 4, bw, bh, 1, 0x28A8E8);
    draw_text(buf, w, h, 4 + pad, 4 + pad, &label, 0x78ECFF, scale);
}

#[inline]
fn blend_px(dst: u32, src: u32, alpha: u8) -> u32 {
    if alpha == 255 {
        return src;
    }
    let a = alpha as u32;
    let ia = 255 - a;
    let r = (((src >> 16) & 0xFF) * a + ((dst >> 16) & 0xFF) * ia) / 255;
    let g = (((src >> 8) & 0xFF) * a + ((dst >> 8) & 0xFF) * ia) / 255;
    let b = ((src & 0xFF) * a + (dst & 0xFF) * ia) / 255;
    (r << 16) | (g << 8) | b
}

fn fill_rect(buf: &mut [u32], bw: usize, bh: usize, x: usize, y: usize, rw: usize, rh: usize, col: u32, alpha: u8) {
    let x1 = (x + rw).min(bw);
    let y1 = (y + rh).min(bh);
    for py in y.min(bh)..y1 {
        let row = &mut buf[py * bw..(py + 1) * bw];
        if alpha == 255 {
            for px in &mut row[x.min(bw)..x1] {
                *px = col;
            }
        } else {
            for px in &mut row[x.min(bw)..x1] {
                *px = blend_px(*px, col, alpha);
            }
        }
    }
}

fn stroke_rect(buf: &mut [u32], bw: usize, bh: usize, x: usize, y: usize, rw: usize, rh: usize, t: usize, col: u32) {
    if rw == 0 || rh == 0 {
        return;
    }
    fill_rect(buf, bw, bh, x, y, rw, t, col, 255);
    fill_rect(buf, bw, bh, x, y + rh.saturating_sub(t), rw, t, col, 255);
    fill_rect(buf, bw, bh, x, y, t, rh, col, 255);
    fill_rect(buf, bw, bh, x + rw.saturating_sub(t), y, t, rh, col, 255);
}

fn draw_text(buf: &mut [u32], bw: usize, bh: usize, x: usize, y: usize, text: &str, col: u32, scale: usize) {
    let mut cx = x;
    for ch in text.chars() {
        let code = ch as u32;
        let idx = if (0x20..=0x7E).contains(&code) {
            (code - 0x20) as usize
        } else {
            (b'?' - 0x20) as usize
        };
        let glyph = FONT_8X8[idx];
        for (gy, &bits) in glyph.iter().enumerate() {
            if bits == 0 {
                continue;
            }
            for gx in 0..8 {
                if (bits & (1 << gx)) != 0 {
                    let px = cx + gx * scale;
                    let py = y + gy * scale;
                    for sy in 0..scale {
                        let yy = py + sy;
                        if yy >= bh {
                            break;
                        }
                        for sx in 0..scale {
                            let xx = px + sx;
                            if xx >= bw {
                                break;
                            }
                            buf[yy * bw + xx] = col;
                        }
                    }
                }
            }
        }
        cx += 8 * scale;
    }
}

fn draw_text_centered(
    buf: &mut [u32],
    bw: usize,
    bh: usize,
    x: usize,
    y: usize,
    area_w: usize,
    text: &str,
    col: u32,
    scale: usize,
) {
    let tw = text.chars().count() * 8 * scale;
    let tx = if tw < area_w { x + (area_w - tw) / 2 } else { x };
    draw_text(buf, bw, bh, tx, y, text, col, scale);
}

/// Public-domain 8x8 ASCII bitmap font (`0x20..=0x7E`, LSB = leftmost pixel).
const FONT_8X8: [[u8; 8]; 95] = [
    [0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00], // ' '
    [0x18,0x3C,0x3C,0x18,0x18,0x00,0x18,0x00], // '!'
    [0x36,0x36,0x00,0x00,0x00,0x00,0x00,0x00], // '"'
    [0x36,0x36,0x7F,0x36,0x7F,0x36,0x36,0x00], // '#'
    [0x0C,0x3E,0x03,0x1E,0x30,0x1F,0x0C,0x00], // '$'
    [0x00,0x63,0x33,0x18,0x0C,0x66,0x63,0x00], // '%'
    [0x1C,0x36,0x1C,0x6E,0x3B,0x33,0x6E,0x00], // '&'
    [0x06,0x06,0x03,0x00,0x00,0x00,0x00,0x00], // '''
    [0x18,0x0C,0x06,0x06,0x06,0x0C,0x18,0x00], // '('
    [0x06,0x0C,0x18,0x18,0x18,0x0C,0x06,0x00], // ')'
    [0x00,0x66,0x3C,0xFF,0x3C,0x66,0x00,0x00], // '*'
    [0x00,0x0C,0x0C,0x3F,0x0C,0x0C,0x00,0x00], // '+'
    [0x00,0x00,0x00,0x00,0x00,0x0C,0x0C,0x06], // ','
    [0x00,0x00,0x00,0x3F,0x00,0x00,0x00,0x00], // '-'
    [0x00,0x00,0x00,0x00,0x00,0x0C,0x0C,0x00], // '.'
    [0x60,0x30,0x18,0x0C,0x06,0x03,0x01,0x00], // '/'
    [0x3E,0x63,0x73,0x7B,0x6F,0x67,0x3E,0x00], // '0'
    [0x0C,0x0E,0x0C,0x0C,0x0C,0x0C,0x3F,0x00], // '1'
    [0x1E,0x33,0x30,0x1C,0x06,0x33,0x3F,0x00], // '2'
    [0x1E,0x33,0x30,0x1C,0x30,0x33,0x1E,0x00], // '3'
    [0x38,0x3C,0x36,0x33,0x7F,0x30,0x78,0x00], // '4'
    [0x3F,0x03,0x1F,0x30,0x30,0x33,0x1E,0x00], // '5'
    [0x1C,0x06,0x03,0x1F,0x33,0x33,0x1E,0x00], // '6'
    [0x3F,0x33,0x30,0x18,0x0C,0x0C,0x0C,0x00], // '7'
    [0x1E,0x33,0x33,0x1E,0x33,0x33,0x1E,0x00], // '8'
    [0x1E,0x33,0x33,0x3E,0x30,0x18,0x0E,0x00], // '9'
    [0x00,0x0C,0x0C,0x00,0x00,0x0C,0x0C,0x00], // ':'
    [0x00,0x0C,0x0C,0x00,0x00,0x0C,0x0C,0x06], // ';'
    [0x18,0x0C,0x06,0x03,0x06,0x0C,0x18,0x00], // '<'
    [0x00,0x00,0x3F,0x00,0x00,0x3F,0x00,0x00], // '='
    [0x06,0x0C,0x18,0x30,0x18,0x0C,0x06,0x00], // '>'
    [0x1E,0x33,0x30,0x18,0x0C,0x00,0x0C,0x00], // '?'
    [0x3E,0x63,0x7B,0x7B,0x7B,0x03,0x1E,0x00], // '@'
    [0x0C,0x1E,0x33,0x33,0x3F,0x33,0x33,0x00], // 'A'
    [0x3F,0x66,0x66,0x3E,0x66,0x66,0x3F,0x00], // 'B'
    [0x3C,0x66,0x03,0x03,0x03,0x66,0x3C,0x00], // 'C'
    [0x1F,0x36,0x66,0x66,0x66,0x36,0x1F,0x00], // 'D'
    [0x7F,0x46,0x16,0x1E,0x16,0x46,0x7F,0x00], // 'E'
    [0x7F,0x46,0x16,0x1E,0x16,0x06,0x0F,0x00], // 'F'
    [0x3C,0x66,0x03,0x03,0x73,0x66,0x7C,0x00], // 'G'
    [0x33,0x33,0x33,0x3F,0x33,0x33,0x33,0x00], // 'H'
    [0x1E,0x0C,0x0C,0x0C,0x0C,0x0C,0x1E,0x00], // 'I'
    [0x78,0x30,0x30,0x30,0x33,0x33,0x1E,0x00], // 'J'
    [0x67,0x66,0x36,0x1E,0x36,0x66,0x67,0x00], // 'K'
    [0x0F,0x06,0x06,0x06,0x46,0x66,0x7F,0x00], // 'L'
    [0x63,0x77,0x7F,0x7F,0x6B,0x63,0x63,0x00], // 'M'
    [0x63,0x67,0x6F,0x7B,0x73,0x63,0x63,0x00], // 'N'
    [0x1C,0x36,0x63,0x63,0x63,0x36,0x1C,0x00], // 'O'
    [0x3F,0x66,0x66,0x3E,0x06,0x06,0x0F,0x00], // 'P'
    [0x1E,0x33,0x33,0x33,0x3B,0x1E,0x38,0x00], // 'Q'
    [0x3F,0x66,0x66,0x3E,0x36,0x66,0x67,0x00], // 'R'
    [0x1E,0x33,0x07,0x0E,0x38,0x33,0x1E,0x00], // 'S'
    [0x3F,0x2D,0x0C,0x0C,0x0C,0x0C,0x1E,0x00], // 'T'
    [0x33,0x33,0x33,0x33,0x33,0x33,0x3F,0x00], // 'U'
    [0x33,0x33,0x33,0x33,0x33,0x1E,0x0C,0x00], // 'V'
    [0x63,0x63,0x63,0x6B,0x7F,0x77,0x63,0x00], // 'W'
    [0x63,0x63,0x36,0x1C,0x1C,0x36,0x63,0x00], // 'X'
    [0x33,0x33,0x33,0x1E,0x0C,0x0C,0x1E,0x00], // 'Y'
    [0x7F,0x63,0x31,0x18,0x4C,0x66,0x7F,0x00], // 'Z'
    [0x1E,0x06,0x06,0x06,0x06,0x06,0x1E,0x00], // '['
    [0x03,0x06,0x0C,0x18,0x30,0x60,0x40,0x00], // '\'
    [0x1E,0x18,0x18,0x18,0x18,0x18,0x1E,0x00], // ']'
    [0x08,0x1C,0x36,0x63,0x00,0x00,0x00,0x00], // '^'
    [0x00,0x00,0x00,0x00,0x00,0x00,0x00,0xFF], // '_'
    [0x0C,0x0C,0x18,0x00,0x00,0x00,0x00,0x00], // '`'
    [0x00,0x00,0x1E,0x30,0x3E,0x33,0x6E,0x00], // 'a'
    [0x07,0x06,0x06,0x3E,0x66,0x66,0x3B,0x00], // 'b'
    [0x00,0x00,0x1E,0x33,0x03,0x33,0x1E,0x00], // 'c'
    [0x38,0x30,0x30,0x3E,0x33,0x33,0x6E,0x00], // 'd'
    [0x00,0x00,0x1E,0x33,0x3F,0x03,0x1E,0x00], // 'e'
    [0x1C,0x36,0x06,0x0F,0x06,0x06,0x0F,0x00], // 'f'
    [0x00,0x00,0x6E,0x33,0x33,0x3E,0x30,0x1F], // 'g'
    [0x07,0x06,0x36,0x6E,0x66,0x66,0x67,0x00], // 'h'
    [0x0C,0x00,0x0E,0x0C,0x0C,0x0C,0x1E,0x00], // 'i'
    [0x30,0x00,0x30,0x30,0x30,0x33,0x33,0x1E], // 'j'
    [0x07,0x06,0x66,0x36,0x1E,0x36,0x67,0x00], // 'k'
    [0x0E,0x0C,0x0C,0x0C,0x0C,0x0C,0x1E,0x00], // 'l'
    [0x00,0x00,0x33,0x7F,0x7F,0x6B,0x63,0x00], // 'm'
    [0x00,0x00,0x1F,0x33,0x33,0x33,0x33,0x00], // 'n'
    [0x00,0x00,0x1E,0x33,0x33,0x33,0x1E,0x00], // 'o'
    [0x00,0x00,0x3B,0x66,0x66,0x3E,0x06,0x0F], // 'p'
    [0x00,0x00,0x6E,0x33,0x33,0x3E,0x30,0x78], // 'q'
    [0x00,0x00,0x3B,0x6E,0x66,0x06,0x0F,0x00], // 'r'
    [0x00,0x00,0x3E,0x03,0x1E,0x30,0x1F,0x00], // 's'
    [0x08,0x0C,0x3E,0x0C,0x0C,0x2C,0x18,0x00], // 't'
    [0x00,0x00,0x33,0x33,0x33,0x33,0x6E,0x00], // 'u'
    [0x00,0x00,0x33,0x33,0x33,0x1E,0x0C,0x00], // 'v'
    [0x00,0x00,0x63,0x6B,0x7F,0x7F,0x36,0x00], // 'w'
    [0x00,0x00,0x63,0x36,0x1C,0x36,0x63,0x00], // 'x'
    [0x00,0x00,0x33,0x33,0x33,0x3E,0x30,0x1F], // 'y'
    [0x00,0x00,0x3F,0x19,0x0C,0x26,0x3F,0x00], // 'z'
    [0x38,0x0C,0x0C,0x07,0x0C,0x0C,0x38,0x00], // '{'
    [0x18,0x18,0x18,0x00,0x18,0x18,0x18,0x00], // '|'
    [0x07,0x0C,0x0C,0x38,0x0C,0x0C,0x07,0x00], // '}'
    [0x6E,0x3B,0x00,0x00,0x00,0x00,0x00,0x00], // '~'
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_settings_roundtrip() {
        let mut s = UserSettings::default();
        s.scale = 4;
        s.res_3d = 3;
        s.fullscreen = true;
        s.spu_interp = false;
        s.gamepad = false;
        s.side_by_side = true;
        s.keep_aspect = false;
        s.bilinear = true;
        s.show_fps = true;
        s.volume = 65;
        s.muted = true;
        s.speed = SpeedMode::Fast200;
        s.bindings.a = KeyCode::KeyJ;
        s.bindings.b = KeyCode::KeyK;
        s.bindings.start = KeyCode::Space;
        s.bindings.select = KeyCode::ControlRight;

        let text = s.serialize();
        let loaded = UserSettings::deserialize(&text);
        assert_eq!(s, loaded);
    }

    #[test]
    fn test_overlay_rebind_and_swap() {
        let mut overlay = SettingsOverlay::new();
        let mut settings = UserSettings::default();
        overlay.open = true;
        overlay.tab = OverlayTab::Controls;
        overlay.selected = 5; // Button A (row 0 = Gamepad, rows 1..=12 = buttons)
        assert_eq!(overlay.handle_key(KeyCode::Enter, &mut settings), OverlayAction::None);
        assert_eq!(overlay.rebinding, Some(ButtonId::A));

        // Bind A to X (currently Button B) -> should swap A=X, B=Z
        assert_eq!(
            overlay.handle_key(KeyCode::KeyX, &mut settings),
            OverlayAction::SettingsChanged
        );
        assert_eq!(overlay.rebinding, None);
        assert_eq!(settings.bindings.a, KeyCode::KeyX);
        assert_eq!(settings.bindings.b, KeyCode::KeyZ);

        // Adjust video scale via arrows
        overlay.tab = OverlayTab::Video;
        overlay.selected = 0;
        assert_eq!(
            overlay.handle_key(KeyCode::ArrowRight, &mut settings),
            OverlayAction::ApplyVideo
        );
        assert_eq!(settings.scale, 3);
    }

    #[test]
    fn test_overlay_render_various_resolutions() {
        let mut overlay = SettingsOverlay::new();
        let settings = UserSettings::default();
        overlay.open = true;
        for (w, h) in [(150, 200), (256, 384), (512, 192), (512, 768), (1280, 720), (1920, 1080)] {
            let mut buf = vec![0x0010_2030u32; w * h];
            for tab in OverlayTab::ALL {
                overlay.tab = tab;
                overlay.selected = 0;
                overlay.draw_overlay(&mut buf, w, h, &settings);
            }
            draw_fps_badge(&mut buf, w, h, 59.9);
        }
    }
}
