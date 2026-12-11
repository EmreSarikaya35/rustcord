//! Decides when to open and close voice connections.
//!
//! Joining a call takes two answers from the main gateway: the client's own
//! voice state, which carries the session id, and the voice server to talk
//! to. This module collects them and reacts to moves, kicks and server
//! changes. It does no I/O itself: every input returns the effects to carry
//! out, which keeps the rules testable.

use std::collections::HashMap;

use rustcord_proto::Id;
use rustcord_proto::gateway::{Event, Outgoing, StreamKey};
use rustcord_voice::{EndReason, VoiceParams};

/// How often a lost voice session is joined again before giving up.
const MAX_REJOINS: u32 = 3;

#[derive(Clone, Debug, PartialEq)]
pub struct VoicePrefs {
    pub input_device: Option<String>,
    pub output_device: Option<String>,
    pub output_volume: f32,
    pub input_volume: f32,
    pub threshold_db: f32,
    /// How loud single people are played, by user id.
    pub user_gains: std::collections::HashMap<u64, f32>,
    pub noise_suppression: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Target {
    /// `None` for a call in a private channel.
    pub guild: Option<Id>,
    pub channel: Id,
}

// Effects are made and consumed at once, a handful per call; boxing the
// gateway frame would buy nothing.
#[allow(clippy::large_enum_variant)]
#[derive(Debug)]
pub enum Effect {
    /// Send a frame over the main gateway.
    Send(Outgoing),
    /// Open a voice connection, replacing any open one.
    Connect(Box<VoiceParams>),
    /// Close the open voice connection, if any.
    Hangup,
    /// Tell the UI which call is being joined.
    Joining(Target),
    /// Tell the UI the call is over.
    Ended(EndReason),
    /// The voice server let go of the client without the gateway saying
    /// why yet. Call `on_wait_over` in a few seconds.
    Wait,
    /// Open the connection of a shared screen: to watch it, or, when it is
    /// the user's `own`, to send it.
    StreamConnect {
        key: StreamKey,
        own: bool,
        params: Box<VoiceParams>,
    },
    /// Close the connection of a shared screen, if it is open.
    StreamHangup(StreamKey),
    /// Tell the UI a shared screen is no longer watched or sent.
    StreamEnded {
        key: StreamKey,
        /// Why, in Discord's words; empty when the user ended it.
        reason: String,
    },
}

/// A shared screen the client watches or sends.
#[derive(Default)]
struct Stream {
    /// Stands in for the server id on the stream's connection.
    rtc_server_id: Option<Id>,
    /// Endpoint and token of the stream's server.
    server: Option<(String, String)>,
    connected: bool,
}

pub struct Coordinator {
    me: Option<Id>,
    /// The id of the main gateway session; voice states carry the id of the
    /// session that is in the call.
    gateway_session: Option<String>,
    target: Option<Target>,
    session_id: Option<String>,
    /// Endpoint and token of the voice server.
    server: Option<(String, String)>,
    connected: bool,
    muted: bool,
    deafened: bool,
    rejoins: u32,
    /// Leaves this client sent itself and whose echo is still to come.
    own_leaves: u32,
    /// Set while waiting for the gateway to explain a removal.
    waiting: bool,
    /// Whether the camera is on, which the others see in the voice state.
    camera: bool,
    streams: HashMap<StreamKey, Stream>,
    gate: MicGate,
    pub prefs: VoicePrefs,
}

/// What held keys do to the microphone, without the others seeing the user
/// as muted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MicGate {
    /// Nothing is sent: push to talk is in use and its key is up, or the
    /// push to mute key is down.
    pub closed: bool,
    /// Everything is sent, however quiet: the push to talk key is down.
    pub open: bool,
}

impl Coordinator {
    pub fn new(prefs: VoicePrefs) -> Self {
        Self {
            me: None,
            gateway_session: None,
            target: None,
            session_id: None,
            server: None,
            connected: false,
            muted: false,
            deafened: false,
            rejoins: 0,
            own_leaves: 0,
            waiting: false,
            camera: false,
            streams: HashMap::new(),
            gate: MicGate::default(),
            prefs,
        }
    }

    pub fn set_gate(&mut self, gate: MicGate) {
        self.gate = gate;
    }

    /// Whether the microphone is kept from sending.
    pub fn mic_muted(&self) -> bool {
        self.muted || self.deafened || self.gate.closed
    }

    /// How loud the microphone must be to send.
    pub fn mic_threshold_db(&self) -> f32 {
        if self.gate.open {
            f32::NEG_INFINITY
        } else {
            self.prefs.threshold_db
        }
    }

    fn state_frame(&self, target: Option<Target>, guild: Option<Id>) -> Effect {
        Effect::Send(Outgoing::UpdateVoiceState {
            guild_id: guild,
            channel_id: target.map(|target| target.channel),
            self_mute: self.muted || self.deafened,
            self_deaf: self.deafened,
            self_video: self.camera && target.is_some(),
        })
    }

