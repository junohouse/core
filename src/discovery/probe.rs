//! Finding hardware that does not announce itself.
//!
//! The other three modules listen. This one asks — and it exists because the most useful thing
//! on the network is sometimes the quietest. A Control4 Director does not advertise over mDNS
//! or SSDP, and what it announces over SDDP is not documented outside a signed licence; but it
//! is unmistakable the moment you knock on the right port.
//!
//! # Only for drivers that are installed
//!
//! Every other kind of discovery matches against the whole registry index, so a controller
//! with nothing installed still shows you your television. Not this one. Probing is an
//! outbound connection to every address on the network, and doing that speculatively — on
//! behalf of drivers nobody has installed, for hardware nobody has said they own — is a
//! different thing from listening to what is already being broadcast. So the ports swept are
//! only ever the ones an *installed* driver declared, which means installing the driver is the
//! consent.
//!
//! # What counts as an answer
//!
//! An open port is a weak claim: something is listening, on the port this driver expects. A
//! driver can do better by declaring a `[transport] probe` — a line to send and the reply that
//! proves it. The Juno Bridge agent answers an unauthenticated hello with
//! `{"op":"denied","reason":"bad token"}`, which is a definite identification that grants
//! nothing and needs no secret.

use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream, UdpSocket};
use std::time::Duration;

/// How long to wait on one address. Generous enough for a busy controller on wifi, short
/// enough that 254 of them in parallel finish inside a survey window.
const CONNECT: Duration = Duration::from_millis(400);
const REPLY: Duration = Duration::from_millis(600);

/// How many addresses are in flight at once. The sweep is almost entirely waiting, so this is
/// bounded by politeness rather than by CPU.
const FANOUT: usize = 48;

/// A port an installed driver says its hardware listens on, and how to be sure.
#[derive(Debug, Clone)]
pub struct Want {
    pub driver_id: String,
    pub port: u16,
    /// Sent on connect, when the driver gave something to send.
    pub send: Option<String>,
    /// Proof, if the reply contains it. Without one, an open port is the whole claim.
    pub expect: Option<String>,
}

/// Something that answered.
#[derive(Debug, Clone)]
pub struct Found {
    pub driver_id: String,
    pub address: String,
    pub port: u16,
    /// Whether it identified itself, or merely had the port open.
    pub confirmed: bool,
}

/// The address this controller would use to reach the rest of the network.
///
/// Connecting a UDP socket sends no packets — it only fixes the route, which is how you ask
/// the kernel "which of my addresses would you leave by". The address it is pointed at is
/// never contacted and does not need to exist.
///
/// Read outside discovery by [`crate::house::media`], which has the same question for a different
/// reason: what address to give an endpoint in another room for a service running here.
pub fn local_v4() -> Option<Ipv4Addr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    socket.connect((Ipv4Addr::new(203, 0, 113, 1), 9)).ok()?;
    match socket.local_addr().ok()?.ip() {
        IpAddr::V4(v4) => Some(v4),
        IpAddr::V6(_) => None,
    }
}

/// Knock on one address, and say whether anything answered.
fn knock(addr: SocketAddr, want: &Want) -> Option<bool> {
    let mut stream = TcpStream::connect_timeout(&addr, CONNECT).ok()?;
    let Some(send) = &want.send else {
        // Nothing to say. An open port is the claim, and a weak one — reported as unconfirmed
        // so the configurator can show it as a maybe rather than a find.
        return Some(false);
    };
    stream.set_write_timeout(Some(CONNECT)).ok()?;
    stream.set_read_timeout(Some(REPLY)).ok()?;
    if stream.write_all(send.as_bytes()).is_err() {
        return Some(false);
    }
    let mut buf = [0u8; 512];
    let n = stream.read(&mut buf).unwrap_or(0);
    let reply = String::from_utf8_lossy(&buf[..n]);
    match &want.expect {
        // A specific question got the wrong answer, so this is somebody else. Not a weak
        // find — no find. Without this, every web server in the house is a maybe: the port
        // opened, something came back, and none of it was this driver's hardware.
        Some(marker) if !reply.contains(marker.as_str()) => None,
        _ => Some(true),
    }
}

