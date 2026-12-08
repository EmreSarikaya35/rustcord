//! Shortcuts the user assigns: acting on them, recording new ones, and
//! their page in the settings.

use gpui_kit::prelude::*;
use gpui_kit::{Context, Div, FontWeight, Keystroke, SharedString, div, px};

use super::widgets::{Handle, act, button, icon};
use super::{Action, AppView, Setting};
use super::{Overlay, SettingsTab};
use crate::backend::Command;
use crate::i18n::{fill, t};
use crate::icons::Icon;
use crate::keybinds::{Chord, HotkeyEvent, KeyAction};
use crate::theme;
use crate::voice::MicGate;

/// The keys of a key press, as shortcuts are kept.
pub(super) fn chord_of(keystroke: &Keystroke) -> Chord {
    Chord {
        control: keystroke.modifiers.control,
        alt: keystroke.modifiers.alt,
        shift: keystroke.modifiers.shift,
        platform: keystroke.modifiers.platform,
        key: keystroke.key.to_lowercase(),
        code: None,
    }
}

/// What the held keys do to the microphone.
pub(super) fn gate(push_to_talk: bool, talk_held: bool, mute_held: bool) -> MicGate {
    MicGate {
        closed: mute_held || (push_to_talk && !talk_held),
        open: push_to_talk && talk_held && !mute_held,
    }
}

impl AppView {
    /// The listener saw a shortcut or, while one is recorded, a mouse
    /// button, whichever window was in front.
    pub(super) fn on_hotkey(&mut self, event: HotkeyEvent, cx: &mut Context<Self>) {
        match event {
            HotkeyEvent::Action { action, pressed } => {
                // While recording, keys are for the recorder alone.
                if self.recording.is_none() {
                    self.key_action(action, pressed);
                }
            }
            HotkeyEvent::Mouse(button) => {
                if self.recording_keybind() {
                    self.record_keybind(Chord::mouse(button));
                } else {
                    self.recording = None;
                }
            }
        }
        self.hotkeys.capture_mouse(self.recording.is_some());
        cx.notify();
    }

    /// Whether the next key press is to become a shortcut.
    pub(super) fn recording_keybind(&self) -> bool {
        self.recording.is_some()
            && matches!(self.overlay, Some(Overlay::Settings))
            && self.settings_tab == SettingsTab::Keybinds
    }

    /// Does what a shortcut stands for. `pressed` is false when a key that
    /// acts while held is let go.
    pub(super) fn key_action(&mut self, action: KeyAction, pressed: bool) {
        if !self.logged_in() {
            return;
        }
        match action {
            KeyAction::PushToTalk => {
                self.talk_held = pressed;
                self.sync_gate();
            }
            KeyAction::PushToMute => {
                self.mute_held = pressed;
                self.sync_gate();
            }
            _ if !pressed => {}
            KeyAction::ToggleMute => self.toggle_mute(),
            KeyAction::ToggleDeafen => self.toggle_deafen(),
            KeyAction::ToggleCamera => {
                if self.voice.is_some() {
                    self.toggle_camera();
                }
            }
            KeyAction::ToggleScreenShare => {
                if self.voice.is_some() {
                    self.toggle_screen_share_now();
                }
            }
            KeyAction::Disconnect => {
                if self.voice.is_some() {
                    self.command(Command::LeaveVoice);
                }
            }
            KeyAction::AnswerCall => {
                if let Some(channel) = self.ringing_call() {
                    self.dismissed_calls.insert(channel);
                    self.call(channel);
                    self.sync_ring();
                }
            }
            KeyAction::DeclineCall => {
                if let Some(channel) = self.ringing_call() {
                    self.dismissed_calls.insert(channel);
                    self.sync_ring();
                }
            }
        }
    }

    /// A key came up in the window. Only matters for held shortcuts the
    /// system does not watch.
    pub(super) fn on_key_released(&mut self, key: &str) {
        let key = key.to_lowercase();
        for action in KeyAction::ALL.into_iter().filter(|action| action.held()) {
            let ours = self
                .settings
                .keybinds
                .get(action)
                .is_some_and(|chord| chord.key == key && !self.hotkeys.watches(chord));
            if ours {
                self.key_action(action, false);
            }
        }
    }

