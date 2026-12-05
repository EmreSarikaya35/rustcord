//! Decides when to open and close voice connections.
//!
//! Joining a call takes two answers from the main gateway: the client's own
//! voice state, which carries the session id, and the voice server to talk
//! to. This module collects them and reacts to moves, kicks and server
//! changes. It does no I/O itself: every input returns the effects to carry
//! out, which keeps the rules testable.

use rustcord_proto::Id;
use rustcord_proto::gateway::{Event, Outgoing};
use rustcord_voice::{EndReason, VoiceParams};

/// How often a lost voice session is joined again before giving up.
const MAX_REJOINS: u32 = 3;

#[derive(Clone, Debug, PartialEq)]
pub struct VoicePrefs {
    pub input_device: Option<String>,
    pub output_device: Option<String>,
    pub output_volume: f32,
    pub threshold_db: f32,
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
    pub prefs: VoicePrefs,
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
            prefs,
        }
    }

    fn state_frame(&self, target: Option<Target>, guild: Option<Id>) -> Effect {
        Effect::Send(Outgoing::UpdateVoiceState {
            guild_id: guild,
            channel_id: target.map(|target| target.channel),
            self_mute: self.muted || self.deafened,
            self_deaf: self.deafened,
            self_video: false,
        })
    }

    fn hangup(&mut self) -> Option<Effect> {
        self.session_id = None;
        self.server = None;
        std::mem::take(&mut self.connected).then_some(Effect::Hangup)
    }

    pub fn join(&mut self, target: Target) -> Vec<Effect> {
        if self.target == Some(target) {
            return Vec::new();
        }
        let mut effects: Vec<Effect> = self.hangup().into_iter().collect();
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
        let mut effects: Vec<Effect> = self.hangup().into_iter().collect();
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
                let mut effects: Vec<Effect> = self.hangup().into_iter().collect();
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
                    let mut effects: Vec<Effect> = self.hangup().into_iter().collect();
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
                let mut effects: Vec<Effect> = Vec::new();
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
            muted: self.muted || self.deafened,
            deafened: self.deafened,
            threshold_db: self.prefs.threshold_db,
            output_volume: self.prefs.output_volume,
        })))
    }

    /// Media flows: earlier trouble is forgotten.
    pub fn on_connected(&mut self) {
        self.rejoins = 0;
    }

    /// The open voice connection ended by itself.
    pub fn on_ended(&mut self, reason: EndReason) -> Vec<Effect> {
        self.connected = false;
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
            threshold_db: -40.0,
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
}
