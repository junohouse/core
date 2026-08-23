//! Wake-on-LAN: one UDP broadcast, no connection to hold.
//!
//! Every other transport in this module owns a socket a driver's calls come back to. A sleeping
//! device answers nothing, so there is nothing to hold and nothing to reconnect — just a frame
//! on the wire and no reply expected. That is the whole reason this is its own tiny module
//! rather than a case inside [`super::line`]: it shares no state and no lifecycle with anything
//! that does.

use std::net::UdpSocket;

/// The magic packet: six bytes of `0xFF`, then the target MAC six times.
///
/// Devised by AMD in 1997 and unchanged since — a NIC in low-power mode watches for this exact
/// pattern anywhere in a frame and wakes the machine, without an IP stack or an OS to answer it.
fn magic_packet(mac: [u8; 6]) -> [u8; 102] {
    let mut packet = [0xFFu8; 102];
    for chunk in packet[6..].chunks_exact_mut(6) {
        chunk.copy_from_slice(&mac);
    }
    packet
}

/// `AA:BB:CC:DD:EE:FF` or `AA-BB-CC-DD-EE-FF`, both of which is what a device's own settings
/// screen shows, and both of which someone will type in verbatim.
fn parse_mac(mac: &str) -> Result<[u8; 6], String> {
    let mut out = [0u8; 6];
    let parts: Vec<&str> = mac.split(&[':', '-'][..]).collect();
    if parts.len() != 6 {
        return Err(format!("`{mac}` is not a MAC address"));
    }
    for (byte, part) in out.iter_mut().zip(parts) {
        *byte =
            u8::from_str_radix(part, 16).map_err(|_| format!("`{mac}` is not a MAC address"))?;
    }
    Ok(out)
}

/// Broadcast the magic packet to the limited broadcast address, port 9 (the discard port —
/// nothing is meant to answer, and nothing does).
///
/// ponytail: `255.255.255.255` only, not each interface's subnet-directed broadcast too. That
/// is every plain `wakeonlan` tool's default, and it is enough on a single flat home LAN — the
/// case this controller runs on. A segmented network where the router only forwards a
/// subnet-directed broadcast needs per-interface enumeration; add it if that turns up.
pub fn send(mac: &str) -> Result<(), String> {
    let mac = parse_mac(mac)?;
    let packet = magic_packet(mac);

    let socket = UdpSocket::bind("0.0.0.0:0").map_err(|e| format!("cannot open a socket: {e}"))?;
    socket
        .set_broadcast(true)
        .map_err(|e| format!("cannot broadcast: {e}"))?;
    socket
        .send_to(&packet, ("255.255.255.255", 9))
        .map_err(|e| format!("cannot broadcast: {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The layout a NIC's wake filter matches against, byte for byte — get this wrong and
    /// nothing on the network complains, the TV just never wakes.
    #[test]
    fn a_magic_packet_is_six_reserved_bytes_then_the_mac_sixteen_times() {
        let mac = [0x00, 0x1A, 0x2B, 0x3C, 0x4D, 0x5E];
        let packet = magic_packet(mac);
        assert_eq!(&packet[..6], &[0xFF; 6]);
        for chunk in packet[6..].chunks_exact(6) {
            assert_eq!(chunk, mac);
        }
        assert_eq!(packet.len(), 102);
    }

    #[test]
    fn a_mac_parses_with_colons_or_dashes() {
        assert_eq!(
            parse_mac("AA:BB:CC:DD:EE:FF").unwrap(),
            [0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF]
        );
        assert_eq!(
            parse_mac("aa-bb-cc-dd-ee-ff").unwrap(),
            [0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF]
        );
    }

    #[test]
    fn garbage_is_refused_rather_than_silently_sent_as_zeros() {
        assert!(parse_mac("not a mac").is_err());
        assert!(parse_mac("AA:BB:CC:DD:EE").is_err());
    }
}
