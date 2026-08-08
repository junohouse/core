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
pub mod sse;
pub mod tls;

pub use http::{Http, HttpResponse};
pub use line::Line;
pub use sse::Sse;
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
    /// Event-stream reassembly, for the connections that turned out to be one. Absent for a
    /// telnet or LEAP socket, which is how those go past untouched.
    streams: BTreeMap<DeviceId, Sse>,
    /// The request that opened each stream, kept so a dropped one can be asked for again. A
    /// bridge that reboots overnight must not leave the house deaf until somebody restarts the
    /// controller.
    reopen: BTreeMap<DeviceId, Vec<u8>>,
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
                            // A driver asking for an event stream gets its bytes reassembled
                            // from here on; anything else is handed over exactly as it arrived.
                            if sse::is_stream_request(&String::from_utf8_lossy(data)) {
                                self.streams.insert(*device, Sse::new());
                                self.reopen.insert(*device, data.clone());
                            }
                            for text in self.frame(*device, &heard) {
                                let mut args = Args::new();
                                args.insert("data".into(), json!(text));
                                for child in rt.project.children_of(*device).map(|c| c.id) {
                                    replies.push((child, "rx", args.clone()));
                                }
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
        // Before reading: anything that should be streaming and is not gets dialled again.
        // Reported through the same channel as any other I/O problem rather than swallowed.
        for problem in self.reopen_streams(rt) {
            eprintln!("{problem}");
        }
        let devices: Vec<DeviceId> = self.lines.keys().copied().collect();
        for device in devices {
            let heard = match self.lines.get_mut(&device) {
                Some(line) => line.read_available(Duration::from_millis(50)),
                None => continue,
            };
            if heard.is_empty() {
                continue;
            }
            for text in self.frame(device, &heard) {
                out.extend(Self::deliver_rx_to(rt, device, &text));
            }
        }
        out
    }

    /// What to hand the drivers, given what just came off a socket.
    ///
    /// One string per whole event for a stream, and the raw text otherwise — a Denon echoing
    /// its volume has no framing to do and must not acquire any. Empty when a stream has only
    /// delivered part of an event, or only a keep-alive.
    fn frame(&mut self, device: DeviceId, heard: &str) -> Vec<String> {
        if heard.is_empty() {
            return Vec::new();
        }
        match self.streams.get_mut(&device) {
            Some(stream) => {
                let events = stream.feed(heard);
                if stream.refused() {
                    // It answered, but not with a stream — a wrong path, a missing key. Stop
                    // pretending and let the driver see the answer it actually got.
                    self.streams.remove(&device);
                    self.reopen.remove(&device);
                    return vec![heard.to_string()];
                }
                events
            }
            None => vec![heard.to_string()],
        }
    }

    /// Ask again for any stream whose socket has gone.
    ///
    /// Called on every pass. A bridge that reboots, a cable pulled, a bridge that hangs up on
    /// an idle client: all the same thing from here, and all fixed by dialling again. Cheap
    /// when there is nothing to do, which is the normal case.
    fn reopen_streams(&mut self, rt: &Runtime) -> Vec<String> {
        let mut problems = Vec::new();
        let gone: Vec<DeviceId> = self
            .reopen
            .keys()
            .copied()
            .filter(|d| !self.lines.contains_key(d))
            .collect();

        for device in gone {
            let Some(request) = self.reopen.get(&device).cloned() else {
                continue;
            };
            match self.line_for(rt, device) {
                Ok(line) => {
                    if let Err(e) = line.send(&request) {
                        problems.push(format!("device {device}: reopening the stream: {e}"));
                        self.lines.remove(&device);
                    } else {
                        // A fresh socket means fresh headers, so the framing starts over.
                        self.streams.insert(device, Sse::new());
                    }
                }
                Err(e) => problems.push(format!("device {device}: reopening the stream: {e}")),
            }
        }
        problems
    }

    /// Hand what a socket pushed to the device that owns it **and to everything behind it**.
    ///
    /// One connection, many devices. A Caséta dimmer holds its own line and hears its own zone,
    /// which is fine for a handful; a Hue bridge publishes every bulb in the house on a single
    /// event stream and expects one subscriber, so twenty-four bulbs each opening their own
    /// would be twenty-four connections the bridge did not want to give.
    ///
    /// So the bridge owns the connection and its children read the same frames. Each one keeps
    /// only what names it — exactly what the Caséta dimmer already does with its zone — and
    /// reports for itself, which keeps the rule that a driver only ever speaks for its own
    /// device. A bridge does not get to notify on a bulb's behalf; the bulb was listening.
    pub fn deliver_rx_to(rt: &mut Runtime, device: DeviceId, text: &str) -> Vec<Event> {
        let mut args = Args::new();
        args.insert("data".into(), json!(text));

        let mut targets = vec![device];
        targets.extend(rt.project.children_of(device).map(|c| c.id));

        let mut out = Vec::new();
        for target in targets {
            if let Ok((events, _)) = rt.deliver_and_fire(target, "rx", &args) {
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

            // Whether this driver does mutual TLS is read off its manifest rather than a second
            // transport flag: a driver that presents a client certificate has to have somewhere
            // to keep one, so declaring the property *is* the declaration. A Caséta bridge does
            // and must; a Hue bridge does not — it wants ordinary TLS with a self-signed
            // certificate, which is what `connect_secure` is for. Guessing wrong either way
            // fails at the handshake, so it is worth reading rather than assuming.
            let mutual = rt
                .manifest_of(device)
                .is_some_and(|m| m.property.iter().any(|p| p.name == "Client certificate"));

            let line = match (transport.is_some_and(|t| t.tls), mutual) {
                (true, true) => {
                    let cert = inst.property("Client certificate").as_str().ok_or(
                        "this device is not paired yet — run its setup flow to get a client certificate",
                    )?;
                    let key = inst
                        .property("Client key")
                        .as_str()
                        .ok_or("this device is not paired yet — no client key")?;
                    Line::connect_tls(&host, port, cert, key)?
                }
                (true, false) => Line::connect_secure(&host, port)?,
                (false, _) => Line::connect(&host, port)?,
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
