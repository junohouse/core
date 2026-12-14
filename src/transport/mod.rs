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
pub mod mqtt;
pub mod sse;
pub mod tls;
pub mod wol;
pub mod ws;

pub use http::{Http, HttpResponse};
pub use line::Line;
pub use mqtt::Mqtt;
pub use sse::Sse;
pub use tls::Tls;
pub use ws::Ws;

use crate::driver::host::HttpRequest;
use crate::driver::{Args, DeviceId};
use crate::house::command::{Command, Issued};
use crate::runtime::{Cause, Event, Runtime};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
pub const READ_TIMEOUT: Duration = Duration::from_secs(6);

/// A button click is an edge, not durable state. Hue repeats the last edge when a stream is
/// opened, so accepting an old one would rerun an automation after Core reconnects. Five seconds
/// is deliberately far wider than the transport cadence while still refusing a delayed
/// physical action that the bridge has already carried out itself.
const MAX_HUE_BUTTON_REPORT_AGE_SECONDS: i64 = 5;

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
    /// Whose socket each device actually speaks over.
    ///
    /// Its own, normally. A child of a bridge that dials the same address and port speaks over
    /// the bridge's — see `speaks_through`. Kept here rather than recomputed because
    /// `send_and_hear` deliberately has no runtime to ask.
    speaks_via: BTreeMap<DeviceId, DeviceId>,
    /// When each held line last carried anything, either way. What a declared `heartbeat` is
    /// measured against — see `beat_quiet_lines`.
    active: BTreeMap<DeviceId, std::time::Instant>,
    /// MQTT connections, held apart from `lines` for the same reason websockets are: the
    /// protocol owns the socket from the CONNECT onwards, and nothing above may write raw bytes
    /// to it.
    mqtt: BTreeMap<DeviceId, Mqtt>,
    /// Topics each device has asked for, kept so a reconnect asks again. A subscription lives on
    /// the broker, and the broker is the thing that just rebooted.
    subscribed: BTreeMap<DeviceId, Vec<String>>,
    /// Devices whose transport said `binary`. Remembered here because [`Self::listen`] has no
    /// runtime to ask — it runs without the project lock on purpose, and reading a manifest
    /// there would put one back.
    binary: std::collections::BTreeSet<DeviceId>,
    /// When a dropped MQTT connection may be dialled again, and how long the wait is now.
    ///
    /// Redialling on every pass is what a pump does with anything it finds missing, and for a
    /// broker that is simply restarting it is right. For one that is refusing — a certificate
    /// it will not accept, a panel that has stopped listening — it is twenty-five handshakes in
    /// fifteen seconds, which is not more likely to work and is heavy enough to be the reason
    /// it keeps failing: an IQ Panel stops accepting connections entirely at around ten held at
    /// once. So each failure doubles the wait, and a success forgets it.
    mqtt_retry: BTreeMap<DeviceId, (std::time::Instant, Duration)>,
}

/// How long to wait before dialling a refused broker again, and the ceiling on it. The first
/// wait is short because most drops are a device rebooting, which comes back in seconds.
const MQTT_RETRY_FIRST: Duration = Duration::from_secs(2);
const MQTT_RETRY_MOST: Duration = Duration::from_secs(60);

/// Bytes off a framed connection, as the single `rx` the driver will frame itself.
///
/// Under `bytes` rather than `data`, and that separation is the point: a driver written for the
/// text path finds the key it looks for simply absent, rather than a frame that has been through
/// a lossy decode and looks almost right. Core does no framing here at all — it cannot know where
/// one message ends, which is the same bargain `SetupStep::Session` already makes.
///
/// A JSON array of numbers rather than base64. It costs about four times the bytes, on a boundary
/// that is in-process and measured in kilobytes; `serde_json` already does it, and a dependency in
/// both core and the SDK to save that is the worse trade.
fn bytes_heard(heard: Vec<u8>) -> Vec<Args> {
    if heard.is_empty() {
        return Vec::new();
    }
    let mut args = Args::new();
    args.insert("bytes".into(), json!(heard));
    vec![args]
}

