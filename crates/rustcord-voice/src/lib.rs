//! Voice for rustcord: the voice gateway, the encrypted UDP transport,
//! end-to-end encryption, the Opus codec and the audio devices.
//!
//! The pieces that only transform bytes (`payload`, `rtp`, `discovery`,
//! `e2ee`, `codec`, `mixer`) have no I/O and are tested on their own.
//! `conn` wires them to the network, `device` to the sound card.

pub mod codec;
pub mod conn;
pub mod device;
pub mod discovery;
pub mod e2ee;
pub mod mixer;
pub mod payload;
pub mod rtp;
pub mod secret;

pub use conn::{EndReason, VoiceEvent, VoiceHandle, VoiceParams, connect, connect_with_audio};
pub use device::{AudioStatus, Devices, devices};
pub use secret::Secret;
