//! The microphone and the speakers.
//!
//! Sound card streams cannot move between threads on every platform, so
//! they live on a thread of their own for as long as the [`AudioIo`] exists.
//! Captured audio leaves as 20 ms frames of 48 kHz stereo; played audio is
//! pulled from the [`Mixer`] in the same format. Devices that run at another
//! rate or channel count are converted on the way.

use std::collections::VecDeque;
use std::sync::mpsc as std_mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample, SampleFormat, StreamConfig};
use tokio::sync::mpsc::UnboundedSender;

use crate::codec::{FRAME_LEN, SAMPLE_RATE};
use crate::mixer::Mixer;

type Stereo = [f32; 2];

/// Converts a stereo stream from one sample rate to another by linear
/// interpolation, which is plenty for speech.
pub struct Resampler {
    /// Input frames consumed per output frame.
    step: f64,
    /// Where the next output frame lies, counted from `previous`.
    position: f64,
    previous: Stereo,
    bypass: bool,
}

impl Resampler {
    pub fn new(from: u32, to: u32) -> Self {
        Self {
            step: f64::from(from.max(1)) / f64::from(to.max(1)),
            position: 0.0,
            previous: [0.0; 2],
            bypass: from == to,
        }
    }

    /// Consumes `input` and appends the converted frames to `output`.
    pub fn process(&mut self, input: &[Stereo], output: &mut impl Extend<Stereo>) {
        if self.bypass {
            output.extend(input.iter().copied());
            return;
        }
        let Some(last) = input.last() else {
            return;
        };
        while self.position < input.len() as f64 {
            let index = self.position as usize;
            let fraction = (self.position - index as f64) as f32;
            let from = if index == 0 {
                self.previous
            } else {
                input[index - 1]
            };
            let to = input[index];
            output.extend([[
                from[0] + (to[0] - from[0]) * fraction,
                from[1] + (to[1] - from[1]) * fraction,
            ]]);
            self.position += self.step;
        }
        self.position -= input.len() as f64;
        self.previous = *last;
    }
}

/// Turns device frames of any channel count into stereo.
fn to_stereo<T>(data: &[T], channels: usize, out: &mut Vec<Stereo>)
where
    T: Sample,
    f32: FromSample<T>,
{
    out.clear();
    for frame in data.chunks_exact(channels.max(1)) {
        let left = f32::from_sample(frame[0]);
        let right = frame
            .get(1)
            .map_or(left, |sample| f32::from_sample(*sample));
        out.push([left, right]);
    }
}

fn to_i16(sample: f32) -> i16 {
    (sample.clamp(-1.0, 1.0) * f32::from(i16::MAX)) as i16
}

/// Cuts a stream of captured audio into codec frames.
struct Capture {
    channels: usize,
    resampler: Resampler,
    stereo: Vec<Stereo>,
    converted: Vec<Stereo>,
    frame: Vec<i16>,
    frames: UnboundedSender<Vec<i16>>,
}

impl Capture {
    fn feed<T>(&mut self, data: &[T])
    where
        T: Sample,
        f32: FromSample<T>,
    {
        to_stereo(data, self.channels, &mut self.stereo);
        self.converted.clear();
        self.resampler.process(&self.stereo, &mut self.converted);
        for [left, right] in &self.converted {
            self.frame.push(to_i16(*left));
            self.frame.push(to_i16(*right));
            if self.frame.len() == FRAME_LEN {
                let frame = std::mem::replace(&mut self.frame, Vec::with_capacity(FRAME_LEN));
                let _ = self.frames.send(frame);
            }
        }
    }
}

/// Feeds the sound card from the mixer.
struct Playback {
    channels: usize,
    resampler: Resampler,
    mixer: Arc<Mutex<Mixer>>,
    mixed: Vec<i16>,
    stereo: Vec<Stereo>,
    ready: VecDeque<Stereo>,
}