    /// Closes the call's connection and everything that hangs on it.
    fn hangup(&mut self) -> Vec<Effect> {
        self.session_id = None;
        self.server = None;
        let mut effects = self.end_streams("");
        if std::mem::take(&mut self.connected) {
            effects.push(Effect::Hangup);
        }
        effects
    }

    /// Shared screens live inside a call: without it they all end.
    fn end_streams(&mut self, reason: &str) -> Vec<Effect> {
        self.camera = false;
        let mut keys: Vec<StreamKey> = self.streams.drain().map(|(key, _)| key).collect();
        keys.sort_by_key(|key| key.user_id);
        keys.into_iter()
            .flat_map(|key| {
                [
                    Effect::StreamHangup(key),
                    Effect::StreamEnded {
                        key,
                        reason: reason.to_owned(),
                    },
                ]
            })
            .collect()
    }

    /// The logged-in user, once the gateway said who that is.
    pub fn me(&self) -> Option<Id> {
        self.me
    }

    /// The key of `user`'s shared screen in the call the client is in.
    pub fn stream_key(&self, user: Id) -> Option<StreamKey> {
        let target = self.target?;
        Some(StreamKey {
            guild_id: target.guild,
            channel_id: target.channel,
            user_id: user,
        })
    }

    /// Turns the camera on or off. Only possible inside a call.
    pub fn set_camera(&mut self, on: bool) -> Vec<Effect> {
        let Some(target) = self.target else {
            return Vec::new();
        };
        if self.camera == on {
            return Vec::new();
        }
        self.camera = on;
        vec![self.state_frame(Some(target), target.guild)]
    }

    /// Starts watching the screen `user` shares in the call the client is in.
    pub fn watch(&mut self, user: Id) -> Vec<Effect> {
        let Some(key) = self.stream_key(user).filter(|_| self.connected) else {
            return Vec::new();
        };
        if Some(user) == self.me || self.streams.contains_key(&key) {
            return Vec::new();
        }
        self.streams.insert(key, Stream::default());
        vec![Effect::Send(Outgoing::StreamWatch {
            stream_key: key.to_string(),
        })]
    }

    /// Starts sharing the user's own screen in the call the client is in.
    pub fn share(&mut self) -> Vec<Effect> {
        let (Some(target), Some(me)) = (self.target.filter(|_| self.connected), self.me) else {
            return Vec::new();
        };
        let Some(key) = self.stream_key(me) else {
            return Vec::new();
        };
        if self.streams.contains_key(&key) {
            return Vec::new();
        }
        self.streams.insert(key, Stream::default());
        vec![
            Effect::Send(Outgoing::StreamCreate {
                guild_id: target.guild,
                channel_id: target.channel,
            }),
            Effect::Send(Outgoing::StreamSetPaused {
                stream_key: key.to_string(),
                paused: false,
            }),
        ]
    }

    /// Stops watching, or sharing, the screen of `user`.
    pub fn stop_stream(&mut self, user: Id) -> Vec<Effect> {
        let Some(key) = self.stream_key(user) else {
            return Vec::new();
        };
        if self.streams.remove(&key).is_none() {
            return Vec::new();
        }
        vec![
            Effect::Send(Outgoing::StreamDelete {
                stream_key: key.to_string(),
            }),
            Effect::StreamHangup(key),
            Effect::StreamEnded {
                key,
                reason: String::new(),
            },
        ]
    }

    /// The connection of a shared screen ended by itself.
    pub fn on_stream_ended(&mut self, key: StreamKey, reason: &EndReason) -> Vec<Effect> {
        if self.streams.remove(&key).is_none() {
            return Vec::new();
        }
        let reason = match reason {
            EndReason::Left => String::new(),
            EndReason::Removed => "stream_ended".to_owned(),
            EndReason::SessionLost => "connection lost".to_owned(),
            EndReason::Failed(reason) => reason.clone(),
        };
        vec![
            Effect::Send(Outgoing::StreamDelete {
                stream_key: key.to_string(),
            }),
            Effect::StreamEnded { key, reason },
        ]
    }

    fn try_connect_stream(&mut self, key: StreamKey) -> Option<Effect> {
        let me = self.me?;
        let session_id = self.session_id.clone()?;
        let stream = self.streams.get_mut(&key)?;
        if stream.connected {
            return None;
        }
        let rtc_server_id = stream.rtc_server_id?;
        let (endpoint, token) = stream.server.clone()?;
        stream.connected = true;
        let own = key.user_id == me;
        Some(Effect::StreamConnect {
            key,
            own,
            params: Box::new(VoiceParams {
                endpoint,
                server_id: rtc_server_id,
                // The encryption group of a stream is named after the id
                // before its server id.
                channel_id: Id(rtc_server_id.0.saturating_sub(1)),
                user_id: me,
                session_id,
                token: token.into(),
                input_device: None,
                output_device: self.prefs.output_device.clone(),
                muted: true,
                deafened: self.deafened,
                threshold_db: self.prefs.threshold_db,
                output_volume: self.prefs.output_volume,
                input_volume: self.prefs.input_volume,
                listen_only: true,
                want_video: !own,
            }),
        })
    }

