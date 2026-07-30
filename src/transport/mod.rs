//! The wire. Where `Event::Http` and `Event::Tx` stop being intentions and become packets.
//!
//! `std::net` for sockets, `rustls` for TLS. This module is the pump — [`Io`] drains what
//! [`Runtime`] decided should happen and does the blocking part — and one protocol per file
//! underneath it:
//!
//! | | |
//! | --- | --- |
//! | [`http`] | HTTP and HTTPS, for drivers and for reaching the driver registry |
//! | [`tls`]  | the handshake, and the one place a certificate is deliberately not verified |
//! | [`line`] | a connection held open, for devices that push unsolicited status |
//! | [`leap`] | Lutron's protocol: raw TLS, one JSON object per line |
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
pub mod leap;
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

/// How long a pairing connection waits for the bridge to confirm its button was pressed.
/// Bounded well under `pylutron-caseta`'s 180s: this runs while the setup flow holds the
/// `Runtime` lock, so a long wait here stalls every other request in the house, not just this
/// one. The installer is told to press the button right when they continue, not in advance.
const PAIRING_PUSH_TIMEOUT: Duration = Duration::from_secs(30);

/// Text callers: the same reassembly, kept deliberately forgiving.
///
/// A body that does not parse as chunked is handed back untouched, because this is called on
/// responses that may or may not be chunked and losing one would be worse than leaving the

