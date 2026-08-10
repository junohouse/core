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
//! | [`ws`]   | websocket framing over one, via `tungstenite` |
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
pub mod ws;

pub use http::{Http, HttpResponse};
pub use line::Line;
pub use sse::Sse;
pub use tls::Tls;
pub use ws::Ws;

use crate::driver::{Args, DeviceId};
use crate::house::command::{Command, Issued};
use crate::runtime::{Cause, Event, Runtime};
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
    /// Websockets, which are held apart from `lines` because [`Ws`] owns the socket it framed
    /// over — there is no `Line` left to keep beside it.
    sockets: BTreeMap<DeviceId, Ws>,
    /// Event-stream reassembly, for the connections that turned out to be one. Absent for a
    /// telnet or LEAP socket, which is how those go past untouched.
    streams: BTreeMap<DeviceId, Sse>,
    /// The request that opened each stream, kept so a dropped one can be asked for again. A
    /// bridge that reboots overnight must not leave the house deaf until somebody restarts the
    /// controller.
    reopen: BTreeMap<DeviceId, Vec<u8>>,
}

/// Where a held connection is and how to authenticate to it.
///
/// Exists so that opening one needs no runtime. Resolving it is a cheap read of the project;
/// acting on it can take seconds, and those two must not happen under the same lock.
struct LineSpec {
    host: String,
    port: u16,
    secure: Secure,
}

/// How to wrap a held connection.
///
/// Three cases, not two. A Caséta bridge demands a client certificate and refuses without one;
/// a Hue bridge wants ordinary TLS and has no certificate to give; a Denon wants none of it.
/// Collapsing the middle case into "no TLS" is what left a Hue event stream trying to speak
/// plaintext to port 443.
enum Secure {
    No,
    /// TLS with only the far end identified — and its certificate is self-signed, which is
    /// what [`Tls::LOCAL`] is for.
    Server,
    /// Mutual TLS: we present a certificate too.
    Mutual(String, String),
}

impl Io {
    pub fn new() -> Io {
        Io::default()
    }

    /// What to hand the drivers, given what just came off a socket.
    ///
    /// One string per whole event for a stream, and the raw text otherwise — a Denon echoing
    /// its volume has no framing to do and must not acquire any. Empty while a stream has only
    /// part of an event, or only a keep-alive.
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

    /// Streams that should be up and are not. A bridge that reboots overnight must not leave
    /// the house deaf until somebody restarts the controller.
    fn dropped_streams(&self) -> Vec<DeviceId> {
        self.reopen
            .keys()
            .copied()
            .filter(|d| !self.lines.contains_key(d) && !self.sockets.contains_key(d))
            .collect()
    }

    /// Dial a dropped stream again and ask for it exactly as the driver first did.
    fn reopen_stream(&mut self, device: DeviceId, spec: Option<LineSpec>) -> Result<(), String> {
        let Some(request) = self.reopen.get(&device).cloned() else {
            return Ok(());
        };
        // A fresh socket means fresh headers, so the framing starts over. A websocket
        // redials through the same path — `send_and_hear` sees the handshake again and
        // performs it, rather than writing it as bytes.
        if !ws::is_handshake(&String::from_utf8_lossy(&request)).is_some() {
            self.streams.insert(device, Sse::new());
        }
        self.send_and_hear(device, spec, &request).map(|_| ())
    }

