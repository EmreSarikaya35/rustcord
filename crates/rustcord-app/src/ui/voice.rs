//! Calls: what the window knows about the one in progress, the panel that
//! controls it and the audio settings.

use std::collections::HashSet;
use std::time::Duration;

use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Div, FontWeight, SharedString, div, px};
use rustcord_proto::Id;
use rustcord_voice::{AudioStatus, EndReason, VoiceEvent};

use super::widgets::{Handle, act, button, icon, icon_button};
use super::{Action, AppView, dm_name};
use crate::backend::Command;
use crate::icons::Icon;
use crate::theme;
use crate::voice::Target;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Phase {
    Connecting,
    Connected,
    Reconnecting,
}

/// The call the user is in.
pub(crate) struct VoiceUi {
    pub target: Target,
    pub phase: Phase,
    /// Whether the call is end-to-end encrypted.
    pub encrypted: bool,
    pub latency: Option<Duration>,
    pub speaking: HashSet<Id>,
}

/// The output volume moves in steps of this many percent.
const VOLUME_STEP: f32 = 0.1;
/// The microphone sensitivity moves in steps of this many decibels.
const SENSITIVITY_STEP: f32 = 5.0;

impl AppView {
    pub(super) fn on_voice_joining(&mut self, target: Target) {
        self.voice = Some(VoiceUi {
            target,
            phase: Phase::Connecting,
            encrypted: false,
            latency: None,
            speaking: HashSet::new(),
        });
    }

    pub(super) fn on_voice_event(&mut self, event: VoiceEvent) {
        if let VoiceEvent::Ended(reason) = event {
            self.voice = None;
            match reason {
                EndReason::Left => {}
                EndReason::Removed => {
                    self.notice = Some("You were disconnected from the call.".into())
                }
                EndReason::SessionLost => {
                    self.notice = Some("The voice connection was lost.".into())
                }
                EndReason::Failed(reason) => {
                    crate::log::line(&format!("voice failed: {reason}"));
                    self.notice = Some(format!("Could not connect to voice: {reason}.").into());
                }
            }
            return;
        }
        if let VoiceEvent::Audio(status) = &event {
            self.on_audio_status(status);
        }
        let Some(voice) = &mut self.voice else {
            return;
        };
        match event {
            VoiceEvent::Connecting => voice.phase = Phase::Connecting,
            VoiceEvent::Connected => voice.phase = Phase::Connected,
            VoiceEvent::Reconnecting => {
                voice.phase = Phase::Reconnecting;
                voice.speaking.clear();
            }
            VoiceEvent::Encryption { active, .. } => voice.encrypted = active,
            VoiceEvent::Speaking { user_id, speaking } => {
                if speaking {
                    voice.speaking.insert(user_id);
                } else {
                    voice.speaking.remove(&user_id);
                }
            }
            VoiceEvent::Latency(latency) => voice.latency = Some(latency),
            VoiceEvent::Audio(_) | VoiceEvent::Ended(_) => {}
        }
    }

    fn on_audio_status(&mut self, status: &AudioStatus) {
        // The reasons come from the sound system and may end in a period.
        let trim = |reason: String| reason.trim_end_matches('.').to_owned();
        let status = AudioStatus {
            input: status.input.clone().map_err(trim),
            output: status.output.clone().map_err(trim),
        };
        let problem = match (&status.input, &status.output) {
            (Err(input), Err(_)) => Some(format!("No sound devices could be opened: {input}.")),
            (Err(input), Ok(_)) => Some(format!(
                "The microphone could not be opened: {input}. You can still listen."
            )),
            (Ok(_), Err(output)) => Some(format!("The speakers could not be opened: {output}.")),
            (Ok(_), Ok(_)) => None,
        };
        if let Some(problem) = problem {
            crate::log::line(&problem);
            self.notice = Some(problem.into());
        }
    }

    /// Whether this user is speaking in the call the user is in.
    pub(super) fn is_speaking(&self, channel: Id, user: Id) -> bool {
        self.voice
            .as_ref()
            .is_some_and(|voice| voice.target.channel == channel && voice.speaking.contains(&user))
    }

