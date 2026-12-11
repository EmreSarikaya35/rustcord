//! Takes steady background noise (fans, hum, hiss) out of the microphone
//! before it is sent, with the RNNoise network.

use nnnoiseless::DenoiseState;

use crate::codec::{CHANNELS, FRAME_LEN};

/// The network works on 10 ms of one channel at a time.
const BLOCK: usize = DenoiseState::FRAME_SIZE;

pub struct Denoiser {
    state: Box<DenoiseState<'static>>,
    input: [f32; BLOCK],
    output: [f32; BLOCK],
}

impl Default for Denoiser {
    fn default() -> Self {
        Self {
            state: DenoiseState::new(),
            input: [0.0; BLOCK],
            output: [0.0; BLOCK],
        }
    }
}

impl Denoiser {
    /// Cleans one frame of interleaved stereo in place. A microphone is one
    /// source, so both channels are cleaned as their mix and carry the same
    /// sound afterwards.
    pub fn process(&mut self, pcm: &mut [i16; FRAME_LEN]) {
        for block in pcm.as_chunks_mut::<{ BLOCK * CHANNELS }>().0 {
            for (mixed, frame) in self.input.iter_mut().zip(block.as_chunks::<CHANNELS>().0) {
                let sum: i32 = frame.iter().map(|sample| i32::from(*sample)).sum();
                *mixed = sum as f32 / CHANNELS as f32;
            }
            self.state.process_frame(&mut self.output, &self.input);
            for (cleaned, frame) in self.output.iter().zip(block.as_chunks_mut::<CHANNELS>().0) {
                let sample = cleaned
                    .round()
                    .clamp(f32::from(i16::MIN), f32::from(i16::MAX))
                    as i16;
                frame.fill(sample);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn level(pcm: &[i16]) -> f64 {
        let squares: f64 = pcm.iter().map(|sample| f64::from(*sample).powi(2)).sum();
        (squares / pcm.len() as f64).sqrt()
    }

    #[test]
    fn steady_noise_comes_out_much_quieter() {
        let mut denoiser = Denoiser::default();
        // A second of it; the hiss comes from a simple generator of random
        // numbers.
        let mut seed = 0x2545_f491u32;
        let mut hiss = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            ((seed >> 16) as i16) / 16
        };
        let (mut before, mut after) = (0.0, 0.0);
        let (mut low, mut phase) = (0.0f32, 0.0f32);
        for _ in 0..50 {
            let mut frame = [0i16; FRAME_LEN];
            for pair in frame.as_chunks_mut::<CHANNELS>().0 {
                // A fan: hiss with the highs taken off, over a mains hum.
                low += (f32::from(hiss()) - low) * 0.05;
                phase += 100.0 / 48_000.0 * std::f32::consts::TAU;
                pair.fill((low * 4.0 + phase.sin() * 600.0) as i16);
            }
            before = level(&frame);
            denoiser.process(&mut frame);
            after = level(&frame);
        }
        assert!(before > 500.0, "the hiss is clearly audible: {before}");
        assert!(after < before / 10.0, "{after} is not much below {before}");
    }

    #[test]
    fn a_frame_keeps_its_length_and_both_channels_match() {
        let mut denoiser = Denoiser::default();
        let mut frame = [0i16; FRAME_LEN];
        for (index, sample) in frame.iter_mut().enumerate() {
            *sample = ((index as f32 * 0.05).sin() * 8000.0) as i16;
        }
        denoiser.process(&mut frame);
        assert!(
            frame
                .as_chunks::<CHANNELS>()
                .0
                .iter()
                .all(|pair| pair[0] == pair[1])
        );
    }
}
