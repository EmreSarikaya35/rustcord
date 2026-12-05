//! Decoding pictures off the UI thread and keeping a bounded cache of them.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::RenderImage;
use image::{Frame, RgbaImage, imageops::FilterType};

/// Decoded pictures kept in memory, in bytes of pixel data.
const CACHE_BUDGET: usize = 96 * 1024 * 1024;

/// Largest file fetched for display, in bytes.
pub const MAX_DOWNLOAD: usize = 12 * 1024 * 1024;

/// Whether animated pictures keep their frames; the user may turn it off.
static ANIMATE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

pub fn set_animated(on: bool) {
    ANIMATE.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Pixel data one animation may keep, in bytes; frames beyond it are left
/// out.
const ANIMATION_BUDGET: usize = 16 * 1024 * 1024;

/// Most frames kept of one animation.
const ANIMATION_FRAMES: usize = 150;

/// The frames of an animated GIF, WebP or PNG, scaled down to fit half the
/// asked size: moving pictures are kept smaller, there are many of each.
/// `None` for anything that does not move.
fn decode_animation(bytes: &[u8], max_width: u32, max_height: u32) -> Option<Vec<Frame>> {
    use image::AnimationDecoder;
    use image::codecs::{gif::GifDecoder, png::PngDecoder, webp::WebPDecoder};
    use std::io::Cursor;

    let frames = match image::guess_format(bytes).ok()? {
        image::ImageFormat::Gif => GifDecoder::new(Cursor::new(bytes)).ok()?.into_frames(),
        image::ImageFormat::WebP => {
            let decoder = WebPDecoder::new(Cursor::new(bytes)).ok()?;
            if !decoder.has_animation() {
                return None;
            }
            decoder.into_frames()
        }
        image::ImageFormat::Png => {
            let decoder = PngDecoder::new(Cursor::new(bytes)).ok()?;
            if !decoder.is_apng().ok()? {
                return None;
            }
            decoder.apng().ok()?.into_frames()
        }
        _ => return None,
    };
    let (max_width, max_height) = ((max_width / 2).max(1), (max_height / 2).max(1));
    let mut kept = Vec::new();
    let mut used = 0;
    for frame in frames.take(ANIMATION_FRAMES) {
        let Ok(frame) = frame else {
            break;
        };
        let delay = frame.delay();
        let mut rgba = frame.into_buffer();
        if rgba.width() > max_width || rgba.height() > max_height {
            rgba = image::DynamicImage::ImageRgba8(rgba)
                .resize(max_width, max_height, FilterType::Triangle)
                .into_rgba8();
        }
        used += rgba.as_raw().len();
        if used > ANIMATION_BUDGET && !kept.is_empty() {
            break;
        }
        // The renderer wants BGRA.
        for pixel in rgba.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
        kept.push(Frame::from_parts(rgba, 0, 0, delay));
    }
    (kept.len() > 1).then_some(kept)
}

/// Decodes a picture and scales it down so that it fits in `max_width` by
/// `max_height` device pixels. Animated pictures keep their frames.
pub fn decode(bytes: &[u8], max_width: u32, max_height: u32) -> Option<Arc<RenderImage>> {
    let animate = ANIMATE.load(std::sync::atomic::Ordering::Relaxed);
    if animate && let Some(frames) = decode_animation(bytes, max_width, max_height) {
        return Some(Arc::new(RenderImage::new(frames)));
    }
    let image = image::load_from_memory(bytes).ok()?;
    let image = if image.width() > max_width || image.height() > max_height {
        image.resize(max_width, max_height, FilterType::Triangle)
    } else {
        image
    };
    let mut rgba: RgbaImage = image.into_rgba8();
    // The renderer wants BGRA.
    for pixel in rgba.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    Some(Arc::new(RenderImage::new(vec![Frame::new(rgba)])))
}

/// How long a picture that failed to load is left alone before the next try.
pub const RETRY_AFTER: Duration = Duration::from_secs(30);

pub enum Slot {
    Loading,
    Ready(Arc<RenderImage>),
    /// Loading failed at this time.
    Failed(Instant),
}

struct Entry {
    slot: Slot,
    bytes: usize,
    last_used: u64,
}

/// Pictures by URL. Least recently drawn pictures are dropped first once the
/// budget is exceeded.
#[derive(Default)]
pub struct ImageCache {
    entries: HashMap<String, Entry>,
    total: usize,
    clock: u64,
}

impl ImageCache {
    /// The picture for a URL, if it is ready. `None` with `true` means it is
    /// not known yet and should be requested.
    pub fn get(&mut self, url: &str) -> (Option<Arc<RenderImage>>, bool) {
        self.get_at(url, Instant::now())
    }

    pub fn get_at(&mut self, url: &str, now: Instant) -> (Option<Arc<RenderImage>>, bool) {
        self.clock += 1;
        match self.entries.get_mut(url) {
            Some(entry) => {
                entry.last_used = self.clock;
                match &entry.slot {
                    Slot::Ready(image) => (Some(image.clone()), false),
                    Slot::Loading => (None, false),
                    Slot::Failed(at) => {
                        // A network hiccup must not blank a picture for good.
                        let retry = now.saturating_duration_since(*at) >= RETRY_AFTER;
                        if retry {
                            entry.slot = Slot::Loading;
                        }
                        (None, retry)
                    }
                }
            }
            None => {
                self.entries.insert(
                    url.to_owned(),
                    Entry {
                        slot: Slot::Loading,
                        bytes: 0,
                        last_used: self.clock,
                    },
                );
                (None, true)
            }
        }
    }

    /// Stores a finished download. Returns the pictures that were evicted to
    /// make room, so the renderer can release them too.
    pub fn insert(
        &mut self,
        url: String,
        image: Option<Arc<RenderImage>>,
    ) -> Vec<Arc<RenderImage>> {
        self.insert_at(url, image, Instant::now())
    }

    /// Lets every failed picture be asked for again the next time it is
    /// drawn; for when the connection is back.
    pub fn retry_failed(&mut self) {
        self.entries
            .retain(|_, entry| !matches!(entry.slot, Slot::Failed(_)));
    }

    pub fn insert_at(
        &mut self,
        url: String,
        image: Option<Arc<RenderImage>>,
        now: Instant,
    ) -> Vec<Arc<RenderImage>> {
        self.clock += 1;
        // Every frame of an animation has the size of the first.
        let bytes = image.as_ref().map_or(0, |image| {
            image.as_bytes(0).map_or(0, <[u8]>::len) * image.frame_count()
        });
        let slot = image.map_or(Slot::Failed(now), Slot::Ready);
        if let Some(old) = self.entries.insert(
            url,
            Entry {
                slot,
                bytes,
                last_used: self.clock,
            },
        ) {
            self.total -= old.bytes;
        }
        self.total += bytes;

        let mut evicted = Vec::new();
        while self.total > CACHE_BUDGET {
            let Some(oldest) = self
                .entries
                .iter()
                .filter(|(_, entry)| entry.bytes > 0)
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(url, _)| url.clone())
            else {
                break;
            };
            if let Some(entry) = self.entries.remove(&oldest) {
                self.total -= entry.bytes;
                if let Slot::Ready(image) = entry.slot {
                    evicted.push(image);
                }
            }
        }
        evicted
    }

    pub fn clear(&mut self) -> Vec<Arc<RenderImage>> {
        self.total = 0;
        self.entries
            .drain()
            .filter_map(|(_, entry)| match entry.slot {
                Slot::Ready(image) => Some(image),
                _ => None,
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    fn gif(frames: usize) -> Vec<u8> {
        let mut bytes = Vec::new();
        {
            let mut encoder = image::codecs::gif::GifEncoder::new(&mut bytes);
            for index in 0..frames {
                let shade = (index * 40) as u8;
                let picture = RgbaImage::from_pixel(8, 4, image::Rgba([shade, 0, 0, 255]));
                encoder.encode_frame(Frame::new(picture)).unwrap();
            }
        }
        bytes
    }

    #[test]
    fn an_animated_gif_keeps_its_frames_at_half_the_size() {
        let image = decode(&gif(3), 8, 8).unwrap();
        assert_eq!(image.frame_count(), 3);
        assert_eq!(image.size(0).width.0, 4);
        let mut cache = ImageCache::default();
        cache.insert("a".to_owned(), Some(image));
        assert_eq!(cache.total, 3 * 4 * 2 * 4);
    }

    #[test]
    fn a_gif_of_one_frame_is_a_plain_picture() {
        let image = decode(&gif(1), 8, 8).unwrap();
        assert_eq!(image.frame_count(), 1);
        assert_eq!(image.size(0).width.0, 8);
    }

    #[test]
    fn a_failed_picture_is_asked_for_again_later() {
        let mut cache = ImageCache::default();
        let start = Instant::now();
        assert!(cache.get_at("a", start).1);
        // Still loading: no second request.
        assert!(!cache.get_at("a", start).1);
        cache.insert_at("a".to_owned(), None, start);
        assert!(!cache.get_at("a", start + Duration::from_secs(1)).1);
        assert!(cache.get_at("a", start + RETRY_AFTER).1);
        // The retry is under way: again no second request.
        assert!(!cache.get_at("a", start + RETRY_AFTER).1);
    }

    #[test]
    fn failed_pictures_can_be_retried_at_once_after_a_reconnect() {
        let mut cache = ImageCache::default();
        let start = Instant::now();
        cache.get_at("a", start);
        cache.insert_at("a".to_owned(), None, start);
        cache.retry_failed();
        assert!(cache.get_at("a", start).1);
    }
}
