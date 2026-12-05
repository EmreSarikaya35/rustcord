//! Shortcuts the user assigns: what they can do, the keys they are made of,
//! and registering them with the system so they work while another window is
//! in front.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::str::FromStr;

use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc::UnboundedSender;

/// Something a shortcut can do.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeyAction {
    ToggleMute,
    ToggleDeafen,
    PushToTalk,
    PushToMute,
    ToggleCamera,
    ToggleScreenShare,
    Disconnect,
    AnswerCall,
    DeclineCall,
}

impl KeyAction {
    pub const ALL: [Self; 9] = [
        Self::ToggleMute,
        Self::ToggleDeafen,
        Self::PushToTalk,
        Self::PushToMute,
        Self::ToggleCamera,
        Self::ToggleScreenShare,
        Self::Disconnect,
        Self::AnswerCall,
        Self::DeclineCall,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::ToggleMute => "Toggle Mute",
            Self::ToggleDeafen => "Toggle Deafen",
            Self::PushToTalk => "Push to Talk",
            Self::PushToMute => "Push to Mute",
            Self::ToggleCamera => "Toggle Camera",
            Self::ToggleScreenShare => "Toggle Screen Share",
            Self::Disconnect => "Disconnect from Voice",
            Self::AnswerCall => "Answer Incoming Call",
            Self::DeclineCall => "Ignore Incoming Call",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            Self::ToggleMute => "Turn your microphone on or off",
            Self::ToggleDeafen => "Turn all call sound on or off",
            Self::PushToTalk => "Your microphone only sends while this is held",
            Self::PushToMute => "Your microphone is silent while this is held",
            Self::ToggleCamera => "Turn your camera on or off in a call",
            Self::ToggleScreenShare => "Start or stop sharing your screen",
            Self::Disconnect => "Leave the call or voice channel",
            Self::AnswerCall => "Join the call that is ringing",
            Self::DeclineCall => "Stop the ringing without joining",
        }
    }

    /// Whether the shortcut acts for as long as it is held, so that letting
    /// go matters.
    pub fn held(self) -> bool {
        matches!(self, Self::PushToTalk | Self::PushToMute)
    }
}

/// A key with the modifiers held with it. Keys are named as the window
/// system names them: `a`, `f8`, `space`, `` ` ``.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Chord {
    pub control: bool,
    pub alt: bool,
    pub shift: bool,
    /// Command on a Mac, the Windows or Super key elsewhere.
    pub platform: bool,
    pub key: String,
}

/// Why a chord cannot be a shortcut.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The key has no name the system knows.
    UnknownKey,
    /// A key people type with, on its own: taking it would break typing in
    /// every other program.
    NeedsModifier,
}

impl Refusal {
    pub fn message(self) -> &'static str {
        match self {
            Self::UnknownKey => "That key can't be used in a shortcut.",
            Self::NeedsModifier => {
                "Add Ctrl, Alt or Cmd to that key, or use a function key such as F8."
            }
        }
    }
}

impl Chord {
    pub fn new(key: &str) -> Self {
        Self {
            control: false,
            alt: false,
            shift: false,
            platform: false,
            key: key.to_lowercase(),
        }
    }

    /// The modifier that shortcuts use on this system: Command on a Mac,
    /// Control elsewhere.
    pub fn primary(mut self) -> Self {
        if cfg!(target_os = "macos") {
            self.platform = true;
        } else {
            self.control = true;
        }
        self
    }

    pub fn shift(mut self) -> Self {
        self.shift = true;
        self
    }

    /// Whether the chord may be used, given that it is taken from every
    /// other program while rustcord runs.
    pub fn check(&self) -> Result<(), Refusal> {
        let code = code(&self.key).ok_or(Refusal::UnknownKey)?;
        let strong = self.control || self.alt || self.platform;
        if !strong && !stands_alone(code) {
            return Err(Refusal::NeedsModifier);
        }
        Ok(())
    }

    fn hotkey(&self) -> Option<HotKey> {
        let mut modifiers = Modifiers::empty();
        modifiers.set(Modifiers::CONTROL, self.control);
        modifiers.set(Modifiers::ALT, self.alt);
        modifiers.set(Modifiers::SHIFT, self.shift);
        modifiers.set(Modifiers::META, self.platform);
        Some(HotKey::new(Some(modifiers), code(&self.key)?))
    }

