//! The Opus codec: 48 kHz stereo, 20 ms frames.

use std::ptr;

use unsafe_libopus::{
    OPUS_APPLICATION_VOIP, OPUS_SET_BITRATE_REQUEST, OPUS_SET_INBAND_FEC_REQUEST,
    OPUS_SET_PACKET_LOSS_PERC_REQUEST, OpusDecoder, OpusEncoder, opus_decode, opus_decoder_create,
    opus_decoder_destroy, opus_encode, opus_encoder_create, opus_encoder_ctl, opus_encoder_destroy,
};

pub const SAMPLE_RATE: u32 = 48_000;
pub const CHANNELS: usize = 2;
/// Samples per channel in one frame.
pub const FRAME: usize = 960;
/// Interleaved samples in one frame.
pub const FRAME_LEN: usize = FRAME * CHANNELS;
/// Bits per second of the outgoing stream.
pub const BITRATE: i32 = 64_000;

/// What Opus sends in place of audio while nobody speaks.
pub const SILENCE: [u8; 3] = [0xf8, 0xff, 0xfe];

/// The largest packet the encoder may produce.
const MAX_PACKET: usize = 1275;

#[derive(Debug, thiserror::Error)]
#[error("the Opus codec failed with code {0}")]
pub struct CodecError(pub i32);

pub struct Encoder {
    state: *mut OpusEncoder,
}

// SAFETY: the encoder state is owned by this value alone and libopus keeps
// no thread-local data, so it may move to another thread.
unsafe impl Send for Encoder {}
// SAFETY: every use of the state goes through `&mut self`, so shared
// references cannot reach it.
unsafe impl Sync for Encoder {}

impl Encoder {
    pub fn new() -> Result<Self, CodecError> {
        let mut error = 0;
        // SAFETY: the arguments are valid constants and `error` outlives the call.
        let state = unsafe {
            opus_encoder_create(
                SAMPLE_RATE as i32,
                CHANNELS as i32,
                OPUS_APPLICATION_VOIP,
                &mut error,
            )
        };
        if state.is_null() || error != 0 {
            return Err(CodecError(error));
        }
        // SAFETY: `state` was just created and each request takes one i32.
        unsafe {
            opus_encoder_ctl!(state, OPUS_SET_BITRATE_REQUEST, BITRATE);
            opus_encoder_ctl!(state, OPUS_SET_INBAND_FEC_REQUEST, 1);
            opus_encoder_ctl!(state, OPUS_SET_PACKET_LOSS_PERC_REQUEST, 10);
        }
        Ok(Self { state })
    }

    /// Encodes one frame of interleaved stereo samples.
    pub fn encode(&mut self, pcm: &[i16; FRAME_LEN]) -> Result<Vec<u8>, CodecError> {
        let mut packet = vec![0u8; MAX_PACKET];
        // SAFETY: `pcm` holds exactly FRAME samples per channel and `packet`
        // is MAX_PACKET bytes long.
        let written = unsafe {
            opus_encode(
                self.state,
                pcm.as_ptr(),
                FRAME as i32,
                packet.as_mut_ptr(),
                MAX_PACKET as i32,
            )
        };
        if written < 0 {
            return Err(CodecError(written));
        }
        packet.truncate(written as usize);
        Ok(packet)
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        // SAFETY: `state` came from `opus_encoder_create` and is not used again.
        unsafe { opus_encoder_destroy(self.state) }
    }
}

pub struct Decoder {
    state: *mut OpusDecoder,
}

// SAFETY: as for `Encoder`.
unsafe impl Send for Decoder {}
// SAFETY: as for `Encoder`.
unsafe impl Sync for Decoder {}

impl Decoder {
    pub fn new() -> Result<Self, CodecError> {
        let mut error = 0;
        // SAFETY: the arguments are valid constants and `error` outlives the call.
        let state = unsafe { opus_decoder_create(SAMPLE_RATE as i32, CHANNELS as i32, &mut error) };
        if state.is_null() || error != 0 {
            return Err(CodecError(error));
        }
        Ok(Self { state })
    }

