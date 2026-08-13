//! What is on the network, whether or not Juno drives it.
//!
//! `discovery::survey` answers "which driver would claim this?" — it listens to what announces
//! itself and matches it against the registry. This answers a different question, the one an
//! integrator standing in a rack asks: *what is plugged in here at all?* A managed switch, a
//! UPS, a NAS, a camera NVR and a router are none of them Juno devices and all of them things
//! somebody has to reach at two in the morning.
//!
//! ```text
//!   sweep  ─▶ TCP connect to every address on the /24, on four ports
//!          ─▶ read the ARP cache the sweep just populated, for MACs
//!          ─▶ name the vendor from the OUI
//!          ─▶ fold in whatever mDNS already told us its name was
//! ```
//!
//! # Why a TCP sweep rather than ARP or ICMP
//!
//! Sending ARP or ICMP directly needs a raw socket, which needs root. A controller that has to
//! run as root to list a network is a controller with a much worse problem than an incomplete
//! list. An ordinary `connect()` needs no privilege, and it populates the kernel's ARP cache as
//! a side effect — so the MAC addresses come free, read out of the cache afterwards, without a
//! single privileged operation.
//!
//! The cost is that a device with all four ports closed is invisible. That is the right trade:
//! a device with nothing listening is a device nobody can reach anyway, which is exactly what
//! this list is for.
//!
//! # This list is the allowlist
//!
//! The remote proxy will only connect to an address that appears here, and an address only
//! appears here by having *answered*. Nothing in this module ever takes an address from a
//! request. Get that wrong and a compromised dealer account is a pivot onto the customer's
//! whole LAN — see the note on `api::proxy`.

use crate::house::store::Sighted;
use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream, UdpSocket};
use std::time::Duration;

/// The four that matter, and why: a web UI on 80 or 443 is the thing a dealer actually wants,
/// and 22 or 23 is how the ones without a web UI are configured. Anything else found by
/// guessing is noise on a screen.
pub const PORTS: [u16; 4] = [80, 443, 22, 23];

/// How long to wait for one address to answer.
///
/// Short. A device on the same LAN answers in single-digit milliseconds or is not there; the
/// only thing a longer timeout buys is a slower scan. Half a second covers a busy AP on wifi.
const CONNECT: Duration = Duration::from_millis(500);

/// Addresses in flight at once. The sweep is almost all waiting, so this is bounded by not
/// looking like a port scan rather than by CPU — the same reasoning, and the same number, as
/// `discovery::probe`.
const FANOUT: usize = 48;

/// The address this controller would leave by, and the /24 it sits on.
///
/// Connecting a UDP socket sends no packets; it only asks the kernel to fix a route. The
/// address named is never contacted and does not need to exist.
pub fn local_v4() -> Option<Ipv4Addr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    socket.connect((Ipv4Addr::new(203, 0, 113, 1), 9)).ok()?;
    match socket.local_addr().ok()?.ip() {
        IpAddr::V4(v4) => Some(v4),
        IpAddr::V6(_) => None,
    }
}

/// Sweep the controller's own /24 and report everything that answered.
///
/// `names` maps an address to a name something already knew — mDNS, usually. Folded in here
/// rather than looked up, because a reverse DNS lookup on 254 addresses is 254 more timeouts
/// and most houses have no reverse zone at all.
///
/// ponytail: one /24, off the interface holding the default route. A site on a /16, or a
/// controller with a second NIC on the AV VLAN, is not covered — widen it by enumerating
/// interfaces with `libc::getifaddrs` when a real installation needs it. `discovery::probe`
/// has the same ceiling for the same reason, and they should move together.
pub fn sweep(names: &BTreeMap<String, String>) -> Vec<Sighted> {
    let Some(me) = local_v4() else {
        return Vec::new();
    };
    let [a, b, c, _] = me.octets();
    let at = super::now();

    let mut open: BTreeMap<String, Vec<u16>> = BTreeMap::new();
    let hosts: Vec<u8> = (1u8..=254).collect();
    for chunk in hosts.chunks(FANOUT) {
        let hits: Vec<(String, u16)> = std::thread::scope(|s| {
            let handles: Vec<_> = chunk
                .iter()
                .flat_map(|h| {
                    PORTS.iter().map(move |port| {
                        let ip = Ipv4Addr::new(a, b, c, *h);
                        (ip, *port)
                    })
                })
                .map(|(ip, port)| {
                    s.spawn(move || {
                        TcpStream::connect_timeout(&SocketAddr::from((ip, port)), CONNECT)
                            .ok()
                            .map(|_| (ip.to_string(), port))
                    })
                })
                .collect();
            handles
                .into_iter()
                .filter_map(|h| h.join().ok().flatten())
                .collect()
        });
        for (ip, port) in hits {
            open.entry(ip).or_default().push(port);
        }
    }

    // After the sweep, not before: every address that answered has just been ARPed for, so the
    // cache is as complete as it will ever be. Reading it first would find yesterday's.
    let arp = arp_cache();

    open.into_iter()
        .map(|(ip, mut ports)| {
            ports.sort_unstable();
            let mac = arp.get(&ip).cloned().unwrap_or_default();
            Sighted {
                vendor: vendor_of(&mac).to_string(),
                hostname: names.get(&ip).cloned().unwrap_or_default(),
                // Prefer TLS where the device offers it. A device that speaks both is nearly
                // always redirecting 80 to 443 anyway, and proxying the redirect rather than
                // the page is a blank tab.
                scheme: if ports.contains(&443) {
                    "https".into()
                } else if ports.contains(&80) {
                    "http".into()
                } else {
                    String::new()
                },
                ip,
                mac,
                ports,
                label: String::new(),
                note: String::new(),
                first_seen: at,
                last_seen: at,
            }
        })
        .collect()
}