/// Where a held connection is and how to authenticate to it.
///
/// Exists so that opening one needs no runtime. Resolving it is a cheap read of the project;
/// acting on it can take seconds, and those two must not happen under the same lock.
struct LineSpec {
    host: String,
    port: u16,
    secure: Secure,
    /// The manifest said to hold this connection open. Until now nothing read that field, so a
    /// device that pushes unsolicited — an alarm panel, a telnet-speaking amplifier — went deaf
    /// the moment its socket dropped and stayed deaf until a driver happened to write again. A
    /// panel that reboots at 3am is exactly the case, and nothing in the house would report it.
    keepalive: bool,
    /// This connection carries framed bytes, not lines of text. See [`Io::send_and_hear`].
    binary: bool,
    /// Datagrams rather than a stream — see [`Line::connect_udp`].
    udp: bool,
    /// The far end's TLS predates forward secrecy, so this one connection goes over the
    /// platform's stack instead of rustls — see [`driver_sdk::manifest::ControlDecl::legacy_tls`].
    legacy_tls: bool,
    /// Fixed MQTT CONNECT credentials off the manifest — see
    /// [`driver_sdk::manifest::TransportDecl::username`]. Ignored by every other kind of
    /// connection [`LineSpec`] describes.
    mqtt_auth: Option<(String, String)>,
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

/// Where this device answers, out of the project rather than out of the driver.
///
/// `Bridge address` is the second name because a child inherits its bridge's — a Hue bulb has
/// no address of its own and never will, and asking the bulb is asking the wrong thing.
fn address_of(rt: &Runtime, device: DeviceId) -> Option<String> {
    let inst = rt.instance(device)?;
    inst.property("Address")
        .as_str()
        .or_else(|| inst.property("Bridge address").as_str())
        .map(str::to_string)
}

/// The port for this device, if anything has said one — with no default, because the right
/// default depends on what is about to be spoken over it.
///
/// A device's own `Port` wins over the manifest's, for the same reason `Address` is a property
/// rather than a manifest field: a port is per *device* whenever it came from mDNS. A Companion
/// link and a HAP accessory both pick one at boot and announce it in their SRV record, so the
/// manifest cannot name one — and a child with neither falls back to its bridge's, the same
/// inheritance its address already has.
fn declared_port(rt: &Runtime, device: DeviceId) -> Option<u16> {
    rt.instance(device)
        .and_then(|inst| inst.property("Port").as_u64())
        .and_then(|p| u16::try_from(p).ok())
        .or_else(|| transport_for(rt, device).and_then(|t| t.port))
}

/// Whether the connection this device dials presents a client certificate.
///
/// Read off a manifest rather than a second transport flag: a driver that presents a client
/// certificate has to have somewhere to keep one, so declaring the property *is* the
/// declaration. A Caséta bridge does and must; a Hue bridge does not — it wants ordinary TLS
/// with a self-signed certificate.
///
/// Which manifest, though, is the bridge's for anything behind one. A Caséta Pico dials the
/// same mutual-TLS port its bridge does, with the same certificate — which it already has,
/// since `resolved_properties` hands a child its parent's. Asking only the child's own
/// manifest meant it presented none, and the bridge answered `BadCertificate` on the first
/// write: the same inheritance the address, the port and the connection itself already have,
/// missing from the one field that decides whether any of them can be used.
fn wants_client_cert(rt: &Runtime, device: DeviceId) -> bool {
    let declares = |device: DeviceId| {
        rt.manifest_of(device)
            .is_some_and(|m| m.property.iter().any(|p| p.name == "Client certificate"))
    };
    declares(device)
        || rt
            .project
            .device(device)
            .and_then(|d| d.parent)
            .is_some_and(declares)
}

/// The connection this device is reached over: its own, or the bridge's it hangs behind.
///
/// Only a dialled one — a patched connection is an emitter or a relay somebody wired, and
/// there is no socket to open for it. Cloned rather than borrowed because the two arms come
/// from different devices and a borrow would have to outlive whichever one it picked.
fn transport_for(rt: &Runtime, device: DeviceId) -> Option<driver_sdk::manifest::ControlDecl> {
    // This unit's own answer, not its driver's first: a panel set up on the security protocol
    // and one set up on the automation protocol run the same driver and dial different ports.
    if let Some(own) = rt.connection_of(device).filter(|c| c.kind.is_dialled()) {
        return Some(own.clone());
    }
    let parent = rt.project.device(device)?.parent?;
    rt.connection_of(parent)
        .filter(|c| c.kind.is_dialled())
        .cloned()
}

/// Turn a device-relative request into an absolute one, or leave it alone.
///
/// A driver that writes `GET /query/apps` is asking for its own hardware, and core already
/// knows where that is: the address is a property it resolved (through the bridge, for a child
/// that has none of its own), the port is `Port` or the manifest's, and whether it is `https`
/// is the transport's `tls`. Every HTTP driver used to rebuild that prefix itself, which meant
/// every one of them also wrote the port down a second time next to the manifest's copy and was
/// free to disagree with it.
///
/// **Only for `/`-leading URLs**, and the rest keep working untouched — because some of them
/// genuinely cannot be relative. A setup flow's `SetupStep::Fetch` runs before the device
/// exists at all, against an address somebody has just typed or that discovery just found; and
/// an artwork URL a driver hands to a screen has to be absolute, since what dereferences it is
/// a browser rather than this function.
///
/// `hap://` is not a scheme anyone dials — see [`super::http`], which routes it to the HomeKit
/// transport instead. It is spelled here because a manifest saying `kind = "hap"` is the only
/// place that fact is written down.
fn base_for(
    rt: &Runtime,
    device: DeviceId,
    request: &HttpRequest,
) -> Result<Option<HttpRequest>, String> {
    if !request.url.starts_with('/') {
        return Ok(None);
    }
    // A child with no transport of its own uses its bridge's, because it is already using its
    // bridge's address: a Hue bulb has no socket, no port and no scheme that are its own, and
    // the alternative is the same three lines copied into all seven of that package's child
    // manifests — where they would be a claim about the bulb rather than about the bridge it
    // is reached through, and free to disagree with it.
    let transport = transport_for(rt, device);
    let transport = transport.as_ref();
    let (scheme, fallback) = match transport {
        Some(t) if t.kind == driver_sdk::manifest::ControlKind::Hap => ("hap", 80),
        Some(t) if t.tls => ("https", 443),
        _ => ("http", 80),
    };
    // Said rather than sent. Every driver that built its own URLs also had to check this, and
    // returned a warning naming the property — losing that to a bare path on the wire would
    // turn "nobody has set the address" into a parse error from an HTTP client, and would mark
    // a device that was never configured as one that stopped answering.
    let host = address_of(rt, device)
        .filter(|h| !h.trim().is_empty())
        .ok_or("no address set on this device")?;
    // A port equal to the scheme's default is left off rather than spelled out, so that a
    // resolved URL is the same string a driver would have written by hand. It matters beyond
    // tidiness: Hue's write pacing buckets requests by URL prefix, and a bridge reached as
    // `https://h` by its setup flow and `https://h:443` by everything else would get two
    // budgets and twice the rate limit it is allowed.
    let port = declared_port(rt, device).unwrap_or(fallback);
    let authority = match (scheme, port) {
        ("https", 443) | ("http", 80) => host.trim().to_string(),
        _ => format!("{}:{port}", host.trim()),
    };
    let mut resolved = request.clone();
    resolved.url = format!("{scheme}://{authority}{}", request.url);
    Ok(Some(resolved))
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

    /// Held lines that have said nothing for longer than they are allowed to.
    ///
    /// `Instant::now()` is taken once and passed in, so every device in a round is judged
    /// against the same moment rather than against how far down the list it is.
    fn quiet_lines(&self, now: std::time::Instant) -> Vec<(DeviceId, Duration)> {
        self.lines
            .keys()
            .copied()
            // How long, not whether: the interval is per connection and lives in the manifest,
            // which this side cannot reach. The caller has the runtime and decides.
            .map(|device| {
                let idle = self
                    .active
                    .get(&device)
                    .map_or(Duration::ZERO, |last| now.duration_since(*last));
                (device, idle)
            })
            .collect()
    }

    /// Write a heartbeat down one line, if it is still there. A failure drops it, which is
    /// what makes the next `dropped_streams` dial it again — the beat that fails is itself the
    /// discovery that the far side has gone.
    fn beat(&mut self, device: DeviceId, payload: &str) {
        let mut data = payload.to_string();
        if !data.ends_with('\n') {
            data.push('\n');
        }
        let Some(line) = self.lines.get_mut(&device) else {
            return;
        };
        if let Err(e) = line.send(data.as_bytes()) {
            tracing::debug!(device, "heartbeat failed, dropping the line: {e}");
            self.lines.remove(&device);
            self.active.remove(&device);
            return;
        }
        self.active.insert(device, std::time::Instant::now());
    }

    /// Whose socket a device speaks over, remembering the answer.
    ///
    /// Everything behind one bridge shares an address and a port, and core held one connection
    /// per *device* — so a Caséta bridge with a dimmer, three Picos and a shade behind it was
    /// six connections to the same socket. That bridge stops accepting them at nine, measured:
    /// the tenth is reset. A house of any size simply had devices that never connected, in
    /// silence, because nothing in a controller counts other people's file descriptors.
    ///
    /// So a child whose parent already holds a line to the same place speaks over that one.
    /// Reading is already shared — `also_behind` hands a frame to every device behind the one
    /// that received it, which is how a Hue bulb and a Caséta dimmer have always heard their
    /// bridge — and this is the writing half of the same arrangement.
    ///
    /// Only when the endpoint genuinely matches. A child reached somewhere else is a child with
    /// its own socket, and a parent that holds none leaves everything exactly as it was.
    fn speaks_through(&mut self, rt: &Runtime, device: DeviceId) -> DeviceId {
        let Some(parent) = rt.project.device(device).and_then(|d| d.parent) else {
            return device;
        };
        // Read off the project rather than off whichever socket happens to exist yet. A bridge
        // and its children are bound in the same round, and every spec in a round is resolved
        // before any of them runs — so asking "does the parent hold a line" answers no for all
        // of them and every device opens its own, which is the bug this exists to fix.
        let parents_own = rt
            .connection_of(parent)
            .filter(|c| c.kind.is_dialled())
            .is_some();
        let same_place = parents_own
            && address_of(rt, device) == address_of(rt, parent)
            && declared_port(rt, device) == declared_port(rt, parent);
        if !same_place {
            return device;
        }
        self.speaks_via.insert(device, parent);
        parent
    }

    /// Everything that speaks over this device's socket, including itself. What has to be told
    /// again after a redial: a child's subscriptions went out on that connection too.
    fn speaking_through(&self, owner: DeviceId) -> Vec<DeviceId> {
        std::iter::once(owner)
            .chain(
                self.speaks_via
                    .iter()
                    .filter(|(_, via)| **via == owner)
                    .map(|(device, _)| *device),
            )
            .collect()
    }

    /// Whether a redialled connection needs its driver asked again what it wants on it.
    ///
    /// A stream or a websocket does not: the stored request *is* the subscription, replaying it
    /// is the whole reconnect, and sending a handshake down a socket that has already performed
    /// one writes it as a message.
    ///
    /// A plain held line does, and this is the case that was broken. Only the last thing a
    /// driver wrote is remembered — see `reopen` — which assumes a driver establishes itself in
    /// one write. A Caséta Pico establishes itself in five, one `SubscribeRequest` per button,
    /// so a redial brought back the last button and silently dropped the other four. Nothing
    /// noticed, because a connection that is up and carrying nothing looks exactly like a
    /// connection that is up.
    fn rebind_after_redial(&self, device: DeviceId) -> bool {
        self.lines.contains_key(&device) && !self.streams.contains_key(&device)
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
    fn spec_for(&mut self, rt: &Runtime, device: DeviceId) -> Result<Option<LineSpec>, String> {
        // Whose socket this is, decided while the runtime is here to be asked and remembered
        // for the writes that follow — see `speaks_via`.
        let device = self.speaks_through(rt, device);
        if self.lines.contains_key(&device)
            || self.sockets.contains_key(&device)
            || self.mqtt.contains_key(&device)
        {
            return Ok(None);
        }
        let inst = rt
            .instance(device)
            .ok_or_else(|| "device has no instance".to_string())?;
        let host = address_of(rt, device).ok_or("no address set on this device")?;
        let transport = rt.connection_of(device).filter(|c| c.kind.is_dialled());
        // Telnet, because this path is the line-oriented one and a device that declared no port
        // is a device somebody expects to talk to over one. The HTTP path defaults differently —
        // see `base_for`.
        let port = declared_port(rt, device).unwrap_or(23);
        let wants_cert = wants_client_cert(rt, device);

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
        let keepalive = transport.is_some_and(|t| t.keepalive);
        let binary = transport.is_some_and(|t| t.binary);
        let udp = transport.is_some_and(|t| t.kind == driver_sdk::manifest::ControlKind::Udp);
        // Declared, never guessed — see `ControlDecl::legacy_tls`.
        let legacy_tls = transport.is_some_and(|t| t.legacy_tls);
        let mqtt_auth = transport.and_then(|t| Some((t.username.clone()?, t.password.clone()?)));
        Ok(Some(LineSpec {
            host,
            port,
            secure,
            keepalive,
            binary,
            udp,
            legacy_tls,
            mqtt_auth,
        }))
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
        // Whose socket, resolved when the spec was — this has no runtime to ask, which is the
        // whole reason `speaks_via` is remembered rather than recomputed.
        let device = self.speaks_via.get(&device).copied().unwrap_or(device);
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

        let keepalive =
            spec.as_ref().is_some_and(|s| s.keepalive) || self.reopen.contains_key(&device);
        // Only when there is not already one. The same guard `mqtt_send` states below, for the
        // same reason and in the same words: the spec is resolved for every queued call at once,
        // before any of them runs, so every call in a round arrives saying "open one" — none of
        // them can have seen the connection an earlier one in the same round opened.
        //
        // Without it a driver that writes more than once on being bound gets a fresh socket per
        // write, each replacing the last in `lines`. A Caséta Pico subscribes once per button,
        // so five subscriptions went out down five connections and four of them were dropped on
        // the floor as they were replaced — leaving one live subscription, to whichever button
        // happened to be written last. On a three-button remote reporting as a five-button one,
        // that is a key with no plastic over it, and the house hears nothing at all, for ever,
        // with a connection that is up and a driver that looks bound.
        if let Some(spec) = spec.filter(|_| {
            !self.lines.contains_key(&device) && !self.sockets.contains_key(&device)
        }) {
            if spec.binary {
                self.binary.insert(device);
            }
            let line = match &spec.secure {
                // The manifest refuses `tls` on `udp`, so there is nothing to wrap.
                _ if spec.udp => Line::connect_udp(&spec.host, spec.port)?,
                Secure::Mutual(cert, key) if spec.legacy_tls => {
                    Line::connect_tls_legacy(&spec.host, spec.port, cert, key)?
                }
                Secure::Mutual(cert, key) => Line::connect_tls(&spec.host, spec.port, cert, key)?,
                Secure::Server => Line::connect_secure(&spec.host, spec.port)?,
                Secure::No => Line::connect(&spec.host, spec.port)?,
            };

            // A driver opens a websocket by sending the handshake it wants made — the same way
            // it opens an event stream. Core recognizes it and takes the protocol over from
            // there, so the vendor's path, subprotocol and key stay in the driver.
            if let Some(h) = ws::is_handshake(&text) {
                let host = format!("{}:{}", spec.host, spec.port);
                let sock = Ws::connect(line, &host, &h.path, h.subprotocol.as_deref(), &h.headers)?;
                self.sockets.insert(device, sock);
                // Kept so a dropped socket is dialled again exactly as it first was.
                self.reopen.insert(device, data.to_vec());
                return Ok(Vec::new());
            }

            self.lines.insert(device, line);
        }
        let binary = self.binary.contains(&device);
        let line = self
            .lines
            .get_mut(&device)
            .ok_or_else(|| "connection lost".to_string())?;
        if let Err(e) = line.send(data) {
            self.lines.remove(&device); // force a reconnect next time
            self.active.remove(&device);
            return Err(e);
        }
        self.active.insert(device, std::time::Instant::now());

        // A framed protocol reads bytes and frames them itself. Going through the text path
        // would do two things to it, either of which is fatal: `read_line` cuts a frame at the
        // first `0x0A` inside a length or a ciphertext, and `String` replaces every byte that
        // is not valid UTF-8 — which, for the ChaCha20 output an encrypted session is made of,
        // is most of them. Neither is recoverable afterwards, so the split is here rather than
        // a decoding problem left to the driver.
        if binary {
            let heard = line.read_bytes_available(Duration::from_millis(250));
            if keepalive {
                self.reopen.insert(device, data.to_vec());
            }
            return Ok(bytes_heard(heard));
        }

        let heard = line.read_available(Duration::from_millis(250));

        // A driver asking for an event stream gets its bytes reassembled from here on, and the
        // request kept so the stream can be asked for again if the socket goes.
        if sse::is_stream_request(&String::from_utf8_lossy(data)) {
            self.streams.insert(device, Sse::new());
            self.reopen.insert(device, data.to_vec());
        }
        // Same bargain for a connection the manifest said to hold open, minus the reassembly:
        // remember the last thing written so a redial asks for whatever this driver asked for.
        // For a panel that is its "tell me everything" request, which is exactly what a
        // reconnect needs to send.
        if keepalive {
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

    /// Publish or subscribe, opening the connection if this is the first of either.
    ///
    /// The connection is lazy for the same reason a `Line` is: a device nobody has spoken to yet
    /// should not hold a socket, and opening one needs the project, which is not available here.
    fn mqtt_send(
        &mut self,
        device: DeviceId,
        spec: Option<LineSpec>,
        client_id: &str,
        topic: &str,
        payload: Option<&str>,
    ) -> Result<(), String> {
        // The spec is resolved for every queued call at once, before any of them runs, so two
        // calls in one round both arrive saying "open one". Checking here rather than trusting
        // the spec is what stops the second connection orphaning the first — which shows up as a
        // broker that thinks the client reconnected and drops the session out from under us.
        if let Some(spec) = spec.filter(|_| !self.mqtt.contains_key(&device)) {
            let line = match &spec.secure {
                Secure::Mutual(cert, key) if spec.legacy_tls => {
                    Line::connect_tls_legacy(&spec.host, spec.port, cert, key)?
                }
                Secure::Mutual(cert, key) => Line::connect_tls(&spec.host, spec.port, cert, key)?,
                Secure::Server => Line::connect_secure(&spec.host, spec.port)?,
                Secure::No => Line::connect(&spec.host, spec.port)?,
            };
            let auth = spec
                .mqtt_auth
                .as_ref()
                .map(|(u, p)| (u.as_str(), p.as_str()));
            let mut client = Mqtt::connect(line, client_id, auth)?;
            // Everything this device had asked for, asked for again. Without this a reconnect
            // leaves a panel connected and silent, which looks exactly like a quiet house.
            for topic in self.subscribed.get(&device).cloned().unwrap_or_default() {
                client.subscribe(&topic)?;
            }
            self.mqtt.insert(device, client);
            // Connected: whatever the last failure was, it is not the state of things now.
            self.mqtt_retry.remove(&device);
        }
        let client = self
            .mqtt
            .get_mut(&device)
            .ok_or_else(|| "no MQTT connection".to_string())?;

        let result = match payload {
            Some(payload) => client.publish(topic, payload.as_bytes()),
            None => {
                let wanted = self.subscribed.entry(device).or_default();
                if !wanted.iter().any(|t| t == topic) {
                    wanted.push(topic.to_string());
                }
                self.mqtt
                    .get_mut(&device)
                    .expect("just checked")
                    .subscribe(topic)
            }
        };
        if result.is_err() {
            // Dropped rather than left half-open, so the next call dials again and re-subscribes.
            self.mqtt.remove(&device);
        }
        result
    }

    /// Drop every MQTT connection, keeping what was subscribed. What a broker restart looks like
    /// from this side, and the only way a test can produce one without killing a real socket.
    #[doc(hidden)]
    pub fn drop_mqtt_for_test(&mut self) {
        self.mqtt.clear();
    }

    /// Devices that should have an MQTT connection and do not.
    ///
    /// Reconnecting matters more here than for a stream a driver polls: everything a panel says
    /// arrives unprompted, so a dropped connection nobody redials is a house that has gone quiet
    /// without anything reporting a fault.
    fn dropped_mqtt(&self) -> Vec<DeviceId> {
        let now = std::time::Instant::now();
        self.subscribed
            .keys()
            .copied()
            .filter(|d| !self.mqtt.contains_key(d))
            // Not the ones still serving out a wait — see `mqtt_retry`.
            .filter(|d| self.mqtt_retry.get(d).is_none_or(|(when, _)| now >= *when))
            .collect()
    }

    /// A redial did not work. Wait longer before the next one.
    fn mqtt_failed(&mut self, device: DeviceId) {
        let wait = self
            .mqtt_retry
            .get(&device)
            .map_or(MQTT_RETRY_FIRST, |(_, held)| {
                (*held * 2).min(MQTT_RETRY_MOST)
            });
        self.mqtt_retry
            .insert(device, (std::time::Instant::now() + wait, wait));
    }

    /// Everything the MQTT connections have pushed, and a keepalive on each if one is due.
    fn listen_mqtt(&mut self) -> Vec<(DeviceId, Args)> {
        let mut heard = Vec::new();
        for device in self.mqtt.keys().copied().collect::<Vec<_>>() {
            let Some(client) = self.mqtt.get_mut(&device) else {
                continue;
            };
            for message in client.poll(Duration::from_millis(50)) {
                let mut args = Args::new();
                args.insert("topic".into(), json!(message.topic));
                args.insert("data".into(), json!(message.payload));
                heard.push((device, args));
            }
        }
        heard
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
            // A framed connection is read as bytes and never reassembled here — see
            // `send_and_hear`. This is the path that carries an unsolicited push, which for
            // Companion is the whole point of holding the socket at all.
            if self.binary.contains(&device) {
                let Some(line) = self.lines.get_mut(&device) else {
                    continue;
                };
                let data = line.read_bytes_available(Duration::from_millis(50));
                let gone = line.is_closed();
                heard.extend(bytes_heard(data).into_iter().map(|args| (device, args)));
                if gone {
                    self.lines.remove(&device);
                }
                continue;
            }
            let Some(line) = self.lines.get_mut(&device) else {
                continue;
            };
            let data = line.read_available(Duration::from_millis(50));
            if !data.is_empty() {
                self.active.insert(device, std::time::Instant::now());
            }
            // Dropped rather than left half-open, so `dropped_streams` dials it again — the
            // same thing the websocket loop above does, and the thing this one never did.
            //
            // A Caséta bridge hangs up an idle connection. Core kept the dead socket in
            // `lines`, which is the collection `dropped_streams` decides from, so it was never
            // redialled: the entry was still there, so nothing was missing. `netstat` showed
            // it plainly — CLOSE_WAIT, the peer's FIN received and never answered — and every
            // button press after that went into a socket nobody was on the other end of. A
            // connection that is up and carrying nothing looks exactly like one that is up.
            if line.is_closed() {
                self.lines.remove(&device);
            }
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

    /// The same, keyed with RSA.
    ///
    /// `generate_simple_self_signed` produces ECDSA, and the hardware this path exists for
    /// wants RSA — an IQ Panel signs an ECDSA request and then rejects the certificate it just
    /// issued. See `make_identity`, which picks RSA for that reason. Exercising the path with
    /// the kind of key it will actually carry is the point.
    fn self_signed_rsa() -> (String, String, rustls_pki_types::CertificateDer<'static>) {
        let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_RSA_SHA256).unwrap();
        let mut params = rcgen::CertificateParams::new(vec!["127.0.0.1".into()]).unwrap();
        params.distinguished_name = rcgen::DistinguishedName::new();
        params
            .distinguished_name
            .push(rcgen::DnType::CommonName, "127.0.0.1");
        let cert = params.self_signed(&key).unwrap();
        let der = cert.der().clone();
        (cert.pem(), key.serialize_pem(), der)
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

    /// A bridge that pairs, and something behind it that dials the bridge's own port.
    const PAIRS: &str = r#"
[driver]
id = "test.pairing_bridge"
name = "Pairing bridge (test)"
manufacturer = "Test"
version = "1.0.0"
runtime = "builtin"

[[proxy]]
id = 1
type = "bridge"
primary = true

[[property]]
name = "Address"
type = "string"

[[property]]
name = "Client certificate"
type = "password"

[[property]]
name = "Client key"
type = "password"
"#;

    const BEHIND_IT: &str = r#"
[driver]
id = "test.paired_child"
name = "Paired child (test)"
manufacturer = "Test"
version = "1.0.0"
runtime = "builtin"
parent = "test.pairing_bridge"

[[proxy]]
id = 1
type = "light"
primary = true

[[control]]
id = 1
kind = "network"
name = "Secure"
port = 8081
tls = true
"#;

    struct Nothing;
    impl driver_sdk::host::DriverModule for Nothing {
        fn on_command(
            &self,
            _i: &mut driver_sdk::host::Instance,
            _p: driver_sdk::LocalId,
            _c: &str,
            _a: &driver_sdk::host::Args,
        ) -> Vec<driver_sdk::host::HostCall> {
            Vec::new()
        }
    }

    /// The bug this pins: a Caséta Pico dials its bridge's mutual-TLS port, on the certificate
    /// its bridge was issued — which it inherits, like the address and the port. Deciding
    /// whether to present one from the *child's* manifest meant it presented none, and the
    /// bridge closed the first write with `BadCertificate`.
    #[test]
    fn something_behind_a_bridge_presents_the_certificate_its_bridge_was_issued() {
        let mut rt = crate::runtime::Runtime::new(
            driver_sdk::proxy::ProxyRegistry::bundled().expect("bundled proxies parse"),
        );
        for source in [PAIRS, BEHIND_IT] {
            let manifest = crate::driver::manifest::Manifest::parse(source).expect("parses");
            rt.load_driver(manifest, Arc::new(Nothing)).expect("loads");
        }
        let bridge = rt.add_device("test.pairing_bridge", "Bridge").expect("a bridge");
        let child = rt.add_device("test.paired_child", "Child").expect("a child");
        rt.set_parent(child, bridge).expect("parented");

        assert!(
            wants_client_cert(&rt, bridge),
            "the bridge declares the certificate, so it presents one",
        );
        assert!(
            wants_client_cert(&rt, child),
            "and so does what hangs behind it, dialling the same port with the same identity",
        );

        // Not something with no bridge behind it: a Hue bridge wants ordinary TLS, and asking
        // for a certificate nothing has is how a working device stops connecting.
        let alone = rt.add_device("test.paired_child", "Orphan").expect("another child");
        assert!(!wants_client_cert(&rt, alone));
    }

    /// A broker that refuses is not dialled again on the very next pass.
    ///
    /// Without this a panel that would not accept the handshake took twenty-five attempts in
    /// fifteen seconds — and an IQ Panel stops accepting connections at around ten held at
    /// once, so the storm was a fair part of why it kept failing.
    #[test]
    fn a_refused_broker_is_given_a_rest() {
        let mut io = Io::new();
        io.subscribed.insert(7, vec!["topic".into()]);
        assert_eq!(io.dropped_mqtt(), vec![7], "a dropped connection is redialled");

        io.mqtt_failed(7);
        assert!(
            io.dropped_mqtt().is_empty(),
            "and not again on the pass immediately after it failed"
        );
        assert_eq!(io.mqtt_retry[&7].1, MQTT_RETRY_FIRST);
        io.mqtt_failed(7);
        assert_eq!(
            io.mqtt_retry[&7].1,
            MQTT_RETRY_FIRST * 2,
            "each failure waits longer than the last"
        );

        // With a ceiling, or a panel switched off for a week ends up dialled once a fortnight.
        for _ in 0..20 {
            io.mqtt_failed(7);
        }
        assert_eq!(io.mqtt_retry[&7].1, MQTT_RETRY_MOST);

        // And a wait that has run out is over.
        io.mqtt_retry.insert(
            7,
            (
                std::time::Instant::now() - Duration::from_secs(1),
                MQTT_RETRY_MOST,
            ),
        );
        assert_eq!(io.dropped_mqtt(), vec![7]);
    }

    /// The legacy stack carries a real session, not just a handshake.
    ///
    /// What it is *for* cannot be tested here — no server in this repository will speak the RSA
    /// key-exchange suites, which is the whole reason the path exists — so this covers the part
    /// that would rot without noticing: the plumbing under `Tls`, where a write, a read with a
    /// deadline, and a drain all have to work against a stream that owns its own socket.
    /// Reaching an IQ Panel's broker with it was verified by hand against the hardware.
    #[test]
    fn the_legacy_stack_carries_a_session() {
        crypto_provider();
        let (_server_cert_pem, server_key_pem, server_cert_der) = self_signed();
        let (client_cert_pem, client_key_pem, client_cert_der) = self_signed_rsa();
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
            Line::connect_tls_legacy("127.0.0.1", port, &client_cert_pem, &client_key_pem).unwrap();
        line.send(b"hello\n").unwrap();
        let reply = line.read_available(Duration::from_millis(1500));
        assert!(reply.contains("ok"), "heard {reply:?}");
        server.join().unwrap();
    }

    /// The bug this pins: a read cannot tell "nothing right now" from "the far side hung up",
    /// because both are no bytes. A Caséta bridge hangs up an idle connection, core kept the
    /// dead socket in `lines` — the collection `dropped_streams` decides from — and so never
    /// redialled it. `netstat` said CLOSE_WAIT and every button press after that went nowhere.
    #[test]
    fn a_hung_up_line_is_told_apart_from_a_quiet_one() {
        let (listener, port) = listen();
        let hang_up = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let waiting = hang_up.clone();

        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            while !waiting.load(std::sync::atomic::Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(10));
            }
            drop(stream); // FIN
        });

        let mut line = Line::connect("127.0.0.1", port).unwrap();
        assert!(line.read_available(Duration::from_millis(20)).is_empty());
        assert!(
            !line.is_closed(),
            "a socket with nothing on it is not a socket that has gone",
        );

        hang_up.store(true, std::sync::atomic::Ordering::SeqCst);
        server.join().unwrap();

        // The FIN is in flight, not instantaneous; a fixed sleep is how this test would start
        // failing on a loaded machine at four in the morning.
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while !line.is_closed() && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(line.is_closed(), "a hung-up line has to say so, or it is never dialled again");
        // And still reads as empty, which is the whole reason a read cannot be the test.
        assert!(line.read_available(Duration::from_millis(20)).is_empty());
    }

    /// The same question of a TLS line, which is the one that matters: a LEAP bridge is the
    /// device this was written for, and rustls buffers records of its own, so "the socket has
    /// nothing on it" and "the connection has nothing for you" are not the same sentence.
    #[test]
    fn a_live_tls_line_does_not_report_itself_closed() {
        crypto_provider();
        let (_cert_pem, key_pem, cert_der) = self_signed();
        let key_der =
            <rustls_pki_types::PrivateKeyDer as rustls_pki_types::pem::PemObject>::from_pem_slice(
                key_pem.as_bytes(),
            )
            .unwrap();
        let (listener, port) = listen();
        let hang_up = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let waiting = hang_up.clone();

        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let config = rustls::ServerConfig::builder()
                .with_no_client_auth()
                .with_single_cert(vec![cert_der], key_der)
                .unwrap();
            let mut conn = rustls::ServerConnection::new(Arc::new(config)).unwrap();
            let mut tls = rustls::Stream::new(&mut conn, &mut stream);
            tls.write_all(b"hello\n").unwrap();
            tls.flush().unwrap();
            while !waiting.load(std::sync::atomic::Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(10));
            }
        });