impl Playback {
    /// Frames pulled from the mixer at a time: 10 ms.
    const CHUNK: usize = 480;

    fn fill<T>(&mut self, data: &mut [T])
    where
        T: Sample + FromSample<f32>,
    {
        let channels = self.channels.max(1);
        let wanted = data.len() / channels;
        while self.ready.len() < wanted {
            self.mixed.resize(Self::CHUNK * 2, 0);
            match self.mixer.lock() {
                Ok(mut mixer) => mixer.mix(&mut self.mixed),
                Err(_) => self.mixed.fill(0),
            }
            self.stereo.clear();
            self.stereo.extend(
                self.mixed
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|[left, right]| [f32::from(*left) / 32768.0, f32::from(*right) / 32768.0]),
            );
            self.resampler.process(&self.stereo, &mut self.ready);
        }
        for frame in data.chunks_exact_mut(channels) {
            let [left, right] = self.ready.pop_front().unwrap_or_default();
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
}

/// Which half of the sound system something is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Input,
    Output,
}

/// Whether a stream error means the device has to be opened again. Most
/// errors, above all a buffer over- or underrun, are passing glitches the
/// stream survives.
pub fn device_is_gone(kind: cpal::ErrorKind) -> bool {
    use cpal::ErrorKind;
    matches!(
        kind,
        ErrorKind::DeviceNotAvailable | ErrorKind::StreamInvalidated | ErrorKind::DeviceChanged
    )
}

/// The names of the sound devices the system offers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Devices {
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,
}

fn name_of(device: &cpal::Device) -> Option<String> {
    device
        .description()
        .ok()
        .map(|description| description.name().to_owned())
}

/// Lists the sound devices. This can take a moment; call it off the UI thread.
pub fn devices() -> Devices {
    let host = cpal::default_host();
    let names = |devices: Option<Vec<cpal::Device>>| {
        let mut names: Vec<String> = devices
            .unwrap_or_default()
            .iter()
            .filter_map(name_of)
            .collect();
        names.dedup();
        names
    };
    Devices {
        inputs: names(host.input_devices().ok().map(Iterator::collect)),
        outputs: names(host.output_devices().ok().map(Iterator::collect)),
    }
}

/// What became of each side when the devices were opened: the device name,
/// or why there is none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioStatus {
    pub input: Result<String, String>,
    pub output: Result<String, String>,
}

/// Open sound devices. Dropping this closes them.
pub struct AudioIo {
    pub status: AudioStatus,
    _stop: std_mpsc::Sender<()>,
}

pub(crate) fn pick(
    wanted: Option<&str>,
    all: Option<Vec<cpal::Device>>,
    default: Option<cpal::Device>,
) -> Result<cpal::Device, String> {
    if let Some(wanted) = wanted
        && let Some(device) = all
            .unwrap_or_default()
            .into_iter()
            .find(|device| name_of(device).as_deref() == Some(wanted))
    {
        return Ok(device);
    }
    default.ok_or_else(|| "no device found".to_owned())
}