/// Sweep the controller's own network for every port an installed driver asked about.
///
/// ponytail: one /24, off the interface holding the default route. A controller with two NICs,
/// or a house on a /16, is not covered — those addresses still get typed in by hand. Widen it
/// by enumerating interfaces with `libc::getifaddrs` if that turns out to matter.
pub fn scan(wants: &[Want]) -> Vec<Found> {
    if wants.is_empty() {
        return Vec::new();
    }
    let Some(me) = local_v4() else {
        return Vec::new();
    };
    let [a, b, c, _] = me.octets();

    // Our own address included. A controller running Juno and the daemon it talks to on one
    // box is an ordinary deployment, and skipping ourselves would be the one case that never
    // gets found.
    let hosts: Vec<u8> = (1u8..=254).collect();
    let mut out = Vec::new();

    for want in wants {
        // Chunked rather than one thread per address: 254 sockets opening at once looks like a
        // port scan to anything watching, and is one on a small network.
        for chunk in hosts.chunks(FANOUT) {
            let hits: Vec<Found> = std::thread::scope(|s| {
                let handles: Vec<_> = chunk
                    .iter()
                    .map(|h| {
                        let addr = SocketAddr::from((Ipv4Addr::new(a, b, c, *h), want.port));
                        s.spawn(move || {
                            knock(addr, want).map(|confirmed| Found {
                                driver_id: want.driver_id.clone(),
                                address: addr.ip().to_string(),
                                port: want.port,
                                confirmed,
                            })
                        })
                    })
                    .collect();
                handles
                    .into_iter()
                    .filter_map(|h| h.join().ok().flatten())
                    .collect()
            });
            out.extend(hits);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    /// The handshake half, against a listener that behaves like the Juno Bridge agent: it
    /// answers an unauthenticated hello with a refusal, and that refusal is the proof.
    #[test]
    fn a_reply_confirms_and_a_wrong_one_does_not() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for stream in listener.incoming().take(2) {
                let mut stream = stream.unwrap();
                let mut buf = [0u8; 128];
                let _ = stream.read(&mut buf);
                let _ = stream.write_all(b"{\"op\":\"denied\",\"reason\":\"bad token\"}\n");
            }
        });

        let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        let want = |expect: &str| Want {
            driver_id: "juno.control4".into(),
            port,
            send: Some("{\"op\":\"hello\",\"token\":\"\"}\n".into()),
            expect: Some(expect.into()),
        };
        assert_eq!(knock(addr, &want("\"op\":\"denied\"")), Some(true));
        // Asked a specific question, got somebody else's answer. Not a find at all — this is
        // what keeps every other listening port in the house out of the list.
        assert_eq!(knock(addr, &want("something else entirely")), None);
    }

    /// The sweep itself, against a stand-in agent bound to this machine's own address.
    ///
    /// Ignored by default because it is the one test here that touches the real network: it
    /// knocks on every address in the controller's /24, which is exactly the thing that should
    /// not happen on somebody's CI runner. Run it by hand when changing the sweep:
    ///
    /// ```text
    /// cargo test --lib discovery::probe -- --ignored --nocapture
    /// ```
    #[test]
    #[ignore = "sweeps the real network"]
    fn the_sweep_finds_a_listener_on_this_network() {
        let listener = TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                std::thread::spawn(move || {
                    let mut buf = [0u8; 128];
                    let _ = stream.read(&mut buf);
                    let _ = stream.write_all(b"{\"op\":\"denied\",\"reason\":\"bad token\"}\n");
                });
            }
        });

        let found = scan(&[Want {
            driver_id: "juno.control4".into(),
            port,
            send: Some("{\"op\":\"hello\",\"token\":\"\"}\n".into()),
            expect: Some("\"op\":\"denied\"".into()),
        }]);
        println!("found {found:?}");
        assert_eq!(found.len(), 1, "expected exactly this machine to answer");
        assert_eq!(found[0].address, local_v4().unwrap().to_string());
        assert!(found[0].confirmed);
    }

    /// Nothing listening is not a find. The bug this stops is a sweep that reports every
    /// address on the network as a device.
    #[test]
    fn a_closed_port_is_not_a_sighting() {
        // Bound and dropped, so the port is one nothing is listening on.
        let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let want = Want {
            driver_id: "juno.control4".into(),
            port,
            send: None,
            expect: None,
        };
        assert_eq!(
            knock(SocketAddr::from((Ipv4Addr::LOCALHOST, port)), &want),
            None
        );
    }
}