    /// How the chord is shown to the user.
    pub fn label(&self) -> String {
        let mac = cfg!(target_os = "macos");
        let mut parts: Vec<String> = Vec::new();
        if self.control {
            parts.push("Ctrl".into());
        }
        if self.alt {
            parts.push(if mac { "Option" } else { "Alt" }.into());
        }
        if self.shift {
            parts.push("Shift".into());
        }
        if self.platform {
            parts.push(if mac { "Cmd" } else { "Super" }.into());
        }
        let key = match self.key.as_str() {
            "space" => "Space".to_owned(),
            "pageup" => "Page Up".to_owned(),
            "pagedown" => "Page Down".to_owned(),
            key if key.chars().count() == 1 => key.to_uppercase(),
            key => {
                let mut name = key.to_owned();
                name[..1].make_ascii_uppercase();
                name
            }
        };
        parts.push(key);
        parts.join(" + ")
    }
}

/// Written as `ctrl-shift-d` in the settings file.
impl fmt::Display for Chord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (held, name) in [
            (self.control, "ctrl"),
            (self.alt, "alt"),
            (self.shift, "shift"),
            (self.platform, "cmd"),
        ] {
            if held {
                write!(f, "{name}-")?;
            }
        }
        f.write_str(&self.key)
    }
}

impl FromStr for Chord {
    type Err = ();

    fn from_str(text: &str) -> Result<Self, ()> {
        let mut chord = Self::new("");
        let mut rest = text;
        loop {
            let (flag, after) = if let Some(after) = rest.strip_prefix("ctrl-") {
                (&mut chord.control, after)
            } else if let Some(after) = rest.strip_prefix("alt-") {
                (&mut chord.alt, after)
            } else if let Some(after) = rest.strip_prefix("shift-") {
                (&mut chord.shift, after)
            } else if let Some(after) = rest.strip_prefix("cmd-") {
                (&mut chord.platform, after)
            } else {
                break;
            };
            // A lone `-` after the modifiers is the minus key.
            if after.is_empty() {
                break;
            }
            *flag = true;
            rest = after;
        }
        if rest.is_empty() || (rest.len() > 1 && rest.ends_with('-')) {
            return Err(());
        }
        chord.key = rest.to_lowercase();
        Ok(chord)
    }
}

impl Serialize for Chord {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Chord {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.parse()
            .map_err(|()| serde::de::Error::custom("not a shortcut"))
    }
}

/// The key the system knows by this name.
fn code(key: &str) -> Option<Code> {
    use Code::*;
    Some(match key {
        "a" => KeyA,
        "b" => KeyB,
        "c" => KeyC,
        "d" => KeyD,
        "e" => KeyE,
        "f" => KeyF,
        "g" => KeyG,
        "h" => KeyH,
        "i" => KeyI,
        "j" => KeyJ,
        "k" => KeyK,
        "l" => KeyL,
        "m" => KeyM,
        "n" => KeyN,
        "o" => KeyO,
        "p" => KeyP,
        "q" => KeyQ,
        "r" => KeyR,
        "s" => KeyS,
        "t" => KeyT,
        "u" => KeyU,
        "v" => KeyV,
        "w" => KeyW,
        "x" => KeyX,
        "y" => KeyY,
        "z" => KeyZ,
        "0" => Digit0,
        "1" => Digit1,
        "2" => Digit2,
        "3" => Digit3,
        "4" => Digit4,
        "5" => Digit5,
        "6" => Digit6,
        "7" => Digit7,
        "8" => Digit8,
        "9" => Digit9,
        "f1" => F1,
        "f2" => F2,
        "f3" => F3,
        "f4" => F4,
        "f5" => F5,
        "f6" => F6,
        "f7" => F7,
        "f8" => F8,
        "f9" => F9,
        "f10" => F10,
        "f11" => F11,
        "f12" => F12,
        "f13" => F13,
        "f14" => F14,
        "f15" => F15,
        "f16" => F16,
        "f17" => F17,
        "f18" => F18,
        "f19" => F19,
        "f20" => F20,
        "`" => Backquote,
        "-" => Minus,
        "=" => Equal,
        "[" => BracketLeft,
        "]" => BracketRight,
        "\\" => Backslash,
        ";" => Semicolon,
        "'" => Quote,
        "," => Comma,
        "." => Period,
        "/" => Slash,
        "space" => Space,
        "tab" => Tab,
        "enter" => Enter,
        "backspace" => Backspace,
        "delete" => Delete,
        "insert" => Insert,
        "home" => Home,
        "end" => End,
        "pageup" => PageUp,
        "pagedown" => PageDown,
        "up" => ArrowUp,
        "down" => ArrowDown,
        "left" => ArrowLeft,
        "right" => ArrowRight,
        _ => return None,
    })
}

