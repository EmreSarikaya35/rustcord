//! Shortcuts the user assigns: what they can do, the keys they are made of,
//! and watching for them while another window is in front.

use crate::i18n::t;
use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::sync::mpsc::UnboundedSender;

use crate::keystate::{Device, Held, Mods};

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
            Self::ToggleMute => t("Toggle Mute"),
            Self::ToggleDeafen => t("Toggle Deafen"),
            Self::PushToTalk => t("Push to Talk"),
            Self::PushToMute => t("Push to Mute"),
            Self::ToggleCamera => t("Toggle Camera"),
            Self::ToggleScreenShare => t("Toggle Screen Share"),
            Self::Disconnect => t("Disconnect from Voice"),
            Self::AnswerCall => t("Answer Incoming Call"),
            Self::DeclineCall => t("Ignore Incoming Call"),
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            Self::ToggleMute => t("Turn your microphone on or off"),
            Self::ToggleDeafen => t("Turn all call sound on or off"),
            Self::PushToTalk => t("Your microphone only sends while this is held"),
            Self::PushToMute => t("Your microphone is silent while this is held"),
            Self::ToggleCamera => t("Turn your camera on or off in a call"),
            Self::ToggleScreenShare => t("Start or stop sharing your screen"),
            Self::Disconnect => t("Leave the call or voice channel"),
            Self::AnswerCall => t("Join the call that is ringing"),
            Self::DeclineCall => t("Stop the ringing without joining"),
        }
    }

    /// Whether the shortcut acts for as long as it is held, so that letting
    /// go matters.
    pub fn held(self) -> bool {
        matches!(self, Self::PushToTalk | Self::PushToMute)
    }
}

/// The physical key or mouse button of a shortcut, by the system's own
/// number for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Code {
    Key(u16),
    Mouse(u8),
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
    /// Known for shortcuts recorded on this computer; without it the
    /// shortcut only works while the window is in front.
    pub code: Option<Code>,
}

impl Chord {
    pub fn new(key: &str) -> Self {
        Self {
            control: false,
            alt: false,
            shift: false,
            platform: false,
            key: key.to_lowercase(),
            code: None,
        }
    }

    /// A mouse button on its own.
    pub fn mouse(button: u8) -> Self {
        Self {
            code: Some(Code::Mouse(button)),
            ..Self::new(&format!("mouse{button}"))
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

    pub fn mods(&self) -> Mods {
        Mods {
            control: self.control,
            alt: self.alt,
            shift: self.shift,
            platform: self.platform,
        }
    }

    /// Whether the chord is meant when its key goes down with these
    /// modifiers held. A symbol is named by what it types, and on some
    /// keyboards typing it takes Shift, which is then not part of the chord.
    pub fn goes_with(&self, mut held: Mods) -> bool {
        let symbol = self.key.chars().count() == 1 && !self.key.chars().all(char::is_alphanumeric);
        if symbol && !self.shift {
            held.shift = false;
        }
        held == self.mods()
    }

    /// Whether both are the same keys to the person pressing them.
    pub fn same_keys(&self, other: &Self) -> bool {
        self.mods() == other.mods() && self.key == other.key
    }

    /// Whether the key is one people type text with, so that it must not be
    /// kept from the text box when it is a shortcut.
    pub fn types_text(&self) -> bool {
        !(self.control || self.alt || self.platform)
            && (self.key.chars().count() == 1 || self.key == "space")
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
        let key = match (self.code, self.key.as_str()) {
            (Some(Code::Mouse(2)), _) => "Middle Mouse".to_owned(),
            (Some(Code::Mouse(button)), _) => format!("Mouse {}", button + 1),
            (_, "space") => "Space".to_owned(),
            (_, "pageup") => "Page Up".to_owned(),
            (_, "pagedown") => "Page Down".to_owned(),
            (_, key) if key.chars().count() == 1 => key.to_uppercase(),
            (_, key) => {
                let mut name = key.to_owned();
                name[..1].make_ascii_uppercase();
                name
            }
        };
        parts.push(key);
        parts.join(" + ")
    }
}

/// Written as `ctrl-shift-d` in the settings file, with `@k40` or `@m2`
/// after it when the physical key or mouse button is known.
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
        f.write_str(&self.key)?;
        match self.code {
            Some(Code::Key(code)) => write!(f, "@k{code}"),
            Some(Code::Mouse(button)) => write!(f, "@m{button}"),
            None => Ok(()),
        }
    }
}

/// The `k40` or `m2` after the `@`.
fn parse_code(text: &str) -> Option<Code> {
    let number = text.get(1..)?;
    match text.as_bytes().first()? {
        b'k' => number.parse().ok().map(Code::Key),
        b'm' => number.parse().ok().map(Code::Mouse),
        _ => None,
    }
}

