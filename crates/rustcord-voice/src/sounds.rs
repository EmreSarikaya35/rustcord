//! The short sounds that confirm what the app just did: muting, deafening,
//! joining and leaving a call. A call that rings does so with one of them
//! played over and over.
//!
//! Every sound is a few sine notes made on the spot, so there are no audio
//! files to ship. They play on an output stream of their own that is opened
//! for the sound and closed after it, in a call or out of one, and whether
//! or not the call audio is deafened.

use std::collections::VecDeque;
use std::f32::consts::TAU;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample, SampleFormat, StreamConfig};

use crate::codec::SAMPLE_RATE;
use crate::device::{Resampler, pick};

type Stereo = [f32; 2];

/// What a sound tells the user.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cue {
    Mute,
    Unmute,
    Deafen,
    Undeafen,
    /// The user's own call connected.
    Connected,
    /// The user's own call ended.
    Disconnected,
    /// Someone else came into the call.
    UserJoined,
    /// Someone else left the call.
    UserLeft,
    /// Someone is calling the user. Made to be repeated.
    IncomingRing,
    /// The user is calling someone who has not answered yet. Made to be
    /// repeated.
    OutgoingRing,
}

/// One note: when it starts in seconds, its pitch in hertz, the seconds
/// until it has faded to about a third, and how loud it is.
type Note = (f32, f32, f32, f32);

impl Cue {
    /// Falling notes switch something off, rising notes switch it on; the
    /// deafen pair sits lower and has one note more than the mute pair, so
    /// the two can be told apart without looking.
    fn notes(self) -> &'static [Note] {
        match self {
            Cue::Mute => &[(0.0, 587.33, 0.05, 0.9), (0.085, 392.0, 0.07, 1.0)],
            Cue::Unmute => &[(0.0, 392.0, 0.05, 0.9), (0.085, 587.33, 0.07, 1.0)],
            Cue::Deafen => &[
                (0.0, 392.0, 0.055, 0.9),
                (0.09, 293.66, 0.055, 0.95),
                (0.18, 196.0, 0.09, 1.0),
            ],
            Cue::Undeafen => &[
                (0.0, 196.0, 0.055, 0.9),
                (0.09, 293.66, 0.055, 0.95),
                (0.18, 392.0, 0.09, 1.0),
            ],
            Cue::Connected => &[
                (0.0, 523.25, 0.08, 0.8),
                (0.1, 659.25, 0.08, 0.8),
                (0.2, 783.99, 0.14, 0.9),
            ],
            Cue::Disconnected => &[
                (0.0, 783.99, 0.08, 0.8),
                (0.1, 622.25, 0.08, 0.8),
                (0.2, 466.16, 0.14, 0.9),
            ],
            Cue::UserJoined => &[(0.0, 659.25, 0.06, 0.7), (0.11, 880.0, 0.11, 0.75)],
            Cue::UserLeft => &[(0.0, 880.0, 0.06, 0.7), (0.11, 659.25, 0.11, 0.75)],
            Cue::IncomingRing => &[
                (0.0, 659.25, 0.09, 0.9),
                (0.16, 783.99, 0.09, 0.9),
                (0.32, 987.77, 0.09, 0.9),
                (0.48, 783.99, 0.16, 0.9),
                (0.9, 659.25, 0.09, 0.9),
                (1.06, 783.99, 0.09, 0.9),
                (1.22, 987.77, 0.09, 0.9),
                (1.38, 1174.66, 0.2, 0.9),
            ],
            Cue::OutgoingRing => &[(0.0, 440.0, 0.16, 0.6), (0.4, 440.0, 0.16, 0.6)],
        }
    }

    /// How long the sound lasts with the silence that follows it when it is
    /// repeated, in seconds. `None` for the sounds that end with their notes.
    fn period(self) -> Option<f32> {
        match self {
            Cue::IncomingRing => Some(3.0),
            Cue::OutgoingRing => Some(3.2),
            _ => None,
        }
    }
}

