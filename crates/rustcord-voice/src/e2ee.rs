//! End-to-end encryption of a call (the DAVE protocol).
//!
//! The voice server drives an MLS group through the gateway; this module
//! answers its messages and encrypts and decrypts media frames with the
//! group's keys. It does no I/O: each handler returns what to send back.

use std::collections::{HashMap, HashSet};
use std::num::NonZeroU16;

use davey::{Codec, DaveSession, MediaType, ProposalsOperationType};

use crate::codec::SILENCE;
use crate::payload::Command;

/// The newest protocol version this client speaks.
pub const MAX_VERSION: u16 = davey::DAVE_PROTOCOL_VERSION;

/// Seconds unencrypted frames stay acceptable after a transition.
const PASSTHROUGH_EXPIRY: u32 = 10;
/// As above while the call is being moved off end-to-end encryption.
const DOWNGRADE_EXPIRY: u32 = 24 * 60 * 60;
/// Frames in a row that may fail to decrypt before the keys are renegotiated.
const FAILURE_TOLERANCE: u32 = 36;

pub struct Dave {
    user_id: u64,
    channel_id: u64,
    version: u16,
    session: Option<DaveSession>,
    /// The members the gateway says are in the call, self included.
    members: HashSet<u64>,
    /// Announced protocol changes by transition id.
    pending: HashMap<u16, u16>,
    last_transition: u16,
    downgraded: bool,
    reinitializing: bool,
    failures: u32,
}

impl Dave {
    pub fn new(user_id: u64, channel_id: u64) -> Self {
        Self {
            user_id,
            channel_id,
            version: 0,
            session: None,
            members: HashSet::from([user_id]),
            pending: HashMap::new(),
            last_transition: 0,
            downgraded: false,
            reinitializing: false,
            failures: 0,
        }
    }

    /// Whether media is end-to-end encrypted right now.
    pub fn is_active(&self) -> bool {
        self.version != 0 && self.session.as_ref().is_some_and(DaveSession::is_ready)
    }

    /// The code both sides of a call can compare to verify its privacy.
    pub fn privacy_code(&self) -> Option<String> {
        self.session
            .as_ref()
            .and_then(|session| session.voice_privacy_code())
            .map(str::to_owned)
    }

    pub fn member_joined(&mut self, user_id: u64) {
        self.members.insert(user_id);
    }

    pub fn member_left(&mut self, user_id: u64) {
        self.members.remove(&user_id);
    }

    /// The session started with this protocol version.
    pub fn on_session_description(&mut self, version: u16) -> Vec<Command> {
        self.version = version.min(MAX_VERSION);
        self.reinit()
    }

    /// Starts over: a fresh key package when encryption is on.
    fn reinit(&mut self) -> Vec<Command> {
        let Some(version) = NonZeroU16::new(self.version) else {
            if let Some(session) = &mut self.session {
                let _ = session.reset();
                session.set_passthrough_mode(true, Some(PASSTHROUGH_EXPIRY));
            }
            return Vec::new();
        };
        let ready = match &mut self.session {
            Some(session) => session
                .reinit(version, self.user_id, self.channel_id, None)
                .is_ok(),
            None => match DaveSession::new(version, self.user_id, self.channel_id, None) {
                Ok(session) => {
                    self.session = Some(session);
                    true
                }
                Err(_) => false,
            },
        };
        if !ready {
            return Vec::new();
        }
        match self.session.as_mut().map(DaveSession::create_key_package) {
            Some(Ok(package)) => vec![Command::KeyPackage(package)],
            _ => Vec::new(),
        }
    }

    pub fn on_external_sender(&mut self, data: &[u8]) {
        if let Some(session) = &mut self.session {
            let _ = session.set_external_sender(data);
        }
    }

    pub fn on_proposals(&mut self, revoke: bool, data: &[u8]) -> Vec<Command> {
        let Some(session) = &mut self.session else {
            return Vec::new();
        };
        let kind = if revoke {
            ProposalsOperationType::REVOKE
        } else {
            ProposalsOperationType::APPEND
        };
        let members: Vec<u64> = self.members.iter().copied().collect();
        match session.process_proposals(kind, data, Some(&members)) {
            Ok(Some(result)) => vec![Command::CommitWelcome {
                commit: result.commit,
                welcome: result.welcome,
            }],
            _ => Vec::new(),
        }
    }

    pub fn on_commit(&mut self, transition_id: u16, commit: &[u8]) -> Vec<Command> {
        let processed = self
            .session
            .as_mut()
            .is_some_and(|session| session.process_commit(commit).is_ok());
        self.after_group_change(transition_id, processed)
    }

