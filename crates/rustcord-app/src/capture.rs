//! Taking pictures from the camera or the screen for a call.
//!
//! A source is opened on a thread of its own, which then hands a steady
//! stream of pictures to the call and, for the user's own tile, to the
//! window. Dropping the [`Capture`] stops it.

use crate::i18n::t;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use image::RgbaImage;
use rustcord_voice::{Picture, VideoInput, VideoShape};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Camera,
    Screen,
}

impl Kind {
    /// Pictures per second.
    fn rate(self) -> u32 {
        match self {
            Kind::Camera => 30,
            Kind::Screen => SCREEN_RATE.load(Ordering::Relaxed).clamp(5, 60),
        }
    }

    /// The most rows a picture from this source is sent with.
    fn max_height(self) -> u32 {
        match self {
            Kind::Camera => MAX_HEIGHT,
            Kind::Screen => SCREEN_HEIGHT.load(Ordering::Relaxed).clamp(360, 2160),
        }
    }

    /// How much data a second pictures of this height are sent with.
    fn bits_per_second(self, height: u32) -> u32 {
        match self {
            Kind::Camera => 1_500_000,
            // More for sharper and for smoother pictures, though less than
            // in proportion: neighboring pictures of a screen are alike.
            Kind::Screen => {
                let sharp = match height {
                    0..=720 => 2_500_000.0,
                    721..=1080 => 4_500_000.0,
                    1081..=1440 => 7_000_000.0,
                    _ => 9_000_000.0,
                };
                let smooth = match self.rate() {
                    0..=15 => 1.0,
                    16..=30 => 1.6,
                    _ => 2.2,
                };
                (sharp * smooth) as u32
            }
        }
    }
}

/// The height that stands for "as large as the screen is".
pub const SOURCE_HEIGHT: u16 = 2160;
/// The sharpest and smoothest stream offered without the FakeNitro plugin.
pub const FREE_HEIGHT: u16 = 720;
pub const FREE_RATE: u8 = 30;

/// The quality a shared screen really gets: what was chosen, held to the
/// free limits unless they are lifted.
pub fn allowed_quality(height: u16, rate: u8, unlocked: bool) -> (u16, u8) {
    if unlocked {
        (height, rate)
    } else {
        (height.min(FREE_HEIGHT), rate.min(FREE_RATE))
    }
}

static SCREEN_HEIGHT: AtomicU32 = AtomicU32::new(720);
static SCREEN_RATE: AtomicU32 = AtomicU32::new(15);

/// Sets how sharp and how smooth the next shared screen is.
pub fn set_screen_quality(height: u16, frames_per_second: u8) {
    SCREEN_HEIGHT.store(u32::from(height), Ordering::Relaxed);
    SCREEN_RATE.store(u32::from(frames_per_second), Ordering::Relaxed);
}

/// Sent pictures are at most this high; larger sources are scaled down.
const MAX_HEIGHT: u32 = 720;
/// How long a source gets to open before it counts as failed. A first use
/// may wait on the system asking the user for permission.
const OPEN_TIMEOUT: Duration = Duration::from_secs(60);

/// The shape video from a source of this size is sent in: the same
/// proportions, at most [`MAX_HEIGHT`] high, with even sides as the codec
/// requires.
pub fn shape_for(width: u32, height: u32, kind: Kind) -> VideoShape {
    let (width, height) = (width.max(2), height.max(2));
    let scale = f64::from(kind.max_height().min(height)) / f64::from(height);
    let even = |side: f64| ((side.round() as u32) / 2 * 2).max(2);
    let height = even(f64::from(height) * scale);
    VideoShape {
        width: even(f64::from(width) * scale),
        height,
        frames_per_second: kind.rate(),
        bits_per_second: kind.bits_per_second(height),
    }
}

/// Scales a picture to exactly `width` by `height` and reorders its bytes
/// to blue, green, red, alpha.
pub fn fit(picture: &RgbaImage, width: u32, height: u32) -> Vec<u8> {
    let scaled;
    let picture = if picture.dimensions() == (width, height) {
        picture
    } else {
        scaled = image::imageops::thumbnail(picture, width, height);
        &scaled
    };
    let mut bgra = picture.as_raw().clone();
    for pixel in bgra.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    bgra
}

/// Something that yields pictures.
trait Source {
    fn size(&self) -> (u32, u32);
    fn next(&mut self) -> Result<RgbaImage, String>;
}

/// A running camera or screen capture.
pub struct Capture {
    stop: Arc<AtomicBool>,
    pub shape: VideoShape,
    feed: mpsc::Sender<VideoInput>,
}

impl std::fmt::Debug for Capture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Capture({}x{})", self.shape.width, self.shape.height)
    }
}