pub(crate) fn connect_tcp(host: &str, port: u16) -> Result<TcpStream, String> {
    let addr = (host, port)
        .to_socket_addrs()
        .map_err(|e| format!("cannot resolve {host}: {e}"))?
        .next()
        .ok_or_else(|| format!("cannot resolve {host}"))?;
    TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT).map_err(|e| format!("cannot reach {host}:{port}: {e}"))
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
    use super::*;
    use super::tls::crypto_provider;
    use crate::driver::host::HttpRequest;
    use std::io::{BufRead, BufReader, Read, Write};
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

    #[test]
    fn leap_round_trips_json_over_unauthenticated_tls() {
        crypto_provider(); // installs a default if the process has none yet
        let (cert_pem, key_pem, cert_der) = self_signed();
        let key_der = rustls_pemfile::private_key(&mut key_pem.as_bytes()).unwrap().unwrap();
        let (listener, port) = listen();

        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let config = rustls::ServerConfig::builder()
                .with_no_client_auth()
                .with_single_cert(vec![cert_der], key_der)
                .unwrap();
            let mut conn = rustls::ServerConnection::new(Arc::new(config)).unwrap();
            let mut stream = stream;
            let mut tls = rustls::Stream::new(&mut conn, &mut stream);
            let mut buf = [0u8; 1024];
            let n = tls.read(&mut buf).unwrap();
            let received: Value = serde_json::from_slice(&buf[..n]).unwrap();
            assert_eq!(received["CommandType"], "CSR");
            tls.write_all(b"{\"paired\":true}\n").unwrap();
        });

        // Deliberately not a `/pair` URL — that path now waits for a button-press push before
        // writing anything, which is covered by its own test below. This one is just proving
        // the generic write-JSON/read-JSON round trip works.
        let req = HttpRequest::new("POST", format!("leap://127.0.0.1:{port}/status"))
            .json(json!({ "CommandType": "CSR" }).to_string());
        let resp = Http::request(&req).unwrap();
        assert_eq!(resp.body.trim(), "{\"paired\":true}");
        let _ = cert_pem;
        server.join().unwrap();
    }

    #[test]
    fn leap_skips_subscribe_acks_ahead_of_the_real_answer() {
        // Exactly what a real Caséta bridge sent back for a `/device` read during live
        // testing: two unsolicited `SubscribeResponse` acks arrive on the same connection
        // before the actual `ReadResponse` — a single JSON value the previous implementation
        // assumed, and would have silently swallowed the answer for.
        crypto_provider();
        let (cert_pem, key_pem, cert_der) = self_signed();
        let key_der = rustls_pemfile::private_key(&mut key_pem.as_bytes()).unwrap().unwrap();
        let (listener, port) = listen();

        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let config = rustls::ServerConfig::builder()
                .with_no_client_auth()
                .with_single_cert(vec![cert_der], key_der)
                .unwrap();
            let mut conn = rustls::ServerConnection::new(Arc::new(config)).unwrap();
            let mut stream = stream;
            let mut tls = rustls::Stream::new(&mut conn, &mut stream);
            let mut buf = [0u8; 1024];
            let _ = tls.read(&mut buf).unwrap();
            tls.write_all(
                b"{\"CommuniqueType\":\"SubscribeResponse\",\"Header\":{\"StatusCode\":\"204 NoContent\"}}\n\
                  {\"CommuniqueType\":\"SubscribeResponse\",\"Header\":{\"StatusCode\":\"204 NoContent\"}}\n\
                  {\"CommuniqueType\":\"ReadResponse\",\"Body\":{\"Devices\":[{\"Name\":\"Kitchen\"}]}}\n",
            )
            .unwrap();
        });

        let req = HttpRequest::new("POST", format!("leaps://127.0.0.1:{port}/device"))
            .header("x-client-cert", &cert_pem)
            .header("x-client-key", &key_pem)
            .json(json!({ "CommuniqueType": "ReadRequest" }).to_string());
        let resp = Http::request(&req).unwrap();
        let parsed: Value = serde_json::from_str(resp.body.trim()).expect("a single JSON value");
        assert_eq!(parsed["CommuniqueType"], "ReadResponse");
        assert_eq!(parsed["Body"]["Devices"][0]["Name"], "Kitchen");
        server.join().unwrap();
    }

    #[test]
    fn leap_pairing_waits_for_the_button_press_push_before_sending_the_csr() {
        crypto_provider();
        let (cert_pem, key_pem, cert_der) = self_signed();
        let key_der = rustls_pemfile::private_key(&mut key_pem.as_bytes()).unwrap().unwrap();
        let (listener, port) = listen();

        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let config = rustls::ServerConfig::builder()
                .with_no_client_auth()
                .with_single_cert(vec![cert_der], key_der)
                .unwrap();
            let mut conn = rustls::ServerConnection::new(Arc::new(config)).unwrap();
            let mut stream = stream;
            let mut tls = rustls::Stream::new(&mut conn, &mut stream);

            // The real bridge pushes this unprompted, before the client sends anything — a
            // client that writes its CSR request first (as this driver originally did) never
            // gets this far on real hardware.
            tls.write_all(b"{\"Body\":{\"Status\":{\"Permissions\":[\"PhysicalAccess\"]}}}\n")
                .unwrap();

            let mut buf = [0u8; 1024];
            let n = tls.read(&mut buf).unwrap();
            let received: Value = serde_json::from_slice(&buf[..n]).unwrap();
            assert_eq!(received["Body"]["CommandType"], "CSR");
            tls.write_all(b"{\"Body\":{\"SigningResult\":{\"Certificate\":\"c\"}}}\n").unwrap();
        });

        let req = HttpRequest::new("POST", format!("leap://127.0.0.1:{port}/pair"))
            .json(json!({ "Body": { "CommandType": "CSR" } }).to_string());
        let resp = Http::request(&req).unwrap();
        assert!(resp.body.contains("SigningResult"), "{}", resp.body);
        let _ = cert_pem;
        server.join().unwrap();
    }

    #[test]
    fn leaps_requires_a_trusted_client_certificate() {
        crypto_provider();
        let (server_cert_pem, server_key_pem, server_cert_der) = self_signed();
        let (client_cert_pem, client_key_pem, client_cert_der) = self_signed();
        let _ = (server_cert_pem, client_cert_pem.clone());
        let server_key_der = rustls_pemfile::private_key(&mut server_key_pem.as_bytes()).unwrap().unwrap();

        let mut roots = rustls::RootCertStore::empty();
        roots.add(client_cert_der).unwrap();
        let verifier = rustls::server::WebPkiClientVerifier::builder(Arc::new(roots))
            .build()
            .unwrap();

        let (listener, port) = listen();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let config = rustls::ServerConfig::builder()
                .with_client_cert_verifier(verifier)
                .with_single_cert(vec![server_cert_der], server_key_der)
                .unwrap();
            let mut conn = rustls::ServerConnection::new(Arc::new(config)).unwrap();
            let mut stream = stream;
            let mut tls = rustls::Stream::new(&mut conn, &mut stream);
            let mut buf = [0u8; 1024];
            // A handshake that never completes (a client with no cert, or the wrong one)
            // fails right here rather than delivering bytes — which is exactly what
            // "mutual TLS is enforced" needs to mean.
            let n = tls.read(&mut buf).unwrap();
            let received: Value = serde_json::from_slice(&buf[..n]).unwrap();
            assert_eq!(received["ping"], true);
            tls.write_all(b"{\"pong\":true}\n").unwrap();
        });

        let req = HttpRequest::new("POST", format!("leaps://127.0.0.1:{port}/x"))
            .header("x-client-cert", client_cert_pem)
            .header("x-client-key", client_key_pem)
            .json(json!({ "ping": true }).to_string());
        let resp = Http::request(&req).unwrap();
        assert_eq!(resp.body.trim(), "{\"pong\":true}");
        server.join().unwrap();
    }
}
