//! The way in from outside the house.
//!
//! `junod` dials the cloud and holds one websocket open. Everything remote rides it: the app
//! when it is not on the LAN, a dealer's browser reaching a device's own web UI, a terminal
//! session to a switch. Requests come **down** the link; nothing dials **in**.
//!
//! ```text
//!   phone / dealer browser ──▶ cloud ──▶ (this link) ──▶ junod ──▶ device on the LAN
//! ```
//!
//! # Why one outbound connection rather than a mesh VPN
//!
//! A house has a NAT and a firewall and no static address, and the customer will not open a
//! port. Any answer to that is a connection the house makes outward and keeps. Given that, a
//! websocket over TLS to a host we already trust is the whole mechanism — no control plane to
//! self-host, no client to install anywhere, no second identity system, and it works from
//! behind carrier-grade NAT and hotel wifi because it is an ordinary HTTPS connection.
//!
//! ponytail: this replaces the NetBird mesh the build plan named. NetBird buys arbitrary IP
//! between VPS and controller; everything here is request/response or a TCP stream, and both
//! fit down a websocket in a few hundred lines. Reach for the mesh when something needs
//! multicast, UDP, or a protocol this cannot frame — and note that it is additive, not a
//! rewrite: the cloud would still address a site by its id.
//!
//! # The cloud says who you are. The controller says whether you may come in.
//!
//! That split is the point, and it is why every request that arrives here is authorised
//! **locally** before anything happens:
//!
//! - A household member arrives as an email address the cloud authenticated. This controller
//!   checks its own `people` table — an account that exists up there and is revoked down here
//!   is refused, with the uplink perfectly healthy and the cloud perfectly convinced.
//! - A dealer arrives as a cloud-signed capability. It is verified against the pinned key and
//!   then against this household's consent, neither of which the cloud can grant to itself.
//!
//! So a compromised cloud can lie about *who* is knocking. It cannot let them in.
//!
//! # And the address is never taken from the request
//!
//! A proxied request names a target. It is checked against [`crate::site::network`]'s
//! inventory, which contains only addresses that answered a scan on this LAN. Skip that check
//! and the link is a hole straight through the firewall to every address in the house — a
//! stolen dealer session would reach the customer's NAS, their cameras and their router's
//! admin page, none of which were ever meant to be on the far side of it.

use super::{Identity, capability, people, ticket};
use crate::house::store::Store;
use crate::transport::{Http, Line};
use anyhow::{Result, anyhow, bail};
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// How long the reader waits on the socket before letting a writer have it. See the note on
/// [`Socket`].
const TURN: Duration = Duration::from_millis(100);

/// The largest body carried in one frame, in or out.
///
/// A device's web UI is a page and some assets. Anything larger is a firmware image, which is
/// not a thing to push through a house's uplink in one buffer.
const MAX_BODY: usize = 16 * 1024 * 1024;

/// How long to wait before dialling again, and the ceiling it backs off to.
const RETRY_MIN: Duration = Duration::from_secs(2);
const RETRY_MAX: Duration = Duration::from_secs(60);

/// The websocket, shared.
///
/// ponytail: one lock over the whole socket, with the reader taking a 100ms turn and giving it
/// back. It is not elegant and it is entirely adequate — the traffic is a handful of concurrent
/// sessions on a house's uplink, and the alternative is splitting the stream and running a
/// writer thread with a channel. Do that if the sessions ever become many, or if a large upload
/// is seen to stall an unrelated request.
type Socket = Arc<Mutex<tungstenite::WebSocket<Line>>>;

/// Dial, serve, and dial again when the line drops. Never returns.
///
/// `api` is where this controller's own HTTP API is listening; requests that are not aimed at a
/// device are forwarded there rather than reaching into the runtime, so remote and local
/// clients go through exactly the same routes and the same code decides what an answer is.
pub fn run(url: &str, store: Arc<Mutex<Store>>, api: String) {
    let mut backoff = RETRY_MIN;
    loop {
        match serve(url, &store, &api) {
            // A clean close is the cloud restarting. Reconnect promptly rather than backing
            // off, or every deploy up there costs every house a minute of being unreachable.
            Ok(()) => backoff = RETRY_MIN,
            Err(e) => {
                eprintln!("link: {e:#}");
                backoff = (backoff * 2).min(RETRY_MAX);
            }
        }
        std::thread::sleep(backoff);
    }
}