        let mut line = Line::connect_secure("127.0.0.1", port).unwrap();
        assert!(line.read_available(Duration::from_millis(1500)).contains("hello"));
        // Quiet, repeatedly. This is the loop `listen` runs, and a false positive here is a
        // reconnect every few seconds for ever.
        for round in 0..5 {
            assert!(line.read_available(Duration::from_millis(20)).is_empty());
            assert!(!line.is_closed(), "a live TLS line called itself closed on round {round}");
        }

        hang_up.store(true, std::sync::atomic::Ordering::SeqCst);
        server.join().unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while !line.is_closed() && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(line.is_closed(), "and says so once the far side has gone");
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

/// How long a held connection may be quiet before its declared heartbeat is sent, when the
/// manifest does not say. Well inside the patience of everything that has needed one so far.
const HEARTBEAT_SECS: u32 = 60;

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
/// What a pass could not do, and whose device it was about.
///
/// The device travels beside the sentence rather than inside it. A line reading "device 61:
/// TLS handshake failed" cannot be found from the panel it is about: the Logs page files a
/// line under the driver that owns the device, and that lookup needs the id, not a number
/// printed in a string. Some problems belong to no device — work abandoned when the rounds ran
/// out — and those keep `None`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub device: Option<DeviceId>,
    pub what: String,
}