/// The loudest a sound gets, as a part of full scale.
const LEVEL: f32 = 0.22;
/// How long a note takes to reach full loudness; long enough not to click.
const ATTACK: f32 = 0.006;
/// A note is cut once it has faded for this many times its fade time.
const TAIL: f32 = 6.0;

/// The sound as 48 kHz stereo.
pub fn render(cue: Cue) -> Vec<Stereo> {
    let rate = SAMPLE_RATE as f32;
    let notes = cue.notes();
    let seconds = notes
        .iter()
        .map(|(at, _, fade, _)| at + ATTACK + fade * TAIL)
        .fold(0.0, f32::max);
    let mut out = vec![[0.0; 2]; (seconds * rate) as usize];
    for &(at, hz, fade, gain) in notes {
        let start = (at * rate) as usize;
        for (index, frame) in out[start..].iter_mut().enumerate() {
            let time = index as f32 / rate;
            let envelope = (time / ATTACK).min(1.0) * (-(time - ATTACK).max(0.0) / fade).exp();
            let phase = TAU * hz * time;
            // A little of the octave above makes the note rounder than a
            // bare sine and audible on small speakers.
            let wave = phase.sin() + 0.25 * (2.0 * phase).sin();
            let sample = wave * envelope * gain * LEVEL / 1.25;
            frame[0] += sample;
            frame[1] += sample;
        }
    }
    // The tail ends close to silence; a short fade takes it all the way.
    let fade = out.len().min((0.01 * rate) as usize);
    let len = out.len();
    for (index, frame) in out[len - fade..].iter_mut().enumerate() {
        let gain = 1.0 - index as f32 / fade as f32;
        frame[0] *= gain;
        frame[1] *= gain;
    }
    if let Some(period) = cue.period() {
        out.resize(out.len().max((period * rate) as usize), [0.0; 2]);
    }
    out
}

enum Wanted {
    /// Play this once.
    Once(Cue),
    /// Repeat this until told otherwise; `None` ends the repeating.
    Ring(Option<Cue>),
}

struct Request {
    wanted: Wanted,
    /// The output device by name; `None` is the system's.
    device: Option<String>,
}

/// Plays a sound on the named output device, or the system's. Returns at
/// once; a sound that is still playing gives way to the new one. Nothing
/// happens when there is no device to play on.
pub fn play(cue: Cue, device: Option<String>) {
    send(Request {
        wanted: Wanted::Once(cue),
        device,
    });
}

/// Repeats a sound until this is called again; `None` brings silence.
pub fn ring(cue: Option<Cue>, device: Option<String>) {
    send(Request {
        wanted: Wanted::Ring(cue),
        device,
    });
}

fn send(request: Request) {
    static PLAYER: OnceLock<Option<Sender<Request>>> = OnceLock::new();
    let player = PLAYER.get_or_init(|| {
        let (requests, received) = mpsc::channel::<Request>();
        thread::Builder::new()
            .name("rustcord-sounds".to_owned())
            .spawn(move || {
                while let Ok(request) = received.recv() {
                    run(request, &received);
                }
            })
            .ok()
            .map(|_| requests)
    });
    if let Some(player) = player {
        let _ = player.send(request);
    }
}

/// What the sound card has yet to play.
type Queue = Arc<Mutex<VecDeque<Stereo>>>;

fn fill<T>(data: &mut [T], channels: usize, queue: &Queue)
where
    T: Sample + FromSample<f32>,
{
    let mut queue = queue.lock().ok();
    for frame in data.chunks_exact_mut(channels.max(1)) {
        let [left, right] = queue
            .as_mut()
            .and_then(|queue| queue.pop_front())
            .unwrap_or_default();
        match frame {
            [only] => *only = T::from_sample((left + right) / 2.0),
            [first, second, rest @ ..] => {
                *first = T::from_sample(left);
                *second = T::from_sample(right);
                rest.fill(T::EQUILIBRIUM);
            }
            [] => {}
        }
    }
}