/// One connection, from handshake to hang-up.
fn serve(url: &str, store: &Arc<Mutex<Store>>, api: &str) -> Result<()> {
    let (host, port, path, secure) = split_url(url)?;
    let identity = Identity::load_or_create(&store.lock())?;

    let line = if secure {
        Line::connect_secure(&host, port).map_err(|e| anyhow!("{e}"))?
    } else {
        Line::connect(&host, port).map_err(|e| anyhow!("{e}"))?
    };

    // Proof of identity in the upgrade itself, so there is no extra round trip and no state
    // held between two halves of a handshake. The signature covers the minute it was made in,
    // which the far side checks against its own clock — a replay is confined to that window, on
    // a connection that is already TLS to a host we chose. A nonce challenge would close the
    // window entirely; it is not worth a round trip on every reconnect until something shows it
    // matters.
    let minute = super::now() / 60;
    let proof = format!("juno-link.{}.{minute}", identity.site_id);
    let signature = hex::encode(identity.sign(proof.as_bytes()));

    let mut line = line;
    line.set_read_timeout(Duration::from_secs(15));
    let request = tungstenite::http::Request::builder()
        .method("GET")
        .uri(format!("ws://{host}{path}"))
        .header("Host", &host)
        .header("Connection", "Upgrade")
        .header("Upgrade", "websocket")
        .header("Sec-WebSocket-Version", "13")
        .header(
            "Sec-WebSocket-Key",
            tungstenite::handshake::client::generate_key(),
        )
        .header("X-Juno-Site", &identity.site_id)
        .header("X-Juno-Proof", format!("{minute}.{signature}"))
        .header("X-Juno-Pubkey", identity.public_hex())
        .body(())
        .map_err(|e| anyhow!("building the link handshake: {e}"))?;

    let (socket, _) = tungstenite::client::client_with_config(request, line, None)
        .map_err(|e| anyhow!("link handshake: {e}"))?;
    println!("link: connected to {host} as site {}", identity.site_id);

    let socket: Socket = Arc::new(Mutex::new(socket));
    let streams: Arc<Mutex<HashMap<u64, Stream>>> = Arc::new(Mutex::new(HashMap::new()));
    let live = Arc::new(AtomicBool::new(true));

    let result = pump(&socket, store, api, &streams, &live);

    // Every terminal session belongs to this connection. Leaving them open across a reconnect
    // would leave the far end holding session ids that now mean nothing, and a device holding
    // a login somebody walked away from.
    live.store(false, Ordering::Relaxed);
    for (_, stream) in streams.lock().drain() {
        let _ = stream.agent.lock().close(None);
    }
    result
}

/// One terminal session, held open against `netmon`.
struct Stream {
    agent: Arc<Mutex<tungstenite::WebSocket<Line>>>,
}