    pub fn join(&mut self, target: Target) -> Vec<Effect> {
        if self.target == Some(target) {
            return Vec::new();
        }
        let mut effects = self.hangup();
        self.target = Some(target);
        self.rejoins = 0;
        self.own_leaves = 0;
        self.waiting = false;
        effects.push(self.state_frame(Some(target), target.guild));
        effects.push(Effect::Joining(target));
        effects
    }

    pub fn leave(&mut self) -> Vec<Effect> {
        let Some(target) = self.target.take() else {
            return Vec::new();
        };
        self.waiting = false;
        let mut effects = self.hangup();
        effects.push(self.state_frame(None, target.guild));
        effects.push(Effect::Ended(EndReason::Left));
        effects
    }

    /// The user muted or deafened themselves; others see it at once.
    pub fn set_flags(&mut self, muted: bool, deafened: bool) -> Vec<Effect> {
        self.muted = muted;
        self.deafened = deafened;
        match self.target {
            Some(target) => vec![self.state_frame(Some(target), target.guild)],
            None => Vec::new(),
        }
    }

    pub fn on_gateway(&mut self, event: &Event) -> Vec<Effect> {
        match event {
            Event::Ready(ready) => {
                self.me = Some(ready.user.id);
                self.gateway_session = Some(ready.session_id.clone());
                // A new gateway session starts outside every call: join again.
                let Some(target) = self.target else {
                    return Vec::new();
                };
                let mut effects = self.hangup();
                effects.push(self.state_frame(Some(target), target.guild));
                effects
            }
            Event::VoiceStateUpdate { state, .. } if Some(state.user_id) == self.me => {
                let Some(target) = self.target else {
                    return Vec::new();
                };
                if state.guild_id != target.guild {
                    // The goodbye of the server a call was just moved away
                    // from, or news about another device of the account.
                    return Vec::new();
                }
                if state.channel_id.is_none() && self.own_leaves > 0 {
                    // The echo of a leave this client sent to join anew.
                    self.own_leaves -= 1;
                    return Vec::new();
                }
                let elsewhere = self
                    .gateway_session
                    .as_ref()
                    .is_some_and(|own| *own != state.session_id);
                let Some(channel) = state.channel_id.filter(|_| !elsewhere) else {
                    // Disconnected by someone, or the account joined from
                    // another device, which takes the call over.
                    self.target = None;
                    self.waiting = false;
                    let mut effects = self.hangup();
                    effects.push(Effect::Ended(EndReason::Removed));
                    return effects;
                };
                let mut effects = Vec::new();
                if channel != target.channel {
                    // Moved to another channel; its server follows.
                    let moved = Target {
                        guild: target.guild,
                        channel,
                    };
                    self.target = Some(moved);
                    effects.push(Effect::Joining(moved));
                }
                self.session_id = Some(state.session_id.clone());
                effects.extend(self.try_connect());
                effects
            }
            Event::VoiceServerUpdate(server) => {
                let Some(target) = self.target else {
                    return Vec::new();
                };
                let ours = match target.guild {
                    Some(guild) => server.guild_id == Some(guild),
                    None => server.guild_id.is_none() && server.channel_id == Some(target.channel),
                };
                if !ours {
                    return Vec::new();
                }
                // Any open connection points at the old server.
                let mut effects = self.end_streams("");
                if std::mem::take(&mut self.connected) {
                    effects.push(Effect::Hangup);
                }
                self.server = server
                    .endpoint
                    .clone()
                    .map(|endpoint| (endpoint, server.token.clone()));
                effects.extend(self.try_connect());
                effects
            }
            Event::StreamCreate {
                stream_key,
                rtc_server_id,
                ..
            } => {
                let Some(key) = StreamKey::parse(stream_key) else {
                    return Vec::new();
                };
                let Some(stream) = self.streams.get_mut(&key) else {
                    return Vec::new();
                };
                stream.rtc_server_id = Some(*rtc_server_id);
                self.try_connect_stream(key).into_iter().collect()
            }
            Event::StreamServerUpdate(server) => {
                let Some(key) = StreamKey::parse(&server.stream_key) else {
                    return Vec::new();
                };
                let Some(stream) = self.streams.get_mut(&key) else {
                    return Vec::new();
                };
                let mut effects = Vec::new();
                if std::mem::take(&mut stream.connected) {
                    // The stream moved to another server.
                    effects.push(Effect::StreamHangup(key));
                }
                stream.server = server
                    .endpoint
                    .clone()
                    .map(|endpoint| (endpoint, server.token.clone()));
                effects.extend(self.try_connect_stream(key));
                effects
            }
            Event::StreamDelete { stream_key, reason } => {
                let Some(key) = StreamKey::parse(stream_key) else {
                    return Vec::new();
                };
                if self.streams.remove(&key).is_none() {
                    return Vec::new();
                }
                vec![
                    Effect::StreamHangup(key),
                    Effect::StreamEnded {
                        key,
                        reason: reason.clone(),
                    },
                ]
            }
            _ => Vec::new(),
        }
    }

