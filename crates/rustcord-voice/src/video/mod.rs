//! Video: cameras and screen shares.
//!
//! `h264` moves encoded frames in and out of RTP packets, `codec` turns
//! them into pictures and back.

pub mod codec;
pub mod h264;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use rustcord_proto::Id;

pub use codec::{Content, Picture, VideoError};

/// The newest picture of everyone whose video is being received.
///
/// The decoder puts pictures in, the interface takes them out. A picture
/// that was not taken in time is replaced by the next, so a slow reader
/// skips pictures instead of falling behind.
#[derive(Clone, Default)]
pub struct Pictures(Arc<Mutex<HashMap<Id, Picture>>>);

impl Pictures {
    /// Stores a picture. Returns whether the reader has to be told: `false`
    /// when an earlier picture was still waiting, since it was told then.
    pub fn put(&self, user: Id, picture: Picture) -> bool {
        match self.0.lock() {
            Ok(mut slots) => slots.insert(user, picture).is_none(),
            Err(_) => false,
        }
    }

    pub fn take(&self, user: Id) -> Option<Picture> {
        self.0.lock().ok()?.remove(&user)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reader_is_told_once_per_picture_it_has_not_taken() {
        let picture = |shade: u8| Picture {
            width: 1,
            height: 1,
            bgra: Arc::new(vec![shade; 4]),
        };
        let pictures = Pictures::default();
        assert!(pictures.put(Id(1), picture(1)));
        assert!(!pictures.put(Id(1), picture(2)));
        assert!(pictures.put(Id(2), picture(9)));
        assert_eq!(pictures.take(Id(1)), Some(picture(2)));
        assert_eq!(pictures.take(Id(1)), None);
        assert!(pictures.put(Id(1), picture(3)));
    }
}