fn pump(
    socket: &Socket,
    store: &Arc<Mutex<Store>>,
    api: &str,
    streams: &Arc<Mutex<HashMap<u64, Stream>>>,
    live: &Arc<AtomicBool>,
) -> Result<()> {
    loop {
        let message = {
            let mut guard = socket.lock();
            guard.get_mut().set_read_timeout(TURN);
            match guard.read() {
                Ok(m) => m,
                Err(tungstenite::Error::Io(e))
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    // Nobody said anything this turn. Drop the lock so a worker with a reply
                    // can have it.
                    continue;
                }
                Err(tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed) => {
                    return Ok(());
                }
                Err(e) => bail!("reading the link: {e}"),
            }
        };

        let bytes = match message {
            tungstenite::Message::Binary(b) => b.to_vec(),
            // Text is accepted for a header-only frame, which is what a hand-typed test sends.
            tungstenite::Message::Text(t) => t.as_bytes().to_vec(),
            tungstenite::Message::Close(_) => return Ok(()),
            _ => continue,
        };

        let Some((header, body)) = decode(&bytes) else {
            eprintln!("link: a frame arrived that is not a Juno frame; ignoring it");
            continue;
        };

        let kind = header.get("t").and_then(Value::as_str).unwrap_or_default();
        let id = header.get("id").and_then(Value::as_u64).unwrap_or(0);

        match kind {
            // Every request is its own thread. A device that takes twenty seconds to render its
            // login page must not stop the link answering anything else — and the work is
            // blocking I/O, which is what threads are for.
            "req" => {
                let socket = Arc::clone(socket);
                let store = Arc::clone(store);
                let api = api.to_string();
                std::thread::spawn(move || {
                    let reply = match request(&store, &api, &header, &body) {
                        Ok(reply) => reply,
                        Err(e) => refusal(id, &e.to_string()),
                    };
                    let _ = write(&socket, &reply.0, &reply.1);
                });
            }
            "open" => {
                let socket = Arc::clone(socket);
                let store = Arc::clone(store);
                let streams = Arc::clone(streams);
                let live = Arc::clone(live);
                std::thread::spawn(move || {
                    if let Err(e) = open(&socket, &store, &streams, &live, id, &header) {
                        let _ = write(
                            &socket,
                            &json!({ "t": "close", "id": id, "error": e.to_string() }),
                            &[],
                        );
                    }
                });
            }
            "data" => {
                // The handle is cloned out of the map rather than the map held across the write:
                // a slow device must not stop the reader answering anything else.
                let handle = streams.lock().get(&id).map(|s| Arc::clone(&s.agent));
                if let Some(handle) = handle {
                    let _ = handle
                        .lock()
                        .send(tungstenite::Message::Binary(body.clone().into()));
                } else {
                    let _ = write(
                        &socket,
                        &json!({ "t": "close", "id": id, "error": "no such session" }),
                        &[],
                    );
                }
            }
            "close" => {
                if let Some(stream) = streams.lock().remove(&id) {
                    let _ = stream.agent.lock().close(None);
                }
            }
            "ping" => {
                let _ = write(socket, &json!({ "t": "pong", "id": id }), &[]);
            }
            other => eprintln!("link: ignoring a `{other}` frame"),
        }
    }
}

// -- authorisation ------------------------------------------------------------------------

/// What the caller may do here, decided by this controller and nobody else.
fn authorise(store: &Store, header: &Value) -> Result<ticket::Claims> {
    let identity = Identity::load_or_create(store)?;

    // A dealer. Two signatures deep: the cloud's, over the capability, and this controller's,
    // over the ticket it turns into.
    if let Some(token) = header.get("capability").and_then(Value::as_str) {
        let (issued, _) = capability::admit(store, &identity, token)?;
        return ticket::check(identity.public_key(), &identity.site_id, &issued);
    }

    // A household member. The cloud vouched for the address; this controller decides whether
    // that address may come in, which is the check that keeps working when the cloud is wrong
    // or compromised.
    let Some(email) = header.get("person").and_then(Value::as_str) else {
        bail!("that request did not say who it is from");
    };
    let Some(person) = people::remote_allowed(store, email)? else {
        bail!("{email} may not reach this house");
    };

    let mut scope = vec!["control".to_string(), "media".to_string()];
    if person.role == "owner" {
        scope.extend(["admin", "inventory", "proxy", "terminal"].map(String::from));
    }
    Ok(ticket::Claims {
        sub: format!("person:{}", person.id),
        scope,
        target: String::new(),
        exp: super::now() + 60,
        iss: identity.site_id,
        person: Some(person.id),
    })
}

/// Which scope a path on this controller's own API needs.
///
/// Default-deny by shape: anything that changes who may be here, or what code runs here, needs
/// `admin`. Everything else is ordinary house control. A route added later inherits `control`,
/// which is the safe direction — a new management route that was forgotten here is reachable by
/// a resident, not by a stranger.
fn scope_for(path: &str) -> &'static str {
    const MANAGEMENT: [&str; 9] = [
        "/people",
        "/access-codes",
        "/consent",
        "/pair",
        "/drivers",
        "/import",
        "/export",
        "/site",
        "/link",
    ];
    if MANAGEMENT.iter().any(|p| path.starts_with(p)) {
        return "admin";
    }
    if path.starts_with("/inventory") {
        return "inventory";
    }
    "control"
}

