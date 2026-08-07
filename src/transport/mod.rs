//! The wire. Where `Event::Http` and `Event::Tx` stop being intentions and become packets.
//!
//! `ureq` for HTTP, `rustls` for TLS, `std::net` for everything held open. All blocking, no
//! async runtime. This module is the pump — [`Io`] drains what [`Runtime`] decided should
//! happen and does the blocking part — and one protocol per file underneath it:
//!
//! | | |
//! | --- | --- |
//! | [`http`] | HTTP and HTTPS, for drivers and for reaching the driver registry |
//! | [`tls`]  | the handshake, and the one place a certificate is deliberately not verified |
//! | [`line`] | a connection held open, for devices that push unsolicited status |
//! | [`hap`]  | HomeKit |
//!
//! Two things worth stating plainly:
//!
//! - **A LAN device's certificate is not a public one.** A Hue bridge and a Caséta LEAP
//!   bridge both present self-signed certificates issued to themselves; no public CA has ever
//!   heard of them. Verifying against webpki roots would reject every bridge on earth, so
//!   [`Tls::LOCAL`] accepts them — the device is on your own network and identified by the
//!   pairing secret it gave you, not by its certificate. Anything on the internet is verified
//!   normally. See [`tls`].
//! - **Blocking, with timeouts.** A bridge that stops answering must not wedge the house, so
//!   every socket has a deadline and a failure is reported, never swallowed.

pub mod hap;
pub mod http;
pub mod line;
pub mod tls;

pub use http::{Http, HttpResponse};
pub use line::Line;
pub use tls::Tls;

use crate::driver::{Args, DeviceId};
use crate::runtime::{Event, Runtime};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
pub const READ_TIMEOUT: Duration = Duration::from_secs(6);

pub(crate) fn connect_tcp(host: &str, port: u16) -> Result<TcpStream, String> {
    let addr = (host, port)
        .to_socket_addrs()
        .map_err(|e| format!("cannot resolve {host}: {e}"))?
        .next()
        .ok_or_else(|| format!("cannot resolve {host}"))?;
    TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT)
        .map_err(|e| format!("cannot reach {host}:{port}: {e}"))
}

/// Carries out what the drivers asked for, and feeds the answers back.
///
/// Kept separate from [`Runtime`] on purpose: dispatch stays synchronous and testable, and
/// the part that can block on a network lives here.
#[derive(Default)]
pub struct Io {
    lines: BTreeMap<DeviceId, Line>,
}

impl Io {
    pub fn new() -> Io {
        Io::default()
    }