    /// Everything a held connection needs in order to be opened, read out of the project
    /// while the runtime lock is held — so that opening it does not need the runtime, and the
    /// lock can be dropped before anything touches a socket.
    fn spec_for(&self, rt: &Runtime, device: DeviceId) -> Result<Option<LineSpec>, String> {
        if self.lines.contains_key(&device) || self.sockets.contains_key(&device) {
            return Ok(None);
        }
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
        // transport flag: a driver that presents a client certificate has to have somewhere to
        // keep one, so declaring the property *is* the declaration. A Caséta bridge does and
        // must; a Hue bridge does not — it wants ordinary TLS with a self-signed certificate.
        let wants_cert = rt
            .manifest_of(device)
            .is_some_and(|m| m.property.iter().any(|p| p.name == "Client certificate"));

        let secure = match (transport.is_some_and(|t| t.tls), wants_cert) {
            (false, _) => Secure::No,
            (true, false) => Secure::Server,
            (true, true) => {
                let cert = inst.property("Client certificate").as_str().ok_or(
                    "this device is not paired yet — run its setup flow to get a client certificate",
                )?;
                let key = inst
                    .property("Client key")
                    .as_str()
                    .ok_or("this device is not paired yet — no client key")?;
                Secure::Mutual(cert.to_string(), key.to_string())
            }
        };
        Ok(Some(LineSpec { host, port, secure }))
    }

    /// Send on a held connection and hear whatever comes straight back.
    ///
    /// No runtime: everything it needs was resolved into `spec` while the lock was held.
    fn send_and_hear(
        &mut self,
        device: DeviceId,
        spec: Option<LineSpec>,
        data: &[u8],
    ) -> Result<Vec<Args>, String> {
        let text = String::from_utf8_lossy(data).into_owned();

        // Already a websocket: this is a message, not bytes to write. The protocol owns the
        // framing from the handshake onwards, so nothing below may touch this socket.
        if let Some(sock) = self.sockets.get_mut(&device) {
            sock.send(&text).map_err(|e| {
                self.sockets.remove(&device); // force a reconnect next time
                e
            })?;
            return Ok(Vec::new());
        }

        if let Some(spec) = spec {
            let line = match &spec.secure {
                Secure::Mutual(cert, key) => Line::connect_tls(&spec.host, spec.port, cert, key)?,
                Secure::Server => Line::connect_secure(&spec.host, spec.port)?,
                Secure::No => Line::connect(&spec.host, spec.port)?,
            };

            // A driver opens a websocket by sending the handshake it wants made — the same way
            // it opens an event stream. Core recognises it and takes the protocol over from
            // there, so the vendor's path, subprotocol and key stay in the driver.
            if let Some(h) = ws::is_handshake(&text) {
                let host = format!("{}:{}", spec.host, spec.port);
                let sock =
                    Ws::connect(line, &host, &h.path, h.subprotocol.as_deref(), &h.headers)?;
                self.sockets.insert(device, sock);
                // Kept so a dropped socket is dialled again exactly as it first was.
                self.reopen.insert(device, data.to_vec());
                return Ok(Vec::new());
            }

            self.lines.insert(device, line);
        }
        let line = self
            .lines
            .get_mut(&device)
            .ok_or_else(|| "connection lost".to_string())?;
        if let Err(e) = line.send(data) {
            self.lines.remove(&device); // force a reconnect next time
            return Err(e);
        }
        let heard = line.read_available(Duration::from_millis(250));

        // A driver asking for an event stream gets its bytes reassembled from here on, and the
        // request kept so the stream can be asked for again if the socket goes.
        if sse::is_stream_request(&String::from_utf8_lossy(data)) {
            self.streams.insert(device, Sse::new());
            self.reopen.insert(device, data.to_vec());
        }
        Ok(self
            .frame(device, &heard)
            .into_iter()
            .map(|text| {
                let mut args = Args::new();
                args.insert("data".into(), json!(text));
                args
            })
            .collect())
    }

