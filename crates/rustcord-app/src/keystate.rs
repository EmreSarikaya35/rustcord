//! Which keys and mouse buttons are held down right now, whichever program
//! has the keyboard. Asking does not take the keys from anyone, which is
//! what lets a single ordinary key be a shortcut.
//!
//! Codes are the system's own numbers for physical keys: they mean nothing
//! on another system.

/// The modifiers held, left or right alike.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub control: bool,
    pub alt: bool,
    pub shift: bool,
    pub platform: bool,
}

/// What is held at one moment.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Held {
    pub mods: Mods,
    /// Keys other than modifiers.
    pub keys: Vec<u16>,
    /// Mouse buttons other than the left and right one.
    pub buttons: Vec<u8>,
}

#[cfg(target_os = "macos")]
mod system {
    use super::{Held, Mods};

    /// The state of the hardware, not of events programs made up.
    const HID_STATE: i32 = 1;
    const SHIFT: [u16; 2] = [56, 60];
    const CONTROL: [u16; 2] = [59, 62];
    const OPTION: [u16; 2] = [58, 61];
    const COMMAND: [u16; 2] = [55, 54];
    const CAPS_LOCK: u16 = 57;
    const FUNCTION: u16 = 63;
    const KEY_CODES: u16 = 128;
    /// The middle button and the two side buttons.
    const BUTTONS: [u8; 3] = [2, 3, 4];

    #[link(name = "ApplicationServices", kind = "framework")]
    unsafe extern "C" {
        fn CGEventSourceKeyState(state: i32, key: u16) -> bool;
        fn CGEventSourceButtonState(state: i32, button: u32) -> bool;
        fn CGPreflightListenEventAccess() -> bool;
        fn CGRequestListenEventAccess() -> bool;
    }

    fn key(code: u16) -> bool {
        // SAFETY: a plain query of the window server with no pointers.
        unsafe { CGEventSourceKeyState(HID_STATE, code) }
    }

    fn any(codes: [u16; 2]) -> bool {
        codes.into_iter().any(key)
    }

    fn is_modifier(code: u16) -> bool {
        [SHIFT, CONTROL, OPTION, COMMAND].concat().contains(&code)
            || code == CAPS_LOCK
            || code == FUNCTION
    }

    pub struct Device;

    impl Device {
        pub fn open() -> Option<Self> {
            Some(Self)
        }

        /// Whether the user let this program see keys meant for others.
        pub fn allowed() -> bool {
            // SAFETY: no arguments, no state.
            unsafe { CGPreflightListenEventAccess() }
        }

        /// Has the system ask the user, the first time only.
        pub fn ask() {
            // SAFETY: no arguments, no state.
            unsafe {
                CGRequestListenEventAccess();
            }
        }

        pub fn held(&mut self, keys: Option<&[u16]>, buttons: Option<&[u8]>) -> Held {
            let down = |code: &u16| !is_modifier(*code) && key(*code);
            let pressed = |button: &u8| {
                // SAFETY: as for the keys.
                unsafe { CGEventSourceButtonState(HID_STATE, u32::from(*button)) }
            };
            Held {
                mods: Mods {
                    control: any(CONTROL),
                    alt: any(OPTION),
                    shift: any(SHIFT),
                    platform: any(COMMAND),
                },
                keys: match keys {
                    Some(keys) => keys.iter().copied().filter(|code| down(code)).collect(),
                    None => (0..KEY_CODES).filter(|code| down(code)).collect(),
                },
                buttons: buttons
                    .unwrap_or(&BUTTONS)
                    .iter()
                    .copied()
                    .filter(|button| pressed(button))
                    .collect(),
            }
        }
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod system {
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{ConnectionExt, KeyButMask, Window};
    use x11rb::rust_connection::RustConnection;

    use super::{Held, Mods};

    /// Only the middle button can be asked about; the side buttons are not
    /// part of what the server reports.
    const MIDDLE: u8 = 2;

    pub struct Device {
        connection: RustConnection,
        root: Window,
        modifiers: Vec<u8>,
    }

    impl Device {
        /// `None` without an X server, as under Wayland alone.
        pub fn open() -> Option<Self> {
            let (connection, screen) = x11rb::connect(None).ok()?;
            let root = connection.setup().roots.get(screen)?.root;
            let modifiers = connection
                .get_modifier_mapping()
                .ok()?
                .reply()
                .ok()?
                .keycodes;
            Some(Self {
                connection,
                root,
                modifiers,
            })
        }

        pub fn allowed() -> bool {
            true
        }

        pub fn ask() {}

        pub fn held(&mut self, keys: Option<&[u16]>, buttons: Option<&[u8]>) -> Held {
            self.read(keys, buttons).unwrap_or_default()
        }

        fn read(&mut self, keys: Option<&[u16]>, buttons: Option<&[u8]>) -> Option<Held> {
            let keymap = self.connection.query_keymap().ok()?;
            let pointer = self.connection.query_pointer(self.root).ok()?;
            let keymap = keymap.reply().ok()?.keys;
            let mask = pointer.reply().ok()?.mask;
            let down = |code: u16| {
                keymap
                    .get(usize::from(code / 8))
                    .is_some_and(|byte| byte & (1 << (code % 8)) != 0)
                    && !u8::try_from(code).is_ok_and(|code| self.modifiers.contains(&code))
            };
            let middle = mask.contains(KeyButMask::BUTTON2)
                && buttons.is_none_or(|buttons| buttons.contains(&MIDDLE));
            Some(Held {
                mods: Mods {
                    control: mask.contains(KeyButMask::CONTROL),
                    alt: mask.contains(KeyButMask::MOD1),
                    shift: mask.contains(KeyButMask::SHIFT),
                    platform: mask.contains(KeyButMask::MOD4),
                },
                keys: match keys {
                    Some(keys) => keys.iter().copied().filter(|code| down(*code)).collect(),
                    None => (8..256).filter(|code| down(*code)).collect(),
                },
                buttons: if middle { vec![MIDDLE] } else { Vec::new() },
            })
        }
    }
}

#[cfg(not(unix))]
mod system {
    use super::Held;

    pub struct Device;

    impl Device {
        pub fn open() -> Option<Self> {
            None
        }

        pub fn allowed() -> bool {
            false
        }

        pub fn ask() {}

        pub fn held(&mut self, _keys: Option<&[u16]>, _buttons: Option<&[u8]>) -> Held {
            Held::default()
        }
    }
}

pub use system::Device;