/// Keys nobody types with, which may be a shortcut without a modifier.
fn stands_alone(code: Code) -> bool {
    use Code::*;
    matches!(
        code,
        F1 | F2
            | F3
            | F4
            | F5
            | F6
            | F7
            | F8
            | F9
            | F10
            | F11
            | F12
            | F13
            | F14
            | F15
            | F16
            | F17
            | F18
            | F19
            | F20
            | Insert
    )
}

/// The user's shortcuts. An action without an entry has none.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Keybinds(BTreeMap<KeyAction, Chord>);

impl Default for Keybinds {
    fn default() -> Self {
        Self(BTreeMap::from([
            (KeyAction::ToggleMute, Chord::new("m").primary().shift()),
            (KeyAction::ToggleDeafen, Chord::new("d").primary().shift()),
        ]))
    }
}

impl Keybinds {
    pub fn get(&self, action: KeyAction) -> Option<&Chord> {
        self.0.get(&action)
    }

    /// Gives the action this chord, taking it from whatever had it.
    pub fn set(&mut self, action: KeyAction, chord: Chord) {
        self.0.retain(|_, other| *other != chord);
        self.0.insert(action, chord);
    }

    pub fn clear(&mut self, action: KeyAction) {
        self.0.remove(&action);
    }

    pub fn iter(&self) -> impl Iterator<Item = (KeyAction, &Chord)> {
        self.0.iter().map(|(action, chord)| (*action, chord))
    }

    /// What pressing these keys does.
    pub fn action_for(&self, chord: &Chord) -> Option<KeyAction> {
        self.iter()
            .find(|(_, other)| *other == chord)
            .map(|(action, _)| action)
    }

    /// Whether the action still has the keys it came with.
    pub fn is_default(&self, action: KeyAction) -> bool {
        let default = Self::default();
        self.get(action).is_some() && self.get(action) == default.get(action)
    }

    /// The shortcuts the user chose themselves. Only these are taken from
    /// other programs: the ones rustcord comes with are common key
    /// combinations that other programs use too.
    pub fn chosen(&self) -> Self {
        let mut chosen = self.clone();
        chosen.0.retain(|action, _| !self.is_default(*action));
        chosen
    }

    /// Whether push to talk is how the microphone is opened.
    pub fn push_to_talk(&self) -> bool {
        self.0.contains_key(&KeyAction::PushToTalk)
    }
}

/// A shortcut went down or came up, wherever the keyboard was pointed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HotkeyEvent {
    id: u32,
    pub pressed: bool,
}

/// The shortcuts the system watches for on rustcord's behalf.
pub struct Hotkeys {
    /// `None` where the system has no such thing (Wayland, for one).
    manager: Option<GlobalHotKeyManager>,
    registered: HashMap<u32, (HotKey, KeyAction, Chord)>,
}