    /// A voice channel was clicked: join it, or open its chat when already in it.
    pub(super) fn click_voice_channel(&mut self, channel: Id, cx: &mut Context<Self>) {
        if self
            .voice
            .as_ref()
            .is_some_and(|voice| voice.target.channel == channel)
        {
            self.select_channel(channel, cx);
            return;
        }
        let guild = self
            .store
            .channel(channel)
            .and_then(|channel| channel.guild_id);
        self.command(Command::JoinVoice(Target { guild, channel }));
    }

    /// The call button of a private channel: join the ongoing call, or start
    /// one and ring the others.
    pub(super) fn call(&mut self, channel: Id) {
        if self.store.call(channel).is_some() {
            self.command(Command::JoinVoice(Target {
                guild: None,
                channel,
            }));
        } else {
            self.command(Command::StartCall(channel));
        }
    }

    pub(super) fn toggle_mute(&mut self) {
        if self.settings.self_deaf {
            // Unmuting while deafened turns both off, as people expect.
            self.settings.self_deaf = false;
            self.settings.self_mute = false;
        } else {
            self.settings.self_mute = !self.settings.self_mute;
        }
        self.send_voice_flags();
    }

    pub(super) fn toggle_deafen(&mut self) {
        self.settings.self_deaf = !self.settings.self_deaf;
        self.send_voice_flags();
    }

    fn send_voice_flags(&mut self) {
        self.settings.save();
        self.command(Command::VoiceFlags {
            muted: self.settings.self_mute,
            deafened: self.settings.self_deaf,
        });
    }

    pub(super) fn set_audio_device(&mut self, input: bool, name: Option<String>) {
        if input {
            self.settings.input_device = name;
        } else {
            self.settings.output_device = name;
        }
        self.send_voice_prefs();
    }

    pub(super) fn adjust_volume(&mut self, steps: i8) {
        let volume = self.settings.output_volume + f32::from(steps) * VOLUME_STEP;
        self.settings.output_volume = (volume * 10.0).round().clamp(0.0, 20.0) / 10.0;
        self.send_voice_prefs();
    }

    pub(super) fn adjust_sensitivity(&mut self, steps: i8) {
        let threshold = self.settings.input_sensitivity_db + f32::from(steps) * SENSITIVITY_STEP;
        self.settings.input_sensitivity_db = threshold.clamp(-70.0, -10.0);
        self.send_voice_prefs();
    }

    fn send_voice_prefs(&mut self) {
        self.settings.save();
        self.command(Command::VoicePrefs(self.settings.voice_prefs()));
    }

