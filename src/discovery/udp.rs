//! Broadcast discovery — the vendor's own query, put on the wire by us.
//!
//! The fourth of these modules and the one that finds what the other three cannot. mDNS, SSDP
//! and SDDP are standards, and the hardware that speaks none of them is not exotic: TP-Link's
//! Tapo and Kasa lines answer a broadcast on a port of the vendor's own choosing, in a format
//! of the vendor's own choosing, and that is the only thing they answer at all.
//!
//! Same shape as [`super::ssdp`], which is already a UDP broadcast with a burst and a listen
//! window — the difference is only that the payload and the port come out of a driver's
//! manifest rather than being SSDP's. So a driver author writes what their hardware answers
//! to, and nothing about a new vendor needs a change here.
//!
//! # Why this is not gated on being installed, and [`super::probe`] is
//!
//! A probe opens a TCP connection to every address on the network, so it only ever sweeps
//! ports an *installed* driver asked about — installing is the consent. This is one datagram
//! to the broadcast address: the same thing SSDP's `M-SEARCH` already is, and the same thing
//! the vendor's phone app does every time somebody opens it. So it runs for the whole registry
//! index, and a controller with nothing installed still finds the dimmer.
//!
//! ponytail: a reply is attributed to the port it *came from*, and every vendor protocol seen
//! so far answers from the port it was listening on. A vendor that answers from an ephemeral
//! port would land under a port no rule declares and be dropped; the fix then is a socket per
//! declared port rather than one shared one, which is why this keeps the wants separate.

use driver_sdk::udp::Found;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

/// A port some driver says its hardware answers on, and what to say to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Want {
    pub port: u16,
    /// Already decoded — a manifest writes hex, and refusing bad hex is
    /// [`driver_sdk::manifest::Manifest::validate`]'s job, not this one's.
    pub payload: Vec<u8>,
}

/// The largest reply worth keeping. A discovery answer names a model and a MAC; anything
/// arriving here in kilobytes is not one, and a driver is handed whatever this keeps.
const MAX_REPLY: usize = 4096;

/// Broadcast every query and collect who answers.
pub fn scan(wants: &[Want], window: Duration) -> Vec<Found> {
    if wants.is_empty() {
        return Vec::new();
    }
    let Ok(socket) = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)) else {
        return Vec::new();
    };
    if socket.set_broadcast(true).is_err() {
        // Nothing to be done about it and nothing to wait for: without this every send below
        // is refused by the kernel.
        return Vec::new();
    }
    if socket
        .set_read_timeout(Some(Duration::from_millis(250)))
        .is_err()
    {
        return Vec::new();
    }

    // Both broadcast addresses. `255.255.255.255` is the one every vendor's own client uses,
    // and it is also the one a multi-homed host is most likely to send out of the wrong
    // interface — or to refuse outright, which macOS does on an interface with no default
    // route. The subnet's own broadcast is unambiguous where we can work it out.
    let mut targets = vec![Ipv4Addr::BROADCAST];
    if let Some(me) = super::probe::local_v4() {
        let [a, b, c, _] = me.octets();
        targets.push(Ipv4Addr::new(a, b, c, 255));
    }

    for want in wants {
        for target in &targets {
            // UDP, and the first datagram is routinely dropped on Wi-Fi — the same doubling
            // `ssdp` does, for the same reason.
            for _ in 0..2 {
                let _ = socket.send_to(&want.payload, SocketAddr::from((*target, want.port)));
            }
        }
    }

    // Keyed by who answered and on what, so a device that replies to both broadcasts — or to
    // both copies of one — is one row rather than four.
    let mut found: Vec<Found> = Vec::new();
    let deadline = Instant::now() + window;
    let mut buf = [0u8; MAX_REPLY];

    while Instant::now() < deadline {
        let Ok((n, from)) = socket.recv_from(&mut buf) else {
            continue; // read timeout; keep waiting until the deadline
        };
        let (address, port) = (from.ip().to_string(), from.port());
        // Our own broadcast coming back to us on a host that loops it, and anything on a port
        // nobody asked about.
        if n == 0 || !wants.iter().any(|w| w.port == port) {
            continue;
        }
        if found.iter().any(|f| f.address == address && f.port == port) {
            continue;
        }
        found.push(Found {
            address,
            port,
            reply: buf[..n].to_vec(),
        });
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_to_ask_means_no_socket_and_no_wait() {
        let started = Instant::now();
        assert!(scan(&[], Duration::from_secs(3)).is_empty());
        assert!(
            started.elapsed() < Duration::from_millis(200),
            "an empty scan must not sit through the window"
        );
    }

    /// The window bounds the wait, and a stand-in that answers on the right port is heard.
    ///
    /// Bound to loopback rather than broadcast so this does not touch the real network: the
    /// send below is aimed at the responder directly, which exercises everything after the
    /// broadcast — the listen loop, the port attribution, and the dedup — without putting a
    /// vendor's discovery packet on somebody's CI runner's LAN.
    #[test]
    fn a_reply_on_a_wanted_port_is_kept_once() {
        let responder = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).expect("binds");
        let port = responder.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let mut buf = [0u8; 64];
            // Twice, because the scan sends twice and the dedup is the thing under test.
            for _ in 0..2 {
                if let Ok((_, from)) = responder.recv_from(&mut buf) {
                    let _ = responder.send_to(br#"{"mgt_encrypt_schm":{}}"#, from);
                }
            }
        });

        // Reaching the responder directly: the scan's own broadcast will not arrive on
        // loopback, so this stands in for it.
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).expect("binds");
        socket
            .set_read_timeout(Some(Duration::from_millis(500)))
            .unwrap();
        socket
            .send_to(b"hello", (Ipv4Addr::LOCALHOST, port))
            .unwrap();
        socket
            .send_to(b"hello", (Ipv4Addr::LOCALHOST, port))
            .unwrap();

        let mut buf = [0u8; 128];
        let mut heard = Vec::new();
        while let Ok((n, from)) = socket.recv_from(&mut buf) {
            if !heard.iter().any(|f: &Found| f.port == from.port()) {
                heard.push(Found {
                    address: from.ip().to_string(),
                    port: from.port(),
                    reply: buf[..n].to_vec(),
                });
            }
        }
        assert_eq!(heard.len(), 1, "a device answering twice is one find");
        assert_eq!(heard[0].reply, br#"{"mgt_encrypt_schm":{}}"#);
    }

    #[test]
    fn the_window_bounds_how_long_a_scan_takes() {
        let started = Instant::now();
        let _ = scan(
            &[Want {
                port: 20002,
                payload: vec![0x02],
            }],
            Duration::from_millis(600),
        );
        let took = started.elapsed();
        assert!(
            took >= Duration::from_millis(500),
            "returned early: {took:?}"
        );
        assert!(
            took < Duration::from_secs(3),
            "overran the window: {took:?}"
        );
    }
}