fn open(wanted: Option<&str>, queue: Queue) -> Result<(cpal::Stream, u32), String> {
    let host = cpal::default_host();
    let device = pick(
        wanted,
        host.output_devices().ok().map(Iterator::collect),
        host.default_output_device(),
    )?;
    let supported = device
        .default_output_config()
        .map_err(|error| error.to_string())?;
    let format = supported.sample_format();
    let config: StreamConfig = supported.into();
    let channels = usize::from(config.channels);
    let rate = config.sample_rate;
    macro_rules! build {
        ($sample:ty) => {
            device.build_output_stream(
                config,
                move |data: &mut [$sample], _: &cpal::OutputCallbackInfo| {
                    fill(data, channels, &queue)
                },
                |_: cpal::Error| {},
                None,
            )
        };
    }
    let stream = match format {
        SampleFormat::F32 => build!(f32),
        SampleFormat::I16 => build!(i16),
        SampleFormat::U16 => build!(u16),
        SampleFormat::I32 => build!(i32),
        other => return Err(format!("unsupported sample format {other}")),
    }
    .map_err(|error| error.to_string())?;
    stream.play().map_err(|error| error.to_string())?;
    Ok((stream, rate))
}

/// Replaces whatever is queued with `cue`, converted to the device's rate.
fn enqueue(cue: Cue, rate: u32, queue: &Queue) {
    let mut converted = Vec::new();
    Resampler::new(SAMPLE_RATE, rate).process(&render(cue), &mut converted);
    if let Ok(mut queue) = queue.lock() {
        queue.clear();
        queue.extend(converted);
    }
}

/// What is repeated, and what a request changes about it.
#[derive(Default)]
struct Ringing(Option<Cue>);

impl Ringing {
    /// Takes a request in. Returns whether there is anything to play now.
    fn take(&mut self, wanted: Wanted, rate: u32, queue: &Queue) -> bool {
        match wanted {
            Wanted::Once(cue) => enqueue(cue, rate, queue),
            Wanted::Ring(Some(cue)) => {
                if self.0 != Some(cue) {
                    self.0 = Some(cue);
                    enqueue(cue, rate, queue);
                }
            }
            Wanted::Ring(None) => {
                if self.0.take().is_some()
                    && let Ok(mut queue) = queue.lock()
                {
                    queue.clear();
                }
            }
        }
        self.0.is_some() || queue.lock().is_ok_and(|queue| !queue.is_empty())
    }

    /// Starts the repeated sound over once the queue has run out.
    fn repeat(&self, rate: u32, queue: &Queue) {
        if let Some(cue) = self.0
            && queue.lock().is_ok_and(|queue| queue.is_empty())
        {
            enqueue(cue, rate, queue);
        }
    }
}

