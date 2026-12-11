//! Mixes the decoded audio of everyone in a call into one stream.
//!
//! The network side pushes frames per speaker as they arrive; the sound card
//! pulls whatever amount it needs. A short buffer per speaker absorbs uneven
//! arrival times.

use std::collections::{HashMap, VecDeque};

use crate::codec::{CHANNELS, FRAME_LEN};

/// Audio a speaker must have queued before playback starts: 60 ms.
const PREBUFFER: usize = FRAME_LEN * 3;
/// The most audio kept per speaker: 400 ms. Older samples are dropped so a
/// stall never turns into lasting delay.
const MAX_QUEUED: usize = FRAME_LEN * 20;

/// Makes one speaker louder or quieter before the mix; 1.0 changes nothing.
pub fn scale(pcm: &mut [i16], gain: f32) {
    if (gain - 1.0).abs() < f32::EPSILON {
        return;
    }
    for sample in pcm {
        let scaled = (f32::from(*sample) * gain).round();
        *sample = scaled.clamp(f32::from(i16::MIN), f32::from(i16::MAX)) as i16;
    }
}

#[derive(Default)]
struct Source {
    queue: VecDeque<i16>,
    playing: bool,
}

pub struct Mixer {
    sources: HashMap<u32, Source>,
    volume: f32,
    /// The running sum, kept between calls so mixing never allocates.
    sum: Vec<i32>,
}

impl Default for Mixer {
    fn default() -> Self {
        Self {
            sources: HashMap::new(),
            volume: 1.0,
            sum: Vec::new(),
        }
    }
}

impl Mixer {
    /// Queues interleaved stereo samples of one speaker.
    pub fn push(&mut self, source: u32, pcm: &[i16]) {
        let source = self.sources.entry(source).or_default();
        source.queue.extend(pcm);
        if source.queue.len() > MAX_QUEUED {
            let excess = source.queue.len() - MAX_QUEUED;
            // Whole frames only, so left and right never swap.
            let excess = excess.next_multiple_of(CHANNELS);
            source.queue.drain(..excess);
        }
    }

    pub fn remove(&mut self, source: u32) {
        self.sources.remove(&source);
    }

    pub fn clear(&mut self) {
        self.sources.clear();
    }

    /// Sets the output volume; 1.0 leaves the audio as received.
    pub fn set_volume(&mut self, volume: f32) {
        self.volume = volume.clamp(0.0, 2.0);
    }

    /// Fills `out` with the mix of all speakers, silence where there is none.
    pub fn mix(&mut self, out: &mut [i16]) {
        self.sum.clear();
        self.sum.resize(out.len(), 0);
        for source in self.sources.values_mut() {
            if !source.playing {
                if source.queue.len() < PREBUFFER {
                    continue;
                }
                source.playing = true;
            }
            for slot in self.sum.iter_mut() {
                let Some(sample) = source.queue.pop_front() else {
                    // Ran dry: buffer again before resuming.
                    source.playing = false;
                    break;
                };
                *slot += i32::from(sample);
            }
        }
        for (slot, sum) in out.iter_mut().zip(&self.sum) {
            let scaled = (*sum as f32 * self.volume).round();
            *slot = scaled.clamp(f32::from(i16::MIN), f32::from(i16::MAX)) as i16;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_speaker_is_scaled_and_clipped() {
        let mut pcm = [100, -100, 20_000];
        scale(&mut pcm, 1.0);
        assert_eq!(pcm, [100, -100, 20_000]);
        scale(&mut pcm, 2.0);
        assert_eq!(pcm, [200, -200, i16::MAX]);
        scale(&mut pcm, 0.0);
        assert_eq!(pcm, [0; 3]);
    }

    #[test]
    fn nothing_queued_is_silence() {
        let mut mixer = Mixer::default();
        let mut out = [7i16; 8];
        mixer.mix(&mut out);
        assert_eq!(out, [0; 8]);
    }

    #[test]
    fn playback_waits_for_the_prebuffer() {
        let mut mixer = Mixer::default();
        mixer.push(1, &[100; FRAME_LEN]);
        let mut out = [0i16; 4];
        mixer.mix(&mut out);
        assert_eq!(out, [0; 4]);
        mixer.push(1, &[100; FRAME_LEN * 2]);
        mixer.mix(&mut out);
        assert_eq!(out, [100; 4]);
    }

    #[test]
    fn speakers_are_added_and_clipped() {
        let mut mixer = Mixer::default();
        mixer.push(1, &[20_000; PREBUFFER]);
        mixer.push(2, &[20_000; PREBUFFER]);
        mixer.push(3, &[-5; PREBUFFER]);
        let mut out = [0i16; 2];
        mixer.mix(&mut out);
        assert_eq!(out, [i16::MAX; 2]);
    }

    #[test]
    fn a_dry_speaker_buffers_again() {
        let mut mixer = Mixer::default();
        mixer.push(1, &[50; PREBUFFER]);
        let mut out = vec![0i16; PREBUFFER + 2];
        mixer.mix(&mut out);
        assert_eq!(out[PREBUFFER - 1], 50);
        assert_eq!(out[PREBUFFER], 0);
        mixer.push(1, &[50; 4]);
        let mut out = [0i16; 2];
        mixer.mix(&mut out);
        assert_eq!(out, [0; 2]);
    }

    #[test]
    fn old_audio_is_dropped_when_too_much_queues_up() {
        let mut mixer = Mixer::default();
        mixer.push(1, &[1; MAX_QUEUED]);
        mixer.push(1, &[2; FRAME_LEN]);
        assert_eq!(mixer.sources[&1].queue.len(), MAX_QUEUED);
        assert_eq!(mixer.sources[&1].queue.back(), Some(&2));
    }

    #[test]
    fn volume_scales_the_mix() {
        let mut mixer = Mixer::default();
        mixer.set_volume(0.5);
        mixer.push(1, &[1000; PREBUFFER]);
        let mut out = [0i16; 2];
        mixer.mix(&mut out);
        assert_eq!(out, [500; 2]);
    }
}