    /// Decodes one packet to interleaved stereo samples. `None` stands for a
    /// lost packet: the decoder fills the gap from what it heard before.
    pub fn decode(&mut self, packet: Option<&[u8]>) -> Result<Vec<i16>, CodecError> {
        // A packet may carry up to 120 ms of audio.
        let capacity = FRAME * 6;
        let mut pcm = vec![0i16; capacity * CHANNELS];
        let (data, len, frames) = match packet {
            Some([]) => return Err(CodecError(-4)),
            Some(packet) => (packet.as_ptr(), packet.len() as i32, capacity as i32),
            None => (ptr::null(), 0, FRAME as i32),
        };
        // SAFETY: `data` is valid for `len` bytes (or null for a lost packet)
        // and `pcm` has room for `frames` samples per channel.
        let decoded = unsafe { opus_decode(self.state, data, len, pcm.as_mut_ptr(), frames, 0) };
        if decoded < 0 {
            return Err(CodecError(decoded));
        }
        pcm.truncate(decoded as usize * CHANNELS);
        Ok(pcm)
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        // SAFETY: `state` came from `opus_decoder_create` and is not used again.
        unsafe { opus_decoder_destroy(self.state) }
    }
}

/// How loud a frame is, in decibels relative to full scale.
pub fn level_db(pcm: &[i16]) -> f32 {
    if pcm.is_empty() {
        return f32::NEG_INFINITY;
    }
    let sum: f64 = pcm.iter().map(|sample| f64::from(*sample).powi(2)).sum();
    let rms = (sum / pcm.len() as f64).sqrt() / f64::from(i16::MAX);
    (20.0 * rms.log10()) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(amplitude: f32) -> [i16; FRAME_LEN] {
        let mut pcm = [0i16; FRAME_LEN];
        for (index, pair) in pcm.chunks_mut(2).enumerate() {
            let phase = index as f32 * 440.0 * std::f32::consts::TAU / SAMPLE_RATE as f32;
            let sample = (phase.sin() * amplitude * f32::from(i16::MAX)) as i16;
            pair.fill(sample);
        }
        pcm
    }

    #[test]
    fn a_tone_survives_encoding_and_decoding() {
        let mut encoder = Encoder::new().unwrap();
        let mut decoder = Decoder::new().unwrap();
        let mut last = Vec::new();
        for _ in 0..10 {
            let packet = encoder.encode(&tone(0.5)).unwrap();
            assert!(packet.len() > 3 && packet.len() < 400);
            last = decoder.decode(Some(&packet)).unwrap();
            assert_eq!(last.len(), FRAME_LEN);
        }
        let level = level_db(&last);
        assert!((-12.0..-6.0).contains(&level), "level was {level}");
    }

    #[test]
    fn a_lost_packet_is_concealed_with_one_frame() {
        let mut encoder = Encoder::new().unwrap();
        let mut decoder = Decoder::new().unwrap();
        let packet = encoder.encode(&tone(0.5)).unwrap();
        decoder.decode(Some(&packet)).unwrap();
        assert_eq!(decoder.decode(None).unwrap().len(), FRAME_LEN);
    }

    #[test]
    fn the_silence_frame_decodes_to_quiet() {
        let mut decoder = Decoder::new().unwrap();
        let pcm = decoder.decode(Some(&SILENCE)).unwrap();
        assert_eq!(pcm.len(), FRAME_LEN);
        assert!(pcm.iter().all(|sample| sample.abs() < 8));
    }

    #[test]
    fn garbage_is_an_error_not_a_crash() {
        let mut decoder = Decoder::new().unwrap();
        assert!(decoder.decode(Some(&[])).is_err());
        // Whatever the decoder makes of noise, it must return.
        let _ = decoder.decode(Some(&[0xff; 40]));
    }

    #[test]
    fn levels_are_measured_in_decibels() {
        assert_eq!(level_db(&[0; 64]), f32::NEG_INFINITY);
        assert!((level_db(&[i16::MAX; 64])).abs() < 0.01);
        assert!((level_db(&[i16::MAX / 10; 64]) + 20.0).abs() < 0.1);
    }
}