/// Read the kernel's ARP cache: address to MAC.
///
/// Two sources because there is no one answer. `/proc/net/arp` is a file on Linux and needs no
/// subprocess — and is not there on macOS, where `arp -an` is, and where modern Linux may also
/// have dropped `arp` in favour of `ip neigh`. Missing MACs are not an error: a device found by
/// TCP with no cache entry is still a device found.
fn arp_cache() -> BTreeMap<String, String> {
    if let Ok(text) = std::fs::read_to_string("/proc/net/arp") {
        return text
            .lines()
            .skip(1)
            .filter_map(|line| {
                let mut fields = line.split_whitespace();
                let ip = fields.next()?.to_string();
                let mac = fields.nth(2)?;
                // The kernel lists incomplete entries with an all-zero address. Recording one
                // would put a vendor of "" against an address that simply has not resolved yet
                // and look like a device that hides its MAC.
                (mac != "00:00:00:00:00:00").then(|| (ip, normalise_mac(mac)))
            })
            .collect();
    }

    let Ok(output) = std::process::Command::new("arp").arg("-an").output() else {
        return BTreeMap::new();
    };
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| {
            // `? (192.168.1.1) at ab:cd:ef:12:34:56 on en0 ifscope [ethernet]`
            let ip = line.split('(').nth(1)?.split(')').next()?.to_string();
            let mac = line.split(" at ").nth(1)?.split_whitespace().next()?;
            (mac != "(incomplete)").then(|| (ip, normalise_mac(mac)))
        })
        .collect()
}

/// Lower case, colon separated, every octet two digits.
///
/// `arp -an` on macOS prints `a:b:1:2:3:4` — leading zeros dropped — and `/proc/net/arp` prints
/// them. Without this the same NIC has two different MACs depending on the platform, and the
/// OUI lookup silently misses on one of them.
fn normalise_mac(mac: &str) -> String {
    mac.split(':')
        .map(|octet| format!("{:0>2}", octet.to_lowercase()))
        .collect::<Vec<_>>()
        .join(":")
}

