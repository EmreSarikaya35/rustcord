//! RTP packets and their transport encryption.
//!
//! Both supported modes ("rtpsize" AEAD) work the same way: the RTP header
//! up to and including the 4-byte extension preamble stays readable and is
//! authenticated; the extension body and the payload are encrypted; a 32-bit
//! counter, from which the nonce is built, is appended to the packet.

use aes_gcm::aead::{AeadInPlace, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};

/// Length of the fixed part of an RTP header.
pub const HEADER_LEN: usize = 12;
const TAG_LEN: usize = 16;
const NONCE_SUFFIX_LEN: usize = 4;
/// The playout delay extension (id 5) with a delay of zero, padded to a word.
const PLAYOUT_DELAY: [u8; 4] = [0x51, 0x00, 0x00, 0x00];

/// Samples per 20 ms frame at 48 kHz; also the RTP timestamp step.
pub const FRAME_SAMPLES: u32 = 960;

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum RtpError {
    #[error("the packet is too short")]
    Short,
    #[error("not an RTP version 2 packet")]
    Version,
    #[error("the packet failed authentication")]
    Authentication,
    #[error("the key must be 32 bytes")]
    Key,
    #[error("unsupported encryption mode `{0}`")]
    Mode(String),
}

/// The readable fields of an RTP packet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    pub payload_type: u8,
    pub marker: bool,
    pub sequence: u16,
    pub timestamp: u32,
    pub ssrc: u32,
    /// Length of the part that is not encrypted.
    clear_len: usize,
    /// Length of the encrypted extension body that precedes the payload.
    extension_len: usize,
}

impl Header {
    pub fn parse(packet: &[u8]) -> Result<Header, RtpError> {
        if packet.len() < HEADER_LEN {
            return Err(RtpError::Short);
        }
        if packet[0] >> 6 != 2 {
            return Err(RtpError::Version);
        }
        let csrc_count = usize::from(packet[0] & 0x0f);
        let has_extension = packet[0] & 0x10 != 0;
        let mut clear_len = HEADER_LEN + 4 * csrc_count;
        let mut extension_len = 0;
        if has_extension {
            let preamble = packet
                .get(clear_len..clear_len + 4)
                .ok_or(RtpError::Short)?;
            extension_len = 4 * usize::from(u16::from_be_bytes([preamble[2], preamble[3]]));
            clear_len += 4;
        }
        if packet.len() < clear_len {
            return Err(RtpError::Short);
        }
        Ok(Header {
            payload_type: packet[1] & 0x7f,
            marker: packet[1] & 0x80 != 0,
            sequence: u16::from_be_bytes([packet[2], packet[3]]),
            timestamp: u32::from_be_bytes([packet[4], packet[5], packet[6], packet[7]]),
            ssrc: u32::from_be_bytes([packet[8], packet[9], packet[10], packet[11]]),
            clear_len,
            extension_len,
        })
    }
}

/// Whether a datagram is RTCP rather than RTP. Both share the socket; RTCP
/// packet types 192 to 223 would be RTP payload types 64 to 95, which media
/// never uses.
pub fn is_rtcp(packet: &[u8]) -> bool {
    packet.len() >= 2 && (192..=223).contains(&packet[1])
}

enum Cipher {
    Aes(Box<Aes256Gcm>),
    XChaCha(Box<XChaCha20Poly1305>),
}

/// Encrypts outgoing and decrypts incoming packets of one voice session.
pub struct Transport {
    cipher: Cipher,
    counter: u32,
}

impl Transport {
    pub fn new(mode: &str, key: &[u8]) -> Result<Self, RtpError> {
        let cipher = match mode {
            "aead_aes256_gcm_rtpsize" => Cipher::Aes(Box::new(
                Aes256Gcm::new_from_slice(key).map_err(|_| RtpError::Key)?,
            )),
            "aead_xchacha20_poly1305_rtpsize" => Cipher::XChaCha(Box::new(
                XChaCha20Poly1305::new_from_slice(key).map_err(|_| RtpError::Key)?,
            )),
            other => return Err(RtpError::Mode(other.to_owned())),
        };
        Ok(Self { cipher, counter: 0 })
    }