impl FromStr for Chord {
    type Err = ();

    fn from_str(text: &str) -> Result<Self, ()> {
        let mut chord = Self::new("");
        let mut rest = text;
        // The key itself may be `@`, so only a well-formed ending counts.
        if let Some((keys, code)) = text.rsplit_once('@')
            && !keys.is_empty()
            && let Some(code) = parse_code(code)
        {
            chord.code = Some(code);
            rest = keys;
        }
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
        self.0.retain(|_, other| !other.same_keys(&chord));
        self.0.insert(action, chord);
    }

    pub fn clear(&mut self, action: KeyAction) {
        self.0.remove(&action);
    }

    pub fn iter(&self) -> impl Iterator<Item = (KeyAction, &Chord)> {
        self.0.iter().map(|(action, chord)| (*action, chord))
    }

    /// What pressing these keys does, and the shortcut as it is kept.
    pub fn action_for(&self, chord: &Chord) -> Option<(KeyAction, &Chord)> {
        self.iter().find(|(_, other)| other.same_keys(chord))
    }

    /// Whether push to talk is how the microphone is opened.
    pub fn push_to_talk(&self) -> bool {
        self.0.contains_key(&KeyAction::PushToTalk)
    }
}

/// What the listener saw, whichever window was in front.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HotkeyEvent {
    /// The keys of a shortcut went down or came up.
    Action { action: KeyAction, pressed: bool },
    /// A mouse button went down while a shortcut was being recorded.
    Mouse(u8),
}

/// Follows the shortcuts from one look at the keyboard to the next.
#[derive(Default)]
struct Tracker {
    down: Vec<(KeyAction, Chord, bool)>,
    buttons: Vec<u8>,
}

impl Tracker {
    fn set(&mut self, binds: &Keybinds) {
        self.down = binds
            .iter()
            .filter(|(_, chord)| chord.code.is_some())
            .map(|(action, chord)| (action, chord.clone(), false))
            .collect();
    }

    /// The keys and buttons worth asking the system about.
    fn wanted(&self) -> (Vec<u16>, Vec<u8>) {
        let mut keys = Vec::new();
        let mut buttons = Vec::new();
        for (_, chord, _) in &self.down {
            match chord.code {
                Some(Code::Key(code)) => keys.push(code),
                Some(Code::Mouse(button)) => buttons.push(button),
                None => {}
            }
        }
        (keys, buttons)
    }

    /// What changed, given what is held now. `capture` reports every mouse
    /// button that went down, for recording.
    fn step(&mut self, held: &Held, capture: bool) -> Vec<HotkeyEvent> {
        let mut events = Vec::new();
        for (action, chord, down) in &mut self.down {
            let key_held = match chord.code {
                Some(Code::Key(code)) => held.keys.contains(&code),
                Some(Code::Mouse(button)) => held.buttons.contains(&button),
                None => false,
            };
            // The modifiers must be right when the key goes down. After
            // that only the key counts, so that a held key stays held.
            let now = key_held && (*down || chord.goes_with(held.mods));
            if now != *down {
                *down = now;
                events.push(HotkeyEvent::Action {
                    action: *action,
                    pressed: now,
                });
            }
        }
        if capture {
            for button in &held.buttons {
                if !self.buttons.contains(button) {
                    events.push(HotkeyEvent::Mouse(*button));
                }
            }
        }
        self.buttons.clone_from(&held.buttons);
        events
    }
}

/// How often the keyboard is looked at while there is something to see.
const POLL: Duration = Duration::from_millis(12);
/// And while there is not.
const IDLE: Duration = Duration::from_millis(250);

struct Shared {
    /// The shortcuts to watch for, when they changed.
    binds: Mutex<Option<Keybinds>>,
    capture: AtomicBool,
    stop: AtomicBool,
}

/// Watches the keyboard and mouse for shortcuts while another window is in
/// front, without taking the keys from that window.
pub struct Hotkeys {
    shared: Arc<Shared>,
    /// For asking what is held at the moment a shortcut is recorded.
    probe: Option<Device>,
    watched: Keybinds,
    asked: bool,
}

impl Hotkeys {
    pub fn new(events: UnboundedSender<HotkeyEvent>) -> Self {
        let shared = Arc::new(Shared {
            binds: Mutex::new(None),
            capture: AtomicBool::new(false),
            stop: AtomicBool::new(false),
        });
        let probe = Device::open();
        if probe.is_some() {
            let shared = shared.clone();
            let spawned = std::thread::Builder::new()
                .name("shortcuts".into())
                .spawn(move || listen(&shared, &events));
            if let Err(error) = spawned {
                crate::log::line(&format!("no shortcut listener: {error}"));
            }
        } else {
            crate::log::line("no global shortcuts: the keyboard cannot be asked");
        }
        Self {
            shared,
            probe,
            watched: Keybinds(BTreeMap::new()),
            asked: false,
        }
    }