impl Problem {
    fn of(device: DeviceId, what: impl Into<String>) -> Problem {
        Problem {
            device: Some(device),
            what: what.into(),
        }
    }

    /// About the pass rather than about any one device.
    fn general(what: impl Into<String>) -> Problem {
        Problem {
            device: None,
            what: what.into(),
        }
    }
}

/// So each round is three phases with the lock released in the middle:
///
/// 1. **Take** — under the runtime lock, for microseconds: what did dispatch queue?
/// 2. **Perform** — no runtime lock at all. HTTP runs concurrently, one request per device, so
///    a slow device costs its own latency and nobody else's.
/// 3. **Deliver** — under the runtime lock again, to feed the answers back in.
///
/// Anything the answers ask for lands on the outbox and is taken by the next round.
pub fn pump(rt: &parking_lot::Mutex<Runtime>, io: &parking_lot::Mutex<Io>) -> Vec<Problem> {
    let mut problems: Vec<Problem> = Vec::new();

    let mut rounds = 0;
    // Whether the *last* round's replies queued more work. That is the whole difference between
    // a driver chaining — which is what the warning at the bottom accuses it of — and an outbox
    // that simply had more independent work in it than four rounds could drain. Both leave the
    // outbox non-empty, and for a long time the message asserted the first about both: driving
    // one binding with a few hundred rapid commands produced a screen of warnings blaming a
    // driver that was doing nothing wrong.
    let mut chained = 0usize;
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
        chained = 0;

        let mut requests: Vec<(DeviceId, &crate::driver::host::HttpRequest)> = Vec::new();
        let mut writes: Vec<(DeviceId, &[u8])> = Vec::new();
        let mut says: Vec<(DeviceId, &str, Option<&str>)> = Vec::new();
        let mut wols: Vec<(DeviceId, &str)> = Vec::new();
        let mut images: Vec<(DeviceId, &str, &str, u32, u32, &str)> = Vec::new();
        for event in &pending {
            match event {
                Event::Image {
                    device,
                    url,
                    tag,
                    width,
                    height,
                    format,
                } => {
                    images.push((*device, url, tag, *width, *height, format));
                }
                Event::Http { device, request } => requests.push((*device, request)),
                Event::Tx {
                    device,
                    control,
                    data,
                } if *control == 0 => writes.push((*device, data)),
                Event::Mqtt {
                    device,
                    topic,
                    payload,
                } => says.push((*device, topic.as_str(), payload.as_deref())),
                Event::Wol { device, mac } => wols.push((*device, mac.as_str())),
                _ => {}
            }
        }

        // No connection, no project lookup, no lock to hold — a magic packet needs only the MAC
        // the driver already gave it. Fire-and-forget, like the broadcast itself: a WoL packet
        // has no acknowledgement to wait for, so a lost one looks identical to a device that was
        // already awake.
        for (device, mac) in wols {
            if let Err(e) = wol::send(mac) {
                problems.push(Problem::of(device, e.to_string()));
            }
        }

        // Device-relative HTTP, resolved while the lock is here anyway — see `base_for`. Done
        // before `fetch_all` so that everything downstream still sees one shape of URL: the Hue
        // write pacing parses it, and so does the `hap://` routing in `super::http`.
        let resolved: Vec<Result<Option<HttpRequest>, String>> = {
            let rt = rt.lock();
            requests
                .iter()
                .map(|(device, request)| base_for(&rt, *device, request))
                .collect()
        };
        let requests: Vec<(DeviceId, &HttpRequest)> = requests
            .iter()
            .zip(&resolved)
            .filter_map(|((device, request), outcome)| match outcome {
                Ok(Some(rewritten)) => Some((*device, rewritten)),
                Ok(None) => Some((*device, *request)),
                // Not sent, and deliberately not counted as unreachable either: a device nobody
                // has given an address is misconfigured rather than unplugged, and reporting it
                // as offline is how a setup somebody never finished reads as hardware at fault.
                Err(why) => {
                    problems.push(Problem::of(*device, format!("{why} ({})", request.url)));
                    None
                }
            })
            .collect();

        // Held connections need their address out of the project. Read it now, while the lock
        // is cheap to hold, so that opening the socket below does not need it.
        let specs: Vec<Result<Option<LineSpec>, String>> = {
            let rt = rt.lock();
            let mut io = io.lock();
            writes
                .iter()
                .map(|(device, _)| io.spec_for(&rt, *device))
                .collect()
        };
        // The same read for the MQTT connections, plus the client id — which is a property
        // because a broker disconnects whoever already holds the one you claim, and a device
        // emulating a particular client has to say which.
        let mqtt_specs: Vec<(Result<Option<LineSpec>, String>, String)> = {
            let rt = rt.lock();
            let mut io = io.lock();
            says.iter()
                .map(|(device, _, _)| {
                    let id = rt
                        .instance(*device)
                        .and_then(|i| i.property("Client id").as_str().map(str::to_string))
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| format!("juno-{device}"));
                    (io.spec_for(&rt, *device), id)
                })
                .collect()
        };

        // -- perform ----------------------------------------------------------------------
        // No runtime lock is held from here until delivery.
        let mut replies: Vec<(DeviceId, &'static str, Args)> = Vec::new();
        // Whether each device answered at all, which is a different question from what it
        // said. An HTTP error counts as reached: a television replying 403 is plugged in.
        let mut reached: Vec<(DeviceId, bool)> = Vec::new();
        // Answering and refusing. `reached` above deliberately counts a 401 as present — a
        // television replying at all is plugged in — which is right and, on its own, silent:
        // core drew no mark, the driver's own state went on reading as it last did, and the only
        // sign was a warning line per request in the log. See `Runtime::note_refused`.
        let mut refusing: Vec<(DeviceId, Option<u16>)> = Vec::new();
        // Every request's outcome, health-bearing or not. Reachability is one question — is this
        // device there — and pacing is another: a request that keeps failing should stop being
        // made every few seconds whether or not its failure condemns anything.
        let mut answered: Vec<(DeviceId, bool)> = Vec::new();
        for (device, tag, result) in convert_all(&images) {
            let mut args = Args::new();
            args.insert("tag".into(), json!(tag));
            match result {
                Ok((bytes, w, h)) => {
                    args.insert("bytes".into(), json!(bytes));
                    args.insert("width".into(), json!(w));
                    args.insert("height".into(), json!(h));
                }
                Err(e) => {
                    // Named rather than dropped: a driver waiting on a picture that never comes
                    // has no way to tell "still fetching" from "that URL is a 404".
                    problems.push(Problem::of(device, format!("{tag}: {e}")));
                    args.insert("error".into(), json!(e));
                }
            }
            replies.push((device, "image_response", args));
        }

        for (device, result, url, method, health) in fetch_all(&requests) {
            match result {
                Ok(response) => {
                    if response.status >= 400 {
                        problems.push(Problem::of(device, format!("{url} answered {} to {method}", response.status)));
                    }
                    // 401 and 403 are the device saying it heard and will not do it — a
                    // credential that has expired, been revoked, or been superseded by pairing
                    // the same thing somewhere else. Nothing else on this path can tell that
                    // apart from working, because the request *succeeded*: it reached the
                    // hardware and came back. Anything else, 404 and 500 included, is one
                    // request going wrong rather than the device shutting us out.
                    refusing.push((device, matches!(response.status, 401 | 403)
                        .then_some(response.status)));
                    let mut args = Args::new();
                    // Asked for bytes, answered in bytes — and never both, because a driver
                    // that wanted one has no use for the other and a ciphertext put through
                    // the parse below comes back as rubble. See `HttpRequest::binary`.
                    if response.bytes.is_empty() {
                        // A driver parses either JSON or XML; hand it whichever it got.
                        args.insert("body".into(), parse_body(&response.body));
                    } else {
                        args.insert("bytes".into(), json!(response.bytes));
                    }
                    args.insert("status".into(), json!(response.status));
                    // What the device sent back, always — a driver could not see these at all
                    // before, which made a session cookie something no driver could hold and a
                    // protocol built on one something no driver could speak.
                    args.insert("headers".into(), json!(response.headers));
                    // A bridge can have several requests in flight and response bodies are not
                    // always self-identifying (a Hue create returns only a resource id). Echo the
                    // request metadata so its driver can safely correlate asynchronous writes.
                    args.insert("url".into(), json!(url));
                    args.insert("method".into(), json!(method));
                    replies.push((device, "http_response", args));
                    answered.push((device, true));
                    if health {
                        reached.push((device, true));
                    }
                }
                Err(e) => {
                    // `Http::request` already names the URL in its error, so adding it again
                    // here is what produced log lines carrying the same address three times.
                    problems.push(Problem::of(device, e.clone()));

                    // Tell the driver. A request that failed at the transport used to reach it
                    // as nothing at all — only a line in the log — which leaves a driver that
                    // tracks a request in flight waiting for a reply that will never come. The
                    // KLAP session in `tapo` is the case that showed it: a connection reset left
                    // the session marked live and the command stranded until the next poll
                    // happened to reset it, which is why a dimmer that failed at 23:54 came back
                    // exactly thirty seconds later and not before.
                    //
                    // `status: 0` and a reason, which is precisely what `SetupStep::Fetch`
                    // already hands a setup flow — "a failed request is data, not a crash". The
                    // runtime path simply never agreed with it. Every driver already guards on
                    // `body` being absent, so one arriving with none is a no-op for anything
                    // that does not care.
                    let mut args = Args::new();
                    args.insert("status".into(), json!(0));
                    args.insert("error".into(), json!(e));
                    args.insert("url".into(), json!(url));
                    args.insert("method".into(), json!(method));
                    replies.push((device, "http_response", args));
                    // Refused, timed out, no route: the device is not there. Most drivers have
                    // no `online` key of their own, so without this a television unplugged at
                    // the wall goes on reading exactly like one that is switched off.
                    //
                    // Unless the request was never about the device. A screen's audio player is
                    // a second daemon on the same box, and with it stopped the only request core
                    // made failed — which reported a working screen as one it could not reach.
                    answered.push((device, false));
                    if health {
                        reached.push((device, false));
                    }
                }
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
                    Err(e) => problems.push(Problem::of(device, e)),
                }
            }
        }

        if !says.is_empty() {
            let mut io = io.lock();
            for ((device, topic, payload), (spec, client_id)) in says.into_iter().zip(mqtt_specs) {
                match spec.and_then(|spec| io.mqtt_send(device, spec, &client_id, topic, payload)) {
                    Ok(()) => {}
                    Err(e) => problems.push(Problem::of(device, e)),
                }
            }
        }

        // -- deliver ----------------------------------------------------------------------
        // Reachability first, and under its own lock, because it has to be recorded even when
        // nothing came back — a round where every request failed has no replies at all, and
        // that is precisely the round that means a device has gone.
        if !reached.is_empty() || !answered.is_empty() {
            let mut rt = rt.lock();
            for (device, ok) in reached {
                if ok {
                    rt.note_reachable(device);
                } else {
                    rt.note_unreachable(device, "no answer");
                }
            }
            for (device, ok) in answered {
                if ok {
                    rt.note_request_answered(device);
                } else {
                    rt.note_request_failed(device);
                }
            }
            for (device, status) in refusing {
                match status {
                    Some(status) => rt.note_refused(device, status),
                    None => rt.note_accepted(device),
                }
            }
        }

        if !replies.is_empty() {
            let mut rt = rt.lock();
            // Measured across this one lock acquisition, so nothing a rule or an API request
            // queued from another thread can be counted as the driver's doing: whatever the
            // outbox grows by between these two reads was queued by applying these replies.
            let before = rt.outbox_len();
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
                        problems.push(Problem::of(target, e));
                    }
                }
            }
            chained = rt.outbox_len().saturating_sub(before);
        }
    }

    // Anything still queued when the rounds run out is work that will not be done: a request
    // never sent, a device never told. Silence here reads as a device that ignored a command.
    //
    // Which of the two it is decides what somebody should go and look at, so it decides the
    // sentence. A chaining driver is a bug in that driver; a backlog is this house being busier
    // than one pass, which is a fact about load and not something to go fixing.
    let left = rt.lock().outbox_len();
    if left > 0 && rounds == MAX_ROUNDS {
        problems.push(Problem::general(if chained > 0 {
            format!(
                "gave up after {rounds} rounds with {left} request(s) unsent — a driver is \
                 answering its own replies without finishing"
            )
        } else {
            format!(
                "{left} request(s) still queued after {rounds} rounds — more arrived than one \
                 pass could drain. Load, not a driver looping; the next pass takes them."
            )
        }));
    }

    problems
}