    fn try_connect(&mut self) -> Option<Effect> {
        if self.connected {
            return None;
        }
        let (target, me) = (self.target?, self.me?);
        let session_id = self.session_id.clone()?;
        let (endpoint, token) = self.server.clone()?;
        self.connected = true;
        self.waiting = false;
        Some(Effect::Connect(Box::new(VoiceParams {
            endpoint,
            server_id: target.guild.unwrap_or(target.channel),
            channel_id: target.channel,
            user_id: me,
            session_id,
            token: token.into(),
            input_device: self.prefs.input_device.clone(),
            output_device: self.prefs.output_device.clone(),
            muted: self.mic_muted(),
            deafened: self.deafened,
            threshold_db: self.mic_threshold_db(),
            output_volume: self.prefs.output_volume,
            input_volume: self.prefs.input_volume,
            listen_only: false,
            want_video: false,
        })))
    }

    /// Media flows: earlier trouble is forgotten.
    pub fn on_connected(&mut self) {
        self.rejoins = 0;
    }

    /// The open voice connection ended by itself.
    pub fn on_ended(&mut self, reason: EndReason) -> Vec<Effect> {
        self.connected = false;
        let mut effects = self.end_streams("");
        effects.extend(self.after_ended(reason));
        effects
    }

    fn after_ended(&mut self, reason: EndReason) -> Vec<Effect> {
        let Some(target) = self.target else {
            return Vec::new();
        };
        if reason == EndReason::SessionLost && self.rejoins < MAX_REJOINS {
            self.rejoins += 1;
            self.session_id = None;
            self.server = None;
            self.own_leaves += 1;
            // Leaving and joining makes the gateway hand out a new session.
            return vec![
                self.state_frame(None, target.guild),
                self.state_frame(Some(target), target.guild),
            ];
        }
        self.session_id = None;
        self.server = None;
        if reason == EndReason::Removed {
            // A move to another channel looks like this when the voice
            // server is quicker than the gateway. Give the gateway a moment
            // to say where the user is now before treating it as a kick.
            self.waiting = true;
            return vec![Effect::Wait];
        }
        self.target = None;
        vec![self.state_frame(None, target.guild), Effect::Ended(reason)]
    }

    /// The gateway did not explain a removal in time: the call is over.
    pub fn on_wait_over(&mut self) -> Vec<Effect> {
        if !std::mem::take(&mut self.waiting) || self.connected {
            return Vec::new();
        }
        let Some(target) = self.target.take() else {
            return Vec::new();
        };
        self.session_id = None;
        self.server = None;
        vec![
            self.state_frame(None, target.guild),
            Effect::Ended(EndReason::Removed),
        ]
    }
}

#[cfg(test)]
mod tests {
    use rustcord_proto::gateway::{Ready, VoiceServer};
    use rustcord_proto::model::{User, VoiceState};

    use super::*;

    const GUILD: Target = Target {
        guild: Some(Id(1)),
        channel: Id(10),
    };

    fn coordinator() -> Coordinator {
        let mut coordinator = Coordinator::new(VoicePrefs {
            input_device: None,
            output_device: Some("Speakers".to_owned()),
            output_volume: 0.8,
            input_volume: 1.0,
            threshold_db: -40.0,
            user_gains: std::collections::HashMap::new(),
            noise_suppression: false,
        });
        coordinator.on_gateway(&ready());
        coordinator
    }

    fn ready() -> Event {
        Event::Ready(Box::new(Ready {
            session_id: "gateway".to_owned(),
            user: User {
                id: Id(7),
                ..User::default()
            },
            ..Ready::default()
        }))
    }

    fn state(user: u64, channel: Option<u64>, session: &str) -> Event {
        Event::VoiceStateUpdate {
            state: Box::new(VoiceState {
                guild_id: Some(Id(1)),
                channel_id: channel.map(Id),
                user_id: Id(user),
                session_id: session.to_owned(),
                ..VoiceState::default()
            }),
            member: None,
        }
    }

    fn server(guild: Option<u64>, channel: Option<u64>, endpoint: Option<&str>) -> Event {
        Event::VoiceServerUpdate(VoiceServer {
            guild_id: guild.map(Id),
            channel_id: channel.map(Id),
            token: "secret".to_owned(),
            endpoint: endpoint.map(str::to_owned),
        })
    }