    /// Whether shortcuts can work while another window is in front.
    pub fn available(&self) -> bool {
        self.probe.is_some()
    }

    /// Whether the system still wants the user's permission for that.
    pub fn needs_permission(&self) -> bool {
        self.probe.is_some() && !Device::allowed()
    }

    /// Replaces what is watched for.
    pub fn set(&mut self, binds: &Keybinds) {
        let mut watched = binds.clone();
        watched.0.retain(|_, chord| chord.code.is_some());
        if !self.available() {
            watched.0.clear();
        }
        if !watched.0.is_empty() && !self.asked {
            self.asked = true;
            Device::ask();
        }
        if let Ok(mut slot) = self.shared.binds.lock() {
            *slot = Some(watched.clone());
        }
        self.watched = watched;
    }

    /// Stops watching altogether.
    pub fn clear(&mut self) {
        self.set(&Keybinds(BTreeMap::new()));
    }

    /// Whether mouse buttons are reported, as while recording a shortcut.
    pub fn capture_mouse(&self, capture: bool) {
        self.shared.capture.store(capture, Ordering::Relaxed);
    }

    /// Whether the listener reports this shortcut, so the window need not.
    pub fn watches(&self, chord: &Chord) -> bool {
        chord.code.is_some() && self.watched.iter().any(|(_, other)| other == chord)
    }

    /// The key that is physically down right now, modifiers aside.
    pub fn key_held_now(&mut self) -> Option<Code> {
        let held = self.probe.as_mut()?.held(None, Some(&[]));
        match held.keys.as_slice() {
            [code] => Some(Code::Key(*code)),
            _ => None,
        }
    }
}

impl Drop for Hotkeys {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
    }
}

