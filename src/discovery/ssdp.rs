//! SSDP discovery, for the devices that do not speak mDNS.
//!
//! Roku is the reason this exists: it answers `M-SEARCH` for `roku:ecp` and advertises
//! nothing over multicast DNS, so a controller that only browses mDNS would never find a
//! television sitting on the same switch.
//!
//! Like [`crate::discovery::mdns`] this is a *transport* capability rather than a driver's business. A
//! driver declares the search target it answers to in its manifest — `[discovery] ssdp` — and
//! core does the looking. Drivers still never open a socket.
//!
//! ponytail: one burst of M-SEARCH and a fixed listen window, no cache and no NOTIFY
//! subscription. Someone pressing "find my devices" waits a second either way; a background
//! listener would need to track byebye messages and cache lifetimes to be worth having.

use serde::Serialize;
use std::collections::BTreeMap;
use std::net::{Ipv4Addr, UdpSocket};
use std::time::{Duration, Instant};

const GROUP: &str = "239.255.255.250:1900";

/// One responder to a search.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Found {
    /// The address it answered from — what a driver will actually talk to.
    pub address: String,
    /// The search target it matched, echoed back in `ST`.
    pub target: String,
    /// `SERVER`, which usually names the model.
    #[serde(default)]
    pub server: String,
    /// `LOCATION`, the device description document.
    #[serde(default)]
    pub location: String,
    /// `USN`, which carries a stable per-device id.
    #[serde(default)]
    pub usn: String,
}

/// Search for a target and collect who answers.
///
/// `targets` are raw `ST` values — `roku:ecp`, `upnp:rootdevice`, a device type URN.
pub fn scan(targets: &[String], window: Duration) -> Vec<Found> {
    if targets.is_empty() {
        return Vec::new();
    }
    let Ok(socket) = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)) else {
        return Vec::new();
    };
    let _ = socket.set_broadcast(true);
    if socket
        .set_read_timeout(Some(Duration::from_millis(250)))
        .is_err()
    {
        return Vec::new();
    }

    // MX tells responders to spread their replies over that many seconds, so it has to be
    // smaller than the listen window or the last of them arrive after we have stopped.
    let mx = window.as_secs().clamp(1, 5).saturating_sub(1).max(1);
    for target in targets {
        let msg = format!(
            "M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\n\
             MAN: \"ssdp:discover\"\r\nMX: {mx}\r\nST: {target}\r\n\r\n"
        );
        // UDP, and the first datagram is routinely dropped on Wi-Fi.
        for _ in 0..2 {
            let _ = socket.send_to(msg.as_bytes(), GROUP);
        }
    }

    let mut found: BTreeMap<String, Found> = BTreeMap::new();
    let deadline = Instant::now() + window;
    let mut buf = [0u8; 2048];

    while Instant::now() < deadline {
        let Ok((n, from)) = socket.recv_from(&mut buf) else {
            continue; // read timeout; keep waiting until the deadline
        };
        let text = String::from_utf8_lossy(&buf[..n]);
        let header = |name: &str| {
            text.lines()
                .find_map(|l| {
                    let (k, v) = l.split_once(':')?;
                    k.trim()
                        .eq_ignore_ascii_case(name)
                        .then(|| v.trim().to_string())
                })
                .unwrap_or_default()
        };

        let target = header("ST");
        if !targets.iter().any(|t| t == &target) {
            continue; // something else's announcement, arriving on the same socket
        }
        let address = from.ip().to_string();
        // A device answers once per search target and sometimes more than once each; key on
        // its identity so the picker shows one row per television.
        let key = {
            let usn = header("USN");
            if usn.is_empty() { address.clone() } else { usn }
        };
        found.entry(key.clone()).or_insert(Found {
            address,
            target,
            server: header("SERVER"),
            location: header("LOCATION"),
            usn: key,
        });
    }

    found.into_values().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_to_search_for_means_no_socket_and_no_wait() {
        let started = Instant::now();
        assert!(scan(&[], Duration::from_secs(3)).is_empty());
        assert!(
            started.elapsed() < Duration::from_millis(200),
            "an empty search must not sit through the window"
        );
    }

    #[test]
    fn the_window_bounds_how_long_a_scan_takes() {
        let started = Instant::now();
        let _ = scan(
            &["juno:nothing-answers-this".into()],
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
