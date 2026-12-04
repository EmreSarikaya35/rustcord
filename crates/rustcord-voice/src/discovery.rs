//! IP discovery: asking the voice server which address and port it sees
//! this client's packets coming from, so media can find its way back
//! through a NAT.

/// Size of a discovery packet in both directions.
pub const PACKET_LEN: usize = 74;

const REQUEST: u16 = 1;
const RESPONSE: u16 = 2;
/// Length of everything after the type and length fields.
const BODY_LEN: u16 = 70;

pub fn request(ssrc: u32) -> [u8; PACKET_LEN] {
    let mut packet = [0u8; PACKET_LEN];
    packet[0..2].copy_from_slice(&REQUEST.to_be_bytes());
    packet[2..4].copy_from_slice(&BODY_LEN.to_be_bytes());
    packet[4..8].copy_from_slice(&ssrc.to_be_bytes());
    packet
}

/// The external address and port in a discovery response, or `None` when
/// the packet is something else.
pub fn parse_response(packet: &[u8]) -> Option<(String, u16)> {
    if packet.len() != PACKET_LEN || u16::from_be_bytes([packet[0], packet[1]]) != RESPONSE {
        return None;
    }
    let address = &packet[8..72];
    let end = address
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(address.len());
    let address = std::str::from_utf8(&address[..end]).ok()?;
    if address.is_empty() {
        return None;
    }
    Some((
        address.to_owned(),
        u16::from_be_bytes([packet[72], packet[73]]),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_carries_type_length_and_ssrc() {
        let packet = request(0x0102_0304);
        assert_eq!(&packet[..8], &[0, 1, 0, 70, 1, 2, 3, 4]);
        assert!(packet[8..].iter().all(|byte| *byte == 0));
    }

    #[test]
    fn response_yields_address_and_port() {
        let mut packet = request(1);
        packet[1] = 2;
        packet[8..19].copy_from_slice(b"203.0.113.7");
        packet[72..74].copy_from_slice(&50_123u16.to_be_bytes());
        assert_eq!(
            parse_response(&packet),
            Some(("203.0.113.7".to_owned(), 50_123))
        );
    }

    #[test]
    fn other_packets_are_not_responses() {
        assert_eq!(parse_response(&request(1)), None);
        assert_eq!(parse_response(&[0, 2, 0, 70]), None);
    }
}
