//! Native zero-dependency Gamepad input (XInput on Windows, `/dev/input/js0` on Linux).

use crate::overlay::{
    EXT_X, EXT_Y, KEY_A, KEY_B, KEY_DOWN, KEY_L, KEY_LEFT, KEY_R, KEY_RIGHT, KEY_SELECT,
    KEY_START, KEY_UP,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GamepadState {
    pub key_mask: u16,
    pub ext_mask: u16,
    pub menu_pressed: bool,
}

/// Maps analog stick (x, y) in `-32768..=32767` (with Y positive = up or down per `invert_y`)
/// onto NDS D-Pad bits using a fixed deadzone.
pub fn stick_to_dpad(lx: i16, ly: i16, invert_y: bool) -> u16 {
    const DEADZONE: i32 = 10_000;
    let x = lx as i32;
    let y = if invert_y { -(ly as i32) } else { ly as i32 };
    let mut mask = 0u16;
    if x < -DEADZONE {
        mask |= KEY_LEFT;
    } else if x > DEADZONE {
        mask |= KEY_RIGHT;
    }
    if y > DEADZONE {
        mask |= KEY_UP;
    } else if y < -DEADZONE {
        mask |= KEY_DOWN;
    }
    mask
}

#[cfg(target_os = "windows")]
mod platform {
    use super::*;
    use std::ffi::c_void;

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct XInputGamepad {
        w_buttons: u16,
        b_left_trigger: u8,
        b_right_trigger: u8,
        s_thumb_lx: i16,
        s_thumb_ly: i16,
        s_thumb_rx: i16,
        s_thumb_ry: i16,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct XInputState {
        dw_packet_number: u32,
        gamepad: XInputGamepad,
    }

    type XInputGetStateFn = unsafe extern "system" fn(u32, *mut XInputState) -> u32;

    #[link(name = "kernel32")]
    extern "system" {
        fn LoadLibraryA(lp_lib_file_name: *const u8) -> *mut c_void;
        fn GetProcAddress(h_module: *mut c_void, lp_proc_name: *const u8) -> *mut c_void;
    }

    pub struct Gamepad {
        get_state: Option<XInputGetStateFn>,
        prev_menu: bool,
    }

    impl Gamepad {
        pub fn new() -> Self {
            let mut get_state = None;
            let dlls: [&[u8]; 3] = [
                b"xinput1_4.dll\0",
                b"xinput1_3.dll\0",
                b"xinput9_1_0.dll\0",
            ];
            for dll in &dlls {
                unsafe {
                    let h = LoadLibraryA(dll.as_ptr());
                    if !h.is_null() {
                        let p = GetProcAddress(h, b"XInputGetState\0".as_ptr());
                        if !p.is_null() {
                            get_state = Some(std::mem::transmute::<*mut c_void, XInputGetStateFn>(p));
                            break;
                        }
                    }
                }
            }
            Self {
                get_state,
                prev_menu: false,
            }
        }

        pub fn poll(&mut self) -> GamepadState {
            let Some(f) = self.get_state else {
                return GamepadState::default();
            };
            let mut st = XInputState::default();
            let rc = unsafe { f(0, &mut st) };
            if rc != 0 {
                self.prev_menu = false;
                return GamepadState::default();
            }
            let b = st.gamepad.w_buttons;
            let mut km = stick_to_dpad(st.gamepad.s_thumb_lx, st.gamepad.s_thumb_ly, false);
            let mut em = 0u16;
            if (b & 0x0001) != 0 { km |= KEY_UP; }
            if (b & 0x0002) != 0 { km |= KEY_DOWN; }
            if (b & 0x0004) != 0 { km |= KEY_LEFT; }
            if (b & 0x0008) != 0 { km |= KEY_RIGHT; }
            if (b & 0x0010) != 0 { km |= KEY_START; }
            if (b & 0x0020) != 0 { km |= KEY_SELECT; }
            if (b & 0x0100) != 0 || st.gamepad.b_left_trigger > 80 { km |= KEY_L; }
            if (b & 0x0200) != 0 || st.gamepad.b_right_trigger > 80 { km |= KEY_R; }
            if (b & 0x1000) != 0 { km |= KEY_A; }
            if (b & 0x2000) != 0 { km |= KEY_B; }
            if (b & 0x4000) != 0 { em |= EXT_X; }
            if (b & 0x8000) != 0 { em |= EXT_Y; }

            // Menu chord: L3 + R3 (thumbstick clicks)
            let menu_now = (b & 0x00C0) == 0x00C0;
            let menu_pressed = menu_now && !self.prev_menu;
            self.prev_menu = menu_now;
            GamepadState {
                key_mask: km,
                ext_mask: em,
                menu_pressed,
            }
        }
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use super::*;
    use std::fs::{File, OpenOptions};
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    use std::time::{Duration, Instant};

    pub struct Gamepad {
        file: Option<File>,
        last_probe: Instant,
        buttons: [bool; 16],
        axes: [i16; 8],
        prev_menu: bool,
    }

    impl Gamepad {
        pub fn new() -> Self {
            Self {
                file: Self::try_open(),
                last_probe: Instant::now(),
                buttons: [false; 16],
                axes: [0; 8],
                prev_menu: false,
            }
        }

        fn try_open() -> Option<File> {
            // O_NONBLOCK = 0x800 on Linux
            OpenOptions::new()
                .read(true)
                .custom_flags(0x800)
                .open("/dev/input/js0")
                .ok()
        }

        pub fn poll(&mut self) -> GamepadState {
            if self.file.is_none() {
                if self.last_probe.elapsed() >= Duration::from_secs(2) {
                    self.last_probe = Instant::now();
                    self.file = Self::try_open();
                } else {
                    return GamepadState::default();
                }
            }
            if let Some(ref mut f) = self.file {
                let mut ev = [0u8; 8];
                loop {
                    match f.read(&mut ev) {
                        Ok(8) => {
                            let val = i16::from_le_bytes([ev[4], ev[5]]);
                            let kind = ev[6] & 0x7F;
                            let num = ev[7] as usize;
                            if kind == 1 && num < self.buttons.len() {
                                self.buttons[num] = val != 0;
                            } else if kind == 2 && num < self.axes.len() {
                                self.axes[num] = val;
                            }
                        }
                        Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                        _ => {
                            self.file = None;
                            self.buttons = [false; 16];
                            self.axes = [0; 8];
                            break;
                        }
                    }
                }
            }

            // Linux standard gamepad layout: axis 0/1 = Left Stick (Y down = +), axis 6/7 = D-Pad
            let mut km = stick_to_dpad(self.axes[0], self.axes[1], true);
            km |= stick_to_dpad(self.axes[6], self.axes[7], true);
            let mut em = 0u16;
            if self.buttons[0] { km |= KEY_A; }
            if self.buttons[1] { km |= KEY_B; }
            if self.buttons[2] { em |= EXT_X; }
            if self.buttons[3] { em |= EXT_Y; }
            if self.buttons[4] { km |= KEY_L; }
            if self.buttons[5] { km |= KEY_R; }
            if self.buttons[6] { km |= KEY_SELECT; }
            if self.buttons[7] { km |= KEY_START; }

            let menu_now = self.buttons[8] || (self.buttons[9] && self.buttons[10]);
            let menu_pressed = menu_now && !self.prev_menu;
            self.prev_menu = menu_now;
            GamepadState {
                key_mask: km,
                ext_mask: em,
                menu_pressed,
            }
        }
    }
}

#[cfg(not(any(target_os = "windows", target_os = "linux")))]
mod platform {
    use super::*;

    pub struct Gamepad;

    impl Gamepad {
        pub fn new() -> Self {
            Self
        }
        pub fn poll(&mut self) -> GamepadState {
            GamepadState::default()
        }
    }
}

pub use platform::Gamepad;

impl Default for Gamepad {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_stick_to_dpad_deadzone_and_directions() {
        assert_eq!(stick_to_dpad(0, 0, false), 0);
        assert_eq!(stick_to_dpad(5000, -5000, false), 0);
        assert_eq!(stick_to_dpad(-20000, 20000, false), KEY_LEFT | KEY_UP);
        assert_eq!(stick_to_dpad(20000, 20000, true), KEY_RIGHT | KEY_DOWN);
    }
}