    /// Read anything the open sockets have pushed since last time — a wall dimmer press, a
    /// front-panel volume change. No runtime, so nothing here can stall the house.
    fn listen(&mut self) -> Vec<(DeviceId, Args)> {
        let mut heard = Vec::new();

        // Websockets first. Already framed, so nothing here reassembles them — a whole
        // message is what `Ws` hands back or it hands back nothing.
        let sockets: Vec<DeviceId> = self.sockets.keys().copied().collect();
        for device in sockets {
            let Some(sock) = self.sockets.get_mut(&device) else {
                continue;
            };
            for text in sock.read_available(Duration::from_millis(50)) {
                let mut args = Args::new();
                args.insert("data".into(), json!(text));
                heard.push((device, args));
            }
            // Dropped rather than left half-open, so `dropped_streams` dials it again.
            if sock.is_closed() {
                self.sockets.remove(&device);
            }
        }

        let devices: Vec<DeviceId> = self.lines.keys().copied().collect();
        for device in devices {
            let Some(line) = self.lines.get_mut(&device) else {
                continue;
            };
            let data = line.read_available(Duration::from_millis(50));
            if data.is_empty() {
                continue;
            }
            // Whole events for a stream, the raw text for anything else.
            for text in self.frame(device, &data) {
                let mut args = Args::new();
                args.insert("data".into(), json!(text));
                heard.push((device, args));
            }
        }
        heard
    }

    pub fn connected(&self) -> Vec<DeviceId> {
        self.lines
            .keys()
            .chain(self.sockets.keys())
            .copied()
            .collect()
    }