/// Who made the NIC, from the first three octets.
///
/// ponytail: a hand-picked table of what turns up in this industry, not the IEEE registry. The
/// full list is around 35,000 rows and several megabytes, which is a real cost on a controller
/// and buys a vendor name for a printer. An unknown prefix reads as blank, which is honest —
/// the address is still shown, and a dealer who needs the name has the MAC to look up. Swap in
/// the IEEE file the day somebody wants coverage rather than the names that matter here.
pub fn vendor_of(mac: &str) -> &'static str {
    const OUI: &[(&str, &str)] = &[
        ("00:0f:d9", "Control4"),
        ("00:0f:ff", "Control4"),
        ("00:1c:2a", "Control4"),
        ("00:26:73", "Control4"),
        ("94:ce:2c", "Control4"),
        ("00:00:8b", "Crestron"),
        ("00:10:7f", "Crestron"),
        ("c4:42:68", "Crestron"),
        ("00:1e:c0", "Lutron"),
        ("00:04:74", "Lutron"),
        ("00:0e:58", "Sonos"),
        ("5c:aa:fd", "Sonos"),
        ("48:a6:b8", "Sonos"),
        ("78:28:ca", "Sonos"),
        ("b8:e9:37", "Sonos"),
        ("00:15:6d", "Ubiquiti"),
        ("24:5a:4c", "Ubiquiti"),
        ("74:83:c2", "Ubiquiti"),
        ("78:8a:20", "Ubiquiti"),
        ("fc:ec:da", "Ubiquiti"),
        ("e0:63:da", "Ubiquiti"),
        ("00:1a:1e", "Ruckus"),
        ("c4:01:7c", "Ruckus"),
        ("00:0b:86", "Aruba"),
        ("6c:f3:7f", "Aruba"),
        ("00:00:0c", "Cisco"),
        ("00:1b:0d", "Cisco"),
        ("00:1e:14", "Cisco"),
        ("70:6d:15", "Cisco"),
        ("00:09:5b", "Netgear"),
        ("00:14:6c", "Netgear"),
        ("a0:40:a0", "Netgear"),
        ("b0:39:56", "Netgear"),
        ("00:1d:7e", "Linksys"),
        ("c0:56:27", "Belkin"),
        ("00:14:bf", "Cisco-Linksys"),
        ("50:c7:bf", "TP-Link"),
        ("a4:2b:b0", "TP-Link"),
        ("d8:07:b6", "TP-Link"),
        ("b8:27:eb", "Raspberry Pi"),
        ("dc:a6:32", "Raspberry Pi"),
        ("e4:5f:01", "Raspberry Pi"),
        ("00:03:93", "Apple"),
        ("00:1b:63", "Apple"),
        ("ac:bc:32", "Apple"),
        ("f0:18:98", "Apple"),
        ("a4:83:e7", "Apple"),
        ("d0:81:7a", "Apple"),
        ("00:16:32", "Samsung"),
        ("8c:71:f8", "Samsung"),
        ("c8:02:8f", "LG"),
        ("00:1c:62", "LG"),
        ("b4:0e:dc", "LG"),
        ("00:0d:4b", "Roku"),
        ("b0:a7:37", "Roku"),
        ("cc:6d:a0", "Roku"),
        ("00:05:cd", "Denon/Marantz"),
        ("00:a0:de", "Yamaha"),
        ("ac:44:f2", "Yamaha"),
        ("00:09:b0", "Onkyo"),
        ("00:24:be", "Sony"),
        ("fc:f1:52", "Sony"),
        ("30:52:cb", "Sony"),
        ("00:04:20", "Slim Devices/Logitech"),
        ("44:65:0d", "Amazon"),
        ("fc:65:de", "Amazon"),
        ("68:54:fd", "Amazon"),
        ("f4:f5:d8", "Google"),
        ("54:60:09", "Google"),
        ("1c:f2:9a", "Google"),
        ("00:17:88", "Philips Hue"),
        ("ec:b5:fa", "Philips Hue"),
        ("00:12:5a", "Microsoft"),
        ("28:18:78", "Microsoft"),
        ("00:1a:22", "eQ-3/Homematic"),
        ("00:0c:29", "VMware"),
        ("00:50:56", "VMware"),
        ("52:54:00", "QEMU/KVM"),
        ("00:1d:c1", "AMX"),
        ("00:60:35", "Dante/Audinate"),
        ("00:1f:12", "Extron"),
        ("00:11:32", "Synology"),
        ("00:08:9b", "QNAP"),
        ("24:5e:be", "QNAP"),
        ("00:40:8c", "Axis"),
        ("ac:cc:8e", "Axis"),
        ("28:57:be", "Hikvision"),
        ("c0:56:e3", "Hikvision"),
        ("00:80:f0", "Panasonic"),
        ("00:19:5b", "SnapAV/Araknis"),
        ("b0:c5:54", "D-Link"),
        ("00:1e:58", "D-Link"),
        ("00:04:f2", "Polycom"),
        ("00:0b:82", "Grandstream"),
        ("00:e0:4c", "Realtek"),
        // Foxconn build a great many of the ISP-supplied routers a Juno controller finds itself
        // sitting behind, so this one turns up more than any brand name on the list.
        ("d4:6a:91", "Hon Hai/Foxconn"),
        ("00:1f:33", "Netgear"),
        ("2c:30:33", "Netgear"),
        ("00:26:5a", "D-Link"),
        ("00:1f:e2", "Wattbox/SnapAV"),
    ];
    let prefix = mac.get(..8).unwrap_or_default();
    OUI.iter()
        .find(|(oui, _)| *oui == prefix)
        .map(|(_, name)| *name)
        .unwrap_or("")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The MAC normaliser is the only thing here that fails silently: an unnormalised address
    /// looks perfectly fine on screen and never matches the OUI table.
    #[test]
    fn macs_are_the_same_string_whichever_platform_printed_them() {
        assert_eq!(normalise_mac("A:B:1:2:3:4"), "0a:0b:01:02:03:04");
        assert_eq!(normalise_mac("0A:0B:01:02:03:04"), "0a:0b:01:02:03:04");
        // macOS drops leading zeros and Linux does not, so these two are the same NIC.
        assert_eq!(
            normalise_mac("0:f:d9:1:2:3"),
            normalise_mac("00:0F:D9:01:02:03")
        );
        assert_eq!(vendor_of(&normalise_mac("0:f:d9:1:2:3")), "Control4");
        assert_eq!(vendor_of("aa:bb:cc:dd:ee:ff"), "", "unknown reads as blank");
        assert_eq!(vendor_of(""), "");
    }

    /// The sweep itself touches the real network, so it is not run by default — the same
    /// reasoning as `discovery::probe`'s ignored test. Run it by hand:
    ///
    /// ```text
    /// cargo test --lib site::network -- --ignored --nocapture
    /// ```
    #[test]
    #[ignore = "sweeps the real network"]
    fn the_sweep_finds_something_on_this_network() {
        let found = sweep(&BTreeMap::new());
        for device in &found {
            println!(
                "{:<16} {:<18} {:<20} {:?} {}",
                device.ip, device.mac, device.vendor, device.ports, device.scheme
            );
        }
        assert!(!found.is_empty(), "a house with nothing listening on 80, 443, 22 or 23 is unusual");
    }
}