/// Everything the MQTT connections have said, redialling any that dropped.
///
/// Separate from the loop below rather than folded into it because that one carries a decade of
/// event-stream reassembly and a Hue special case, and an MQTT message needs none of it: the
/// protocol framed it already, and the topic it arrived on is part of the message rather than
/// something to infer.
fn hear_mqtt(rt: &parking_lot::Mutex<Runtime>, io: &parking_lot::Mutex<Io>) {
    let dropped = io.lock().dropped_mqtt();
    if !dropped.is_empty() {
        let specs: Vec<(DeviceId, Result<Option<LineSpec>, String>, String)> = {
            let rt = rt.lock();
            let mut io = io.lock();
            dropped
                .into_iter()
                .map(|d| {
                    let id = rt
                        .instance(d)
                        .and_then(|i| i.property("Client id").as_str().map(str::to_string))
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| format!("juno-{d}"));
                    (d, io.spec_for(&rt, d), id)
                })
                .collect()
        };
        let mut io = io.lock();
        for (device, spec, client_id) in specs {
            // Reconnecting *is* re-subscribing — `mqtt_send` replays what this device asked for
            // before it does anything else — so the first topic is enough to bring it all back.
            let Some(topic) = io.subscribed.get(&device).and_then(|t| t.first()).cloned() else {
                continue;
            };
            if let Ok(spec) = spec
                && let Err(e) = io.mqtt_send(device, spec, &client_id, &topic, None)
            {
                io.mqtt_failed(device);
                tracing::warn!(device, "reopening the MQTT connection: {e}");
            }
        }
    }

    let heard = io.lock().listen_mqtt();
    if heard.is_empty() {
        return;
    }
    let mut rt = rt.lock();
    let at = rt.now();
    for (device, args) in heard {
        // Not `also_behind`: an MQTT message belongs to the connection's owner. A driver that
        // holds one on behalf of things behind it re-aims what it learns with `HostCall::ForNode`,
        // which is a decision only it can make — the topic says nothing core can route on.
        let issued = Issued::new(
            Command::Report {
                device,
                note: "mqtt".into(),
                args,
            },
            Cause::Device,
            at,
        );
        if let Err(e) = issued.apply(&mut rt) {
            tracing::warn!(device, "MQTT message: {e}");
        }
    }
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
        // Not the presented nodes. A child with its own manifest reads the shared stream and
        // keeps what names it — that is the Hue and Caséta arrangement above. A node is the
        // other kind of child: its parent already parsed the frame and re-aimed the result with
        // `HostCall::ForNode`, so handing it the same bytes runs the same module once per zone
        // to reach the same conclusion, and a panel with forty of them does that forty times a
        // line.
        out.extend(
            rt.project
                .children_of(device)
                .filter(|c| !c.properties.contains_key(Runtime::NODE_PROPERTY))
                .map(|c| c.id),
        );
    }
    out
}

/// Every request at once, so the batch costs the slowest device rather than the sum of them.
///
/// This is the difference between one unreachable device delaying its own room and delaying
/// the whole house: with N devices offline the old serial loop spent N × the connect timeout,
/// and did it holding the runtime.
///
/// Hue writes are the deliberate exception. A room command can represent thirty bulbs, and
/// launching all thirty CLIP requests together makes the bridge answer 429 to an arbitrary
/// subset. Writes to one Hue bridge are paced in one worker and a throttled request is retried;
/// unrelated devices and separate bridges remain parallel.
const HUE_WRITE_INTERVAL: Duration = Duration::from_millis(110);

/// How much longer one bridge's write budget needs before the next request may start.
///
/// The budget is start-to-start. Sleeping for the full interval *after* a response adds the
/// bridge's response time to every group member even though that time already consumed the rate
/// limit interval — three warm, quick writes still remain paced, while three slow TLS handshakes
/// no longer pay an additional fixed delay between each one.
fn hue_write_wait(last_started: Option<std::time::Instant>, now: std::time::Instant) -> Duration {
    last_started
        .map(|last| HUE_WRITE_INTERVAL.saturating_sub(now.saturating_duration_since(last)))
        .unwrap_or_default()
}

fn fetch_all(
    requests: &[(DeviceId, &crate::driver::host::HttpRequest)],
) -> Vec<(DeviceId, Result<HttpResponse, String>, String, String, bool)> {
    // One request is the common case by far — a keypad turning on one light. Not worth a
    // thread, a spawn and a join.
    if requests.len() == 1 {
        let (device, request) = requests[0];
        return vec![fetch_one(device, request)];
    }

    std::thread::scope(|scope| {
        let mut hue: BTreeMap<String, Vec<(DeviceId, &crate::driver::host::HttpRequest)>> =
            BTreeMap::new();
        let mut ordinary = Vec::new();
        for (device, request) in requests {
            if let Some(bridge) = hue_write_bridge(request) {
                hue.entry(bridge).or_default().push((*device, *request));
            } else {
                ordinary.push((*device, *request));
            }
        }

        let mut running: Vec<_> = ordinary
            .into_iter()
            .map(|(device, request)| scope.spawn(move || vec![fetch_one(device, request)]))
            .collect();
        running.extend(hue.into_values().map(|batch| {
            scope.spawn(move || {
                let mut answers = Vec::with_capacity(batch.len());
                let mut last_started = None;
                for (device, request) in batch {
                    let wait = hue_write_wait(last_started, std::time::Instant::now());
                    if !wait.is_zero() {
                        std::thread::sleep(wait);
                    }
                    last_started = Some(std::time::Instant::now());
                    answers.push(fetch_one(device, request));
                }
                answers
            })
        }));
        running
            .into_iter()
            .filter_map(|handle| handle.join().ok())
            .flatten()
            .collect()
    })
}

/// One physical Hue bridge is one write budget. The application-key header identifies CLIP
/// without teaching the transport any device ids, and the URL prefix separates two bridges.
fn hue_write_bridge(request: &crate::driver::host::HttpRequest) -> Option<String> {
    if !matches!(request.method.as_str(), "PUT" | "POST")
        || !request
            .headers
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case("hue-application-key"))
    {
        return None;
    }
    request
        .url
        .split_once("/clip/v2/")
        .map(|(bridge, _)| bridge.to_string())
}

fn fetch_one(
    device: DeviceId,
    request: &crate::driver::host::HttpRequest,
) -> (DeviceId, Result<HttpResponse, String>, String, String, bool) {
    let hue_write = hue_write_bridge(request).is_some();
    let mut answer = Http::request(request);
    if hue_write {
        // A bridge may already be serving its own app or another controller. Retry only the
        // explicit throttle response; network faults and every other status retain their normal
        // one-attempt semantics. The final answer is what reaches the driver and logs.
        for delay in [120, 250, 500] {
            if !matches!(&answer, Ok(response) if response.status == 429) {
                break;
            }
            std::thread::sleep(Duration::from_millis(delay));
            answer = Http::request(request);
        }
    }
    (
        device,
        answer,
        request.url.clone(),
        request.method.clone(),
        // Whether this request answering says anything about the device — see
        // `HttpRequest::reachability`. Carried out here because only the request knows.
        request.reachability,
    )
}

