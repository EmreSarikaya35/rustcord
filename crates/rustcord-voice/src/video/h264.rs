//! H.264 over RTP (RFC 6184): cutting encoded frames into packets and
//! putting received packets back together.
//!
//! Frames are in Annex B form on both sides: each NAL unit is preceded by a
//! start code. Only the packet kinds Discord's clients use are handled:
//! single NAL units, STAP-A aggregates and FU-A fragments.

const START_CODE: [u8; 4] = [0, 0, 0, 1];
const NAL_IDR: u8 = 5;
const NAL_SPS: u8 = 7;
const NAL_STAP_A: u8 = 24;
const NAL_FU_A: u8 = 28;

/// The largest RTP payload produced. With headers and encryption this stays
/// well below the 1200 bytes that survive any sane network path.
pub const MAX_PAYLOAD: usize = 1100;

/// A frame is given up when it grows past this; no real frame is as large.
const MAX_FRAME: usize = 8 * 1024 * 1024;

/// The NAL units of an Annex B frame, without their start codes.
pub fn nal_units(frame: &[u8]) -> Vec<&[u8]> {
    let mut units = Vec::new();
    let mut start = None;
    let mut index = 0;
    while index + 3 <= frame.len() {
        if frame[index] == 0 && frame[index + 1] == 0 && frame[index + 2] == 1 {
            if let Some(start) = start {
                // A four-byte start code leaves a zero behind the unit.
                let mut end = index;
                if end > start && frame[end - 1] == 0 {
                    end -= 1;
                }
                if end > start {
                    units.push(&frame[start..end]);
                }
            }
            start = Some(index + 3);
            index += 3;
        } else {
            index += 1;
        }
    }
    if let Some(start) = start.filter(|start| *start < frame.len()) {
        units.push(&frame[start..]);
    }
    units
}

/// Whether a frame can be decoded without the ones before it.
pub fn is_keyframe(frame: &[u8]) -> bool {
    nal_units(frame)
        .iter()
        .any(|unit| matches!(unit[0] & 0x1f, NAL_IDR | NAL_SPS))
}

/// Cuts one encoded frame into RTP payloads. The last payload of the result
/// is the one to send with the marker bit.
pub fn packetize(frame: &[u8]) -> Vec<Vec<u8>> {
    let mut payloads = Vec::new();
    for unit in nal_units(frame) {
        if unit.len() <= MAX_PAYLOAD {
            payloads.push(unit.to_vec());
            continue;
        }
        let indicator = (unit[0] & 0xe0) | NAL_FU_A;
        let kind = unit[0] & 0x1f;
        let chunks: Vec<&[u8]> = unit[1..].chunks(MAX_PAYLOAD - 2).collect();
        let last = chunks.len() - 1;
        for (index, chunk) in chunks.into_iter().enumerate() {
            let mut header = kind;
            if index == 0 {
                header |= 0x80;
            }
            if index == last {
                header |= 0x40;
            }
            let mut payload = Vec::with_capacity(chunk.len() + 2);
            payload.extend_from_slice(&[indicator, header]);
            payload.extend_from_slice(chunk);
            payloads.push(payload);
        }
    }
    payloads
}

/// A complete frame put back together.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Assembled {
    pub timestamp: u32,
    /// Annex B, four-byte start codes.
    pub data: Vec<u8>,
}

/// Rebuilds the frames of one stream from its packets.
///
/// Packets are expected in order. A gap spoils the frame it falls in, and
/// since later frames build on earlier ones, everything up to the next
/// keyframe is withheld: showing it would smear the picture.
#[derive(Default)]
pub struct Depacketizer {
    data: Vec<u8>,
    timestamp: Option<u32>,
    next_sequence: Option<u16>,
    /// The frame being collected has lost a packet.
    spoiled: bool,
    /// A fragmented unit has started and not ended.
    in_fragment: bool,
    waiting_for_keyframe: bool,
}

impl Depacketizer {
    pub fn new() -> Self {
        Self {
            waiting_for_keyframe: true,
            ..Self::default()
        }
    }

    /// Whether frames are being withheld until a keyframe arrives.
    pub fn waiting_for_keyframe(&self) -> bool {
        self.waiting_for_keyframe
    }

    pub fn push(
        &mut self,
        sequence: u16,
        timestamp: u32,
        marker: bool,
        payload: &[u8],
    ) -> Option<Assembled> {
        let mut gap = false;
        if let Some(expected) = self.next_sequence {
            let ahead = sequence.wrapping_sub(expected);
            if ahead >= 0x8000 {
                // Older than what was already seen: a duplicate or a
                // straggler whose frame is long gone.
                return None;
            }
            gap = ahead != 0;
        }
        self.next_sequence = Some(sequence.wrapping_add(1));

        if self.timestamp != Some(timestamp) {
            if self.timestamp.is_some() {
                // The previous frame never got its last packet.
                self.waiting_for_keyframe = true;
            }
            self.data.clear();
            self.in_fragment = false;
            // A gap at the border may have eaten the start of this frame.
            self.spoiled = gap;
            self.timestamp = Some(timestamp);
        } else if gap {
            self.spoiled = true;
        }

        if !self.spoiled && !self.append(payload) {
            self.spoiled = true;
        }
        if !marker {
            return None;
        }

        let data = std::mem::take(&mut self.data);
        let spoiled = std::mem::take(&mut self.spoiled) || self.in_fragment;
        self.in_fragment = false;
        self.timestamp = None;
        if spoiled || data.is_empty() {
            self.waiting_for_keyframe = true;
            return None;
        }
        if self.waiting_for_keyframe {
            if !is_keyframe(&data) {
                return None;
            }
            self.waiting_for_keyframe = false;
        }
        Some(Assembled { timestamp, data })
    }