fn open_input(
    host: &cpal::Host,
    wanted: Option<&str>,
    frames: UnboundedSender<Vec<i16>>,
    problems: UnboundedSender<Side>,
) -> Result<(cpal::Stream, String), String> {
    let device = pick(
        wanted,
        host.input_devices().ok().map(Iterator::collect),
        host.default_input_device(),
    )?;
    let name = name_of(&device).unwrap_or_else(|| "microphone".to_owned());
    let supported = device
        .default_input_config()
        .map_err(|error| error.to_string())?;
    let format = supported.sample_format();
    let config: StreamConfig = supported.into();
    let mut capture = Capture {
        channels: usize::from(config.channels),
        resampler: Resampler::new(config.sample_rate, SAMPLE_RATE),
        stereo: Vec::new(),
        converted: Vec::new(),
        frame: Vec::with_capacity(FRAME_LEN),
        frames,
    };
    let on_error = move |error: cpal::Error| {
        if device_is_gone(error.kind()) {
            let _ = problems.send(Side::Input);
        }
    };
    macro_rules! build {
        ($sample:ty) => {
            device.build_input_stream(
                config,
                move |data: &[$sample], _: &cpal::InputCallbackInfo| capture.feed(data),
                on_error,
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
    Ok((stream, name))
}

fn open_output(
    host: &cpal::Host,
    wanted: Option<&str>,
    mixer: Arc<Mutex<Mixer>>,
    problems: UnboundedSender<Side>,
) -> Result<(cpal::Stream, String), String> {
    let device = pick(
        wanted,
        host.output_devices().ok().map(Iterator::collect),
        host.default_output_device(),
    )?;
    let name = name_of(&device).unwrap_or_else(|| "speakers".to_owned());
    let supported = device
        .default_output_config()
        .map_err(|error| error.to_string())?;
    let format = supported.sample_format();
    let config: StreamConfig = supported.into();
    let mut playback = Playback {
        channels: usize::from(config.channels),
        resampler: Resampler::new(SAMPLE_RATE, config.sample_rate),
        mixer,
        mixed: Vec::new(),
        stereo: Vec::new(),
        ready: VecDeque::new(),
    };
    let on_error = move |error: cpal::Error| {
        if device_is_gone(error.kind()) {
            let _ = problems.send(Side::Output);
        }
    };
    macro_rules! build {
        ($sample:ty) => {
            device.build_output_stream(
                config,
                move |data: &mut [$sample], _: &cpal::OutputCallbackInfo| playback.fill(data),
                on_error,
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
    Ok((stream, name))
}

impl AudioIo {
    /// Opens the named devices, or the system defaults. Either side may fail
    /// on its own; a call still works one way. Without `capture` no
    /// microphone is opened at all. `problems` hears about
    /// devices that stop working later. Blocks until the devices are open.
    pub fn start(
        mixer: Arc<Mutex<Mixer>>,
        frames: UnboundedSender<Vec<i16>>,
        problems: UnboundedSender<Side>,
        input: Option<String>,
        output: Option<String>,
        capture: bool,
    ) -> AudioIo {
        let (stop, stopped) = std_mpsc::channel::<()>();
        let (report, reported) = std_mpsc::channel();
        let spawned = thread::Builder::new()
            .name("rustcord-audio".to_owned())
            .spawn(move || {
                let host = cpal::default_host();
                // A watched screen share is only listened to; the microphone
                // stays closed so the system does not show it as in use.
                let input = if capture {
                    open_input(&host, input.as_deref(), frames, problems.clone())
                } else {
                    Err("not used".to_owned())
                };
                let output = open_output(&host, output.as_deref(), mixer, problems);
                let status = AudioStatus {
                    input: input
                        .as_ref()
                        .map(|(_, name)| name.clone())
                        .map_err(Clone::clone),
                    output: output
                        .as_ref()
                        .map(|(_, name)| name.clone())
                        .map_err(Clone::clone),
                };
                let _ = report.send(status);
                // Keeps the streams alive until the owner goes away.
                let _ = stopped.recv();
                drop((input, output));
            });
        let failed = |reason: &str| AudioStatus {
            input: Err(reason.to_owned()),
            output: Err(reason.to_owned()),
        };
        let status = match spawned {
            Ok(_) => reported
                .recv_timeout(Duration::from_secs(10))
                .unwrap_or_else(|_| failed("the sound system did not answer")),
            Err(_) => failed("could not start the audio thread"),
        };
        AudioIo {
            status,
            _stop: stop,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ramp(len: usize) -> Vec<Stereo> {
        (0..len)
            .map(|index| [index as f32, -(index as f32)])
            .collect()
    }

    #[test]
    fn only_a_lost_device_asks_for_a_restart() {
        assert!(!device_is_gone(cpal::ErrorKind::Xrun));
        assert!(!device_is_gone(cpal::ErrorKind::Other));
        assert!(device_is_gone(cpal::ErrorKind::DeviceNotAvailable));
        assert!(device_is_gone(cpal::ErrorKind::StreamInvalidated));
    }

    #[test]
    fn equal_rates_pass_through() {
        let mut resampler = Resampler::new(48_000, 48_000);
        let mut out = Vec::new();
        resampler.process(&ramp(5), &mut out);
        assert_eq!(out, ramp(5));
    }

    #[test]
    fn upsampling_doubles_the_frames_and_interpolates() {
        let mut resampler = Resampler::new(24_000, 48_000);
        let mut out = Vec::new();
        resampler.process(&[[2.0, 2.0], [4.0, 4.0]], &mut out);
        assert_eq!(out, vec![[0.0, 0.0], [1.0, 1.0], [2.0, 2.0], [3.0, 3.0]]);
    }

    #[test]
    fn the_frame_count_follows_the_rate_across_calls() {
        let mut resampler = Resampler::new(44_100, 48_000);
        let mut out = Vec::new();
        for _ in 0..100 {
            resampler.process(&ramp(441), &mut out);
        }
        assert!((47_999..=48_001).contains(&out.len()), "got {}", out.len());
    }

    #[test]
    fn downsampling_is_continuous_across_calls() {
        let mut whole = Vec::new();
        Resampler::new(96_000, 48_000).process(&ramp(64), &mut whole);
        let mut parts = Vec::new();
        let mut resampler = Resampler::new(96_000, 48_000);
        let input = ramp(64);
        for chunk in input.chunks(7) {
            resampler.process(chunk, &mut parts);
        }
        assert_eq!(whole, parts);
        assert_eq!(whole.len(), 32);
    }

    #[test]
    fn mono_is_copied_to_both_sides_and_extra_channels_are_dropped() {
        let mut out = Vec::new();
        to_stereo(&[0.5f32, -0.5], 1, &mut out);
        assert_eq!(out, vec![[0.5, 0.5], [-0.5, -0.5]]);
        to_stereo(&[0.1f32, 0.2, 0.3, 0.4, 0.5, 0.6], 3, &mut out);
        assert_eq!(out, vec![[0.1, 0.2], [0.4, 0.5]]);
    }

    #[test]
    fn captured_audio_leaves_in_whole_frames() {
        let (frames, mut received) = tokio::sync::mpsc::unbounded_channel();
        let mut capture = Capture {
            channels: 1,
            resampler: Resampler::new(48_000, 48_000),
            stereo: Vec::new(),
            converted: Vec::new(),
            frame: Vec::new(),
            frames,
        };
        capture.feed(&vec![0.5f32; 1000]);
        let frame = received.try_recv().unwrap();
        assert_eq!(frame.len(), FRAME_LEN);
        assert_eq!(frame[0], 16383);
        assert!(received.try_recv().is_err());
        capture.feed(&vec![0.5f32; 1000]);
        assert!(received.try_recv().is_ok());
    }

    #[test]
    fn playback_pulls_from_the_mixer_for_any_channel_count() {
        let mixer = Arc::new(Mutex::new(Mixer::default()));
        mixer.lock().unwrap().push(1, &[16384; FRAME_LEN * 4]);
        let mut playback = Playback {
            channels: 3,
            resampler: Resampler::new(48_000, 48_000),
            mixer,
            mixed: Vec::new(),
            stereo: Vec::new(),
            ready: VecDeque::new(),
        };
        let mut data = [9.0f32; 9];
        playback.fill(&mut data);
        assert_eq!(data, [0.5, 0.5, 0.0, 0.5, 0.5, 0.0, 0.5, 0.5, 0.0]);
        playback.channels = 1;
        let mut mono = [0i16; 2];
        playback.fill(&mut mono);
        assert_eq!(mono, [16384, 16384]);
    }
}