/// Hear whatever the open connections have pushed, and feed it in.
///
/// Same rule as [`pump`]: the reading happens with the runtime released, because a rack of
/// serial devices at 50 ms each would otherwise hold it for a second at a time, every tick.
pub fn listen(rt: &parking_lot::Mutex<Runtime>, io: &parking_lot::Mutex<Io>) {
    hear_mqtt(rt, io);
    // Anything that should be streaming and is not gets dialled again before we read. The
    // address comes out of the project under the lock; the socket is opened without it, which
    // is the same bargain the rest of this module makes.
    let dropped = io.lock().dropped_streams();
    if !dropped.is_empty() {
        let specs: Vec<(DeviceId, Option<LineSpec>)> = {
            let rt = rt.lock();
            let mut io = io.lock();
            dropped
                .into_iter()
                .map(|d| (d, io.spec_for(&rt, d).ok().flatten()))
                .collect()
        };
        // Which of them will need `on_bind` running again once the socket is back. Collected
        // rather than done here: `bind_device` takes the runtime lock, and holding this one
        // across it is the freeze this whole module exists to avoid.
        let mut rebind = Vec::new();
        {
            let mut io = io.lock();
            for (device, spec) in specs {
                if let Err(e) = io.reopen_stream(device, spec) {
                    tracing::warn!(device, "reopening the event stream: {e}");
                    continue;
                }
                if io.rebind_after_redial(device) {
                    // Everything that speaks over this socket, not only the device that owns
                    // it. A bridge's children put their subscriptions on this connection too,
                    // and a redial that only asked the bridge would leave them deaf.
                    rebind.extend(io.speaking_through(device));
                }
            }
        }
        // "Tell me where you stand" is the question a fresh socket asks, and `on_bind` is
        // already that question — `poll_due` reuses it for the same reason. Until this, it was
        // asked once at startup and never again, so everything a driver set up on a connection
        // was established exactly once and lost with the first drop.
        for device in rebind {
            if let Err(e) = rt.lock().bind_device(device) {
                tracing::warn!(device, "re-binding after a redial: {e}");
            }
        }
    }

    // Anything holding a connection that has gone quiet gets whatever its manifest says to
    // say. A device that hangs up on an idle client is common and is not a fault — a Caséta
    // bridge does it within minutes — and the redial that follows costs every push that
    // happened in between. See `ControlDecl::heartbeat`.
    let quiet = io.lock().quiet_lines(std::time::Instant::now());
    let beats: Vec<(DeviceId, String)> = {
        let rt = rt.lock();
        quiet
            .into_iter()
            .filter_map(|(device, idle)| {
                let control = transport_for(&rt, device)?;
                let payload = control.heartbeat.clone()?;
                let every =
                    Duration::from_secs(u64::from(control.heartbeat_secs.unwrap_or(HEARTBEAT_SECS)));
                (idle >= every).then_some((device, payload))
            })
            .collect()
    };
    if !beats.is_empty() {
        let mut io = io.lock();
        for (device, payload) in beats {
            io.beat(device, &payload);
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
        // Whether anything behind this connection recognized the frame. A bridge fans one frame
        // out to every device behind it and all but one of them say nothing, which is normal —
        // so the interesting case is *none* of them saying anything, and until now that was
        // indistinguishable from the ordinary case because the outcome was dropped on the floor.
        //
        // It is the failure that looks exactly like working. A light nobody adopted, a resource
        // type the driver does not parse, a firmware that renamed a field: in every one of them
        // the stream is connected, frames are arriving, and the house does not move.
        // Hue CLIP v2 wraps the resource records a driver needs in an event envelope:
        // `[ { "creationtime": ..., "data": [ { "type": "light", ... } ] } ]`.
        // Core owns this transport grammar, so its Hue driver always receives the resource list
        // itself — exactly the shape a startup HTTP read has.  Crucially this is not a
        // first-recognized-wins fallback: one SSE event can carry several lights, buttons, and
        // sensors, and all of them must be read. There is no brightness/change threshold here;
        // `Runtime::process` applies every value a device reports and journals each exact state
        // transition.
        let hue_bridge = is_hue_bridge(&rt, device);
        let dispatched = if hue_bridge {
            let Some(text) = args.get("data").and_then(Value::as_str) else {
                rt.record_log(Some(device), "warn", "Hue SSE frame had no text payload");
                continue;
            };
            if let Some(clip) = clip_resources(&args) {
                if clip.partial_tail {
                    // Never carry a truncated packet into the following independent event. A
                    // scene can contain several complete update envelopes before a transport
                    // cut; those are true state reports and are applied immediately, while the
                    // unterminated tail is retained only in the diagnostic log.
                    rt.record_log(
                        Some(device),
                        "warn",
                        format!(
                            "raw Hue SSE packet cut after {} complete update(s); applied them and discarded the incomplete tail ← {text}",
                            clip.events
                        ),
                    );
                }
                trace_hue_sse(&mut rt, device, &args, &clip.resources);
                clip.resources
            } else if serde_json::from_str::<Value>(text).is_ok() {
                // Preserve the established fallback for a valid, future Hue resource shape
                // that is not the CLIP v2 update envelope.
                trace_hue_sse(&mut rt, device, &args, &args);
                args.clone()
            } else {
                // An incomplete payload is not necessarily a continuation. Treating the next
                // valid event as its suffix was the source of the permanently stale lights.
                trace_hue_sse(&mut rt, device, &args, &args);
                rt.record_log(
                    Some(device),
                    "warn",
                    "discarded incomplete Hue SSE payload; the next event will be parsed independently",
                );
                continue;
            }
        } else {
            args.clone()
        };
        let claimed = deliver_stream_frame(&mut rt, device, &dispatched, at);
        // The installed Hue driver owns its vendor vocabulary, but older builds did not emit a
        // notification for every perfectly valid `light` resource (notably a color-temperature
        // only update). Keep a small, exact state reconciliation here as a compatibility net.
        // It never samples, debounces, or applies a percentage threshold: the raw brightness is
        // retained alongside Juno's whole-percent control value, so even a 0.01% SSE change is
        // an observable committed state transition.
        let reconciled = hue_bridge && reconcile_hue_lights(&mut rt, &dispatched);
        // Hue dimmer and smart-button presses are their own `button` resources. The currently
        // installed driver predates that CLIP v2 payload and therefore ignores it completely.
        // Translate the documented button report at the bridge boundary so physical presses use
        // the normal notification, journal, automation, and live-log paths immediately.
        let buttons = hue_bridge && reconcile_hue_buttons(&mut rt, &dispatched);
        if !claimed && !reconciled && !buttons {
            // Through the log rather than out of the process. This was an `eprintln!` while
            // everything else in this function recorded properly, so the one line about a
            // frame nobody wanted arrived on stderr with no timestamp, no level, no device
            // and no way to see it from the Logs page — printed *past* the controller's
            // logging rather than through it, and impossible to filter or turn up.
            //
            // `debug`, not `warn`: unclaimed frames are the ordinary case on a chatty
            // protocol. A Caséta bridge acknowledges every subscription and volunteers a
            // deprecated zone feed, none of which any driver notifies on, so a warning per
            // frame would bury the Logs page in normal traffic. Attached to the device, so
            // turning that one driver up is what shows it — see `log_level` on a manifest.
            rt.record_log(
                Some(device),
                "debug",
                format!("nothing recognized this frame ← {}", summarize(&args)),
            );
        }
    }
}

/// Record each Hue resource at Core ingress, before any driver/parser state comparison sees it.
/// A scene may contain dozens of resources, so logging resource-by-resource keeps every exact
/// update readable and avoids one giant line burying the lights after it. If an envelope cannot
/// be decoded, retain the untouched frame instead — that distinction is how a Logs page exposes
/// protocol drift rather than making it look like the bridge fell silent.
fn trace_hue_sse(rt: &mut Runtime, device: DeviceId, raw: &Args, resources: &Args) {
    if let Some(items) = resources.get("data").and_then(Value::as_array) {
        for item in items {
            rt.record_log(Some(device), "debug", format!("raw Hue SSE ← {item}"));
        }
        return;
    }
    let payload = raw
        .get("data")
        .map(Value::to_string)
        .unwrap_or_else(|| "null".into());
    rt.record_log(
        Some(device),
        "debug",
        format!("raw Hue SSE (unparsed) ← {payload}"),
    );
}

/// The configured device identity is the stable answer to "is this the Hue bridge?" on the
/// live data path. `manifest_of` is useful for driver metadata, but it can be temporarily absent
/// while a package is being refreshed even though the already-configured bridge socket is still
/// correctly delivering SSE frames. Dropping that narrow window made real Hue updates look like
/// unrecognized data.
fn is_hue_bridge(rt: &Runtime, device: DeviceId) -> bool {
    rt.project
        .device(device)
        .is_some_and(|configured| configured.driver_id == "signify.hue.bridge")
}

/// Reconcile standard Hue CLIP v2 button reports that an older installed Hue driver does not
/// claim. Each imported Hue remote stores `Button N id`; that is the stable link from the
/// bridge resource to its keypad binding.
fn reconcile_hue_buttons(rt: &mut Runtime, args: &Args) -> bool {
    let Some(resources) = args.get("data").and_then(Value::as_array) else {
        return false;
    };
    let mut handled = false;
    let mut events = Vec::new();

    for resource in resources {
        if resource.get("type").and_then(Value::as_str) != Some("button") {
            continue;
        }
        let Some(resource_id) = resource.get("id").and_then(Value::as_str) else {
            continue;
        };
        let Some(event) = resource
            .pointer("/button/button_report/event")
            .and_then(Value::as_str)
        else {
            continue;
        };
        let Some(notification) = hue_button_notification(event) else {
            continue;
        };
        let Some((device, binding, key)) = hue_button_binding(rt, resource_id) else {
            continue;
        };
        let updated = resource
            .pointer("/button/button_report/updated")
            .and_then(Value::as_str)
            .unwrap_or(event);
        if let Some(age) = hue_button_age_seconds(updated, rt.now())
            && age > MAX_HUE_BUTTON_REPORT_AGE_SECONDS
        {
            // Hue's initial stream snapshot contains the most recent button edge. It is useful
            // provenance, but it did not happen now, so never let it toggle a light or look
            // like a fresh press in the live activity log.
            rt.record_log(
                Some(device),
                "debug",
                format!("ignored stale Hue button `{event}` ({age}s old at stream receipt)"),
            );
            handled = true;
            continue;
        }
        // The resource ID plus Hue's report timestamp is an event identity, not a debounce.
        // A held button's repeated reports carry different timestamps and all pass through.
        if !rt.accept_hue_button_report(format!("{resource_id}:{updated}")) {
            handled = true;
            continue;
        }
        let report = Args::from([("key".into(), Value::from(key))]);
        match rt.report_from_device(binding, notification, &report) {
            Ok(mut emitted) => {
                handled = true;
                events.append(&mut emitted);
            }
            Err(error) => {
                rt.record_log(
                    Some(device),
                    "warn",
                    format!("Hue button report `{event}` could not be applied: {error}"),
                );
                handled = true;
            }
        }
    }
    if !events.is_empty() {
        rt.fire(&events);
    }
    handled
}

/// `None` means the driver did not include a RFC 3339 timestamp. In that case the report still
/// goes through — silently inventing a clock would be less correct than accepting the bridge's
/// live stream. Positive values mean the Hue report preceded Core's receipt by that many whole
/// seconds; a future-dated bridge clock is treated as fresh.
fn hue_button_age_seconds(updated: &str, now: i64) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(updated)
        .ok()
        .map(|stamp| (now - stamp.timestamp()).max(0))
}

/// Hue's press phases have a direct keypad meaning. A release is deliberately not another
/// click: the click already happened on `initial_press`, and emitting both would run a rule
/// twice. `repeat` remains an observable repeated event, with its own Hue `updated` identity.
fn hue_button_notification(event: &str) -> Option<&'static str> {
    match event {
        "initial_press" => Some("clicked"),
        "repeat" => Some("repeating"),
        "long_press" => Some("held"),
        _ => None,
    }
}

/// Locate the device and keypad binding that owns a Hue CLIP button resource.
fn hue_button_binding(rt: &Runtime, resource_id: &str) -> Option<(DeviceId, u32, u64)> {
    for device in &rt.project.devices {
        for (property, value) in &device.properties {
            let Some(key_text) = property
                .strip_prefix("Button ")
                .and_then(|text| text.strip_suffix(" id"))
            else {
                continue;
            };
            let Ok(key) = key_text.parse::<u64>() else {
                continue;
            };
            if value.as_str() != Some(resource_id) {
                continue;
            }
            if let Some(binding) = rt
                .project
                .bindings_of(device.id)
                .find(|binding| binding.proxy_type == "keypad")
            {
                return Some((device.id, binding.id, key));
            }
        }
    }
    None
}