impl Hotkeys {
    /// Must be called on the main thread. Events go to `events` from then
    /// on.
    pub fn new(events: UnboundedSender<HotkeyEvent>) -> Self {
        let manager = match GlobalHotKeyManager::new() {
            Ok(manager) => Some(manager),
            Err(error) => {
                crate::log::line(&format!("no global shortcuts: {error}"));
                None
            }
        };
        GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
            let _ = events.send(HotkeyEvent {
                id: event.id(),
                pressed: event.state() == HotKeyState::Pressed,
            });
        }));
        Self {
            manager,
            registered: HashMap::new(),
        }
    }

    /// Whether shortcuts can work while another window is in front.
    pub fn available(&self) -> bool {
        self.manager.is_some()
    }

    /// Replaces what is watched for. Returns the actions whose keys the
    /// system would not give, usually because another program has them.
    pub fn set(&mut self, binds: &Keybinds) -> Vec<KeyAction> {
        let Some(manager) = &self.manager else {
            return Vec::new();
        };
        for (_, (hotkey, _, _)) in self.registered.drain() {
            let _ = manager.unregister(hotkey);
        }
        let mut refused = Vec::new();
        for (action, chord) in binds.iter() {
            let Some(hotkey) = chord.hotkey() else {
                continue;
            };
            match manager.register(hotkey) {
                Ok(()) => {
                    self.registered
                        .insert(hotkey.id(), (hotkey, action, chord.clone()));
                }
                Err(error) => {
                    crate::log::line(&format!("shortcut for {action:?} not registered: {error}"));
                    refused.push(action);
                }
            }
        }
        refused
    }

    /// Stops watching altogether.
    pub fn clear(&mut self) {
        self.set(&Keybinds(BTreeMap::new()));
    }

    /// What the event is about: the action and the keys that stand for it.
    pub fn bind(&self, event: HotkeyEvent) -> Option<(KeyAction, &Chord)> {
        self.registered
            .get(&event.id)
            .map(|(_, action, chord)| (*action, chord))
    }

    /// Whether the system reports this chord, so the window need not.
    pub fn watches(&self, chord: &Chord) -> bool {
        self.registered.values().any(|(_, _, other)| other == chord)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chords_survive_the_settings_file() {
        for text in ["ctrl-shift-d", "f8", "alt-cmd--", "alt-`", "ctrl-space"] {
            let chord: Chord = text.parse().unwrap();
            assert_eq!(chord.to_string(), text);
        }
        let chord: Chord = "ctrl-shift-d".parse().unwrap();
        assert!(chord.control && chord.shift && !chord.alt && !chord.platform);
        assert_eq!(chord.key, "d");
        assert!("".parse::<Chord>().is_err());
        assert!("ctrl-".parse::<Chord>().is_err());
    }

    #[test]
    fn keys_people_type_with_need_a_modifier() {
        assert_eq!(Chord::new("d").check(), Err(Refusal::NeedsModifier));
        assert_eq!(Chord::new("d").shift().check(), Err(Refusal::NeedsModifier));
        assert_eq!(Chord::new("space").check(), Err(Refusal::NeedsModifier));
        assert_eq!(Chord::new("d").primary().check(), Ok(()));
        assert_eq!(Chord::new("f8").check(), Ok(()));
        assert_eq!(Chord::new("unheard-of").check(), Err(Refusal::UnknownKey));
    }

    #[test]
    fn a_chord_belongs_to_one_action() {
        let mut binds = Keybinds::default();
        let chord = Chord::new("f8");
        binds.set(KeyAction::PushToTalk, chord.clone());
        assert!(binds.push_to_talk());
        binds.set(KeyAction::ToggleCamera, chord.clone());
        assert_eq!(binds.action_for(&chord), Some(KeyAction::ToggleCamera));
        assert!(!binds.push_to_talk());
        binds.clear(KeyAction::ToggleCamera);
        assert_eq!(binds.action_for(&chord), None);
    }

    #[test]
    fn only_chosen_shortcuts_are_taken_from_other_programs() {
        let mut binds = Keybinds::default();
        assert_eq!(binds.chosen().iter().count(), 0);
        binds.set(KeyAction::PushToTalk, Chord::new("f8"));
        binds.set(KeyAction::ToggleMute, Chord::new("f9"));
        let chosen: Vec<KeyAction> = binds.chosen().iter().map(|(action, _)| action).collect();
        assert_eq!(chosen, [KeyAction::ToggleMute, KeyAction::PushToTalk]);
        assert!(binds.is_default(KeyAction::ToggleDeafen));
        assert!(!binds.is_default(KeyAction::Disconnect));
    }

    #[test]
    fn shortcuts_are_kept_in_the_settings_by_name() {
        let mut binds = Keybinds::default();
        binds.clear(KeyAction::ToggleDeafen);
        binds.set(KeyAction::PushToTalk, Chord::new("f8"));
        binds.set(KeyAction::ToggleMute, "ctrl-shift-m".parse().unwrap());
        let json = serde_json::to_string(&binds).unwrap();
        assert_eq!(
            json,
            r#"{"toggle_mute":"ctrl-shift-m","push_to_talk":"f8"}"#
        );
        assert_eq!(serde_json::from_str::<Keybinds>(&json).unwrap(), binds);
    }

    #[test]
    fn labels_read_like_keys() {
        let chord: Chord = "ctrl-shift-d".parse().unwrap();
        assert_eq!(chord.label(), "Ctrl + Shift + D");
        assert_eq!(Chord::new("f8").label(), "F8");
        assert_eq!(Chord::new("pageup").label(), "Page Up");
    }
}