    pub fn disconnect(&mut self, device: DeviceId) {
        self.lines.remove(&device);
        // Closed rather than dropped: the far end is entitled to know, and a Sonos player that
        // never hears the close keeps the session open until it times out.
        if let Some(mut sock) = self.sockets.remove(&device) {
            sock.close();
        }
        self.reopen.remove(&device);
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
        let key_der =
            <rustls_pki_types::PrivateKeyDer as rustls_pki_types::pem::PemObject>::from_pem_slice(
                key_pem.as_bytes(),
            )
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
        let server_key_der =
            <rustls_pki_types::PrivateKeyDer as rustls_pki_types::pem::PemObject>::from_pem_slice(
                server_key_pem.as_bytes(),
            )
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

// ---------------------------------------------------------------------------------------
// The pump
// ---------------------------------------------------------------------------------------

/// One level of chaining per round. A driver that answers its own request forever is a bug,
/// not a workload — see `tests/pump.rs`.
const MAX_ROUNDS: u32 = 4;

/// Carry out everything dispatch queued, **without holding the runtime while doing it**.
///
/// This is the whole point of the module. The runtime lock is what every request, every rule
/// and every keypad press needs, so anything held across a socket is a freeze of the entire
/// house: at a three-second connect timeout, one unplugged thermostat used to stall every
/// other room until it gave up.
///
/// So each round is three phases with the lock released in the middle:
///
/// 1. **Take** — under the runtime lock, for microseconds: what did dispatch queue?
/// 2. **Perform** — no runtime lock at all. HTTP runs concurrently, one request per device, so
///    a slow device costs its own latency and nobody else's.
/// 3. **Deliver** — under the runtime lock again, to feed the answers back in.
///
/// Anything the answers ask for lands on the outbox and is taken by the next round.
pub fn pump(rt: &parking_lot::Mutex<Runtime>, io: &parking_lot::Mutex<Io>) -> Vec<String> {
    let mut problems = Vec::new();

    let mut rounds = 0;
    for _ in 0..MAX_ROUNDS {
        // -- take -------------------------------------------------------------------------
        let pending = {
            let mut rt = rt.lock();
            rt.take_outbox()
        };
        if pending.is_empty() {
            break;
        }
        rounds += 1;

        let mut requests: Vec<(DeviceId, &crate::driver::host::HttpRequest)> = Vec::new();
        let mut writes: Vec<(DeviceId, &[u8])> = Vec::new();
        for event in &pending {
            match event {
                Event::Http { device, request } => requests.push((*device, request)),
                Event::Tx {
                    device,
                    control,
                    data,
                } if *control == 0 => writes.push((*device, data)),
                _ => {}
            }
        }

        // Held connections need their address out of the project. Read it now, while the lock
        // is cheap to hold, so that opening the socket below does not need it.
        let specs: Vec<Result<Option<LineSpec>, String>> = {
            let rt = rt.lock();
            let io = io.lock();
            writes
                .iter()
                .map(|(device, _)| io.spec_for(&rt, *device))
                .collect()
        };

        // -- perform ----------------------------------------------------------------------
        // No runtime lock is held from here until delivery.
        let mut replies: Vec<(DeviceId, &'static str, Args)> = Vec::new();
        for (device, result, url, method) in fetch_all(&requests) {
            match result {
                Ok(response) => {
                    if response.status >= 400 {
                        problems.push(format!("{url} answered {} to {method}", response.status));
                    }
                    // A driver parses either JSON or XML; hand it whichever it got.
                    let mut args = Args::new();
                    args.insert("body".into(), parse_body(&response.body));
                    args.insert("status".into(), json!(response.status));
                    replies.push((device, "http_response", args));
                }
                Err(e) => problems.push(format!("{url}: {e}")),
            }
        }

        if !writes.is_empty() {
            // ponytail: the connection map is one lock, so writes to different devices are
            // serial — bounded by the 250 ms read after each. The runtime is free throughout,
            // which is the property that matters; give `Io` a lock per device if a rack full
            // of serial gear ever makes this show up.
            let mut io = io.lock();
            for ((device, data), spec) in writes.into_iter().zip(specs) {
                match spec.and_then(|spec| io.send_and_hear(device, spec, data)) {
                    Ok(heard) => {
                        for args in heard {
                            replies.push((device, "rx", args));
                        }
                    }
                    Err(e) => problems.push(format!("device {device}: {e}")),
                }
            }
        }

        // -- deliver ----------------------------------------------------------------------
        if !replies.is_empty() {
            let mut rt = rt.lock();
            let at = rt.now();
            for (device, note, args) in replies {
                // Through `Issued` for the same reason a keypad press is: this is the data
                // plane, and a report is the largest share of it. A replica is handed the same
                // value and reaches the same house. See ARCHITECTURE.md §0d.
                for target in also_behind(&rt, device, note) {
                    let issued = Issued::new(
                        Command::Report {
                            device: target,
                            note: note.to_string(),
                            args: args.clone(),
                        },
                        Cause::Device,
                        at,
                    );
                    if let Err(e) = issued.apply(&mut rt) {
                        problems.push(format!("device {target}: {e}"));
                    }
                }
            }
        }
    }

    // Anything still queued when the rounds run out is work that will not be done: a request
    // never sent, a device never told. Silence here reads as a device that ignored a command.
    let left = rt.lock().outbox_len();
    if left > 0 && rounds == MAX_ROUNDS {
        problems.push(format!(
            "gave up after {rounds} rounds with {left} request(s) unsent — a driver is \
             answering its own replies without finishing"
        ));
    }

    problems
}

/// A report, and who else should hear it.
///
/// One connection, many devices. A Caséta dimmer holds its own line and hears its own zone; a
/// Hue bridge publishes every bulb in the house on a single event stream and expects one
/// subscriber, so the bridge owns the connection and its children read the same frames. Each
/// keeps only what names it — which is what lets one socket serve twenty-four bulbs without any
/// driver ever speaking for a device that is not its own.
///
/// An HTTP response normally belongs to whoever asked for it — except when a bridge asked on
/// behalf of everything behind it. A hub's collection read ("every light you have") is one
/// request whose answer is about all of them, and the alternative is what this replaced:
/// twenty-four bulbs each asking for themselves at once, which a Hue bridge answers with 429.
///
/// Narrow on purpose. Only a bridge fans its answers out, and a child that finds nothing of its
/// own in one returns nothing — the same filter it already applies to the event stream.
fn also_behind(rt: &Runtime, device: DeviceId, note: &str) -> Vec<DeviceId> {
    let mut out = vec![device];
    if note == "rx" || (note == "http_response" && rt.is_infrastructure(device)) {
        out.extend(rt.project.children_of(device).map(|c| c.id));
    }
    out
}

/// Every request at once, so the batch costs the slowest device rather than the sum of them.
///
/// This is the difference between one unreachable device delaying its own room and delaying
/// the whole house: with N devices offline the old serial loop spent N × the connect timeout,
/// and did it holding the runtime.
fn fetch_all(
    requests: &[(DeviceId, &crate::driver::host::HttpRequest)],
) -> Vec<(DeviceId, Result<HttpResponse, String>, String, String)> {
    // One request is the common case by far — a keypad turning on one light. Not worth a
    // thread, a spawn and a join.
    if requests.len() == 1 {
        let (device, request) = requests[0];
        return vec![(
            device,
            Http::request(request),
            request.url.clone(),
            request.method.clone(),
        )];
    }

    std::thread::scope(|scope| {
        let running: Vec<_> = requests
            .iter()
            .map(|(device, request)| {
                let device = *device;
                scope.spawn(move || {
                    (
                        device,
                        Http::request(request),
                        request.url.clone(),
                        request.method.clone(),
                    )
                })
            })
            .collect();
        running
            .into_iter()
            .filter_map(|handle| handle.join().ok())
            .collect()
    })
}

/// Hear whatever the open connections have pushed, and feed it in.
///
/// Same rule as [`pump`]: the reading happens with the runtime released, because a rack of
/// serial devices at 50 ms each would otherwise hold it for a second at a time, every tick.
pub fn listen(rt: &parking_lot::Mutex<Runtime>, io: &parking_lot::Mutex<Io>) {
    // Anything that should be streaming and is not gets dialled again before we read. The
    // address comes out of the project under the lock; the socket is opened without it, which
    // is the same bargain the rest of this module makes.
    let dropped = io.lock().dropped_streams();
    if !dropped.is_empty() {
        let specs: Vec<(DeviceId, Option<LineSpec>)> = {
            let rt = rt.lock();
            let io = io.lock();
            dropped
                .into_iter()
                .map(|d| (d, io.spec_for(&rt, d).ok().flatten()))
                .collect()
        };
        let mut io = io.lock();
        for (device, spec) in specs {
            if let Err(e) = io.reopen_stream(device, spec) {
                eprintln!("device {device}: reopening the event stream: {e}");
            }
        }
    }

    let heard = {
        let mut io = io.lock();
        io.listen()
    };
    if heard.is_empty() {
        return;
    }
    let mut rt = rt.lock();
    let at = rt.now();
    for (device, args) in heard {
        // Whether anything behind this connection recognised the frame. A bridge fans one frame
        // out to every device behind it and all but one of them say nothing, which is normal —
        // so the interesting case is *none* of them saying anything, and until now that was
        // indistinguishable from the ordinary case because the outcome was dropped on the floor.
        //
        // It is the failure that looks exactly like working. A light nobody adopted, a resource
        // type the driver does not parse, a firmware that renamed a field: in every one of them
        // the stream is connected, frames are arriving, and the house does not move.
        let mut claimed = false;
        for target in also_behind(&rt, device, "rx") {
            let issued = Issued::new(
                Command::Report {
                    device: target,
                    note: "rx".into(),
                    args: args.clone(),
                },
                Cause::Device,
                at,
            );
            match issued.apply(&mut rt) {
                Ok(outcome) => claimed |= !outcome.events.is_empty(),
                // `pump` already reports these; there was no reason for the streaming path to be
                // quieter about the same failure.
                Err(e) => eprintln!("device {target}: event stream frame: {e}"),
            }
        }
        if !claimed {
            eprintln!(
                "device {device}: nothing behind this stream recognised a frame: {}",
                summarise(&args)
            );
        }
    }
}

/// A frame, short enough to put on one line of a log.
///
/// Truncated because a Hue scene recall names every light in the house in one push, and a log
/// line long enough to hold that is a log nobody reads.
fn summarise(args: &crate::driver::Args) -> String {
    let text = args
        .get("data")
        .and_then(|d| d.as_str())
        .unwrap_or("")
        .trim();
    match text.char_indices().nth(300) {
        Some((cut, _)) => format!("{}…", &text[..cut]),
        None => text.to_string(),
    }
}