    pub fn on_welcome(&mut self, transition_id: u16, welcome: &[u8]) -> Vec<Command> {
        let processed = self
            .session
            .as_mut()
            .is_some_and(|session| session.process_welcome(welcome).is_ok());
        self.after_group_change(transition_id, processed)
    }

    fn after_group_change(&mut self, transition_id: u16, processed: bool) -> Vec<Command> {
        if !processed {
            return self.recover(transition_id);
        }
        if transition_id == 0 {
            self.reinitializing = false;
            self.last_transition = 0;
            return Vec::new();
        }
        self.pending.insert(transition_id, self.version);
        vec![Command::TransitionReady { transition_id }]
    }

    /// Asks the server to remove and re-add this client after a commit or
    /// welcome it could not use.
    fn recover(&mut self, transition_id: u16) -> Vec<Command> {
        if self.reinitializing {
            return Vec::new();
        }
        self.reinitializing = true;
        self.failures = 0;
        let mut commands = vec![Command::InvalidCommitWelcome { transition_id }];
        commands.extend(self.reinit());
        commands
    }

    pub fn on_prepare_transition(&mut self, transition_id: u16, version: u16) -> Vec<Command> {
        self.pending.insert(transition_id, version);
        if transition_id == 0 {
            self.on_execute_transition(0);
            return Vec::new();
        }
        if version == 0
            && let Some(session) = &mut self.session
        {
            session.set_passthrough_mode(true, Some(DOWNGRADE_EXPIRY));
        }
        vec![Command::TransitionReady { transition_id }]
    }

    pub fn on_execute_transition(&mut self, transition_id: u16) {
        let Some(version) = self.pending.remove(&transition_id) else {
            return;
        };
        let previous = std::mem::replace(&mut self.version, version);
        if previous != version && version == 0 {
            self.downgraded = true;
        } else if transition_id > 0 && self.downgraded {
            self.downgraded = false;
            if let Some(session) = &mut self.session {
                session.set_passthrough_mode(true, Some(PASSTHROUGH_EXPIRY));
            }
        }
        self.reinitializing = false;
        self.last_transition = transition_id;
    }

    pub fn on_prepare_epoch(&mut self, epoch: u64, version: u16) -> Vec<Command> {
        if epoch != 1 {
            return Vec::new();
        }
        self.version = version.min(MAX_VERSION);
        self.reinit()
    }

    /// Encrypts an outgoing Opus frame. `None` means the frame cannot be
    /// sent safely and must be dropped.
    pub fn encrypt(&mut self, frame: &[u8]) -> Option<Vec<u8>> {
        if self.version == 0 || frame == SILENCE {
            return Some(frame.to_vec());
        }
        match &mut self.session {
            // Never send clear audio into a call that is meant to be encrypted.
            Some(session) if session.is_ready() => session
                .encrypt_opus(frame)
                .ok()
                .map(|frame| frame.into_owned()),
            _ => None,
        }
    }

    /// Decrypts a frame received from `user_id`. Returns the frame to play
    /// and what to send to the server, which is only ever a request to
    /// renegotiate after repeated failures.
    pub fn decrypt(&mut self, user_id: u64, frame: &[u8]) -> (Option<Vec<u8>>, Vec<Command>) {
        if frame == SILENCE {
            return (Some(frame.to_vec()), Vec::new());
        }
        self.decrypt_media(user_id, MediaType::AUDIO, frame)
    }

    /// Encrypts one outgoing H.264 frame, under the same rule as audio:
    /// `None` means it must not be sent.
    pub fn encrypt_video(&mut self, frame: &[u8]) -> Option<Vec<u8>> {
        if self.version == 0 {
            return Some(frame.to_vec());
        }
        match &mut self.session {
            Some(session) if session.is_ready() => session
                .encrypt(MediaType::VIDEO, Codec::H264, frame)
                .ok()
                .map(|frame| frame.into_owned()),
            _ => None,
        }
    }

    /// Decrypts a whole video frame received from `user_id`.
    pub fn decrypt_video(&mut self, user_id: u64, frame: &[u8]) -> (Option<Vec<u8>>, Vec<Command>) {
        self.decrypt_media(user_id, MediaType::VIDEO, frame)
    }

