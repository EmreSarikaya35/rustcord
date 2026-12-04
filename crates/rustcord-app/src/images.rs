//! Decoding pictures off the UI thread and keeping a bounded cache of them.

use std::collections::HashMap;
use std::sync::Arc;

use gpui_kit::RenderImage;
use image::{Frame, RgbaImage, imageops::FilterType};

/// Decoded pictures kept in memory, in bytes of pixel data.
const CACHE_BUDGET: usize = 96 * 1024 * 1024;

/// Largest file fetched for display, in bytes.
pub const MAX_DOWNLOAD: usize = 12 * 1024 * 1024;

/// Decodes a picture and scales it down so that it fits in `max_width` by
/// `max_height` device pixels. Animated pictures show their first frame.
pub fn decode(bytes: &[u8], max_width: u32, max_height: u32) -> Option<Arc<RenderImage>> {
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

pub enum Slot {
    Loading,
    Ready(Arc<RenderImage>),
    Failed,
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
        self.clock += 1;
        match self.entries.get_mut(url) {
            Some(entry) => {
                entry.last_used = self.clock;
                match &entry.slot {
                    Slot::Ready(image) => (Some(image.clone()), false),
                    Slot::Loading | Slot::Failed => (None, false),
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
        self.clock += 1;
        let bytes = image
            .as_ref()
            .and_then(|image| image.as_bytes(0))
            .map_or(0, <[u8]>::len);
        let slot = image.map_or(Slot::Failed, Slot::Ready);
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