    fn sent(effect: &Effect) -> (Option<Id>, bool, bool) {
        match effect {
            Effect::Send(Outgoing::UpdateVoiceState {
                channel_id,
                self_mute,
                self_deaf,
                ..
            }) => (*channel_id, *self_mute, *self_deaf),
            other => panic!("expected a voice state frame, got {other:?}"),
        }
    }

    #[test]
    fn joining_asks_the_gateway_then_connects_once_both_answers_are_in() {
        let mut voice = coordinator();
        let effects = voice.join(GUILD);
        assert_eq!(sent(&effects[0]), (Some(Id(10)), false, false));
        assert!(matches!(effects[1], Effect::Joining(GUILD)));
        assert!(voice.on_gateway(&state(7, Some(10), "gateway")).is_empty());
        let effects = voice.on_gateway(&server(Some(1), None, Some("voice.example:443")));
        let [Effect::Connect(params)] = effects.as_slice() else {
            panic!("expected a connection, got {effects:?}");
        };
        assert_eq!(params.endpoint, "voice.example:443");
        assert_eq!(
            (params.server_id, params.channel_id, params.user_id),
            (Id(1), Id(10), Id(7))
        );
        assert_eq!(
            (params.session_id.as_str(), params.token.as_str()),
            ("gateway", "secret")
        );
        assert_eq!(params.output_device.as_deref(), Some("Speakers"));
        // Joining the same channel again changes nothing.
        assert!(voice.join(GUILD).is_empty());
    }

    #[test]
    fn the_answers_may_arrive_in_either_order() {
        let mut voice = coordinator();
        voice.join(GUILD);
        assert!(
            voice
                .on_gateway(&server(Some(1), None, Some("voice.example")))
                .is_empty()
        );
        let effects = voice.on_gateway(&state(7, Some(10), "gateway"));
        assert!(matches!(effects.as_slice(), [Effect::Connect(_)]));
    }

    #[test]
    fn a_private_call_is_keyed_by_its_channel() {
        let mut voice = coordinator();
        let call = Target {
            guild: None,
            channel: Id(50),
        };
        voice.join(call);
        voice.on_gateway(&state_in(None, Some(50)));
        assert!(
            voice
                .on_gateway(&server(None, Some(51), Some("other")))
                .is_empty()
        );
        let effects = voice.on_gateway(&server(None, Some(50), Some("voice.example")));
        let [Effect::Connect(params)] = effects.as_slice() else {
            panic!("expected a connection, got {effects:?}");
        };
        assert_eq!(params.server_id, Id(50));
    }

    #[test]
    fn other_peoples_states_and_servers_are_ignored() {
        let mut voice = coordinator();
        assert!(voice.on_gateway(&state(7, Some(10), "gateway")).is_empty());
        voice.join(GUILD);
        assert!(voice.on_gateway(&state(8, Some(10), "theirs")).is_empty());
        assert!(
            voice
                .on_gateway(&server(Some(2), None, Some("elsewhere")))
                .is_empty()
        );
    }

    #[test]
    fn leaving_hangs_up_and_tells_the_gateway() {
        let mut voice = coordinator();
        voice.join(GUILD);
        voice.on_gateway(&state(7, Some(10), "gateway"));
        voice.on_gateway(&server(Some(1), None, Some("voice.example")));
        let effects = voice.leave();
        assert!(matches!(effects[0], Effect::Hangup));
        assert_eq!(sent(&effects[1]), (None, false, false));
        assert!(matches!(effects[2], Effect::Ended(EndReason::Left)));
        assert!(voice.leave().is_empty());
    }

    #[test]
    fn being_disconnected_ends_the_call() {
        let mut voice = coordinator();
        voice.join(GUILD);
        voice.on_gateway(&state(7, Some(10), "gateway"));
        voice.on_gateway(&server(Some(1), None, Some("voice.example")));
        let effects = voice.on_gateway(&state(7, None, "gateway"));
        assert!(matches!(
            effects.as_slice(),
            [Effect::Hangup, Effect::Ended(EndReason::Removed)]
        ));
    }

    #[test]
    fn joining_from_another_device_takes_the_call_over() {
        let mut voice = coordinator();
        voice.join(GUILD);
        voice.on_gateway(&state(7, Some(10), "gateway"));
        voice.on_gateway(&server(Some(1), None, Some("voice.example")));
        let effects = voice.on_gateway(&state(7, Some(10), "phone"));
        assert!(matches!(
            effects.as_slice(),
            [Effect::Hangup, Effect::Ended(EndReason::Removed)]
        ));
    }