    /// Builds an encrypted audio packet around an encoded frame.
    pub fn seal(
        &mut self,
        payload_type: u8,
        sequence: u16,
        timestamp: u32,
        ssrc: u32,
        frame: &[u8],
    ) -> Vec<u8> {
        let mut clear = Vec::with_capacity(HEADER_LEN);
        clear.extend_from_slice(&[0x80, payload_type & 0x7f]);
        clear.extend_from_slice(&sequence.to_be_bytes());
        clear.extend_from_slice(&timestamp.to_be_bytes());
        clear.extend_from_slice(&ssrc.to_be_bytes());
        self.seal_parts(clear, frame.to_vec())
    }

    /// Builds an encrypted video packet. Discord wants the playout delay
    /// header extension on every one of them; `marker` goes on the last
    /// packet of a frame.
    pub fn seal_video(
        &mut self,
        payload_type: u8,
        marker: bool,
        sequence: u16,
        timestamp: u32,
        ssrc: u32,
        payload: &[u8],
    ) -> Vec<u8> {
        let mut clear = Vec::with_capacity(HEADER_LEN + 4);
        clear.extend_from_slice(&[0x90, (payload_type & 0x7f) | (u8::from(marker) << 7)]);
        clear.extend_from_slice(&sequence.to_be_bytes());
        clear.extend_from_slice(&timestamp.to_be_bytes());
        clear.extend_from_slice(&ssrc.to_be_bytes());
        // One-byte extensions, one 32-bit word of them.
        clear.extend_from_slice(&[0xbe, 0xde, 0x00, 0x01]);
        let mut body = Vec::with_capacity(PLAYOUT_DELAY.len() + payload.len());
        body.extend_from_slice(&PLAYOUT_DELAY);
        body.extend_from_slice(payload);
        self.seal_parts(clear, body)
    }

    /// Builds an encrypted RTCP sender report, which tells the server how
    /// the stream's clock relates to wall time and how much was sent.
    pub fn seal_sender_report(
        &mut self,
        ssrc: u32,
        ntp: u64,
        rtp_timestamp: u32,
        packets: u32,
        bytes: u32,
    ) -> Vec<u8> {
        let mut clear = vec![0x80, 200, 0x00, 0x06];
        clear.extend_from_slice(&ssrc.to_be_bytes());
        let mut body = Vec::with_capacity(20);
        body.extend_from_slice(&ntp.to_be_bytes());
        body.extend_from_slice(&rtp_timestamp.to_be_bytes());
        body.extend_from_slice(&packets.to_be_bytes());
        body.extend_from_slice(&bytes.to_be_bytes());
        self.seal_parts(clear, body)
    }

    /// Encrypts `body` with `clear` as the authenticated, readable part.
    fn seal_parts(&mut self, clear: Vec<u8>, mut body: Vec<u8>) -> Vec<u8> {
        let mut packet = clear;
        self.counter = self.counter.wrapping_add(1);
        let suffix = self.counter.to_be_bytes();
        let tag = match &self.cipher {
            Cipher::Aes(cipher) => {
                let mut nonce = [0u8; 12];
                nonce[..4].copy_from_slice(&suffix);
                cipher
                    .encrypt_in_place_detached(Nonce::from_slice(&nonce), &packet, &mut body)
                    .map(|tag| tag.to_vec())
            }
            Cipher::XChaCha(cipher) => {
                let mut nonce = [0u8; 24];
                nonce[..4].copy_from_slice(&suffix);
                cipher
                    .encrypt_in_place_detached(XNonce::from_slice(&nonce), &packet, &mut body)
                    .map(|tag| tag.to_vec())
            }
        }
        // Encryption only fails for inputs far larger than a datagram.
        .unwrap_or_else(|_| vec![0; TAG_LEN]);
        packet.reserve(body.len() + TAG_LEN + NONCE_SUFFIX_LEN);
        packet.extend_from_slice(&body);
        packet.extend_from_slice(&tag);
        packet.extend_from_slice(&suffix);
        packet
    }