/// Reconcile Hue's standard light resource fields when an installed driver does not surface
/// them itself. This is intentionally narrow: it keys strictly on the paired `Light id`, only
/// writes the state fields shared by the `light` contract, and hands generated state events to
/// the normal automation engine.
fn reconcile_hue_lights(rt: &mut Runtime, args: &Args) -> bool {
    let Some(resources) = args.get("data").and_then(Value::as_array) else {
        return false;
    };
    let mut handled = false;
    let mut events = Vec::new();
    for resource in resources {
        if resource.get("type").and_then(Value::as_str) != Some("light") {
            continue;
        }
        let Some(id) = resource.get("id").and_then(Value::as_str) else {
            continue;
        };
        let updates = hue_light_updates(resource);
        if updates.is_empty() {
            continue;
        }
        let bindings: Vec<_> = rt
            .project
            .devices
            .iter()
            .filter(|candidate| {
                candidate.properties.get("Light id").and_then(Value::as_str) == Some(id)
            })
            .flat_map(|candidate| rt.project.bindings_of(candidate.id))
            .filter(|binding| binding.proxy_type == "light")
            .map(|binding| binding.id)
            .collect();
        for binding in bindings {
            handled = true;
            for (key, value) in &updates {
                events.extend(rt.force_state(binding, key, value.clone()));
            }
        }
    }
    if !events.is_empty() {
        // These are not a cache repair: they are exactly the updates the device pushed. Let the
        // same rules, timers, journal, and revision stream see them as a driver notification.
        rt.fire(&events);
    }
    handled
}

/// Hue brightness is a fraction-free percentage with two decimals. Juno's control contract
/// remains integral, while `brightness` preserves Hue's exact reported value for live status.
fn hue_light_updates(resource: &Value) -> Vec<(String, Value)> {
    let mut out = Vec::new();
    if let Some(on) = resource.pointer("/on/on").and_then(Value::as_bool) {
        out.push(("on".into(), Value::Bool(on)));
        if !on {
            // Hue remembers the last brightness while off. The canonical Juno `level` must be
            // zero so an off light cannot render as on merely because it has a remembered level.
            out.push(("level".into(), Value::from(0_u64)));
        }
    }
    if let Some(brightness) = resource
        .pointer("/dimming/brightness")
        .and_then(Value::as_f64)
    {
        out.push(("brightness".into(), json!(brightness)));
        out.push((
            "level".into(),
            Value::from(brightness.round().clamp(0.0, 100.0) as u64),
        ));
    }
    if let Some(mirek) = resource
        .pointer("/color_temperature/mirek")
        .and_then(Value::as_f64)
        && mirek > 0.0
    {
        out.push(("mirek".into(), json!(mirek)));
        out.push((
            "kelvin".into(),
            Value::from((1_000_000.0 / mirek).round() as u64),
        ));
    }
    if let Some(status) = resource.get("status").and_then(Value::as_str) {
        out.push(("online".into(), Value::Bool(status == "connected")));
    }
    out
}

/// Deliver one stream frame to the connection owner and every device behind its bridge.
///
/// The return value is deliberately about a driver producing an observable result, rather than
/// merely accepting its input: the caller uses it to decide whether a compatibility fallback is
/// needed for an older Hue driver.
fn deliver_stream_frame(rt: &mut Runtime, device: DeviceId, args: &Args, at: i64) -> bool {
    let mut claimed = false;
    for target in also_behind(rt, device, "rx") {
        let issued = Issued::new(
            Command::Report {
                device: target,
                note: "rx".into(),
                args: args.clone(),
            },
            Cause::Device,
            at,
        );
        match issued.apply(rt) {
            Ok(outcome) => claimed |= !outcome.events.is_empty(),
            // `pump` already reports these; there was no reason for the streaming path to be
            // quieter about the same failure.
            Err(e) => tracing::warn!(device = target, "event stream frame: {e}"),
        }
    }
    claimed
}

/// Pull the resources out of a Hue CLIP v2 SSE envelope.
///
/// `None` means the payload is not the wrapper at all; an empty resource list is still a real
/// envelope and lets the caller keep its useful "nothing recognized" diagnostic.
struct HueResources {
    resources: Args,
    /// Number of complete Hue update envelopes consumed from the wire packet.
    events: usize,
    /// The wire packet ended inside a later envelope. Earlier complete envelopes are safe to
    /// apply; the remainder must not leak into the next independently framed SSE event.
    partial_tail: bool,
}

fn clip_resources(args: &Args) -> Option<HueResources> {
    let text = args.get("data")?.as_str()?;
    let (events, partial_tail) = match serde_json::from_str::<Value>(text) {
        Ok(Value::Array(events)) => (events, false),
        Ok(_) => return None,
        Err(_) => {
            let events = complete_hue_event_objects(text);
            if events.is_empty() {
                return None;
            }
            (events, true)
        }
    };
    let mut resources = Vec::new();
    let mut envelope = false;
    for event in &events {
        let Some(data) = event.get("data").and_then(Value::as_array) else {
            continue;
        };
        envelope = true;
        resources.extend(data.iter().cloned());
    }
    envelope.then(|| HueResources {
        resources: Args::from([("data".into(), Value::Array(resources))]),
        events: events.len(),
        partial_tail,
    })
}

/// Recover complete outer event objects from an otherwise incomplete Hue array. This is a
/// deliberately narrow JSON scanner: it only starts at the outer `[` and accepts a complete
/// `{...}` item, respecting nested arrays/objects and quoted strings. It is a safety net for a
/// bad/truncated wire packet, not a replacement for the SSE/HTTP framing layer.
fn complete_hue_event_objects(text: &str) -> Vec<Value> {
    let trimmed = text.trim_start();
    let mut cursor = text.len() - trimmed.len();
    if !trimmed.starts_with('[') {
        return Vec::new();
    }
    cursor += 1;
    let mut events = Vec::new();

    loop {
        while let Some(ch) = text.get(cursor..).and_then(|tail| tail.chars().next()) {
            if ch.is_whitespace() || ch == ',' {
                cursor += ch.len_utf8();
            } else {
                break;
            }
        }
        if text.get(cursor..).is_none() || text[cursor..].starts_with(']') {
            break;
        }
        if !text[cursor..].starts_with('{') {
            break;
        }

        let start = cursor;
        let mut depth = 0_u32;
        let mut in_string = false;
        let mut escaped = false;
        let mut end = None;
        for (offset, ch) in text[cursor..].char_indices() {
            if in_string {
                if escaped {
                    escaped = false;
                } else if ch == '\\' {
                    escaped = true;
                } else if ch == '"' {
                    in_string = false;
                }
                continue;
            }
            match ch {
                '"' => in_string = true,
                '{' | '[' => depth += 1,
                '}' | ']' if depth > 0 => {
                    depth -= 1;
                    if depth == 0 {
                        end = Some(cursor + offset + ch.len_utf8());
                        break;
                    }
                }
                _ => {}
            }
        }
        let Some(end) = end else {
            break;
        };
        let Ok(event) = serde_json::from_str::<Value>(&text[start..end]) else {
            break;
        };
        events.push(event);
        cursor = end;
    }
    events
}