    #[test]
    fn being_moved_follows_to_the_new_channel() {
        let mut voice = coordinator();
        voice.join(GUILD);
        voice.on_gateway(&state(7, Some(10), "gateway"));
        voice.on_gateway(&server(Some(1), None, Some("voice.example")));
        let effects = voice.on_gateway(&state(7, Some(11), "gateway"));
        assert!(matches!(
            effects.as_slice(),
            [Effect::Joining(Target {
                channel: Id(11),
                ..
            })]
        ));
        let effects = voice.on_gateway(&server(Some(1), None, Some("voice2.example")));
        let [Effect::Hangup, Effect::Connect(params)] = effects.as_slice() else {
            panic!("expected a new connection, got {effects:?}");
        };
        assert_eq!(
            (params.endpoint.as_str(), params.channel_id),
            ("voice2.example", Id(11))
        );
    }

    #[test]
    fn a_server_without_an_endpoint_waits_for_the_next_one() {
        let mut voice = coordinator();
        voice.join(GUILD);
        voice.on_gateway(&state(7, Some(10), "gateway"));
        assert!(voice.on_gateway(&server(Some(1), None, None)).is_empty());
        let effects = voice.on_gateway(&server(Some(1), None, Some("voice.example")));
        assert!(matches!(effects.as_slice(), [Effect::Connect(_)]));
    }

    #[test]
    fn muting_is_announced_and_deafening_implies_muting() {
        let mut voice = coordinator();
        assert!(voice.set_flags(true, false).is_empty());
        let effects = voice.join(GUILD);
        assert_eq!(sent(&effects[0]), (Some(Id(10)), true, false));
        let effects = voice.set_flags(false, true);
        assert_eq!(sent(&effects[0]), (Some(Id(10)), true, true));
    }

    #[test]
    fn a_lost_session_is_joined_again_a_few_times() {
        let mut voice = coordinator();
        voice.join(GUILD);
        for _ in 0..MAX_REJOINS {
            voice.on_gateway(&state(7, Some(10), "gateway"));
            voice.on_gateway(&server(Some(1), None, Some("voice.example")));
            let effects = voice.on_ended(EndReason::SessionLost);
            assert_eq!(sent(&effects[0]).0, None);
            assert_eq!(sent(&effects[1]).0, Some(Id(10)));
        }
        let effects = voice.on_ended(EndReason::SessionLost);
        assert!(matches!(
            effects.as_slice(),
            [Effect::Send(_), Effect::Ended(EndReason::SessionLost)]
        ));
    }

    #[test]
    fn a_failure_leaves_the_channel() {
        let mut voice = coordinator();
        voice.join(GUILD);
        voice.on_gateway(&state(7, Some(10), "gateway"));
        voice.on_gateway(&server(Some(1), None, Some("voice.example")));
        let effects = voice.on_ended(EndReason::Failed("no route".to_owned()));
        assert_eq!(sent(&effects[0]).0, None);
        assert!(
            matches!(&effects[1], Effect::Ended(EndReason::Failed(reason)) if reason == "no route")
        );
        // The call can be joined afresh afterwards.
        assert_eq!(voice.join(GUILD).len(), 2);
    }

    #[test]
    fn a_new_gateway_session_joins_the_call_again() {
        let mut voice = coordinator();
        voice.join(GUILD);
        voice.on_gateway(&state(7, Some(10), "gateway"));
        voice.on_gateway(&server(Some(1), None, Some("voice.example")));
        let effects = voice.on_gateway(&ready());
        assert!(matches!(effects[0], Effect::Hangup));
        assert_eq!(sent(&effects[1]).0, Some(Id(10)));
    }

    fn connected() -> Coordinator {
        let mut voice = coordinator();
        voice.join(GUILD);
        voice.on_gateway(&state(7, Some(10), "gateway"));
        voice.on_gateway(&server(Some(1), None, Some("voice.example")));
        voice
    }

    fn state_in(guild: Option<u64>, channel: Option<u64>) -> Event {
        Event::VoiceStateUpdate {
            state: Box::new(VoiceState {
                guild_id: guild.map(Id),
                channel_id: channel.map(Id),
                user_id: Id(7),
                session_id: "gateway".to_owned(),
                ..VoiceState::default()
            }),
            member: None,
        }
    }

    #[test]
    fn switching_servers_survives_the_old_servers_goodbye() {
        let mut voice = connected();
        let other = Target {
            guild: Some(Id(2)),
            channel: Id(20),
        };
        voice.join(other);
        // The old server reports that the user left it.
        assert!(voice.on_gateway(&state_in(Some(1), None)).is_empty());
        assert!(voice.on_gateway(&state_in(Some(2), Some(20))).is_empty());
        let effects = voice.on_gateway(&server(Some(2), None, Some("voice2.example")));
        assert!(
            matches!(effects.as_slice(), [Effect::Connect(params)] if params.channel_id == Id(20))
        );
    }

