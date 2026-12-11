//! Calls: what the window knows about the one in progress, the panel that
//! controls it and the audio settings.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Div, FontWeight, RenderImage, SharedString, div, px};
use rustcord_proto::Id;
use rustcord_proto::gateway::Event;
use rustcord_voice::sounds::{self, Cue};
use rustcord_voice::{AudioStatus, EndReason, VoiceEvent};

use super::widgets::{Handle, act, button, icon, icon_button};
use super::{Action, AppView, MenuItem, dm_name};
use crate::backend::{Command, StreamState, VideoSource};
use crate::capture;
use crate::i18n::{fill, t};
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
    /// Whose camera is on, as the voice server tells it.
    pub cameras: HashSet<Id>,
    /// The newest picture of every camera and shared screen.
    pub pictures: HashMap<VideoSource, Arc<RenderImage>>,
    /// The shared screens the user asked to watch.
    pub streams: HashMap<Id, StreamState>,
    /// The user's own camera and screen share: `None` is off,
    /// `Some(false)` is being turned on, `Some(true)` is on.
    pub camera: Option<bool>,
    pub sharing: Option<bool>,
    /// The tile that is shown large.
    pub focused: Option<VideoSource>,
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
            cameras: HashSet::new(),
            pictures: HashMap::new(),
            streams: HashMap::new(),
            camera: None,
            sharing: None,
            focused: None,
        });
    }

    pub(super) fn on_voice_event(&mut self, event: VoiceEvent, cx: &mut Context<Self>) {
        if let VoiceEvent::Ended(reason) = event {
            if let Some(voice) = self.voice.take() {
                self.cue(Cue::Disconnected);
                for (_, picture) in voice.pictures {
                    cx.drop_image(picture, None);
                }
            }
            if self.view == super::MainView::Call {
                self.view = super::MainView::Chat;
            }
            match reason {
                EndReason::Left => {}
                EndReason::Removed => {
                    self.notice = Some(t("You were disconnected from the call.").into())
                }
                EndReason::SessionLost => {
                    self.notice = Some(t("The voice connection was lost.").into())
                }
                EndReason::Failed(reason) => {
                    crate::log::line(&format!("voice failed: {reason}"));
                    self.notice = Some(
                        fill(
                            t("Could not connect to voice: {reason}."),
                            &[("reason", &reason)],
                        )
                        .into(),
                    );
                }
            }
            return;
        }
        if let VoiceEvent::Audio(status) = &event {
            self.on_audio_status(status);
        }
        if matches!(event, VoiceEvent::Connected)
            && self
                .voice
                .as_ref()
                .is_some_and(|voice| voice.phase == Phase::Connecting)
        {
            self.cue(Cue::Connected);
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
            VoiceEvent::Video { user_id, on } => {
                if on {
                    voice.cameras.insert(user_id);
                } else {
                    voice.cameras.remove(&user_id);
                    let source = VideoSource::Camera(user_id);
                    if voice.focused == Some(source) {
                        voice.focused = None;
                    }
                    if let Some(picture) = voice.pictures.remove(&source) {
                        cx.drop_image(picture, None);
                    }
                }
            }
            VoiceEvent::Audio(_) | VoiceEvent::Ended(_) | VoiceEvent::PictureReady { .. } => {}
        }
    }

    /// A new picture of a camera or shared screen is ready to draw.
    pub(super) fn on_picture(&mut self, source: VideoSource, cx: &mut Context<Self>) {
        let Some(picture) = self
            .backend
            .as_ref()
            .and_then(|backend| backend.frames.take(source))
        else {
            return;
        };
        let me = self.store.me().map(|me| me.id);
        let Some(voice) = &mut self.voice else {
            return;
        };
        // A picture that arrives after its source was switched off would
        // stay on the tile forever.
        let live = match source {
            VideoSource::Camera(user) if Some(user) == me => voice.camera.is_some(),
            VideoSource::Camera(user) => voice.cameras.contains(&user),
            VideoSource::Screen(user) if Some(user) == me => voice.sharing.is_some(),
            VideoSource::Screen(user) => voice.streams.contains_key(&user),
        };
        if !live {
            return;
        }
        if let Some(old) = voice.pictures.insert(source, picture) {
            cx.drop_image(old, None);
        }
    }

    pub(super) fn on_stream(&mut self, user: Id, state: StreamState, cx: &mut Context<Self>) {
        let Some(voice) = &mut self.voice else {
            return;
        };
        if let StreamState::Ended(reason) = state {
            voice.streams.remove(&user);
            let source = VideoSource::Screen(user);
            if voice.focused == Some(source) {
                voice.focused = None;
            }
            if let Some(picture) = voice.pictures.remove(&source) {
                cx.drop_image(picture, None);
            }
            match reason.as_str() {
                "" | "stream_ended" | "user_requested" => {}
                "stream_full" => self.notice = Some(t("This stream is full.").into()),
                "unauthorized" => {
                    self.notice = Some(t("You are not allowed to watch this stream.").into())
                }
                other => {
                    crate::log::line(&format!("stream ended: {other}"));
                    self.notice = Some(t("The stream could not be shown.").into());
                }
            }
        } else {
            voice.streams.insert(user, state);
        }
    }

    pub(super) fn on_capture(
        &mut self,
        kind: capture::Kind,
        on: bool,
        error: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if let Some(error) = error {
            crate::log::line(&format!("capture failed: {error}"));
            let what = match kind {
                capture::Kind::Camera => t("The camera could not be turned on"),
                capture::Kind::Screen => t("The screen could not be shared"),
            };
            self.notice = Some(format!("{what}: {}.", error.trim_end_matches('.')).into());
        }
        let me = self.store.me().map(|me| me.id);
        let (Some(voice), Some(me)) = (&mut self.voice, me) else {
            return;
        };
        let (flag, source) = match kind {
            capture::Kind::Camera => (&mut voice.camera, VideoSource::Camera(me)),
            capture::Kind::Screen => (&mut voice.sharing, VideoSource::Screen(me)),
        };
        *flag = on.then_some(true);
        if !on {
            if voice.focused == Some(source) {
                voice.focused = None;
            }
            if let Some(picture) = voice.pictures.remove(&source) {
                cx.drop_image(picture, None);
            }
        }
    }

    pub(super) fn toggle_camera(&mut self) {
        let Some(voice) = &mut self.voice else {
            return;
        };
        let on = voice.camera.is_none();
        voice.camera = on.then_some(false);
        self.command(Command::Camera(on));
    }

    /// Others' cameras are only received while the call is on screen.
    pub(super) fn sync_video_wanted(&mut self, cx: &mut Context<Self>) {
        let wanted = self.voice.is_some() && self.view == super::MainView::Call;
        if wanted == self.video_wanted {
            return;
        }
        self.video_wanted = wanted;
        self.command(Command::WantVideo(wanted));
        if !wanted && let Some(voice) = &mut self.voice {
            let me = self.store.me().map(|me| me.id);
            let stale: Vec<VideoSource> = voice
                .pictures
                .keys()
                .filter(|source| matches!(source, VideoSource::Camera(user) if Some(*user) != me))
                .copied()
                .collect();
            for source in stale {
                if let Some(picture) = voice.pictures.remove(&source) {
                    cx.drop_image(picture, None);
                }
            }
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
            (Err(input), Err(_)) => Some(fill(
                t("No sound devices could be opened: {input}."),
                &[("input", &input)],
            )),
            (Err(input), Ok(_)) => Some(fill(
                t("The microphone could not be opened: {input}. You can still listen."),
                &[("input", &input)],
            )),
            (Ok(_), Err(output)) => Some(fill(
                t("The speakers could not be opened: {output}."),
                &[("output", &output)],
            )),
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

    /// A voice channel was clicked: join it, or show the call when already
    /// in it.
    pub(super) fn click_voice_channel(&mut self, channel: Id, cx: &mut Context<Self>) {
        if self
            .voice
            .as_ref()
            .is_some_and(|voice| voice.target.channel == channel)
        {
            self.view = super::MainView::Call;
            self.overlay = None;
            cx.notify();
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
            self.cue(Cue::Undeafen);
        } else {
            self.settings.self_mute = !self.settings.self_mute;
            self.cue(if self.settings.self_mute {
                Cue::Mute
            } else {
                Cue::Unmute
            });
        }
        self.send_voice_flags();
    }

    pub(super) fn toggle_deafen(&mut self) {
        self.settings.self_deaf = !self.settings.self_deaf;
        self.cue(if self.settings.self_deaf {
            Cue::Deafen
        } else {
            Cue::Undeafen
        });
        self.send_voice_flags();
    }

    /// Plays a sound of the interface, unless the user turned them off.
    pub(super) fn cue(&self, cue: Cue) {
        if self.settings.sounds {
            sounds::play(cue, self.settings.output_device.clone());
        }
    }

    /// The sound for someone coming into or leaving the call the user is
    /// in. Looks at the event before the store takes it in, while the store
    /// still knows where the person was.
    pub(super) fn voice_change_sound(&self, event: &Event) {
        let Event::VoiceStateUpdate { state, .. } = event else {
            return;
        };
        let Some(voice) = self
            .voice
            .as_ref()
            .filter(|voice| voice.phase == Phase::Connected)
        else {
            return;
        };
        if self.store.me().is_none_or(|me| me.id == state.user_id) {
            return;
        }
        let here = Some(voice.target.channel);
        let was = self
            .store
            .voice_state(state.guild_id, state.user_id)
            .and_then(|state| state.channel_id);
        match (was == here, state.channel_id == here) {
            (false, true) => self.cue(Cue::UserJoined),
            (true, false) => self.cue(Cue::UserLeft),
            _ => {}
        }
    }

    /// The ringing the calls ask for right now: someone calls the user, or
    /// the user waits for someone to answer.
    fn wanted_ring(&self) -> Option<Cue> {
        if !self.settings.sounds {
            return None;
        }
        let me = self.store.me()?.id;
        let waiting = self.voice.as_ref().is_some_and(|voice| {
            voice.target.guild.is_none()
                && self
                    .store
                    .call(voice.target.channel)
                    .is_some_and(|call| call.ringing.iter().any(|user| *user != me))
        });
        if waiting {
            return Some(Cue::OutgoingRing);
        }
        self.ringing_call().map(|_| Cue::IncomingRing)
    }

    /// Starts or stops the ringing sound so it matches the calls.
    pub(super) fn sync_ring(&mut self) {
        let wanted = self.wanted_ring();
        if wanted != self.ring {
            self.ring = wanted;
            sounds::ring(wanted, self.settings.output_device.clone());
        }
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

    pub(super) fn adjust_input_volume(&mut self, steps: i8) {
        let volume = self.settings.input_volume + f32::from(steps) * VOLUME_STEP;
        self.settings.input_volume = (volume * 10.0).round().clamp(0.0, 20.0) / 10.0;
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
            Phase::Connected => (t("Voice Connected"), theme::online()),
            Phase::Connecting => (t("Connecting…"), theme::warning()),
            Phase::Reconnecting => (t("Reconnecting…"), theme::warning()),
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
            (None, _) => t("Call").to_owned(),
        };
        let latency: Option<SharedString> = voice
            .latency
            .filter(|_| voice.phase == Phase::Connected)
            .map(|latency| format!("{} ms", latency.as_millis().max(1)).into());
        let camera = voice.camera.is_some();
        let sharing = voice.sharing.is_some();
        // The wide buttons under the connection line, as in Discord.
        let wide = |id: &'static str, shape: Icon, on: bool, action: Action| {
            div()
                .id(id)
                .flex_1()
                .h(px(32.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded_lg()
                .cursor_pointer()
                .bg(if on {
                    theme::online()
                } else {
                    theme::bg_button()
                })
                .hover(|style| style.opacity(0.85))
                .child(icon(
                    shape,
                    20.0,
                    if on {
                        gpui_kit::white()
                    } else {
                        theme::text().into()
                    },
                ))
                .on_click(act(handle, action))
        };
        let controls = div()
            .flex()
            .gap_2()
            .child(wide(
                "panel-camera",
                Icon::Video,
                camera,
                Action::ToggleCamera,
            ))
            .child(wide(
                "panel-screen",
                Icon::Screen,
                sharing,
                Action::ToggleScreenShare,
            ));
        let line = div().flex().items_center().gap_2();
        Some(
            div()
                .flex_shrink_0()
                .px_2()
                .py_2()
                .flex()
                .flex_col()
                .gap_2()
                .bg(theme::bg_user_panel())
                .border_b_1()
                .border_color(theme::divider())
                .child(
                    line.child(icon(Icon::Signal, 18.0, color))
                        .child(
                            div()
                                .id("open-call")
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .cursor_pointer()
                                .on_click(act(handle, Action::OpenCall))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .text_sm()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(color)
                                        .child(label)
                                        .children(
                                            voice.encrypted.then(|| icon(Icon::Lock, 12.0, color)),
                                        )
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
                        )),
                )
                .child(controls)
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
                    .map_or_else(|| t("Someone").to_owned(), dm_name);
                div()
                    .w(px(320.0))
                    .p_3()
                    .flex()
                    .items_center()
                    .gap_3()
                    .rounded_lg()
                    .bg(theme::bg_floating())
                    .border_1()
                    .border_color(theme::divider())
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
                                    .child(t("Incoming call…")),
                            ),
                    )
                    .child(
                        button(("accept-call", channel.0), t("Join"), theme::online())
                            .on_click(act(handle, Action::Call(channel))),
                    )
                    .child(
                        button(
                            ("decline-call", channel.0),
                            t("Ignore"),
                            theme::bg_selected(),
                        )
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
                t("System default").into(),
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
            .child(heading(t("MICROPHONE")))
            .child(devices(
                true,
                known.map(|devices| &devices.inputs),
                &settings.input_device,
            ))
            .child(heading(t("SPEAKERS")))
            .child(devices(
                false,
                known.map(|devices| &devices.outputs),
                &settings.output_device,
            ))
            .child(heading(t("LEVELS")))
            .child(row(
                t("Input volume"),
                t("How loud your microphone is for everyone else."),
                stepper(
                    "input-volume",
                    format!("{:.0}%", settings.input_volume * 100.0).into(),
                    Action::AdjustInputVolume(-1),
                    Action::AdjustInputVolume(1),
                ),
            ))
            .child(row(
                t("Output volume"),
                t("How loud everyone else is."),
                stepper(
                    "volume",
                    format!("{:.0}%", settings.output_volume * 100.0).into(),
                    Action::AdjustVolume(-1),
                    Action::AdjustVolume(1),
                ),
            ))
            .child(row(
                t("Microphone sensitivity"),
                t("Sound quieter than this is not transmitted. Lower it if your voice cuts out."),
                stepper(
                    "sensitivity",
                    format!("{:.0} dB", settings.input_sensitivity_db).into(),
                    Action::AdjustSensitivity(-1),
                    Action::AdjustSensitivity(1),
                ),
            ))
            .child(super::settings::toggle(
                handle,
                t("Noise suppression"),
                t("Takes fans, hum and other steady background noise out of your microphone."),
                settings.noise_suppression,
                super::Setting::NoiseSuppression,
            ))
            .children(self.voice.as_ref().map(|voice| {
                let line = if voice.encrypted {
                    t("This call is end-to-end encrypted.")
                } else {
                    t("This call is encrypted in transit, but not end-to-end.")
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

/// What a moderator does to someone in a voice channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum VoiceChange {
    Mute(bool),
    Deafen(bool),
    Move(Id),
    Disconnect,
}

impl VoiceChange {
    /// The change as the request to edit a member carries it.
    pub(crate) fn patch(self) -> serde_json::Value {
        use serde_json::json;
        match self {
            Self::Mute(on) => json!({"mute": on}),
            Self::Deafen(on) => json!({"deaf": on}),
            Self::Move(channel) => json!({"channel_id": channel.to_string()}),
            Self::Disconnect => json!({"channel_id": null}),
        }
    }
}

/// The loudness steps offered for one person, in percent.
const USER_VOLUMES: [u16; 8] = [0, 25, 50, 75, 100, 125, 150, 200];

impl AppView {
    /// How loud someone is played in calls, in percent, leaving aside
    /// whether they are silenced.
    fn user_volume_percent(&self, user: Id) -> u16 {
        let volume = self.settings.user_volumes.get(&user.0).copied();
        (volume.unwrap_or(1.0) * 100.0).round() as u16
    }

    pub(super) fn toggle_user_mute(&mut self, user: Id) {
        let muted = &mut self.settings.muted_users;
        match muted.iter().position(|id| *id == user.0) {
            Some(index) => {
                muted.remove(index);
            }
            None => muted.push(user.0),
        }
        self.send_voice_prefs();
    }

    pub(super) fn set_user_volume(&mut self, user: Id, percent: u16) {
        let percent = percent.min(200);
        if percent == 100 {
            self.settings.user_volumes.remove(&user.0);
        } else {
            let volume = f32::from(percent) / 100.0;
            self.settings.user_volumes.insert(user.0, volume);
        }
        self.send_voice_prefs();
    }

    /// The menu of someone in a voice channel of the open server.
    pub(super) fn voice_user_menu(&self, user: Id) -> Vec<MenuItem> {
        use rustcord_proto::model::Permissions;
        let mut items = vec![
            MenuItem::new(t("Profile"), Action::ShowOverlayProfile(user)).icon(Icon::UserCircle),
        ];
        let own = self.store.me().is_some_and(|me| me.id == user);
        if !own {
            items.push(MenuItem::new(t("Message"), Action::OpenDm(user)).icon(Icon::Message));
            let muted = self.settings.muted_users.contains(&user.0);
            items.push(
                MenuItem::new(
                    if muted {
                        t("Unmute for me")
                    } else {
                        t("Mute for me")
                    },
                    Action::ToggleUserMute(user),
                )
                .icon(if muted { Icon::Mic } else { Icon::MicOff }),
            );
            items.push(
                MenuItem::new(
                    fill(
                        t("User volume: {percent}%"),
                        &[("percent", &self.user_volume_percent(user))],
                    ),
                    Action::AskUserVolume(user),
                )
                .icon(Icon::Volume),
            );
        }
        let state = self
            .selected_guild
            .and_then(|guild| Some((guild, self.store.voice_state(Some(guild), user)?)));
        if let Some((guild, state)) = state
            && let Some(channel) = state.channel_id
        {
            let may = |needed| self.store.may(guild, Some(channel), needed);
            let edit = |change| Action::EditVoice {
                guild,
                user,
                change,
            };
            if may(Permissions::MUTE_MEMBERS) {
                items.push(
                    MenuItem::new(
                        if state.mute {
                            t("Remove server mute")
                        } else {
                            t("Server mute")
                        },
                        edit(VoiceChange::Mute(!state.mute)),
                    )
                    .icon(Icon::MicOff),
                );
            }
            if may(Permissions::DEAFEN_MEMBERS) {
                items.push(
                    MenuItem::new(
                        if state.deaf {
                            t("Remove server deafen")
                        } else {
                            t("Server deafen")
                        },
                        edit(VoiceChange::Deafen(!state.deaf)),
                    )
                    .icon(Icon::HeadphonesOff),
                );
            }
            if may(Permissions::MOVE_MEMBERS) {
                items.push(
                    MenuItem::new(t("Move to…"), Action::AskMoveUser { guild, user })
                        .icon(Icon::Forward),
                );
                items.push(
                    MenuItem::new(t("Disconnect"), edit(VoiceChange::Disconnect))
                        .icon(Icon::PhoneOff)
                        .danger(),
                );
            }
        }
        items.push(
            MenuItem::new(t("Copy user ID"), Action::CopyText(user.to_string().into()))
                .icon(Icon::IdCard),
        );
        items
    }

    pub(super) fn render_user_volume(&self, handle: &Handle, user: Id) -> Div {
        let name: SharedString = self
            .store
            .display_name(self.selected_guild, user)
            .unwrap_or_default()
            .to_owned()
            .into();
        let chosen = self.user_volume_percent(user);
        super::settings::dialog(handle, t("User Volume"), name)
            .child(
                div()
                    .pt_2()
                    .text_xs()
                    .text_color(theme::text_muted())
                    .child(t(
                        "How loud you hear this person in calls. Only you are affected.",
                    )),
            )
            .child(
                div()
                    .pt_3()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .children(USER_VOLUMES.iter().map(|percent| {
                        let percent = *percent;
                        let on = chosen == percent;
                        div()
                            .id(("user-volume", usize::from(percent)))
                            .h(px(32.0))
                            .px_3()
                            .flex()
                            .items_center()
                            .rounded_lg()
                            .cursor_pointer()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .border_1()
                            .border_color(if on {
                                theme::accent()
                            } else {
                                theme::divider()
                            })
                            .bg(if on {
                                theme::mention_bg()
                            } else {
                                theme::bg_button()
                            })
                            .text_color(theme::text_bright())
                            .child(format!("{percent}%"))
                            .on_click(act(handle, Action::SetUserVolume { user, percent }))
                    })),
            )
            .child(div().pt_2())
            .into()
    }

    pub(super) fn render_move_user(&self, handle: &Handle, guild: Id, user: Id) -> Div {
        use rustcord_proto::model::Permissions;
        let name: SharedString = self
            .store
            .display_name(Some(guild), user)
            .unwrap_or_default()
            .to_owned()
            .into();
        let now = self
            .store
            .voice_state(Some(guild), user)
            .and_then(|state| state.channel_id);
        let mut channels: Vec<_> = self
            .store
            .channels_in(guild)
            .into_iter()
            .filter(|channel| channel.kind.is_voice() && Some(channel.id) != now)
            .filter(|channel| {
                self.store
                    .may(guild, Some(channel.id), Permissions::MOVE_MEMBERS)
            })
            .collect();
        channels.sort_by_key(|channel| channel.position);
        let mut body = super::settings::dialog(handle, t("Move To"), name).child(div().pt_2());
        if channels.is_empty() {
            body = body.child(
                div()
                    .py_4()
                    .text_sm()
                    .text_color(theme::text_muted())
                    .child(t("There is no other voice channel to move to.")),
            );
        }
        for channel in channels {
            let id = channel.id;
            body = body.child(
                div()
                    .id(("move-to", id.0))
                    .h(px(40.0))
                    .px_3()
                    .flex()
                    .items_center()
                    .gap_2()
                    .rounded_md()
                    .cursor_pointer()
                    .text_color(theme::text_bright())
                    .hover(|style| style.bg(theme::bg_hover()))
                    .child(icon(Icon::Volume, 18.0, theme::text_muted()))
                    .child(channel.name.clone().unwrap_or_default())
                    .on_click(act(
                        handle,
                        Action::EditVoice {
                            guild,
                            user,
                            change: VoiceChange::Move(id),
                        },
                    )),
            );
        }
        body.into()
    }
}