    /// Tells the backend what the held keys mean for the microphone, when
    /// that changed.
    pub(super) fn sync_gate(&mut self) {
        let gate = gate(self.settings.push_to_talk, self.talk_held, self.mute_held);
        if gate != self.gate {
            self.gate = gate;
            self.command(Command::MicGate(gate));
        }
    }

    /// Has the system watch for the shortcuts as they are now.
    pub(super) fn apply_keybinds(&mut self) {
        if self.settings.global_keybinds {
            self.hotkeys.set(&self.settings.keybinds);
        } else {
            self.hotkeys.clear();
        }
        // A key that was held may no longer be a shortcut.
        self.talk_held = false;
        self.mute_held = false;
        self.sync_gate();
    }

    pub(super) fn save_keybinds(&mut self) {
        // Without a key, push to talk would silence the microphone for good.
        if !self.settings.keybinds.push_to_talk() {
            self.settings.push_to_talk = false;
        }
        self.settings.save();
        self.apply_keybinds();
    }

    /// The key press or mouse button that follows "record": becomes the
    /// shortcut, unless it is Escape.
    pub(super) fn record_keybind(&mut self, mut chord: Chord) {
        let Some(action) = self.recording.take() else {
            return;
        };
        self.hotkeys.capture_mouse(false);
        let bare = !(chord.control || chord.alt || chord.shift || chord.platform);
        if chord.key == "escape" && bare {
            return;
        }
        if chord.code.is_none() {
            // The key is still down: ask which one it is, so that it can be
            // watched for while another window is in front.
            chord.code = self.hotkeys.key_held_now();
        }
        self.settings.keybinds.set(action, chord);
        // Giving push to talk a key is asking for push to talk.
        if action == KeyAction::PushToTalk {
            self.settings.push_to_talk = true;
        }
        self.save_keybinds();
    }

    /// The call that is ringing for the user, if any.
    pub(super) fn ringing_call(&self) -> Option<rustcord_proto::Id> {
        let me = self.store.me()?.id;
        self.store
            .calls()
            .filter(|call| {
                call.ringing.contains(&me) && !self.dismissed_calls.contains(&call.channel_id)
            })
            .map(|call| call.channel_id)
            .find(|channel| {
                self.voice
                    .as_ref()
                    .is_none_or(|voice| voice.target.channel != *channel)
            })
    }