fn listen(shared: &Shared, events: &UnboundedSender<HotkeyEvent>) {
    let Some(mut device) = Device::open() else {
        return;
    };
    let mut tracker = Tracker::default();
    while !shared.stop.load(Ordering::Relaxed) {
        if let Ok(mut slot) = shared.binds.lock()
            && let Some(binds) = slot.take()
        {
            tracker.set(&binds);
        }
        let capture = shared.capture.load(Ordering::Relaxed);
        if tracker.down.is_empty() && !capture {
            std::thread::sleep(IDLE);
            continue;
        }
        let (keys, buttons) = tracker.wanted();
        let held = device.held(Some(&keys), (!capture).then_some(&buttons));
        for event in tracker.step(&held, capture) {
            if events.send(event).is_err() {
                return;
            }
        }
        std::thread::sleep(POLL);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chords_survive_the_settings_file() {
        for text in [
            "ctrl-shift-d",
            "f8",
            "alt-cmd--",
            "alt-`",
            "ctrl-space",
            "\"@k49",
            "ctrl-d@k40",
            "mouse2@m2",
            "@",
            "@@k11",
        ] {
            let chord: Chord = text.parse().unwrap();
            assert_eq!(chord.to_string(), text);
        }
        let chord: Chord = "ctrl-shift-d@k40".parse().unwrap();
        assert!(chord.control && chord.shift && !chord.alt && !chord.platform);
        assert_eq!(chord.key, "d");
        assert_eq!(chord.code, Some(Code::Key(40)));
        assert_eq!("@".parse::<Chord>().unwrap().code, None);
        assert!("".parse::<Chord>().is_err());
        assert!("ctrl-".parse::<Chord>().is_err());
    }

    #[test]
    fn a_chord_belongs_to_one_action() {
        let mut binds = Keybinds::default();
        let chord = Chord::new("f8");
        binds.set(KeyAction::PushToTalk, chord.clone());
        assert!(binds.push_to_talk());
        // The same keys, now with the physical key known.
        let recorded: Chord = "f8@k74".parse().unwrap();
        binds.set(KeyAction::ToggleCamera, recorded.clone());
        assert_eq!(
            binds.action_for(&chord),
            Some((KeyAction::ToggleCamera, &recorded))
        );
        assert!(!binds.push_to_talk());
        binds.clear(KeyAction::ToggleCamera);
        assert_eq!(binds.action_for(&chord), None);
    }

    #[test]
    fn shortcuts_are_kept_in_the_settings_by_name() {
        let mut binds = Keybinds::default();
        binds.clear(KeyAction::ToggleDeafen);
        binds.set(KeyAction::PushToTalk, "\"@k49".parse().unwrap());
        binds.set(KeyAction::ToggleMute, "ctrl-shift-m".parse().unwrap());
        let json = serde_json::to_string(&binds).unwrap();
        assert_eq!(
            json,
            r#"{"toggle_mute":"ctrl-shift-m","push_to_talk":"\"@k49"}"#
        );
        assert_eq!(serde_json::from_str::<Keybinds>(&json).unwrap(), binds);
    }

    #[test]
    fn labels_read_like_keys() {
        let chord: Chord = "ctrl-shift-d".parse().unwrap();
        assert_eq!(chord.label(), "Ctrl + Shift + D");
        assert_eq!(Chord::new("f8").label(), "F8");
        assert_eq!(Chord::new("pageup").label(), "Page Up");
        assert_eq!(Chord::new("\"").label(), "\"");
        assert_eq!(Chord::mouse(2).label(), "Middle Mouse");
        assert_eq!(Chord::mouse(3).label(), "Mouse 4");
    }

    #[test]
    fn typing_keys_are_told_from_the_rest() {
        assert!(Chord::new("\"").types_text());
        assert!(Chord::new("d").shift().types_text());
        assert!(!Chord::new("d").primary().types_text());
        assert!(!Chord::new("f8").types_text());
    }

    fn held(mods: Mods, keys: &[u16], buttons: &[u8]) -> Held {
        Held {
            mods,
            keys: keys.to_vec(),
            buttons: buttons.to_vec(),
        }
    }

    fn pressed(action: KeyAction, pressed: bool) -> HotkeyEvent {
        HotkeyEvent::Action { action, pressed }
    }

    #[test]
    fn a_single_key_is_a_shortcut_while_it_is_held() {
        let mut binds = Keybinds(BTreeMap::new());
        binds.set(KeyAction::PushToTalk, "\"@k49".parse().unwrap());
        binds.set(KeyAction::ToggleDeafen, "ctrl-d@k40".parse().unwrap());
        // Without a physical key there is nothing to watch for.
        binds.set(KeyAction::ToggleMute, Chord::new("m").primary().shift());
        let mut tracker = Tracker::default();
        tracker.set(&binds);
        assert_eq!(tracker.wanted(), (vec![40, 49], vec![]));
        let none = Mods::default();
        let shift = Mods {
            shift: true,
            ..none
        };
        let control = Mods {
            control: true,
            ..none
        };

        assert_eq!(tracker.step(&held(none, &[], &[]), false), []);
        assert_eq!(
            tracker.step(&held(none, &[49], &[]), false),
            [pressed(KeyAction::PushToTalk, true)]
        );
        // Still held: nothing new, also when a modifier joins.
        assert_eq!(tracker.step(&held(none, &[49], &[]), false), []);
        assert_eq!(tracker.step(&held(shift, &[49], &[]), false), []);
        assert_eq!(
            tracker.step(&held(shift, &[], &[]), false),
            [pressed(KeyAction::PushToTalk, false)]
        );
        // With the wrong modifiers down first, the key is something else.
        assert_eq!(tracker.step(&held(control, &[49], &[]), false), []);
        assert_eq!(tracker.step(&held(none, &[], &[]), false), []);
        // A symbol that this keyboard only types with Shift.
        let mut quote = Tracker::default();
        let mut binds = Keybinds(BTreeMap::new());
        binds.set(KeyAction::ToggleMute, "\"@k48".parse().unwrap());
        quote.set(&binds);
        assert_eq!(
            quote.step(&held(shift, &[48], &[]), false),
            [pressed(KeyAction::ToggleMute, true)]
        );
        // A key that needs a modifier does nothing without it.
        assert_eq!(tracker.step(&held(none, &[40], &[]), false), []);
        assert_eq!(tracker.step(&held(none, &[], &[]), false), []);
        assert_eq!(
            tracker.step(&held(control, &[40], &[]), false),
            [pressed(KeyAction::ToggleDeafen, true)]
        );
    }

    #[test]
    fn mouse_buttons_are_shortcuts_and_can_be_recorded() {
        let mut binds = Keybinds(BTreeMap::new());
        binds.set(KeyAction::PushToTalk, Chord::mouse(3));
        let mut tracker = Tracker::default();
        tracker.set(&binds);
        assert_eq!(tracker.wanted(), (vec![], vec![3]));
        let none = Mods::default();
        assert_eq!(
            tracker.step(&held(none, &[], &[3]), false),
            [pressed(KeyAction::PushToTalk, true)]
        );
        assert_eq!(
            tracker.step(&held(none, &[], &[]), false),
            [pressed(KeyAction::PushToTalk, false)]
        );
        // While recording, each press is reported once.
        assert_eq!(
            tracker.step(&held(none, &[], &[2]), true),
            [HotkeyEvent::Mouse(2)]
        );
        assert_eq!(tracker.step(&held(none, &[], &[2]), true), []);
    }
}