impl Capture {
    /// Where the pictures go from now on. Until this is called they are
    /// only shown to the user.
    pub fn send_to(&self, input: VideoInput) {
        let _ = self.feed.send(input);
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Opens the camera or the main screen. Blocks until the source is open,
/// which can take as long as the user needs to answer a permission prompt.
/// `preview` gets every picture that is taken.
pub fn start(kind: Kind, preview: impl Fn(Picture) + Send + 'static) -> Result<Capture, String> {
    let stop = Arc::new(AtomicBool::new(false));
    let (opened, wait_opened) = mpsc::channel::<Result<(u32, u32), String>>();
    let (feed, inputs) = mpsc::channel::<VideoInput>();
    let stopped = stop.clone();
    std::thread::Builder::new()
        .name("rustcord-capture".to_owned())
        .spawn(move || {
            // Opened here: capture handles must stay on their thread.
            let mut source = match open(kind) {
                Ok(source) => source,
                Err(reason) => {
                    let _ = opened.send(Err(reason));
                    return;
                }
            };
            let (width, height) = source.size();
            let shape = shape_for(width, height, kind);
            if opened.send(Ok((width, height))).is_err() {
                return;
            }
            let pause = Duration::from_secs(1) / kind.rate();
            let mut input: Option<VideoInput> = None;
            let mut failures = 0;
            while !stopped.load(Ordering::Relaxed) {
                let started = Instant::now();
                if let Ok(newer) = inputs.try_recv() {
                    input = Some(newer);
                }
                match source.next() {
                    Ok(picture) => {
                        failures = 0;
                        let bgra = fit(&picture, shape.width, shape.height);
                        if let Some(sink) = &input
                            && !sink.push(bgra.clone())
                        {
                            // The call ended; keep showing the preview
                            // until the owner lets go.
                            input = None;
                        }
                        preview(Picture {
                            width: shape.width,
                            height: shape.height,
                            bgra: Arc::new(bgra),
                        });
                    }
                    Err(_) => {
                        failures += 1;
                        if failures > 50 {
                            return;
                        }
                    }
                }
                std::thread::sleep(pause.saturating_sub(started.elapsed()));
            }
        })
        .map_err(|_| t("could not start the capture thread").to_owned())?;
    let (width, height) = wait_opened
        .recv_timeout(OPEN_TIMEOUT)
        .map_err(|_| t("the device did not answer").to_owned())??;
    Ok(Capture {
        stop,
        shape: shape_for(width, height, kind),
        feed,
    })
}

fn open(kind: Kind) -> Result<Box<dyn Source>, String> {
    match kind {
        Kind::Camera => camera::open(),
        Kind::Screen => screen::open(),
    }
}

#[cfg(feature = "camera")]
mod camera {
    use image::RgbaImage;
    use nokhwa::Camera;
    use nokhwa::pixel_format::RgbAFormat;
    use nokhwa::utils::{
        CameraFormat, CameraIndex, FrameFormat, RequestedFormat, RequestedFormatType, Resolution,
    };

    use super::Source;

    struct Webcam(Camera);

    impl Source for Webcam {
        fn size(&self) -> (u32, u32) {
            let resolution = self.0.resolution();
            (resolution.width(), resolution.height())
        }

        fn next(&mut self) -> Result<RgbaImage, String> {
            let frame = self.0.frame().map_err(|error| error.to_string())?;
            frame
                .decode_image::<RgbAFormat>()
                .map_err(|error| error.to_string())
        }
    }

    /// Asks the system for permission where it wants to be asked.
    fn allowed() -> bool {
        if !cfg!(target_os = "macos") {
            return true;
        }
        let (answer, answered) = std::sync::mpsc::channel();
        nokhwa::nokhwa_initialize(move |granted| {
            let _ = answer.send(granted);
        });
        answered
            .recv_timeout(std::time::Duration::from_secs(55))
            .unwrap_or(false)
    }

    pub fn open() -> Result<Box<dyn Source>, String> {
        if !allowed() {
            return Err(crate::i18n::t("the system did not allow using the camera").to_owned());
        }
        // Cameras differ in what they can deliver: built-in ones on macOS
        // know neither MJPEG nor every size. Each request is tried in turn,
        // and one only counts once a picture really arrived and was read.
        let size = Resolution::new(1280, 720);
        let closest = |format| RequestedFormatType::Closest(CameraFormat::new(size, format, 30));
        let requests = [
            closest(FrameFormat::NV12),
            closest(FrameFormat::YUYV),
            closest(FrameFormat::MJPEG),
            RequestedFormatType::HighestFrameRate(30),
            RequestedFormatType::AbsoluteHighestFrameRate,
            RequestedFormatType::AbsoluteHighestResolution,
            RequestedFormatType::None,
        ];
        let mut reason = String::new();
        for (attempt, request) in requests.into_iter().enumerate() {
            match open_with(request) {
                Ok(webcam) => {
                    let format = webcam.0.camera_format();
                    crate::log::line(&format!(
                        "camera opened on attempt {}: {}x{} {:?} {} fps",
                        attempt + 1,
                        format.resolution().width(),
                        format.resolution().height(),
                        format.format(),
                        format.frame_rate()
                    ));
                    return Ok(Box::new(webcam));
                }
                Err(error) => {
                    crate::log::line(&format!("camera attempt {} failed: {error}", attempt + 1));
                    reason = error;
                }
            }
        }
        Err(reason)
    }

    /// Opens the first camera with one kind of request and reads a picture
    /// to prove that it works.
    fn open_with(request: RequestedFormatType) -> Result<Webcam, String> {
        let request = RequestedFormat::new::<RgbAFormat>(request);
        let mut camera =
            Camera::new(CameraIndex::Index(0), request).map_err(|error| error.to_string())?;
        camera.open_stream().map_err(|error| error.to_string())?;
        let mut webcam = Webcam(camera);
        // The first pictures of a camera that is waking up may be empty.
        let mut reason = String::new();
        for _ in 0..5 {
            match webcam.next() {
                Ok(_) => return Ok(webcam),
                Err(error) => reason = error,
            }
        }
        let _ = webcam.0.stop_stream();
        Err(reason)
    }
}

#[cfg(not(feature = "camera"))]
mod camera {
    pub fn open() -> Result<Box<dyn super::Source>, String> {
        Err(crate::i18n::t("this build has no camera support").to_owned())
    }
}

/// What a shared screen shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(not(feature = "screen-share"), allow(dead_code))]
pub enum ScreenSource {
    /// The main screen.
    #[default]
    Primary,
    /// One screen, by the id the system gives it.
    Monitor(u32),
    /// One window, by the id the system gives it.
    Window(u32),
}

/// A screen or window that can be shared, as the picker shows it.
#[derive(Clone, Debug)]
pub struct SourceInfo {
    pub source: ScreenSource,
    pub name: String,
    /// A small picture of what it shows now.
    pub thumbnail: Option<RgbaImage>,
}

static SCREEN_SOURCE: std::sync::Mutex<ScreenSource> = std::sync::Mutex::new(ScreenSource::Primary);

/// Sets what the next shared screen shows.
pub fn set_screen_source(source: ScreenSource) {
    if let Ok(mut chosen) = SCREEN_SOURCE.lock() {
        *chosen = source;
    }
}

#[cfg_attr(not(feature = "screen-share"), allow(dead_code))]
fn screen_source() -> ScreenSource {
    SCREEN_SOURCE
        .lock()
        .map(|chosen| *chosen)
        .unwrap_or_default()
}

/// The screens and the windows that can be shared, each with a small
/// picture. Slow: every one of them is photographed.
pub fn list_sources() -> (Vec<SourceInfo>, Vec<SourceInfo>) {
    screen::list()
}

/// The width of the pictures in the picker.
#[cfg_attr(not(feature = "screen-share"), allow(dead_code))]
const THUMBNAIL_WIDTH: u32 = 416;

#[cfg(feature = "screen-share")]
mod screen {
    use image::RgbaImage;
    use xcap::{Monitor, Window};

    use super::{ScreenSource, Source, SourceInfo};

    enum Target {
        Monitor(Monitor),
        Window(Window),
    }

    struct Screen {
        target: Target,
        size: (u32, u32),
    }

    impl Target {
        fn capture(&self) -> Result<RgbaImage, String> {
            match self {
                Target::Monitor(monitor) => monitor.capture_image(),
                Target::Window(window) => window.capture_image(),
            }
            .map_err(|error| error.to_string())
        }
    }

    impl Source for Screen {
        fn size(&self) -> (u32, u32) {
            self.size
        }

        fn next(&mut self) -> Result<RgbaImage, String> {
            self.target.capture()
        }
    }

    fn primary(monitors: &[Monitor]) -> Option<Monitor> {
        monitors
            .iter()
            .find(|monitor| monitor.is_primary().unwrap_or(false))
            .or(monitors.first())
            .cloned()
    }

    pub fn open() -> Result<Box<dyn Source>, String> {
        let missing = || crate::i18n::t("no screen was found").to_owned();
        let monitors = || Monitor::all().map_err(|error| error.to_string());
        let target = match super::screen_source() {
            ScreenSource::Primary => Target::Monitor(primary(&monitors()?).ok_or_else(missing)?),
            ScreenSource::Monitor(id) => {
                let monitors = monitors()?;
                let chosen = monitors.iter().find(|m| m.id().ok() == Some(id)).cloned();
                // A screen that was unplugged meanwhile: the main one instead.
                Target::Monitor(chosen.or_else(|| primary(&monitors)).ok_or_else(missing)?)
            }
            ScreenSource::Window(id) => Target::Window(
                Window::all()
                    .map_err(|error| error.to_string())?
                    .into_iter()
                    .find(|w| w.id().ok() == Some(id))
                    .ok_or_else(|| crate::i18n::t("that window is no longer open").to_owned())?,
            ),
        };
        // The first picture tells the real size, which on high-density
        // screens is larger than what the system reports.
        let first = target.capture()?;
        Ok(Box::new(Screen {
            target,
            size: first.dimensions(),
        }))
    }

    fn small(picture: &RgbaImage) -> RgbaImage {
        let (width, height) = picture.dimensions();
        let scaled = (u64::from(height) * u64::from(super::THUMBNAIL_WIDTH)
            / u64::from(width.max(1)))
        .clamp(1, 1000) as u32;
        image::imageops::thumbnail(picture, super::THUMBNAIL_WIDTH, scaled)
    }

    pub fn list() -> (Vec<SourceInfo>, Vec<SourceInfo>) {
        let mut screens = Vec::new();
        for (index, monitor) in Monitor::all().unwrap_or_default().into_iter().enumerate() {
            let Ok(id) = monitor.id() else { continue };
            screens.push(SourceInfo {
                source: ScreenSource::Monitor(id),
                name: crate::i18n::fill(
                    crate::i18n::t("Screen {number}"),
                    &[("number", &(index + 1).to_string())],
                ),
                thumbnail: monitor.capture_image().ok().map(|p| small(&p)),
            });
        }
        let own = std::process::id();
        let mut windows = Vec::new();
        for window in Window::all().unwrap_or_default() {
            let Ok(id) = window.id() else { continue };
            let title = window.title().unwrap_or_default();
            let app = window.app_name().unwrap_or_default();
            let (width, height) = (window.width().unwrap_or(0), window.height().unwrap_or(0));
            // Bars, docks and other helper surfaces are windows too.
            if window.is_minimized().unwrap_or(false)
                || window.pid().ok() == Some(own)
                || width < 120
                || height < 90
                || (title.is_empty() && app.is_empty())
            {
                continue;
            }
            let Ok(picture) = window.capture_image() else {
                continue;
            };
            windows.push(SourceInfo {
                source: ScreenSource::Window(id),
                name: if title.is_empty() { app } else { title },
                thumbnail: Some(small(&picture)),
            });
            if windows.len() >= 24 {
                break;
            }
        }
        (screens, windows)
    }
}

#[cfg(not(feature = "screen-share"))]
mod screen {
    pub fn open() -> Result<Box<dyn super::Source>, String> {
        Err(crate::i18n::t("this build has no screen sharing support").to_owned())
    }

    pub fn list() -> (Vec<super::SourceInfo>, Vec<super::SourceInfo>) {
        (Vec::new(), Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stream_quality_is_held_to_the_free_limits_unless_unlocked() {
        assert_eq!(allowed_quality(1440, 60, false), (720, 30));
        assert_eq!(allowed_quality(720, 15, false), (720, 15));
        assert_eq!(allowed_quality(1440, 60, true), (1440, 60));
        assert_eq!(
            allowed_quality(SOURCE_HEIGHT, 60, true),
            (SOURCE_HEIGHT, 60)
        );
    }

    #[test]
    fn large_sources_are_scaled_down_and_sides_are_even() {
        let shape = shape_for(3456, 2234, Kind::Screen);
        assert_eq!((shape.width, shape.height), (1114, 720));
        assert_eq!(shape.frames_per_second, 15);
        let shape = shape_for(1280, 720, Kind::Camera);
        assert_eq!(
            (shape.width, shape.height, shape.frames_per_second),
            (1280, 720, 30)
        );
        // Small sources are not blown up; odd sides are made even.
        let shape = shape_for(641, 481, Kind::Camera);
        assert_eq!((shape.width, shape.height), (640, 480));
        let shape = shape_for(0, 0, Kind::Camera);
        assert_eq!((shape.width, shape.height), (2, 2));
    }

    #[test]
    fn pictures_are_fitted_and_reordered() {
        let picture = RgbaImage::from_pixel(4, 4, image::Rgba([10, 20, 30, 255]));
        assert_eq!(fit(&picture, 4, 4)[..4], [30, 20, 10, 255]);
        let small = fit(&picture, 2, 2);
        assert_eq!(small.len(), 2 * 2 * 4);
        assert_eq!(small[..4], [30, 20, 10, 255]);
    }
}