// -- proxied requests ---------------------------------------------------------------------

/// Answer one `req` frame.
fn request(
    store: &Arc<Mutex<Store>>,
    api: &str,
    header: &Value,
    body: &[u8],
) -> Result<(Value, Vec<u8>)> {
    if body.len() > MAX_BODY {
        bail!("that request is too large to carry");
    }
    let id = header.get("id").and_then(Value::as_u64).unwrap_or(0);
    let claims = authorise(&store.lock(), header)?;
    let method = header
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or("GET")
        .to_string();
    let path = header.get("path").and_then(Value::as_str).unwrap_or("/");
    let target = header
        .get("target")
        .and_then(Value::as_str)
        .unwrap_or_default();

    let headers = forwarded(header);

    // Two destinations, and the scope check differs because the questions do.
    //
    // An empty target is for the controller itself, and goes straight back out to its own
    // listener rather than into the runtime — remote and local clients then travel identical
    // routes, and one place decides what an answer looks like.
    //
    // A target is a device on the customer's LAN, which is `netmon`'s business. This checks the
    // *grant*; `netmon` checks the *address* against what it actually found on a scan. Two
    // checks in two places, each holding the fact it needs — see `site::agents`.
    let mut headers = headers;
    let url = if target.is_empty() {
        if !claims.has(scope_for(path)) {
            bail!("that is not within this session's grant");
        }
        format!("http://{api}{path}")
    } else {
        if !claims.has("proxy") {
            bail!("that is not within this session's grant");
        }
        let base = crate::site::agents::find(crate::site::agents::Agent::Network)
            .ok_or_else(|| anyhow!("no network monitor was found on this network"))?;
        // This controller's credential for the agent, not the caller's — `forwarded` strips
        // every inbound `Authorization` precisely so it cannot be confused with one. Without it
        // an agent off loopback refuses, and the 401 surfaces at the browser as if the *device*
        // had rejected the session.
        if let Ok(token) = std::env::var("JUNO_NETMON_TOKEN")
            && !token.is_empty()
        {
            headers.push(("authorization".into(), format!("Bearer {token}")));
        }
        format!("{base}/proxy/{target}{path}")
    };

    let (status, out, bytes) =
        Http::proxy(&method, &url, &headers, body).map_err(|e| anyhow!("{e}"))?;

    Ok((
        json!({ "t": "res", "id": id, "status": status, "headers": headers_json(&out) }),
        bytes,
    ))
}