/// Plays one request, and those that arrive while the device is open, then
/// closes the device again.
fn run(first: Request, more: &mpsc::Receiver<Request>) {
    if matches!(first.wanted, Wanted::Ring(None)) {
        return;
    }
    let queue = Queue::default();
    let Ok((stream, rate)) = open(first.device.as_deref(), queue.clone()) else {
        return;
    };
    let mut ringing = Ringing::default();
    ringing.take(first.wanted, rate, &queue);
    // Sound cards buffer: the stream stays open a little past the last
    // sample, and a single sound that takes far too long is given up on.
    let mut quiet = 0;
    let mut waited = 0;
    while quiet < 15 && waited < 500 {
        match more.recv_timeout(Duration::from_millis(20)) {
            Ok(request) => {
                ringing.take(request.wanted, rate, &queue);
                waited = 0;
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        ringing.repeat(rate, &queue);
        if ringing.0.is_some() {
            waited = 0;
        } else {
            waited += 1;
        }
        let empty = queue.lock().map_or(true, |queue| queue.is_empty());
        quiet = if empty { quiet + 1 } else { 0 };
    }
    drop(stream);
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Cue; 10] = [
        Cue::IncomingRing,
        Cue::OutgoingRing,
        Cue::Mute,
        Cue::Unmute,
        Cue::Deafen,
        Cue::Undeafen,
        Cue::Connected,
        Cue::Disconnected,
        Cue::UserJoined,
        Cue::UserLeft,
    ];

    #[test]
    fn every_sound_is_short_audible_and_never_clips() {
        for cue in ALL {
            let sound = render(cue);
            let seconds = sound.len() as f32 / SAMPLE_RATE as f32;
            let wanted = if cue.period().is_some() {
                2.0..4.0
            } else {
                0.2..1.2
            };
            assert!(wanted.contains(&seconds), "{cue:?} lasts {seconds} s");
            let peak = sound.iter().map(|frame| frame[0].abs()).fold(0.0, f32::max);
            assert!((0.08..=0.5).contains(&peak), "{cue:?} peaks at {peak}");
        }
    }

    #[test]
    fn sounds_start_and_end_in_silence() {
        for cue in ALL {
            let sound = render(cue);
            assert!(sound[0][0].abs() < 0.001, "{cue:?} starts with a click");
            assert!(
                sound.last().unwrap()[0].abs() < 0.001,
                "{cue:?} ends with a click"
            );
        }
    }

    #[test]
    fn no_two_sounds_are_the_same() {
        for (index, one) in ALL.iter().enumerate() {
            for other in &ALL[index + 1..] {
                assert_ne!(render(*one), render(*other), "{one:?} and {other:?}");
            }
        }
    }

    #[test]
    fn a_ring_repeats_until_it_is_called_off() {
        let queue = Queue::default();
        let mut ringing = Ringing::default();
        assert!(ringing.take(Wanted::Ring(Some(Cue::IncomingRing)), 48_000, &queue));
        let whole = render(Cue::IncomingRing).len();
        assert_eq!(queue.lock().unwrap().len(), whole);
        // Asking for the same ring again does not start it over.
        queue.lock().unwrap().pop_front();
        ringing.take(Wanted::Ring(Some(Cue::IncomingRing)), 48_000, &queue);
        assert_eq!(queue.lock().unwrap().len(), whole - 1);
        // It starts over only once it has played to its end.
        ringing.repeat(48_000, &queue);
        assert_eq!(queue.lock().unwrap().len(), whole - 1);
        queue.lock().unwrap().clear();
        ringing.repeat(48_000, &queue);
        assert_eq!(queue.lock().unwrap().len(), whole);
        // Another sound plays over the ring, which then goes on.
        assert!(ringing.take(Wanted::Once(Cue::Mute), 48_000, &queue));
        assert_eq!(queue.lock().unwrap().len(), render(Cue::Mute).len());
        assert!(!ringing.take(Wanted::Ring(None), 48_000, &queue));
        assert!(queue.lock().unwrap().is_empty());
        ringing.repeat(48_000, &queue);
        assert!(queue.lock().unwrap().is_empty());
    }

    #[test]
    fn both_sides_carry_the_same_sound() {
        assert!(render(Cue::Mute).iter().all(|[left, right]| left == right));
    }

    #[test]
    fn the_card_gets_the_queue_and_then_silence() {
        let queue = Queue::default();
        queue.lock().unwrap().extend([[0.5, 0.5], [0.25, -0.25]]);
        let mut data = [9.0f32; 6];
        fill(&mut data, 2, &queue);
        assert_eq!(data, [0.5, 0.5, 0.25, -0.25, 0.0, 0.0]);
        queue.lock().unwrap().push_back([0.5, 0.1]);
        let mut mono = [9.0f32; 2];
        fill(&mut mono, 1, &queue);
        assert_eq!(mono, [0.3, 0.0]);
    }

    #[test]
    fn a_new_sound_replaces_the_one_that_is_playing() {
        let queue = Queue::default();
        enqueue(Cue::Deafen, 48_000, &queue);
        enqueue(Cue::Mute, 48_000, &queue);
        assert_eq!(queue.lock().unwrap().len(), render(Cue::Mute).len());
        enqueue(Cue::Mute, 24_000, &queue);
        let halved = queue.lock().unwrap().len();
        assert!(halved.abs_diff(render(Cue::Mute).len() / 2) <= 1);
    }
}