    /// The shortcuts page of the settings.
    pub(super) fn render_keybind_settings(&self, handle: &Handle) -> Div {
        let global = self.settings.global_keybinds;
        let row = |action: KeyAction| {
            let chord = self.settings.keybinds.get(action);
            let recording = self.recording == Some(action);
            let label: SharedString = if recording {
                t("Press a key…").into()
            } else {
                chord.map_or_else(|| t("Not set").into(), |chord| chord.label().into())
            };
            let window_only = global
                && self.hotkeys.available()
                && chord.is_some_and(|chord| chord.code.is_none());
            let hint: SharedString = if window_only {
                fill(
                    t("{keys} (in this window only)"),
                    &[("keys", &action.hint())],
                )
                .into()
            } else {
                action.hint().into()
            };
            div()
                .py_2()
                .flex()
                .items_center()
                .gap_3()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(div().text_color(theme::text_bright()).child(action.label()))
                        .child(div().text_xs().text_color(theme::text_muted()).child(hint)),
                )
                .child(
                    div()
                        .id(("record-keybind", action as usize))
                        .w(px(190.0))
                        .h(px(34.0))
                        .px_3()
                        .flex()
                        .flex_shrink_0()
                        .items_center()
                        .justify_center()
                        .rounded_md()
                        .border_1()
                        .cursor_pointer()
                        .text_sm()
                        .bg(theme::bg_darkest())
                        .when(recording, |chip| {
                            chip.border_color(theme::danger())
                                .text_color(theme::text_bright())
                        })
                        .when(!recording, |chip| {
                            chip.border_color(theme::divider())
                                .hover(|style| style.border_color(theme::text_muted()))
                        })
                        .when(!recording && chord.is_some(), |chip| {
                            chip.font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme::text_bright())
                        })
                        .when(!recording && chord.is_none(), |chip| {
                            chip.text_color(theme::text_muted())
                        })
                        .child(label)
                        .on_click(act(handle, Action::RecordKeybind(action))),
                )
                .child(
                    div()
                        .id(("clear-keybind", action as usize))
                        .size(px(28.0))
                        .flex()
                        .flex_shrink_0()
                        .items_center()
                        .justify_center()
                        .rounded_md()
                        .when(chord.is_some(), |clear| {
                            clear
                                .cursor_pointer()
                                .hover(|style| style.bg(theme::bg_selected()))
                                .child(icon(Icon::Close, 16.0, theme::text_muted()))
                                .on_click(act(handle, Action::ClearKeybind(action)))
                        }),
                )
        };

        let (note, warning): (SharedString, bool) = if self.recording.is_some() {
            (
                t("Press a key, a key combination or a mouse button. Escape keeps the old one.")
                    .into(),
                false,
            )
        } else if global && !self.hotkeys.available() {
            (
                t(
                    "This system does not let programs see the keyboard while another window \
                 is in front, so shortcuts only work in this window.",
                )
                .into(),
                true,
            )
        } else if global && self.hotkeys.needs_permission() {
            (
                t(
                    "To use shortcuts while another app is in front, allow rustcord under \
                 System Settings → Privacy & Security → Input Monitoring, then restart it.",
                )
                .into(),
                true,
            )
        } else {
            (
                t("Click a box, then press the key you want. A single key is enough.").into(),
                false,
            )
        };
        let mut page = div()
            .id("keybinds")
            .flex()
            .flex_col()
            .min_h_0()
            .overflow_y_scroll()
            .child(
                div()
                    .pt_4()
                    .pb_1()
                    .text_xs()
                    .text_color(if warning {
                        theme::danger()
                    } else {
                        theme::text_muted()
                    })
                    .child(note),
            );
        for action in KeyAction::ALL {
            page = page.child(row(action));
        }
        let page = page
            .child(
                div()
                    .id("global-keybinds")
                    .mt_2()
                    .py_2()
                    .flex()
                    .items_center()
                    .gap_3()
                    .cursor_pointer()
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .text_color(theme::text_bright())
                                    .child(t("Work in the background")),
                            )
                            .child(div().text_xs().text_color(theme::text_muted()).child(
                                t("Shortcuts act while another window is in front. The keys still reach \
                             that window."),
                        )),
                    )
                    .child(
                        div()
                            .w(px(40.0))
                            .h(px(24.0))
                            .p(px(3.0))
                            .flex()
                            .flex_shrink_0()
                            .rounded_full()
                            .when(global, |track| track.bg(theme::online()).justify_end())
                            .when(!global, |track| track.bg(theme::offline()))
                            .child(div().size(px(18.0)).rounded_full().bg(theme::text_bright())),
                    )
                    .on_click(act(handle, Action::ToggleSetting(Setting::GlobalKeybinds))),
            )
            .child(
                div().pt_3().flex().child(
                    button("reset-keybinds", t("Reset to Defaults"), theme::bg_selected())
                        .on_click(act(handle, Action::ResetKeybinds)),
                ),
            );
        div().flex().flex_col().min_h_0().child(page)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn held_keys_open_and_close_the_microphone() {
        // No push to talk: the voice threshold decides, as before.
        assert_eq!(gate(false, false, false), MicGate::default());
        // Push to talk: silent until the key is down, then everything goes.
        assert_eq!(
            gate(true, false, false),
            MicGate {
                closed: true,
                open: false
            }
        );
        assert_eq!(
            gate(true, true, false),
            MicGate {
                closed: false,
                open: true
            }
        );
        // Push to mute wins over everything.
        for talk in [false, true] {
            for held in [false, true] {
                assert!(gate(talk, held, true).closed);
                assert!(!gate(talk, held, true).open);
            }
        }
    }
}