/// The headers to pass on to whatever is being asked.
///
/// `X-Juno-*` and `Authorization` are stripped: they are how the *cloud* addressed this
/// controller, and forwarding them would hand a device — or this controller's own API — a
/// credential it has no business seeing and might well log.
fn forwarded(header: &Value) -> Vec<(String, String)> {
    header
        .get("headers")
        .and_then(Value::as_object)
        .map(|map| {
            map.iter()
                .filter_map(|(name, value)| {
                    let lower = name.to_ascii_lowercase();
                    if lower.starts_with("x-juno-")
                        || lower == "authorization"
                        || lower == "cookie2"
                        || lower == "host"
                        || lower == "content-length"
                        || lower == "connection"
                    {
                        return None;
                    }
                    Some((lower, value.as_str()?.to_string()))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn headers_json(headers: &[(String, String)]) -> Value {
    Value::Object(
        headers
            .iter()
            .map(|(k, v)| (k.clone(), Value::String(v.clone())))
            .collect(),
    )
}

fn refusal(id: u64, why: &str) -> (Value, Vec<u8>) {
    let body = json!({ "error": why }).to_string().into_bytes();
    (
        json!({
            "t": "res",
            "id": id,
            "status": 403,
            "headers": { "content-type": "application/json" }
        }),
        body,
    )
}

// -- terminal sessions --------------------------------------------------------------------

/// Open a terminal session and pump it into the link.
///
/// The bytes come from `netmon`, not from a socket opened here. This process checks the *grant*
/// — whether this session may have a terminal at all — and `netmon` checks the address against
/// what it found on a scan, dials the device, and speaks SSH where the port calls for it.
///
/// That split is the reason SSH exists at all. A browser cannot speak SSH down a byte pipe, so
/// something has to be a real SSH client, and a crate full of cryptography and network parsing
/// has no business in the address space holding the pairing keys. Out in `netmon` its blast
/// radius is a process that can be restarted.
///
/// The cost is one extra hop. It is a websocket to a service on this box or one LAN away,
/// carrying a person's typing — Rule 1's "a proxy hop is free for control" applies exactly.
fn open(
    socket: &Socket,
    store: &Arc<Mutex<Store>>,
    streams: &Arc<Mutex<HashMap<u64, Stream>>>,
    live: &Arc<AtomicBool>,
    id: u64,
    header: &Value,
) -> Result<()> {
    let claims = authorise(&store.lock(), header)?;
    if !claims.has("terminal") {
        bail!("that is not within this session's grant");
    }
    let target = header
        .get("target")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();

    let base = crate::site::agents::find(crate::site::agents::Agent::Network)
        .ok_or_else(|| anyhow!("no network monitor was found on this network"))?;
    let rest = base
        .trim_start_matches("http://")
        .trim_start_matches("https://");
    let (host, port) = match rest.rsplit_once(':') {
        Some((h, p)) => (h.to_string(), p.parse().unwrap_or(7440)),
        None => (rest.to_string(), 7440u16),
    };

    let line = Line::connect(&host, port).map_err(|e| anyhow!("{e}"))?;
    let mut line = line;
    line.set_read_timeout(Duration::from_secs(15));
    let mut request = tungstenite::http::Request::builder()
        .method("GET")
        .uri(format!(
            "ws://{host}:{port}/terminal?target={}",
            form_urlencoded::byte_serialize(target.as_bytes()).collect::<String>()
        ))
        .header("Host", format!("{host}:{port}"))
        .header("Connection", "Upgrade")
        .header("Upgrade", "websocket")
        .header("Sec-WebSocket-Version", "13")
        .header(
            "Sec-WebSocket-Key",
            tungstenite::handshake::client::generate_key(),
        );
    if let Ok(token) = std::env::var("JUNO_NETMON_TOKEN")
        && !token.is_empty()
    {
        request = request.header("Authorization", format!("Bearer {token}"));
    }
    let request = request
        .body(())
        .map_err(|e| anyhow!("building the terminal handshake: {e}"))?;

    let (agent, _) = tungstenite::client::client_with_config(request, line, None)
        .map_err(|e| anyhow!("the network monitor refused a terminal: {e}"))?;

    let agent = Arc::new(Mutex::new(agent));
    streams.lock().insert(
        id,
        Stream {
            agent: Arc::clone(&agent),
        },
    );
    write(socket, &json!({ "t": "opened", "id": id }), &[])?;

    let socket = Arc::clone(socket);
    let streams = Arc::clone(streams);
    let live = Arc::clone(live);
    std::thread::spawn(move || {
        while live.load(Ordering::Relaxed) {
            let message = {
                let mut held = agent.lock();
                held.get_mut().set_read_timeout(TURN);
                held.read()
            };
            match message {
                Ok(tungstenite::Message::Binary(bytes)) => {
                    if write(&socket, &json!({ "t": "data", "id": id }), &bytes).is_err() {
                        break;
                    }
                }
                // `netmon` says "connected to …", "session ended" and its refusals as text, and
                // every one of them is meant for the person watching the terminal.
                Ok(tungstenite::Message::Text(text)) => {
                    if write(&socket, &json!({ "t": "data", "id": id }), text.as_bytes()).is_err() {
                        break;
                    }
                }
                Ok(tungstenite::Message::Close(_)) => break,
                Ok(_) => {}
                Err(tungstenite::Error::Io(e))
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) => {}
                Err(_) => break,
            }
        }
        streams.lock().remove(&id);
        let _ = write(&socket, &json!({ "t": "close", "id": id }), &[]);
    });
    Ok(())
}

// -- framing ------------------------------------------------------------------------------

/// `[4-byte big-endian header length][header JSON][body bytes]`, in one binary frame.
///
/// One frame rather than a JSON frame followed by a binary one: two frames can interleave with
/// another session's under any implementation that writes concurrently, and reassembling them
/// correctly is a state machine nobody wants to debug at two in the morning. A length prefix is
/// four bytes and has no such failure.
pub fn encode(header: &Value, body: &[u8]) -> Vec<u8> {
    let head = serde_json::to_vec(header).unwrap_or_else(|_| b"{}".to_vec());
    let mut out = Vec::with_capacity(4 + head.len() + body.len());
    out.extend_from_slice(&(head.len() as u32).to_be_bytes());
    out.extend_from_slice(&head);
    out.extend_from_slice(body);
    out
}

pub fn decode(bytes: &[u8]) -> Option<(Value, Vec<u8>)> {
    let length = u32::from_be_bytes(bytes.get(..4)?.try_into().ok()?) as usize;
    // Checked before slicing: a frame claiming a four-gigabyte header is the first thing
    // anybody sends at this, and `bytes[4..4 + length]` would panic on it.
    let head = bytes.get(4..4 + length)?;
    Some((
        serde_json::from_slice(head).ok()?,
        bytes.get(4 + length..)?.to_vec(),
    ))
}

fn write(socket: &Socket, header: &Value, body: &[u8]) -> Result<()> {
    let frame = encode(header, body);
    let mut guard = socket.lock();
    guard
        .send(tungstenite::Message::Binary(frame.into()))
        .map_err(|e| anyhow!("writing to the link: {e}"))?;
    Ok(())
}

/// `wss://host[:port]/path` into its parts.
fn split_url(url: &str) -> Result<(String, u16, String, bool)> {
    let (secure, rest) = match url.trim() {
        u if u.starts_with("wss://") => (true, &u[6..]),
        u if u.starts_with("ws://") => (false, &u[5..]),
        _ => bail!("the link address must be ws:// or wss://"),
    };
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) => (
            h.to_string(),
            p.parse().map_err(|_| anyhow!("`{p}` is not a port"))?,
        ),
        None => (authority.to_string(), if secure { 443 } else { 80 }),
    };
    if host.is_empty() {
        bail!("the link address has no host");
    }
    Ok((host, port, path.to_string(), secure))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_survives_a_round_trip_and_a_malformed_one_does_not_panic() {
        let header = json!({ "t": "res", "id": 7, "status": 200 });
        let body = b"\x00\x01binary\xff".to_vec();
        let (read, out) = decode(&encode(&header, &body)).unwrap();
        assert_eq!(read, header);
        assert_eq!(out, body);

        // An empty body is a legitimate frame, not a truncated one.
        assert_eq!(decode(&encode(&header, &[])).unwrap().1, Vec::<u8>::new());

        // The three ways a hostile frame arrives.
        assert!(decode(&[]).is_none());
        assert!(
            decode(&[0, 0, 0, 8, b'{']).is_none(),
            "header shorter than claimed"
        );
        assert!(
            decode(&[0xff, 0xff, 0xff, 0xff, b'{', b'}']).is_none(),
            "a four-gigabyte header claim must not index past the end"
        );
    }

    // The two checks that used to be tested here — that a device's cookie cannot escape its
    // session, and that only a scanned address is reachable — moved to `netmon` with the code
    // that does them. They are covered by `proxy::tests` and `store::tests` over there, beside
    // the inventory those checks read.

    #[test]
    fn management_routes_need_more_than_control() {
        assert_eq!(scope_for("/people"), "admin");
        assert_eq!(scope_for("/consent/grant"), "admin");
        assert_eq!(scope_for("/drivers/install"), "admin");
        assert_eq!(scope_for("/inventory"), "inventory");
        assert_eq!(scope_for("/call"), "control");
        // A route nobody thought about lands on `control`, which a stranger still does not have.
        assert_eq!(scope_for("/something/new"), "control");
    }

    #[test]
    fn the_link_address_is_read_the_way_it_is_written() {
        assert_eq!(
            split_url("wss://link.juno.house/link").unwrap(),
            ("link.juno.house".into(), 443, "/link".into(), true)
        );
        assert_eq!(
            split_url("ws://127.0.0.1:8081/link").unwrap(),
            ("127.0.0.1".into(), 8081, "/link".into(), false)
        );
        assert_eq!(split_url("wss://example.net").unwrap().2, "/");
        split_url("https://example.net").expect_err("only websocket schemes");
    }
}
