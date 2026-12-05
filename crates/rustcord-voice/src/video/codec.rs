//! Turning H.264 into pictures and pictures into H.264.

use std::sync::Arc;

use openh264::OpenH264API;
use openh264::decoder::Decoder;
use openh264::encoder::{BitRate, Encoder, EncoderConfig, FrameRate, UsageType};
use openh264::formats::{BgraSliceU8, YUVBuffer, YUVSource};

/// The largest picture accepted from the network, per side.
pub const MAX_SIDE: usize = 4096;

#[derive(Debug, thiserror::Error)]
pub enum VideoError {
    #[error("the video codec failed: {0}")]
    Codec(String),
    #[error("a picture of {0}x{1} is not supported")]
    Size(usize, usize),
}

fn codec_error(error: openh264::Error) -> VideoError {
    VideoError::Codec(error.to_string())
}

/// One decoded picture, four bytes per pixel in blue, green, red, alpha
/// order, rows from the top.
#[derive(Clone, PartialEq, Eq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub bgra: Arc<Vec<u8>>,
}

impl std::fmt::Debug for Picture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Picture({}x{})", self.width, self.height)
    }
}

pub struct VideoDecoder {
    decoder: Decoder,
}

impl VideoDecoder {
    pub fn new() -> Result<Self, VideoError> {
        Ok(Self {
            decoder: Decoder::new().map_err(codec_error)?,
        })
    }

    /// Decodes one Annex B frame. `None` when the decoder needs more data
    /// before it can show anything.
    pub fn decode(&mut self, frame: &[u8]) -> Result<Option<Picture>, VideoError> {
        let Some(yuv) = self.decoder.decode(frame).map_err(codec_error)? else {
            return Ok(None);
        };
        let (width, height) = yuv.dimensions();
        if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE {
            return Err(VideoError::Size(width, height));
        }
        let mut bgra = vec![0u8; width * height * 4];
        yuv.write_rgba8(&mut bgra);
        for pixel in bgra.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
        Ok(Some(Picture {
            width: width as u32,
            height: height as u32,
            bgra: Arc::new(bgra),
        }))
    }
}

/// What a stream is encoded for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Content {
    Camera,
    Screen,
}

pub struct VideoEncoder {
    encoder: Encoder,
    width: usize,
    height: usize,
}

impl VideoEncoder {
    /// `width` and `height` must be even.
    pub fn new(
        width: usize,
        height: usize,
        frames_per_second: f32,
        bits_per_second: u32,
        content: Content,
    ) -> Result<Self, VideoError> {
        if width == 0 || height == 0 || !width.is_multiple_of(2) || !height.is_multiple_of(2) {
            return Err(VideoError::Size(width, height));
        }
        let config = EncoderConfig::new()
            .bitrate(BitRate::from_bps(bits_per_second))
            .max_frame_rate(FrameRate::from_hz(frames_per_second))
            .usage_type(match content {
                Content::Camera => UsageType::CameraVideoRealTime,
                Content::Screen => UsageType::ScreenContentRealTime,
            });
        let encoder =
            Encoder::with_api_config(OpenH264API::from_source(), config).map_err(codec_error)?;
        Ok(Self {
            encoder,
            width,
            height,
        })
    }

    pub fn size(&self) -> (usize, usize) {
        (self.width, self.height)
    }

    /// Makes the next frame one that can be decoded on its own.
    pub fn request_keyframe(&mut self) {
        self.encoder.force_intra_frame();
    }

    /// Encodes one picture of the size given at creation. The result is an
    /// Annex B frame; it is empty when the encoder skipped the picture.
    pub fn encode(&mut self, bgra: &[u8]) -> Result<Vec<u8>, VideoError> {
        if bgra.len() != self.width * self.height * 4 {
            return Err(VideoError::Size(self.width, self.height));
        }
        let yuv = YUVBuffer::from_bgra8_source(BgraSliceU8::new(bgra, (self.width, self.height)));
        let stream = self.encoder.encode(&yuv).map_err(codec_error)?;
        Ok(stream.to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::video::h264;

    /// A picture with a bright square on a dark ground, moved by `step`.
    fn picture(width: usize, height: usize, step: usize) -> Vec<u8> {
        let mut bgra = vec![0u8; width * height * 4];
        for y in 0..height {
            for x in 0..width {
                let inside = (x + step * 8) % width < width / 4 && y < height / 2;
                let pixel = &mut bgra[(y * width + x) * 4..][..4];
                pixel.copy_from_slice(if inside {
                    &[20, 40, 240, 255]
                } else {
                    &[30, 30, 30, 255]
                });
            }
        }
        bgra
    }

    #[test]
    fn pictures_survive_encoding_packets_and_decoding() {
        let (width, height) = (320, 240);
        let mut encoder = VideoEncoder::new(width, height, 30.0, 800_000, Content::Camera).unwrap();
        let mut decoder = VideoDecoder::new().unwrap();
        let mut depacketizer = h264::Depacketizer::new();
        let mut sequence = 0u16;
        let mut shown = 0;
        for step in 0..10 {
            let frame = encoder.encode(&picture(width, height, step)).unwrap();
            if frame.is_empty() {
                continue;
            }
            assert_eq!(h264::is_keyframe(&frame), step == 0);
            let payloads = h264::packetize(&frame);
            let last = payloads.len() - 1;
            let mut assembled = None;
            for (index, payload) in payloads.iter().enumerate() {
                assembled = depacketizer.push(sequence, step as u32 * 3000, index == last, payload);
                sequence += 1;
            }
            let assembled = assembled.expect("a whole frame");
            if let Some(picture) = decoder.decode(&assembled.data).unwrap() {
                shown += 1;
                assert_eq!((picture.width, picture.height), (320, 240));
                // Top left is inside the red square at step 0 and stays
                // red-ish while the square is there; the bottom is dark.
                let bottom = &picture.bgra[(200 * width + 300) * 4..][..4];
                assert!(bottom[0] < 80 && bottom[2] < 80, "{bottom:?}");
                if step == 0 {
                    let top = &picture.bgra[(10 * width + 10) * 4..][..4];
                    assert!(top[2] > 180 && top[0] < 90, "{top:?}");
                }
            }
        }
        assert!(shown >= 8, "only {shown} pictures came out");
    }

    #[test]
    fn a_keyframe_can_be_asked_for() {
        let mut encoder = VideoEncoder::new(160, 120, 15.0, 300_000, Content::Screen).unwrap();
        let first = encoder.encode(&picture(160, 120, 0)).unwrap();
        assert!(h264::is_keyframe(&first));
        let second = encoder.encode(&picture(160, 120, 1)).unwrap();
        assert!(!h264::is_keyframe(&second));
        encoder.request_keyframe();
        let third = encoder.encode(&picture(160, 120, 2)).unwrap();
        assert!(h264::is_keyframe(&third));
    }

    #[test]
    fn nonsense_is_refused_not_crashed_on() {
        assert!(VideoEncoder::new(0, 10, 30.0, 1, Content::Camera).is_err());
        assert!(VideoEncoder::new(321, 240, 30.0, 1, Content::Camera).is_err());
        let mut encoder = VideoEncoder::new(160, 120, 15.0, 300_000, Content::Camera).unwrap();
        assert!(encoder.encode(&[0; 7]).is_err());
        let mut decoder = VideoDecoder::new().unwrap();
        let _ = decoder.decode(&[0, 0, 0, 1, 0x65, 1, 2, 3]);
        let _ = decoder.decode(&[9; 100]);
        let _ = decoder.decode(&[]);
    }
}