    #[test]
    fn rejoining_after_a_lost_session_survives_its_own_leave() {
        let mut voice = connected();
        voice.on_ended(EndReason::SessionLost);
        // The gateway echoes the leave, then the join.
        assert!(voice.on_gateway(&state_in(Some(1), None)).is_empty());
        assert!(voice.on_gateway(&state_in(Some(1), Some(10))).is_empty());
        let effects = voice.on_gateway(&server(Some(1), None, Some("voice.example")));
        assert!(matches!(effects.as_slice(), [Effect::Connect(_)]));
        // A later leave is a real one again.
        let effects = voice.on_gateway(&state_in(Some(1), None));
        assert!(matches!(
            effects.as_slice(),
            [Effect::Hangup, Effect::Ended(EndReason::Removed)]
        ));
    }

    #[test]
    fn a_move_announced_by_the_voice_server_first_is_followed() {
        let mut voice = connected();
        // The voice server closes before the gateway says where to.
        let effects = voice.on_ended(EndReason::Removed);
        assert!(matches!(effects.as_slice(), [Effect::Wait]), "{effects:?}");
        let effects = voice.on_gateway(&state_in(Some(1), Some(11)));
        assert!(matches!(
            effects.as_slice(),
            [Effect::Joining(Target {
                channel: Id(11),
                ..
            })]
        ));
        let effects = voice.on_gateway(&server(Some(1), None, Some("voice2.example")));
        assert!(
            matches!(effects.as_slice(), [Effect::Connect(params)] if params.channel_id == Id(11))
        );
        // The wait running out afterwards changes nothing.
        assert!(voice.on_wait_over().is_empty());
    }

    #[test]
    fn a_removal_nobody_explains_ends_the_call_after_the_wait() {
        let mut voice = connected();
        voice.on_ended(EndReason::Removed);
        let effects = voice.on_wait_over();
        assert_eq!(sent(&effects[0]).0, None);
        assert!(matches!(effects[1], Effect::Ended(EndReason::Removed)));
        assert!(voice.on_wait_over().is_empty());
    }

    /// A coordinator inside a connected call in channel 10 of server 1.
    fn in_call() -> Coordinator {
        let mut voice = coordinator();
        voice.join(GUILD);
        voice.on_gateway(&state(7, Some(10), "gateway"));
        voice.on_gateway(&server(Some(1), None, Some("voice.example")));
        voice
    }

    fn key(user: u64) -> StreamKey {
        StreamKey {
            guild_id: Some(Id(1)),
            channel_id: Id(10),
            user_id: Id(user),
        }
    }

    fn stream_created(user: u64) -> Event {
        Event::StreamCreate {
            stream_key: key(user).to_string(),
            rtc_server_id: Id(900),
            paused: false,
        }
    }

    fn stream_server(user: u64, endpoint: &str) -> Event {
        Event::StreamServerUpdate(rustcord_proto::gateway::StreamServer {
            stream_key: key(user).to_string(),
            token: "stream-secret".to_owned(),
            endpoint: Some(endpoint.to_owned()),
        })
    }

    #[test]
    fn the_camera_shows_in_the_voice_state_and_only_inside_a_call() {
        let mut voice = coordinator();
        assert!(voice.set_camera(true).is_empty());
        let mut voice = in_call();
        let effects = voice.set_camera(true);
        assert!(matches!(
            effects.as_slice(),
            [Effect::Send(Outgoing::UpdateVoiceState {
                self_video: true,
                channel_id: Some(Id(10)),
                ..
            })]
        ));
        assert!(voice.set_camera(true).is_empty());
        // Muting keeps the camera on.
        assert!(matches!(
            voice.set_flags(true, false).as_slice(),
            [Effect::Send(Outgoing::UpdateVoiceState {
                self_video: true,
                ..
            })]
        ));
        // Leaving turns it off.
        let effects = voice.leave();
        assert!(effects.iter().any(|effect| matches!(
            effect,
            Effect::Send(Outgoing::UpdateVoiceState {
                self_video: false,
                channel_id: None,
                ..
            })
        )));
    }

    #[test]
    fn watching_a_screen_asks_the_gateway_then_connects_to_its_server() {
        let mut voice = in_call();
        let effects = voice.watch(Id(6));
        assert!(matches!(
            effects.as_slice(),
            [Effect::Send(Outgoing::StreamWatch { stream_key })] if stream_key == "guild:1:10:6"
        ));
        // Asking twice changes nothing.
        assert!(voice.watch(Id(6)).is_empty());
        assert!(voice.on_gateway(&stream_created(6)).is_empty());
        let effects = voice.on_gateway(&stream_server(6, "stream.example:443"));
        let [
            Effect::StreamConnect {
                key: got,
                own,
                params,
            },
        ] = effects.as_slice()
        else {
            panic!("expected a stream connection, got {effects:?}");
        };
        assert_eq!((*got, *own), (key(6), false));
        assert_eq!(params.endpoint, "stream.example:443");
        assert_eq!((params.server_id, params.channel_id), (Id(900), Id(899)));
        assert_eq!(
            (params.session_id.as_str(), params.token.as_str()),
            ("gateway", "stream-secret")
        );
        assert!(params.listen_only && params.want_video);
        assert_eq!(params.output_device.as_deref(), Some("Speakers"));
    }