    /// Execute one batch of events, then deliver every reply back into the runtime.
    ///
    /// Returns whatever those replies caused — a Hue poll reporting a light someone changed
    /// at the wall becomes state changes, and those can fire automations.
    pub fn flush(&mut self, rt: &mut Runtime, events: &[Event]) -> Vec<String> {
        let mut problems = Vec::new();
        let mut replies: Vec<(DeviceId, &'static str, Args)> = Vec::new();

        for event in events {
            match event {
                Event::Http { device, request } => match Http::request(request) {
                    Ok(response) => {
                        if response.status >= 400 {
                            problems.push(format!(
                                "{} answered {} to {}",
                                request.url, response.status, request.method
                            ));
                        }
                        // A driver parses either JSON or XML; hand it whichever it got.
                        let body = parse_body(&response.body);
                        let mut args = Args::new();
                        args.insert("body".into(), body);
                        args.insert("status".into(), json!(response.status));
                        replies.push((*device, "http_response", args));
                    }
                    Err(e) => problems.push(format!("{}: {e}", request.url)),
                },

                Event::Tx {
                    device,
                    control,
                    data,
                } if *control == 0 => match self.line_for(rt, *device) {
                    Ok(line) => {
                        if let Err(e) = line.send(data) {
                            problems.push(format!("device {device}: {e}"));
                            self.lines.remove(device); // force a reconnect next time
                        } else {
                            let heard = line.read_available(Duration::from_millis(250));
                            if !heard.is_empty() {
                                let mut args = Args::new();
                                args.insert("data".into(), json!(heard));
                                replies.push((*device, "rx", args));
                            }
                        }
                    }
                    Err(e) => problems.push(format!("device {device}: {e}")),
                },

                _ => {}
            }
        }

        for (device, note, args) in replies {
            match rt.deliver_and_fire(device, note, &args) {
                Ok((caused, _)) => {
                    // A reply can produce more requests — a Roku's app list, a Denon's status
                    // echo. One extra pass is enough; deeper than that is a loop.
                    if !caused.is_empty() {
                        problems.extend(self.flush_once(rt, &caused));
                    }
                }
                Err(e) => problems.push(format!("device {device}: {e}")),
            }
        }
        problems
    }

    /// One pass with no follow-up, so `flush` cannot recurse forever.
    fn flush_once(&mut self, rt: &mut Runtime, events: &[Event]) -> Vec<String> {
        let mut problems = Vec::new();
        for event in events {
            if let Event::Http { device, request } = event {
                match Http::request(request) {
                    Ok(response) => {
                        let mut args = Args::new();
                        args.insert("body".into(), parse_body(&response.body));
                        args.insert("status".into(), json!(response.status));
                        let _ = rt.deliver_and_fire(*device, "http_response", &args);
                    }
                    Err(e) => problems.push(format!("{}: {e}", request.url)),
                }
            }
        }
        problems
    }

    /// Drain everything dispatch queued and carry it out, including whatever the replies
    /// cause. This is the one call a server loop needs.
    pub fn pump(&mut self, rt: &mut Runtime) -> Vec<String> {
        let mut problems = Vec::new();
        // A reply can queue more work — a Roku's app list, a Denon echoing its status. Bound
        // it: a driver that answers its own request forever is a bug, not a workload.
        for _ in 0..4 {
            let pending = rt.take_outbox();
            if pending.is_empty() {
                break;
            }
            problems.extend(self.flush(rt, &pending));
        }
        problems
    }

    /// Read anything the open sockets have pushed since last time — a wall dimmer press, a
    /// front-panel volume change.
    pub fn poll_lines(&mut self, rt: &mut Runtime) -> Vec<Event> {
        let mut out = Vec::new();
        let devices: Vec<DeviceId> = self.lines.keys().copied().collect();
        for device in devices {
            let heard = match self.lines.get_mut(&device) {
                Some(line) => line.read_available(Duration::from_millis(50)),
                None => continue,
            };
            if heard.is_empty() {
                continue;
            }
            let mut args = Args::new();
            args.insert("data".into(), json!(heard));
            if let Ok((events, _)) = rt.deliver_and_fire(device, "rx", &args) {
                out.extend(events);
            }
        }
        out
    }

    fn line_for(&mut self, rt: &Runtime, device: DeviceId) -> Result<&mut Line, String> {
        if !self.lines.contains_key(&device) {
            let inst = rt
                .instance(device)
                .ok_or_else(|| "device has no instance".to_string())?;
            let host = inst
                .property("Address")
                .as_str()
                .or_else(|| inst.property("Bridge address").as_str())
                .ok_or("no address set on this device")?
                .to_string();
            let transport = rt.manifest_of(device).and_then(|m| m.transport.first());
            let port = transport.and_then(|t| t.port).unwrap_or(23);

            let line = if transport.is_some_and(|t| t.tls) {
                let cert = inst.property("Client certificate").as_str().ok_or(
                    "this device is not paired yet — run its setup flow to get a client certificate",
                )?;
                let key = inst
                    .property("Client key")
                    .as_str()
                    .ok_or("this device is not paired yet — no client key")?;
                Line::connect_tls(&host, port, cert, key)?
            } else {
                Line::connect(&host, port)?
            };
            self.lines.insert(device, line);
        }
        self.lines
            .get_mut(&device)
            .ok_or_else(|| "connection lost".to_string())
    }

    pub fn connected(&self) -> Vec<DeviceId> {
        self.lines.keys().copied().collect()
    }

    pub fn disconnect(&mut self, device: DeviceId) {
        self.lines.remove(&device);
    }
}

/// Drivers written against JSON get JSON; ones expecting XML get the text. Guessing here is
/// better than making every driver handle both.
fn parse_body(body: &str) -> Value {
    let trimmed = body.trim();
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        serde_json::from_str(trimmed).unwrap_or_else(|_| json!(trimmed))
    } else {
        json!(trimmed)
    }
}