    fn decrypt_media(
        &mut self,
        user_id: u64,
        media: MediaType,
        frame: &[u8],
    ) -> (Option<Vec<u8>>, Vec<Command>) {
        let clear = (Some(frame.to_vec()), Vec::new());
        let Some(session) = &mut self.session else {
            // No keys were ever set up. In an encrypted call that frame is
            // unreadable; playing it would be noise.
            return if self.version == 0 {
                clear
            } else {
                (None, Vec::new())
            };
        };
        if self.version == 0 {
            if !session.is_ready() || !session.can_passthrough(user_id) {
                return clear;
            }
        } else if !session.is_ready() {
            return (None, Vec::new());
        }
        match session.decrypt(user_id, media, frame) {
            Ok(frame) => {
                self.failures = 0;
                (Some(frame), Vec::new())
            }
            Err(_) => {
                if self.reinitializing || !self.pending.is_empty() {
                    return (None, Vec::new());
                }
                self.failures += 1;
                if self.failures > FAILURE_TOLERANCE {
                    let commands = self.recover(self.last_transition);
                    return (None, commands);
                }
                (None, Vec::new())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_encryption_frames_pass_untouched() {
        let mut dave = Dave::new(1, 2);
        assert!(dave.on_session_description(0).is_empty());
        assert!(!dave.is_active());
        assert_eq!(dave.encrypt(&[1, 2, 3]), Some(vec![1, 2, 3]));
        assert_eq!(dave.decrypt(9, &[4, 5]).0, Some(vec![4, 5]));
    }

    #[test]
    fn an_encrypted_session_starts_by_offering_a_key_package() {
        let mut dave = Dave::new(1, 2);
        let commands = dave.on_session_description(1);
        assert!(
            matches!(commands.as_slice(), [Command::KeyPackage(package)] if !package.is_empty())
        );
        assert!(!dave.is_active());
    }

    #[test]
    fn audio_is_held_back_until_the_keys_are_ready() {
        let mut dave = Dave::new(1, 2);
        dave.on_session_description(1);
        assert_eq!(dave.encrypt(&[1, 2, 3]), None);
        assert_eq!(dave.encrypt(&SILENCE), Some(SILENCE.to_vec()));
    }

    #[test]
    fn encrypted_audio_is_not_played_before_the_keys_are_ready() {
        let mut dave = Dave::new(1, 2);
        dave.on_session_description(1);
        assert_eq!(dave.decrypt(9, &[4, 5]).0, None);
        assert_eq!(dave.decrypt(9, &SILENCE).0, Some(SILENCE.to_vec()));
    }

    #[test]
    fn a_downgrade_is_acknowledged_then_applied() {
        let mut dave = Dave::new(1, 2);
        dave.on_session_description(1);
        let commands = dave.on_prepare_transition(7, 0);
        assert_eq!(
            commands,
            vec![Command::TransitionReady { transition_id: 7 }]
        );
        assert_eq!(dave.encrypt(&[1]), None);
        dave.on_execute_transition(7);
        assert_eq!(dave.encrypt(&[1]), Some(vec![1]));
    }

    #[test]
    fn transition_zero_applies_at_once() {
        let mut dave = Dave::new(1, 2);
        dave.on_session_description(1);
        assert!(dave.on_prepare_transition(0, 0).is_empty());
        assert_eq!(dave.encrypt(&[1]), Some(vec![1]));
    }

    #[test]
    fn an_unusable_welcome_asks_to_be_added_again() {
        let mut dave = Dave::new(1, 2);
        dave.on_session_description(1);
        let commands = dave.on_welcome(3, &[0, 1, 2]);
        assert!(matches!(
            commands.as_slice(),
            [
                Command::InvalidCommitWelcome { transition_id: 3 },
                Command::KeyPackage(_)
            ]
        ));
        // A second failure while recovering stays quiet.
        assert!(dave.on_commit(4, &[9]).is_empty());
    }

    #[test]
    fn a_new_first_epoch_offers_a_fresh_key_package() {
        let mut dave = Dave::new(1, 2);
        dave.on_session_description(1);
        assert!(dave.on_prepare_epoch(5, 1).is_empty());
        assert!(matches!(
            dave.on_prepare_epoch(1, 1).as_slice(),
            [Command::KeyPackage(_)]
        ));
    }

    #[test]
    fn malformed_server_data_is_ignored() {
        let mut dave = Dave::new(1, 2);
        dave.on_session_description(1);
        dave.on_external_sender(&[1, 2, 3]);
        assert!(dave.on_proposals(false, &[1, 2, 3]).is_empty());
    }

    #[test]
    fn video_follows_the_same_rule_as_audio() {
        let frame = [0, 0, 0, 1, 0x65, 1, 2, 3];
        let mut clear = Dave::new(1, 2);
        clear.on_session_description(0);
        assert_eq!(clear.encrypt_video(&frame).as_deref(), Some(&frame[..]));
        assert_eq!(
            clear.decrypt_video(9, &frame).0.as_deref(),
            Some(&frame[..])
        );

        let mut waiting = Dave::new(1, 2);
        waiting.on_session_description(1);
        assert_eq!(waiting.encrypt_video(&frame), None);
        assert_eq!(waiting.decrypt_video(9, &frame).0, None);
    }
}