    #[test]
    fn streams_nobody_asked_for_are_ignored() {
        let mut voice = in_call();
        assert!(voice.on_gateway(&stream_created(6)).is_empty());
        assert!(
            voice
                .on_gateway(&stream_server(6, "stream.example"))
                .is_empty()
        );
        // Outside a call there is nothing to watch.
        let mut voice = coordinator();
        assert!(voice.watch(Id(6)).is_empty());
        assert!(voice.share().is_empty());
        // One does not watch oneself.
        let mut voice = in_call();
        assert!(voice.watch(Id(7)).is_empty());
    }

    #[test]
    fn sharing_the_own_screen_creates_a_stream_that_only_sends() {
        let mut voice = in_call();
        let effects = voice.share();
        assert!(matches!(
            effects.as_slice(),
            [
                Effect::Send(Outgoing::StreamCreate {
                    guild_id: Some(Id(1)),
                    channel_id: Id(10)
                }),
                Effect::Send(Outgoing::StreamSetPaused { paused: false, .. })
            ]
        ));
        assert!(voice.share().is_empty());
        voice.on_gateway(&stream_server(7, "stream.example"));
        let effects = voice.on_gateway(&stream_created(7));
        let [
            Effect::StreamConnect {
                own: true, params, ..
            },
        ] = effects.as_slice()
        else {
            panic!("expected the own stream to connect, got {effects:?}");
        };
        assert!(params.listen_only && !params.want_video);

        let effects = voice.stop_stream(Id(7));
        assert!(matches!(
            effects.as_slice(),
            [
                Effect::Send(Outgoing::StreamDelete { stream_key }),
                Effect::StreamHangup(_),
                Effect::StreamEnded { reason, .. }
            ] if stream_key == "guild:1:10:7" && reason.is_empty()
        ));
        assert!(voice.stop_stream(Id(7)).is_empty());
    }

    #[test]
    fn a_stream_that_ends_is_closed_and_reported_with_its_reason() {
        let mut voice = in_call();
        voice.watch(Id(6));
        voice.on_gateway(&stream_created(6));
        voice.on_gateway(&stream_server(6, "stream.example"));
        let effects = voice.on_gateway(&Event::StreamDelete {
            stream_key: key(6).to_string(),
            reason: "stream_ended".to_owned(),
        });
        assert!(matches!(
            effects.as_slice(),
            [Effect::StreamHangup(_), Effect::StreamEnded { reason, .. }] if reason == "stream_ended"
        ));
        // It can be watched again later.
        assert_eq!(voice.watch(Id(6)).len(), 1);
        // A connection that fails on its own tells the gateway to let go.
        voice.on_gateway(&stream_created(6));
        voice.on_gateway(&stream_server(6, "stream.example"));
        let effects = voice.on_stream_ended(key(6), &EndReason::Failed("no route".to_owned()));
        assert!(matches!(
            effects.as_slice(),
            [Effect::Send(Outgoing::StreamDelete { .. }), Effect::StreamEnded { reason, .. }] if reason == "no route"
        ));
    }

    #[test]
    fn leaving_the_call_ends_every_stream() {
        let mut voice = in_call();
        voice.watch(Id(6));
        voice.share();
        let effects = voice.leave();
        let hung_up: Vec<Id> = effects
            .iter()
            .filter_map(|effect| match effect {
                Effect::StreamHangup(key) => Some(key.user_id),
                _ => None,
            })
            .collect();
        assert_eq!(hung_up, [Id(6), Id(7)]);
        assert!(
            effects
                .iter()
                .any(|effect| matches!(effect, Effect::Hangup))
        );
        // And so does losing the call's own connection.
        let mut voice = in_call();
        voice.watch(Id(6));
        let effects = voice.on_ended(EndReason::Failed("gone".to_owned()));
        assert!(matches!(effects[0], Effect::StreamHangup(_)));
    }

    #[test]
    fn a_stream_that_moves_servers_is_reconnected() {
        let mut voice = in_call();
        voice.watch(Id(6));
        voice.on_gateway(&stream_created(6));
        voice.on_gateway(&stream_server(6, "one.example"));
        let effects = voice.on_gateway(&stream_server(6, "two.example"));
        assert!(matches!(
            effects.as_slice(),
            [Effect::StreamHangup(_), Effect::StreamConnect { params, .. }] if params.endpoint == "two.example"
        ));
    }
}
