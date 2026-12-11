//! Voice for rustcord: the voice gateway, the encrypted UDP transport,
//! end-to-end encryption, the Opus codec and the audio devices.
//!
//! The pieces that only transform bytes (`payload`, `rtp`, `discovery`,
//! `e2ee`, `codec`, `mixer`) have no I/O and are tested on their own.
//! `conn` wires them to the network, `device` to the sound card. `sounds`
//! makes and plays the short sounds of the interface.

pub mod codec;
pub mod conn;
pub mod denoise;
pub mod device;
pub mod discovery;
pub mod e2ee;
pub mod mixer;
pub mod payload;
pub mod rtp;
pub mod secret;
pub mod sounds;
pub mod video;

pub use conn::{
    EndReason, VideoInput, VoiceEvent, VoiceHandle, VoiceParams, connect, connect_with_audio,
};
pub use device::{AudioStatus, Devices, devices};
pub use payload::VideoShape;
pub use secret::Secret;
pub use video::{Content, Picture, Pictures};