    /// Adds one payload to the frame. `false` means it made no sense.
    fn append(&mut self, payload: &[u8]) -> bool {
        let Some(&first) = payload.first() else {
            return false;
        };
        if self.data.len() + payload.len() > MAX_FRAME {
            return false;
        }
        match first & 0x1f {
            NAL_STAP_A => {
                let mut rest = &payload[1..];
                while rest.len() >= 2 {
                    let len = usize::from(u16::from_be_bytes([rest[0], rest[1]]));
                    let Some(unit) = rest.get(2..2 + len).filter(|unit| !unit.is_empty()) else {
                        return false;
                    };
                    self.data.extend_from_slice(&START_CODE);
                    self.data.extend_from_slice(unit);
                    rest = &rest[2 + len..];
                }
                rest.is_empty()
            }
            NAL_FU_A => {
                let Some(&header) = payload.get(1) else {
                    return false;
                };
                let (start, end) = (header & 0x80 != 0, header & 0x40 != 0);
                if start {
                    if self.in_fragment {
                        return false;
                    }
                    self.in_fragment = true;
                    self.data.extend_from_slice(&START_CODE);
                    self.data.push((first & 0xe0) | (header & 0x1f));
                } else if !self.in_fragment {
                    return false;
                }
                self.data.extend_from_slice(&payload[2..]);
                if end {
                    self.in_fragment = false;
                }
                true
            }
            1..=23 => {
                if self.in_fragment {
                    return false;
                }
                self.data.extend_from_slice(&START_CODE);
                self.data.extend_from_slice(payload);
                true
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(units: &[&[u8]]) -> Vec<u8> {
        let mut data = Vec::new();
        for unit in units {
            data.extend_from_slice(&START_CODE);
            data.extend_from_slice(unit);
        }
        data
    }

    fn big_unit(kind: u8, len: usize) -> Vec<u8> {
        let mut unit = vec![0x60 | kind];
        unit.extend((0..len).map(|i| (i % 251) as u8 + 2));
        unit
    }

    /// Sends a frame through, dropping the packets whose index is in `lost`.
    fn send(
        depacketizer: &mut Depacketizer,
        sequence: &mut u16,
        timestamp: u32,
        data: &[u8],
        lost: &[usize],
    ) -> Option<Assembled> {
        let payloads = packetize(data);
        let last = payloads.len() - 1;
        let mut out = None;
        for (index, payload) in payloads.iter().enumerate() {
            let this = *sequence;
            *sequence = sequence.wrapping_add(1);
            if lost.contains(&index) {
                continue;
            }
            out = out.or(depacketizer.push(this, timestamp, index == last, payload));
        }
        out
    }

    #[test]
    fn start_codes_of_both_lengths_split_a_frame() {
        let data = [0, 0, 1, 0x67, 9, 0, 0, 0, 1, 0x68, 8, 0, 0, 1, 0x65, 7, 7];
        let units = nal_units(&data);
        assert_eq!(units, [&[0x67, 9][..], &[0x68, 8], &[0x65, 7, 7]]);
        assert!(nal_units(&[]).is_empty());
        assert!(nal_units(&[0, 0, 1]).is_empty());
        assert!(nal_units(&[1, 2, 3, 4]).is_empty());
    }

    #[test]
    fn small_units_travel_whole_and_large_ones_in_fragments() {
        let idr = big_unit(NAL_IDR, 3000);
        let data = frame(&[&[0x67, 1, 2], &[0x68, 3], &idr]);
        let payloads = packetize(&data);
        assert_eq!(payloads[0], [0x67, 1, 2]);
        assert_eq!(payloads[1], [0x68, 3]);
        assert_eq!(payloads.len(), 2 + 3);
        assert!(payloads.iter().all(|payload| payload.len() <= MAX_PAYLOAD));
        assert_eq!(payloads[2][..2], [0x60 | NAL_FU_A, 0x80 | NAL_IDR]);
        assert_eq!(payloads[3][1], NAL_IDR);
        assert_eq!(payloads[4][1], 0x40 | NAL_IDR);
    }

    #[test]
    fn a_frame_survives_the_trip() {
        let idr = big_unit(NAL_IDR, 5000);
        let key = frame(&[&[0x67, 1, 2], &[0x68, 3], &idr]);
        let delta = frame(&[&big_unit(1, 2500)]);
        let mut depacketizer = Depacketizer::new();
        let mut sequence = 65_530; // wraps on the way
        let got = send(&mut depacketizer, &mut sequence, 1000, &key, &[]).unwrap();
        assert_eq!((got.timestamp, &got.data), (1000, &key));
        let got = send(&mut depacketizer, &mut sequence, 4000, &delta, &[]).unwrap();
        assert_eq!(got.data, delta);
    }

    #[test]
    fn nothing_is_shown_before_the_first_keyframe() {
        let mut depacketizer = Depacketizer::new();
        let mut sequence = 0;
        let delta = frame(&[&[0x61, 1, 2, 3]]);
        assert_eq!(send(&mut depacketizer, &mut sequence, 0, &delta, &[]), None);
        assert!(depacketizer.waiting_for_keyframe());
        let key = frame(&[&[0x67, 1], &[0x68, 1], &[0x65, 1]]);
        assert!(send(&mut depacketizer, &mut sequence, 3000, &key, &[]).is_some());
        assert!(send(&mut depacketizer, &mut sequence, 6000, &delta, &[]).is_some());
    }

    #[test]
    fn a_lost_packet_withholds_frames_until_the_next_keyframe() {
        let key = frame(&[&[0x67, 1], &[0x68, 1], &big_unit(NAL_IDR, 4000)]);
        let delta = frame(&[&big_unit(1, 4000)]);
        for lost in [0, 1, 3] {
            let mut depacketizer = Depacketizer::new();
            let mut sequence = 10;
            assert!(send(&mut depacketizer, &mut sequence, 0, &key, &[]).is_some());
            assert_eq!(
                send(&mut depacketizer, &mut sequence, 3000, &delta, &[lost]),
                None,
                "lost packet {lost}"
            );
            assert_eq!(
                send(&mut depacketizer, &mut sequence, 6000, &delta, &[]),
                None
            );
            assert!(send(&mut depacketizer, &mut sequence, 9000, &key, &[]).is_some());
            assert!(send(&mut depacketizer, &mut sequence, 12000, &delta, &[]).is_some());
        }
    }

    #[test]
    fn a_frame_that_never_ends_spoils_what_follows() {
        let key = frame(&[&[0x67, 1], &[0x68, 1], &[0x65, 1]]);
        let delta = frame(&[&big_unit(1, 4000)]);
        let mut depacketizer = Depacketizer::new();
        let mut sequence = 0;
        assert!(send(&mut depacketizer, &mut sequence, 0, &key, &[]).is_some());
        // The last packet, the one with the marker, is lost.
        let last = packetize(&delta).len() - 1;
        assert_eq!(
            send(&mut depacketizer, &mut sequence, 3000, &delta, &[last]),
            None
        );
        assert_eq!(
            send(&mut depacketizer, &mut sequence, 6000, &delta, &[]),
            None
        );
        assert!(send(&mut depacketizer, &mut sequence, 9000, &key, &[]).is_some());
    }

    #[test]
    fn duplicates_and_stragglers_are_ignored() {
        let key = frame(&[&[0x67, 1], &[0x68, 1], &[0x65, 1]]);
        let mut depacketizer = Depacketizer::new();
        let payloads = packetize(&key);
        assert_eq!(depacketizer.push(5, 0, false, &payloads[0]), None);
        assert_eq!(depacketizer.push(5, 0, false, &payloads[0]), None);
        assert_eq!(depacketizer.push(6, 0, false, &payloads[1]), None);
        assert_eq!(depacketizer.push(4, 0, false, &payloads[0]), None);
        assert_eq!(
            depacketizer.push(7, 0, true, &payloads[2]).unwrap().data,
            key
        );
    }

    #[test]
    fn aggregates_are_unpacked() {
        let mut depacketizer = Depacketizer::new();
        let stap = [NAL_STAP_A, 0, 2, 0x67, 1, 0, 1, 0x68];
        assert_eq!(depacketizer.push(0, 0, false, &stap), None);
        let got = depacketizer.push(1, 0, true, &[0x65, 9]).unwrap();
        assert_eq!(got.data, frame(&[&[0x67, 1], &[0x68], &[0x65, 9]]));
    }

    #[test]
    fn garbage_never_panics_and_never_yields_a_frame() {
        let mut depacketizer = Depacketizer::new();
        let junk: [&[u8]; 8] = [
            &[],
            &[NAL_STAP_A],
            &[NAL_STAP_A, 0],
            &[NAL_STAP_A, 0, 9, 1],
            &[NAL_STAP_A, 0, 0],
            &[NAL_FU_A],
            &[NAL_FU_A, 0x05, 1],
            &[0x1f, 1, 2],
        ];
        for (index, payload) in junk.iter().enumerate() {
            let index = index as u16;
            assert_eq!(
                depacketizer.push(index, u32::from(index), true, payload),
                None
            );
        }
    }
}