    /// Decrypts a received packet. Returns its header and the media payload
    /// with the header extension removed.
    pub fn open(&self, packet: &[u8]) -> Result<(Header, Vec<u8>), RtpError> {
        let header = Header::parse(packet)?;
        let encrypted_end = packet
            .len()
            .checked_sub(NONCE_SUFFIX_LEN)
            .filter(|end| *end >= header.clear_len + TAG_LEN)
            .ok_or(RtpError::Short)?;
        let (clear, rest) = packet.split_at(header.clear_len);
        let suffix = &packet[encrypted_end..];
        let sealed = &rest[..encrypted_end - header.clear_len];
        let (ciphertext, tag) = sealed.split_at(sealed.len() - TAG_LEN);
        let mut body = ciphertext.to_vec();
        match &self.cipher {
            Cipher::Aes(cipher) => {
                let mut nonce = [0u8; 12];
                nonce[..4].copy_from_slice(suffix);
                cipher.decrypt_in_place_detached(
                    Nonce::from_slice(&nonce),
                    clear,
                    &mut body,
                    tag.into(),
                )
            }
            Cipher::XChaCha(cipher) => {
                let mut nonce = [0u8; 24];
                nonce[..4].copy_from_slice(suffix);
                cipher.decrypt_in_place_detached(
                    XNonce::from_slice(&nonce),
                    clear,
                    &mut body,
                    tag.into(),
                )
            }
        }
        .map_err(|_| RtpError::Authentication)?;
        if body.len() < header.extension_len {
            return Err(RtpError::Short);
        }
        body.drain(..header.extension_len);
        if packet[0] & 0x20 != 0 {
            // Padding: the last byte says how many bytes to cut, itself
            // included.
            let padding = usize::from(body.last().copied().unwrap_or(0));
            if padding == 0 || padding > body.len() {
                return Err(RtpError::Short);
            }
            body.truncate(body.len() - padding);
        }
        Ok((header, body))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: [u8; 32] = [7; 32];

    #[test]
    fn sealed_packets_open_again_in_both_modes() {
        for mode in ["aead_aes256_gcm_rtpsize", "aead_xchacha20_poly1305_rtpsize"] {
            let mut sender = Transport::new(mode, &KEY).unwrap();
            let receiver = Transport::new(mode, &KEY).unwrap();
            let packet = sender.seal(120, 513, 96_000, 0xAABB_CCDD, b"opus frame");
            assert_eq!(&packet[..2], &[0x80, 120]);
            assert_eq!(packet.len(), 12 + 10 + 16 + 4);
            let (header, payload) = receiver.open(&packet).unwrap();
            assert_eq!(payload, b"opus frame");
            assert_eq!(
                (
                    header.payload_type,
                    header.sequence,
                    header.timestamp,
                    header.ssrc
                ),
                (120, 513, 96_000, 0xAABB_CCDD)
            );
        }
    }

    #[test]
    fn every_packet_uses_a_new_nonce() {
        let mut sender = Transport::new("aead_aes256_gcm_rtpsize", &KEY).unwrap();
        let first = sender.seal(120, 1, 0, 1, b"same");
        let second = sender.seal(120, 1, 0, 1, b"same");
        assert_eq!(&first[first.len() - 4..], &[0, 0, 0, 1]);
        assert_eq!(&second[second.len() - 4..], &[0, 0, 0, 2]);
        assert_ne!(first[12..16], second[12..16]);
    }

    #[test]
    fn tampering_is_detected() {
        let mut sender = Transport::new("aead_xchacha20_poly1305_rtpsize", &KEY).unwrap();
        let mut packet = sender.seal(120, 1, 0, 1, b"frame");
        // The header is authenticated although it is not encrypted.
        packet[3] ^= 1;
        assert_eq!(sender.open(&packet).unwrap_err(), RtpError::Authentication);
    }

    #[test]
    fn header_extension_is_stripped_from_the_payload() {
        // Build what a server sends: extension bit set, a one-word extension
        // whose body is encrypted together with the payload.
        let key = Aes256Gcm::new_from_slice(&KEY).unwrap();
        let mut clear = vec![0x90, 120, 0, 1, 0, 0, 0, 2, 0, 0, 0, 3];
        clear.extend_from_slice(&[0xBE, 0xDE, 0, 1]);
        let mut body = vec![0x10, 0xFF, 0, 0];
        body.extend_from_slice(b"voice");
        let mut nonce = [0u8; 12];
        nonce[..4].copy_from_slice(&[0, 0, 0, 9]);
        let tag = key
            .encrypt_in_place_detached(Nonce::from_slice(&nonce), &clear, &mut body)
            .unwrap();
        let mut packet = clear;
        packet.extend_from_slice(&body);
        packet.extend_from_slice(&tag);
        packet.extend_from_slice(&[0, 0, 0, 9]);

        let transport = Transport::new("aead_aes256_gcm_rtpsize", &KEY).unwrap();
        let (header, payload) = transport.open(&packet).unwrap();
        assert_eq!(payload, b"voice");
        assert_eq!((header.sequence, header.timestamp, header.ssrc), (1, 2, 3));
    }

    #[test]
    fn rejects_bad_input() {
        assert!(matches!(
            Transport::new("xsalsa20_poly1305", &KEY),
            Err(RtpError::Mode(_))
        ));
        assert!(matches!(
            Transport::new("aead_aes256_gcm_rtpsize", &[1; 5]),
            Err(RtpError::Key)
        ));
        let transport = Transport::new("aead_aes256_gcm_rtpsize", &KEY).unwrap();
        assert_eq!(transport.open(&[0x80; 8]).unwrap_err(), RtpError::Short);
        assert_eq!(transport.open(&[0x00; 40]).unwrap_err(), RtpError::Version);
    }

    #[test]
    fn tells_rtcp_from_rtp() {
        assert!(is_rtcp(&[0x80, 200, 0, 0]));
        assert!(is_rtcp(&[0x81, 201, 0, 0]));
        assert!(!is_rtcp(&[0x80, 120, 0, 0]));
        assert!(!is_rtcp(&[0x80, 0x80 | 120, 0, 0]));
    }

    #[test]
    fn video_packets_carry_the_marker_and_lose_their_extension_on_arrival() {
        for mode in ["aead_aes256_gcm_rtpsize", "aead_xchacha20_poly1305_rtpsize"] {
            let mut sender = Transport::new(mode, &[7; 32]).unwrap();
            let receiver = Transport::new(mode, &[7; 32]).unwrap();
            let packet = sender.seal_video(101, true, 9, 90_000, 77, b"nal unit");
            assert_eq!(packet[0], 0x90);
            assert_eq!(&packet[12..16], [0xbe, 0xde, 0, 1]);
            let (header, payload) = receiver.open(&packet).unwrap();
            assert!(header.marker);
            assert_eq!(
                (header.payload_type, header.sequence, header.ssrc),
                (101, 9, 77)
            );
            assert_eq!(payload, b"nal unit");
            let packet = sender.seal_video(101, false, 10, 90_000, 77, b"x");
            assert!(!receiver.open(&packet).unwrap().0.marker);
        }
    }

    #[test]
    fn padding_is_cut_off() {
        let mut sender = Transport::new("aead_aes256_gcm_rtpsize", &[7; 32]).unwrap();
        let receiver = Transport::new("aead_aes256_gcm_rtpsize", &[7; 32]).unwrap();
        let mut clear = vec![0xa0, 101];
        clear.extend_from_slice(&[0, 1, 0, 0, 0, 2, 0, 0, 0, 3]);
        let packet = sender.seal_parts(clear.clone(), vec![1, 2, 3, 0, 0, 3]);
        assert_eq!(receiver.open(&packet).unwrap().1, [1, 2, 3]);
        // A padding length that makes no sense is refused.
        let packet = sender.seal_parts(clear, vec![1, 2, 9]);
        assert_eq!(receiver.open(&packet), Err(RtpError::Short));
    }

    #[test]
    fn sender_reports_look_like_rtcp() {
        let mut sender = Transport::new("aead_aes256_gcm_rtpsize", &[7; 32]).unwrap();
        let report = sender.seal_sender_report(77, 1 << 40, 90_000, 10, 1000);
        assert!(is_rtcp(&report));
        assert_eq!(&report[..8], [0x80, 200, 0, 6, 0, 0, 0, 77]);
        assert_eq!(report.len(), 8 + 20 + 16 + 4);
    }
}