    /// The strip above the user panel while in a call.
    pub(super) fn render_voice_panel(&self, handle: &Handle) -> Option<AnyElement> {
        let voice = self.voice.as_ref()?;
        let (label, color) = match voice.phase {
            Phase::Connected => ("Voice Connected", theme::online()),
            Phase::Connecting => ("Connecting…", theme::warning()),
            Phase::Reconnecting => ("Reconnecting…", theme::warning()),
        };
        let channel = self.store.channel(voice.target.channel);
        let place = match (
            channel,
            voice.target.guild.and_then(|guild| self.store.guild(guild)),
        ) {
            (Some(channel), Some(guild)) => {
                format!(
                    "{} / {}",
                    channel.name.as_deref().unwrap_or("channel"),
                    guild.name
                )
            }
            (Some(channel), None) => dm_name(channel),
            (None, _) => "Call".to_owned(),
        };
        let latency: Option<SharedString> = voice
            .latency
            .filter(|_| voice.phase == Phase::Connected)
            .map(|latency| format!("{} ms", latency.as_millis().max(1)).into());
        Some(
            div()
                .flex_shrink_0()
                .px_2()
                .py_2()
                .flex()
                .items_center()
                .gap_2()
                .bg(theme::bg_user_panel())
                .border_b_1()
                .border_color(theme::divider())
                .child(icon(Icon::Signal, 18.0, color))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(color)
                                .child(label)
                                .children(voice.encrypted.then(|| icon(Icon::Lock, 12.0, color)))
                                .children(latency.map(|latency| {
                                    div()
                                        .pl_1()
                                        .text_xs()
                                        .font_weight(FontWeight::NORMAL)
                                        .text_color(theme::text_muted())
                                        .child(latency)
                                })),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_xs()
                                .text_color(theme::text_muted())
                                .child(SharedString::from(place)),
                        ),
                )
                .child(icon_button(
                    "leave-voice",
                    Icon::PhoneOff,
                    handle,
                    Action::LeaveVoice,
                ))
                .into_any_element(),
        )
    }

    /// The microphone and headphone buttons of the user panel.
    pub(super) fn render_voice_toggles(&self, handle: &Handle) -> [AnyElement; 2] {
        let toggle =
            |id: &'static str, off: bool, on_icon: Icon, off_icon: Icon, action: Action| {
                div()
                    .id(id)
                    .size(px(28.0))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_md()
                    .cursor_pointer()
                    .hover(|style| style.bg(theme::bg_selected()))
                    .child(if off {
                        icon(off_icon, 18.0, theme::danger())
                    } else {
                        icon(on_icon, 18.0, theme::text_muted())
                    })
                    .on_click(act(handle, action))
                    .into_any_element()
            };
        let deafened = self.settings.self_deaf;
        [
            toggle(
                "toggle-mute",
                self.settings.self_mute || deafened,
                Icon::Mic,
                Icon::MicOff,
                Action::ToggleMute,
            ),
            toggle(
                "toggle-deafen",
                deafened,
                Icon::Headphones,
                Icon::HeadphonesOff,
                Action::ToggleDeafen,
            ),
        ]
    }

    /// A card for each private call that rings for the user.
    pub(super) fn render_incoming_calls(&self, handle: &Handle) -> Vec<AnyElement> {
        let Some(me) = self.store.me().map(|me| me.id) else {
            return Vec::new();
        };
        self.store
            .calls()
            .filter(|call| {
                call.ringing.contains(&me) && !self.dismissed_calls.contains(&call.channel_id)
            })
            .filter(|call| {
                self.voice
                    .as_ref()
                    .is_none_or(|voice| voice.target.channel != call.channel_id)
            })
            .map(|call| {
                let channel = call.channel_id;
                let name = self
                    .store
                    .channel(channel)
                    .map_or_else(|| "Someone".to_owned(), dm_name);
                div()
                    .w(px(320.0))
                    .p_3()
                    .flex()
                    .items_center()
                    .gap_3()
                    .rounded_lg()
                    .bg(theme::bg_floating())
                    .border_1()
                    .border_color(theme::bg_darkest())
                    .shadow_lg()
                    .child(icon(Icon::Phone, 22.0, theme::online()))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .truncate()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme::text_bright())
                                    .child(name),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme::text_muted())
                                    .child("Incoming call…"),
                            ),
                    )
                    .child(
                        button(("accept-call", channel.0), "Join", theme::online())
                            .on_click(act(handle, Action::Call(channel))),
                    )
                    .child(
                        button(("decline-call", channel.0), "Ignore", theme::bg_selected())
                            .on_click(act(handle, Action::DismissCall(channel))),
                    )
                    .into_any_element()
            })
            .collect()
    }

    /// The audio page of the settings.
    pub(super) fn render_voice_settings(&self, handle: &Handle) -> Div {
        let heading = |title: &'static str| {
            div()
                .pt_4()
                .pb_1()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::text_muted())
                .child(title)
        };
        let devices = |input: bool, names: Option<&Vec<String>>, chosen: &Option<String>| {
            let option = |index: usize, label: SharedString, value: Option<String>| {
                let selected = *chosen == value;
                div()
                    .id((
                        if input {
                            "input-device"
                        } else {
                            "output-device"
                        },
                        index,
                    ))
                    .h(px(32.0))
                    .px_3()
                    .flex()
                    .items_center()
                    .gap_2()
                    .rounded_md()
                    .cursor_pointer()
                    .text_sm()
                    .when(selected, |row| {
                        row.bg(theme::bg_selected())
                            .text_color(theme::text_bright())
                    })
                    .when(!selected, |row| {
                        row.hover(|style| style.bg(theme::bg_hover()))
                    })
                    .child(
                        div()
                            .size(px(10.0))
                            .rounded_full()
                            .border_1()
                            .border_color(theme::text_muted())
                            .when(selected, |dot| {
                                dot.bg(theme::accent()).border_color(theme::accent())
                            }),
                    )
                    .child(div().truncate().child(label))
                    .on_click(act(handle, Action::SetAudioDevice { input, name: value }))
            };
            let mut list = div().flex().flex_col().gap(px(1.0)).child(option(
                0,
                "System default".into(),
                None,
            ));
            // A remembered device that is unplugged stays listed, so the
            // choice is visible and comes back with the device.
            let mut all: Vec<String> = names.cloned().unwrap_or_default();
            if let Some(chosen) = chosen
                && !all.contains(chosen)
            {
                all.push(chosen.clone());
            }
            for (index, name) in all.into_iter().take(8).enumerate() {
                list = list.child(option(index + 1, name.clone().into(), Some(name)));
            }
            list
        };
        let stepper = |id: &'static str, value: SharedString, down: Action, up: Action| {
            let step = |suffix: &'static str, label: &'static str, action: Action| {
                div()
                    .id((id, usize::from(suffix == "up")))
                    .size(px(28.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_md()
                    .cursor_pointer()
                    .bg(theme::bg_sidebar())
                    .hover(|style| style.bg(theme::bg_selected()))
                    .text_color(theme::text_bright())
                    .child(label)
                    .on_click(act(handle, action))
            };
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(step("down", "−", down))
                .child(
                    div()
                        .w(px(72.0))
                        .text_center()
                        .text_color(theme::text_bright())
                        .child(value),
                )
                .child(step("up", "+", up))
        };
        let row = |label: &'static str, hint: &'static str, control: Div| {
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
                        .child(div().text_color(theme::text_bright()).child(label))
                        .child(div().text_xs().text_color(theme::text_muted()).child(hint)),
                )
                .child(control.flex_shrink_0())
        };
        let settings = &self.settings;
        let known = self.audio_devices.as_ref();
        div()
            .flex()
            .flex_col()
            .child(heading("MICROPHONE"))
            .child(devices(
                true,
                known.map(|devices| &devices.inputs),
                &settings.input_device,
            ))
            .child(heading("SPEAKERS"))
            .child(devices(
                false,
                known.map(|devices| &devices.outputs),
                &settings.output_device,
            ))
            .child(heading("LEVELS"))
            .child(row(
                "Output volume",
                "How loud everyone else is.",
                stepper(
                    "volume",
                    format!("{:.0}%", settings.output_volume * 100.0).into(),
                    Action::AdjustVolume(-1),
                    Action::AdjustVolume(1),
                ),
            ))
            .child(row(
                "Microphone sensitivity",
                "Sound quieter than this is not transmitted. Lower it if your voice cuts out.",
                stepper(
                    "sensitivity",
                    format!("{:.0} dB", settings.input_sensitivity_db).into(),
                    Action::AdjustSensitivity(-1),
                    Action::AdjustSensitivity(1),
                ),
            ))
            .children(self.voice.as_ref().map(|voice| {
                let line = if voice.encrypted {
                    "This call is end-to-end encrypted."
                } else {
                    "This call is encrypted in transit, but not end-to-end."
                };
                div()
                    .pt_3()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_xs()
                    .text_color(theme::text_muted())
                    .child(icon(
                        Icon::Lock,
                        14.0,
                        if voice.encrypted {
                            theme::online()
                        } else {
                            theme::text_muted()
                        },
                    ))
                    .child(line)
            }))
    }
}