/// A frame, short enough to put on one line of a log.
///
/// Truncated because a Hue scene recall names every light in the house in one push, and a log
/// line long enough to hold that is a log nobody reads.
fn summarize(args: &crate::driver::Args) -> String {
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

#[cfg(test)]
mod stream_tests {
    use super::*;
    use crate::driver::host::HttpRequest;
    use crate::house::project::{Binding, Device, ItemContext};
    use driver_sdk::proxy::ProxyRegistry;
    use std::collections::BTreeMap;

    #[test]
    fn hue_writes_share_one_bridge_budget_but_reads_and_other_devices_do_not() {
        let write = HttpRequest::new("PUT", "https://192.168.1.20/clip/v2/resource/light/one")
            .header("hue-application-key", "secret");
        assert_eq!(
            hue_write_bridge(&write).as_deref(),
            Some("https://192.168.1.20")
        );

        let read = HttpRequest::new("GET", "https://192.168.1.20/clip/v2/resource/light")
            .header("hue-application-key", "secret");
        assert_eq!(hue_write_bridge(&read), None);

        let ordinary = HttpRequest::new("PUT", "https://192.168.1.30/api/light/one");
        assert_eq!(hue_write_bridge(&ordinary), None);
    }

    #[test]
    fn hue_clip_event_envelope_falls_back_to_its_resources() {
        let args = Args::from([(
            "data".into(),
            json!(
                r#"[{"creationtime":"2026-08-10T08:31:21Z","data":[
                {"id":"first","type":"light","on":{"on":true}},
                {"id":"second","type":"button","button":{"last_event":"initial_press"}}
            ]}]"#
            ),
        )]);

        let unpacked = clip_resources(&args).expect("the outer Hue event is recognized");
        assert_eq!(
            unpacked.resources.get("data"),
            Some(&json!([
                {"id":"first","type":"light","on":{"on":true}},
                {"id":"second","type":"button","button":{"last_event":"initial_press"}}
            ])),
            "drivers receive the same resource list as the startup HTTP read"
        );
    }

    /// A relative URL is the driver saying "my own hardware", and core is the only thing that
    /// knows where that is. Every HTTP driver used to rebuild this prefix itself and write the
    /// port down a second time to do it.
    #[test]
    fn a_device_relative_url_is_resolved_against_the_project() {
        let mut rt = Runtime::new(ProxyRegistry::bundled().expect("the standard contracts load"));
        let manifest = |id: &str, extra: &str| {
            crate::driver::manifest::Manifest::parse(&format!(
                "[driver]\nid = \"{id}\"\nname = \"T\"\nversion = \"1.0.0\"\nruntime = \"wasm\"\n\n\
                 [[proxy]]\nid = 1\ntype = \"tv\"\nprimary = true\n{extra}"
            ))
            .expect("the fixture manifest parses")
        };
        let tv = rt
            .proxies
            .get("tv")
            .expect("the tv contract is bundled")
            .clone();
        let spy = std::sync::Arc::new(crate::driver::dummy::Dummy::new("T".into(), tv, 1));
        for (id, extra) in [
            (
                "t.plain",
                "\n[[control]]\nid = 1\nname = \"Network\"\nkind = \"network\"\nport = 8060\n",
            ),
            (
                "t.tls",
                "\n[[control]]\nid = 1\nname = \"Network\"\nkind = \"network\"\nport = 7345\ntls = true\n",
            ),
            (
                "t.hap",
                "\n[[control]]\nid = 1\nname = \"HAP\"\nkind = \"hap\"\n",
            ),
            (
                "t.bare",
                "\n[[control]]\nid = 1\nname = \"Network\"\nkind = \"network\"\ntls = true\n",
            ),
        ] {
            rt.load_driver(manifest(id, extra), spy.clone())
                .expect("loads");
        }

        let device = |rt: &mut Runtime, driver: &str, props: &[(&str, Value)]| {
            let d = rt.add_device(driver, "T").expect("installs");
            for (k, v) in props {
                rt.set_property(d, k, v.clone());
            }
            d
        };
        let url = |rt: &Runtime, d, path: &str| {
            base_for(rt, d, &HttpRequest::new("GET", path))
                .ok()
                .flatten()
                .map(|r| r.url)
        };

        let plain = device(&mut rt, "t.plain", &[("Address", json!("10.0.0.4"))]);
        assert_eq!(
            url(&rt, plain, "/query/apps").as_deref(),
            Some("http://10.0.0.4:8060/query/apps")
        );

        // `tls` is what picks the scheme, so a driver stops spelling `https` in every format!.
        let tls = device(&mut rt, "t.tls", &[("Address", json!("10.0.0.5"))]);
        assert_eq!(
            url(&rt, tls, "/state/device").as_deref(),
            Some("https://10.0.0.5:7345/state/device")
        );

        // The device's own `Port` beats the manifest's — a HAP accessory announces one at boot.
        let hap = device(
            &mut rt,
            "t.hap",
            &[("Address", json!("10.0.0.6")), ("Port", json!(51826))],
        );
        assert_eq!(
            url(&rt, hap, "/accessories").as_deref(),
            Some("hap://10.0.0.6:51826/accessories")
        );

        // Nothing said a port, so the scheme's own default stands in rather than telnet's 23.
        let bare = device(&mut rt, "t.bare", &[("Address", json!("10.0.0.7"))]);
        // 443 is https's own default, so it is left off — the string a driver would have
        // written, and the one Hue's per-bridge write pacing already buckets on.
        assert_eq!(
            url(&rt, bare, "/clip/v2").as_deref(),
            Some("https://10.0.0.7/clip/v2")
        );

        // A child with no transport of its own is reached over its bridge's — the same
        // inheritance `Bridge address` already has. Without it a Hue bulb, whose own manifest
        // declares no transport at all, resolved to `http://<bridge>:80`.
        rt.load_driver(manifest("t.child", ""), spy.clone())
            .expect("loads");
        let child = rt.add_device("t.child", "Bulb").expect("installs");
        rt.project
            .device_mut(child)
            .expect("the child exists")
            .parent = Some(tls);
        rt.set_property(child, "Bridge address", json!("10.0.0.5"));
        assert_eq!(
            url(&rt, child, "/clip/v2/resource/light").as_deref(),
            Some("https://10.0.0.5:7345/clip/v2/resource/light"),
        );

        // Absolute stays absolute: a setup flow runs before any of this exists, and an artwork
        // URL is dereferenced by a browser rather than by us.
        assert!(
            base_for(&rt, plain, &HttpRequest::new("GET", "https://elsewhere/x"))
                .unwrap()
                .is_none()
        );
        // And a device with no address yet cannot be resolved against, rather than producing
        // `http://:8060/…` and a connection refused nobody can explain.
        let homeless = rt.add_device("t.plain", "T").expect("installs");
        assert!(base_for(&rt, homeless, &HttpRequest::new("GET", "/x")).is_err());
    }

    #[test]
    fn ordinary_stream_payloads_are_not_rewritten() {
        let args = Args::from([("data".into(), json!(r#"[{"id":"light"}]"#))]);
        assert!(clip_resources(&args).is_none());
    }

    #[test]
    fn hue_reconciliation_retains_sub_percentage_brightness() {
        let updates = hue_light_updates(&json!({
            "type": "light", "id": "light-1", "on": { "on": true },
            "dimming": { "brightness": 56.49 }
        }));
        assert!(
            updates.contains(&("brightness".into(), json!(56.49))),
            "no rounding or threshold may discard Hue's reported brightness"
        );
        assert!(
            updates.contains(&("level".into(), json!(56))),
            "the ordinary whole-percent control state remains usable"
        );
    }

    #[test]
    fn every_hue_sse_brightness_change_reaches_its_configured_light() {
        let mut rt = Runtime::new(ProxyRegistry::bundled().expect("the standard contracts load"));
        rt.project.devices.push(Device {
            id: 1,
            driver_id: "signify.hue.bridge".into(),
            name: "Hue Bridge".into(),
            simulation: None,
            dynamic_contracts: BTreeMap::new(),
            dynamic_connections: None,
            found_as: None,
            properties: BTreeMap::new(),
            connection: None,
            parent: None,
            group: None,
            context: ItemContext::default(),
        });
        rt.project.devices.push(Device {
            id: 2,
            driver_id: "signify.hue.bulb".into(),
            name: "Kitchen lamp".into(),
            simulation: None,
            dynamic_contracts: BTreeMap::new(),
            dynamic_connections: None,
            found_as: None,
            properties: BTreeMap::from([("Light id".into(), json!("light-1"))]),
            connection: None,
            parent: Some(1),
            group: None,
            context: ItemContext::default(),
        });
        rt.project.bindings.push(Binding {
            id: 3,
            device: 2,
            local: 1,
            proxy_type: "light".into(),
            name: "Kitchen lamp".into(),
            voice_out: None,
        });
        assert!(is_hue_bridge(&rt, 1));

        for brightness in [59.68, 79.84, 100.0] {
            assert!(reconcile_hue_lights(
                &mut rt,
                &Args::from([(
                    "data".into(),
                    json!([
                        { "type": "light", "id": "light-1", "dimming": { "brightness": brightness } }
                    ])
                )])
            ));
            assert_eq!(
                rt.state_of(3).and_then(|state| state.get("brightness")),
                Some(&json!(brightness)),
            );
        }
    }

    #[test]
    fn truncated_hue_packet_recovers_complete_events_without_poisoning_the_next_one() {
        let truncated = Args::from([(
            "data".into(),
            json!(
                r#"[{"creationtime":"now","data":[{"type":"light","id":"one"}]},{"creationtime":"later","data":[{"type":"light","id":"two""#
            ),
        )]);
        let recovered = clip_resources(&truncated).expect("the first complete update is safe");
        assert!(recovered.partial_tail);
        assert_eq!(recovered.events, 1);
        assert_eq!(
            recovered.resources.get("data"),
            Some(&json!([
                {"type":"light", "id":"one"}
            ]))
        );

        let next = Args::from([(
            "data".into(),
            json!(r#"[{"creationtime":"next","data":[{"type":"light","id":"three"}]}]"#),
        )]);
        let independently_parsed = clip_resources(&next).expect("a later event starts fresh");
        assert!(!independently_parsed.partial_tail);
        assert_eq!(
            independently_parsed.resources.get("data"),
            Some(&json!([
                {"type":"light", "id":"three"}
            ]))
        );
    }

    #[test]
    fn hue_button_phases_preserve_single_click_semantics() {
        assert_eq!(hue_button_notification("initial_press"), Some("clicked"));
        assert_eq!(hue_button_notification("repeat"), Some("repeating"));
        assert_eq!(hue_button_notification("long_press"), Some("held"));
        assert_eq!(hue_button_notification("short_release"), None);
        assert_eq!(hue_button_notification("long_release"), None);
    }

    #[test]
    fn a_slow_hue_response_consumes_the_write_interval() {
        let started = std::time::Instant::now();
        assert_eq!(hue_write_wait(Some(started), started), HUE_WRITE_INTERVAL);
        assert_eq!(
            hue_write_wait(Some(started), started + Duration::from_millis(45)),
            Duration::from_millis(65)
        );
        assert_eq!(
            hue_write_wait(Some(started), started + Duration::from_millis(150)),
            Duration::ZERO,
            "response time beyond the bridge interval must not earn another fixed sleep"
        );
    }

    #[test]
    fn hue_button_age_comes_from_the_bridge_timestamp() {
        assert_eq!(
            hue_button_age_seconds("2026-08-10T09:00:00Z", 1_786_352_405),
            Some(5),
        );
        assert_eq!(
            hue_button_age_seconds("2026-08-10T09:00:00Z", 1_786_352_399),
            Some(0),
            "a bridge clock slightly ahead remains fresh"
        );
        assert_eq!(hue_button_age_seconds("not-a-time", 0), None);
    }
}

/// Fetch, decode, scale and repack the pictures a driver asked for.
///
/// The host half of [`HostCall::Image`]. A driver says what its device draws — a 48-pixel square
/// in RGB565, say — and gets back exactly that, with none of the image library anywhere near the
/// sandbox. Sequential rather than parallel: this runs a handful of icons when a room's apps
/// change, not continuously, and a thread pool for that would be machinery for nothing.
fn convert_all(
    wanted: &[(DeviceId, &str, &str, u32, u32, &str)],
) -> Vec<(DeviceId, String, Result<(Vec<u8>, u32, u32), String>)> {
    wanted
        .iter()
        .map(|(device, url, tag, w, h, format)| {
            (
                *device,
                (*tag).to_string(),
                convert_one(url, *w, *h, format),
            )
        })
        .collect()
}

fn convert_one(url: &str, w: u32, h: u32, format: &str) -> Result<(Vec<u8>, u32, u32), String> {
    if w == 0 || h == 0 || w > 512 || h > 512 {
        return Err(format!("{w}x{h} is not a sensible icon size"));
    }
    let body = Http::fetch_url(url)?;
    convert_bytes(&body, w, h, format).map_err(|e| format!("{url}: {e}"))
}

/// The half that is only pixels, so it can be tested without a network.
pub(crate) fn convert_bytes(
    body: &[u8],
    w: u32,
    h: u32,
    format: &str,
) -> Result<(Vec<u8>, u32, u32), String> {
    let img = image::load_from_memory(body).map_err(|e| e.to_string())?;
    // Exact, not fitted. An icon grid is a grid, and a driver that asked for a square and got a
    // letterboxed one would have to pad it itself — with the image library it does not have.
    let img = img.resize_exact(w, h, image::imageops::FilterType::Lanczos3);

    match format {
        "rgba" => Ok((img.to_rgba8().into_raw(), w, h)),
        // Little-endian RGB565, which is what every small display in this house wants and what
        // LVGL calls its native order. Flattened onto black rather than carrying alpha: these are
        // drawn on dark chrome, and the channel would double the bytes over the wire for an edge
        // nobody can see against it.
        "rgb565" => {
            let rgba = img.to_rgba8();
            let mut out = Vec::with_capacity((w * h * 2) as usize);
            for p in rgba.pixels() {
                let a = u32::from(p[3]);
                let mix = |c: u8| ((u32::from(c) * a) / 255) as u8;
                let (r, g, b) = (mix(p[0]), mix(p[1]), mix(p[2]));
                let v = (u16::from(r & 0xF8) << 8) | (u16::from(g & 0xFC) << 3) | u16::from(b >> 3);
                out.extend_from_slice(&v.to_le_bytes());
            }
            Ok((out, w, h))
        }
        other => Err(format!(
            "`{other}` is not a picture format core can produce"
        )),
    }
}

#[cfg(test)]
mod image_tests {
    /// Real artwork, at the size a T2i draws. The check that matters is the byte count: RGB565 is
    /// exactly two per pixel, and a conversion that quietly kept an alpha channel or fitted rather
    /// than filled would come back the wrong length — which the device would render as a smear.
    #[test]
    fn artwork_comes_back_as_the_square_a_screen_asked_for() {
        let png = include_bytes!("../../tests/fixtures/netflix.png");
        let (bytes, w, h) = super::convert_bytes(png, 48, 48, "rgb565").expect("converts");
        assert_eq!((w, h), (48, 48));
        assert_eq!(
            bytes.len(),
            48 * 48 * 2,
            "two bytes a pixel, no alpha, no padding"
        );

        let (rgba, _, _) = super::convert_bytes(png, 32, 32, "rgba").expect("converts");
        assert_eq!(rgba.len(), 32 * 32 * 4);

        assert!(
            super::convert_bytes(png, 48, 48, "tiff").is_err(),
            "and says so when it cannot"
        );
        assert!(super::convert_bytes(b"not a picture", 48, 48, "rgb565").is_err());
    }
}
