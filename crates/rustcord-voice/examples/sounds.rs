//! Writes every interface sound as a WAV file, to listen to them while
//! tuning: `cargo run -p rustcord-voice --example sounds -- <directory>`.

use std::fs;
use std::path::PathBuf;

use rustcord_voice::sounds::{Cue, render};

fn main() -> std::io::Result<()> {
    let directory = PathBuf::from(std::env::args().nth(1).unwrap_or_else(|| ".".to_owned()));
    fs::create_dir_all(&directory)?;
    let cues = [
        (Cue::Mute, "mute"),
        (Cue::Unmute, "unmute"),
        (Cue::Deafen, "deafen"),
        (Cue::Undeafen, "undeafen"),
        (Cue::Connected, "connected"),
        (Cue::Disconnected, "disconnected"),
        (Cue::UserJoined, "user-joined"),
        (Cue::UserLeft, "user-left"),
        (Cue::IncomingRing, "incoming-ring"),
        (Cue::OutgoingRing, "outgoing-ring"),
    ];
    for (cue, name) in cues {
        let sound = render(cue);
        let bytes = (sound.len() * 4) as u32;
        let mut wav = Vec::with_capacity(44 + bytes as usize);
        wav.extend(b"RIFF");
        wav.extend((36 + bytes).to_le_bytes());
        wav.extend(b"WAVEfmt ");
        wav.extend(16u32.to_le_bytes());
        wav.extend(1u16.to_le_bytes());
        wav.extend(2u16.to_le_bytes());
        wav.extend(48_000u32.to_le_bytes());
        wav.extend((48_000u32 * 4).to_le_bytes());
        wav.extend(4u16.to_le_bytes());
        wav.extend(16u16.to_le_bytes());
        wav.extend(b"data");
        wav.extend(bytes.to_le_bytes());
        for frame in sound {
            for sample in frame {
                wav.extend(((sample * 32767.0) as i16).to_le_bytes());
            }
        }
        fs::write(directory.join(format!("{name}.wav")), wav)?;
    }
    Ok(())
}