/// A LEAP bridge is not reachable from a laptop, so these prove the two paths a real one
/// needs — pairing (TLS, no client cert) and the authenticated port (mutual TLS) — against a
/// local stand-in server instead. What they cannot prove is that a real bridge's dialect of
/// LEAP matches these fixtures; only hardware can confirm that.
#[cfg(test)]
mod tests {
    use super::tls::crypto_provider;
    use super::*;
    
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::Arc;

    fn self_signed() -> (String, String, rustls_pki_types::CertificateDer<'static>) {
        let ck = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()]).unwrap();
        let cert_der = ck.cert.der().clone();
        (ck.cert.pem(), ck.key_pair.serialize_pem(), cert_der)
    }

    fn listen() -> (TcpListener, u16) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        (listener, port)
    }

    /// The property that justifies a held connection existing at all.
    ///
    /// A `Fetch` is write-then-read, so it cannot hear a device that speaks first — and a
    /// Caseta bridge announces its button press before it will accept anything. Opening a
    /// second connection to listen does not help: the announcement is not repeated. So this
    /// reads, then writes, then reads again, all on one connection.
    ///
    /// What is deliberately absent is any idea of what those bytes mean. Framing, and which
    /// reply is the answer, belong to the driver that speaks the protocol.
    #[test]
    fn a_held_connection_hears_a_device_that_speaks_first() {
        crypto_provider();
        let (_cert_pem, key_pem, cert_der) = self_signed();
        let key_der = rustls_pemfile::private_key(&mut key_pem.as_bytes())
            .unwrap()
            .unwrap();
        let (listener, port) = listen();

        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let config = rustls::ServerConfig::builder()
                .with_no_client_auth()
                .with_single_cert(vec![cert_der], key_der)
                .unwrap();
            let mut conn = rustls::ServerConnection::new(Arc::new(config)).unwrap();
            let mut tls = rustls::Stream::new(&mut conn, &mut stream);

            tls.write_all(b"greeting\n").unwrap();
            let mut buf = [0u8; 256];
            let n = tls.read(&mut buf).unwrap();
            assert_eq!(&buf[..n], b"answer\n");
            tls.write_all(b"reply\n").unwrap();
        });

        let mut line = Line::connect_secure("127.0.0.1", port).unwrap();
        let greeting = line.read_available(Duration::from_millis(1500));
        assert!(greeting.contains("greeting"), "heard {greeting:?}");

        line.send(b"answer\n").unwrap();
        let reply = line.read_available(Duration::from_millis(1500));
        assert!(reply.contains("reply"), "heard {reply:?}");
        server.join().unwrap();
    }

    /// Presenting a client certificate is core's job — a bridge's authenticated port refuses
    /// the handshake without one, and that is transport, not protocol.
    #[test]
    fn a_held_connection_can_present_a_client_certificate() {
        crypto_provider();
        let (_server_cert_pem, server_key_pem, server_cert_der) = self_signed();
        let (client_cert_pem, client_key_pem, client_cert_der) = self_signed();
        let server_key_der = rustls_pemfile::private_key(&mut server_key_pem.as_bytes())
            .unwrap()
            .unwrap();

        let mut roots = rustls::RootCertStore::empty();
        roots.add(client_cert_der).unwrap();
        let verifier = rustls::server::WebPkiClientVerifier::builder(Arc::new(roots))
            .build()
            .unwrap();
        let (listener, port) = listen();

        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let config = rustls::ServerConfig::builder()
                .with_client_cert_verifier(verifier)
                .with_single_cert(vec![server_cert_der], server_key_der)
                .unwrap();
            let mut conn = rustls::ServerConnection::new(Arc::new(config)).unwrap();
            let mut tls = rustls::Stream::new(&mut conn, &mut stream);
            let mut buf = [0u8; 256];
            let n = tls.read(&mut buf).unwrap_or(0);
            if n > 0 {
                tls.write_all(b"ok\n").unwrap();
            }
        });

        let mut line =
            Line::connect_tls("127.0.0.1", port, &client_cert_pem, &client_key_pem).unwrap();
        line.send(b"hello\n").unwrap();
        let reply = line.read_available(Duration::from_millis(1500));
        assert!(reply.contains("ok"), "heard {reply:?}");
        server.join().unwrap();
    }
}
