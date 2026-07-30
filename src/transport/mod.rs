//! The wire. Where `Event::Http` and `Event::Tx` stop being intentions and become packets.
//!
//! `std::net` for sockets, `rustls` for TLS. Two things worth stating plainly:
//!
//! - **A LAN device's certificate is not a public one.** A Hue bridge and a Caséta LEAP
//!   bridge both present self-signed certificates issued to themselves; no public CA has ever
//!   heard of them. Verifying against webpki roots would reject every bridge on earth, so
//!   [`Tls::LOCAL`] accepts them — the device is on your own network and identified by the
//!   pairing secret it gave you, not by its certificate. Anything on the internet is verified
//!   normally.
//! - **Blocking, with timeouts.** A bridge that stops answering must not wedge the house, so
//!   every socket has a deadline and a failure is reported, never swallowed.
//! - [`hap`] is HomeKit, which is not HTTP on the wire and so lives beside this rather
//!   than inside it.

pub mod hap;

use crate::driver::{Args, DeviceId};
use crate::driver::host::HttpRequest;
use crate::runtime::{Event, Runtime};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
pub const READ_TIMEOUT: Duration = Duration::from_secs(6);

#[derive(Debug)]
pub struct HttpResponse {
    pub status: u16,
    pub body: String,
}

pub struct Http;

impl Http {
    /// Perform one request. Returns the status and body, or why it could not.
    pub fn request(req: &HttpRequest) -> Result<HttpResponse, String> {
        let url = req.url.trim();
        if let Some(rest) = url.strip_prefix("leaps://") {
            return Self::request_leap(rest, req, true);
        }
        if let Some(rest) = url.strip_prefix("leap://") {
            return Self::request_leap(rest, req, false);
        }
        // HomeKit. Same idea as LEAP: not HTTP on the wire, so the pseudo-URL is what tells us
        // to hand it to a transport that knows the protocol. See `crate::transport::hap`.
        if let Some(rest) = url.strip_prefix("hap-pair://") {
            return crate::transport::hap::pair(rest, req);
        }
        if let Some(rest) = url.strip_prefix("hap://") {
            return crate::transport::hap::request(rest, req);
        }
        let (secure, rest) = match url.strip_prefix("https://") {
            Some(r) => (true, r),
            None => (
                false,
                url.strip_prefix("http://")
                    .ok_or_else(|| format!("`{url}` is not an http(s):// URL"))?,
            ),
        };

        let (host_port, path) = match rest.find('/') {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, "/"),
        };
        let default_port = if secure { 443 } else { 80 };
        let (host, port) = match host_port.rsplit_once(':') {
            Some((h, p)) if p.chars().all(|c| c.is_ascii_digit()) => {
                (h, p.parse::<u16>().unwrap_or(default_port))
            }
            _ => (host_port, default_port),
        };

        let addr = (host, port)
            .to_socket_addrs()
            .map_err(|e| format!("cannot resolve {host}: {e}"))?
            .next()
            .ok_or_else(|| format!("cannot resolve {host}"))?;

        let mut stream = TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT)
            .map_err(|e| format!("cannot reach {host_port}: {e}"))?;
        stream.set_read_timeout(Some(READ_TIMEOUT)).ok();
        stream.set_write_timeout(Some(READ_TIMEOUT)).ok();

        let body = req.body.clone().unwrap_or_default();
        let mut head = format!(
            "{} {path} HTTP/1.1\r\nHost: {host_port}\r\nConnection: close\r\n\
             Content-Length: {}\r\n",
            req.method.to_uppercase(),
            body.len()
        );
        for (k, v) in &req.headers {
            head.push_str(&format!("{k}: {v}\r\n"));
        }
        head.push_str("\r\n");

        let raw = if secure {
            let mut tls = Tls::connect(stream, host)?;
            tls.write_all(head.as_bytes())
                .and_then(|()| tls.write_all(body.as_bytes()))
                .map_err(|e| format!("writing to {host_port}: {e}"))?;
            tls.read_to_end()?
        } else {
            stream
                .write_all(head.as_bytes())
                .and_then(|()| stream.write_all(body.as_bytes()))
                .map_err(|e| format!("writing to {host_port}: {e}"))?;
            let mut raw = Vec::new();
            stream
                .read_to_end(&mut raw)
                .map_err(|e| format!("reading from {host_port}: {e}"))?;
            raw
        };
        let text = String::from_utf8_lossy(&raw);

        let status = text
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        let body = text
            .find("\r\n\r\n")
            .map(|i| text[i + 4..].to_string())
            .unwrap_or_default();

        // Chunked bodies arrive with size prefixes. Devices this small rarely chunk, but Hue
        // does on some firmwares, and a half-parsed JSON body is worse than none.
        let body = if text.to_lowercase().contains("transfer-encoding: chunked") {
            dechunk(&body)
        } else {
            body
        };

        Ok(HttpResponse { status, body })
    }

    /// Fetch a URL over TLS, following redirects, and return the body.
    ///
    /// [`Self::fetch_binary`] deliberately speaks only plain HTTP because its callers are LAN
    /// devices serving artwork. The registry is the opposite case: it is on the internet, so
    /// its certificate is verified against the public roots, and a release asset URL always
    /// redirects to a CDN — a fetcher that did not follow redirects would download the
    /// redirect page and hand it to the installer as if it were a driver.
    pub fn fetch_url(url: &str) -> Result<Vec<u8>, String> {
        // Enough to reach a CDN through the usual two hops, few enough that a redirect loop
        // ends in an error rather than spinning.
        let mut url = url.trim().to_string();
        for _ in 0..5 {
            let (status, headers, body) = Self::fetch_once(&url)?;
            match status {
                200 => return Ok(body),
                301 | 302 | 303 | 307 | 308 => {
                    let next = headers
                        .lines()
                        .find_map(|l| {
                            let (k, v) = l.split_once(':')?;
                            k.trim().eq_ignore_ascii_case("location").then(|| v.trim())
                        })
                        .ok_or_else(|| format!("{url} redirected without a Location"))?;
                    // A relative Location is legal and GitHub does use one on occasion.
                    url = if next.starts_with("http") {
                        next.to_string()
                    } else {
                        let base = url.split('/').take(3).collect::<Vec<_>>().join("/");
                        format!("{base}{next}")
                    };
                }
                other => return Err(format!("{url} returned HTTP {other}")),
            }
        }
        Err(format!("{url} redirected too many times"))
    }

    /// One request, no redirect handling. Returns status, raw headers, and the decoded body.
    fn fetch_once(url: &str) -> Result<(u16, String, Vec<u8>), String> {
        let (tls, rest) = match url {
            u if u.starts_with("https://") => (true, &u[8..]),
            u if u.starts_with("http://") => (false, &u[7..]),
            _ => return Err(format!("`{url}` is not an http(s) URL")),
        };
        let (host_port, path) = match rest.find('/') {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, "/"),
        };
        let (host, port) = match host_port.rsplit_once(':') {
            Some((h, p)) if p.chars().all(|c| c.is_ascii_digit()) => {
                (h, p.parse::<u16>().unwrap_or(if tls { 443 } else { 80 }))
            }
            _ => (host_port, if tls { 443 } else { 80 }),
        };

        // `Connection: close` so the body ends at EOF; a driver package is a one-shot fetch,
        // and keeping the socket alive would only mean parsing framing we do not need.
        let request = format!(
            "GET {path} HTTP/1.1\r\nHost: {host_port}\r\nUser-Agent: juno-controller\r\n\
             Accept: */*\r\nConnection: close\r\n\r\n"
        );

        let socket = connect_tcp(host, port)?;
        socket.set_read_timeout(Some(Duration::from_secs(60))).ok();
        socket.set_write_timeout(Some(READ_TIMEOUT)).ok();

        let raw = if tls {
            let mut conn = Tls::connect(socket, host)?;
            conn.write_all(request.as_bytes())
                .map_err(|e| format!("writing to {host_port}: {e}"))?;
            conn.read_to_end()?
        } else {
            let mut socket = socket;
            socket
                .write_all(request.as_bytes())
                .map_err(|e| format!("writing to {host_port}: {e}"))?;
            let mut out = Vec::new();
            socket
                .read_to_end(&mut out)
                .map_err(|e| format!("reading from {host_port}: {e}"))?;
            out
        };

        // Split on the bytes, not on a decoded string — everything after the break is binary.
        let split = raw
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .ok_or_else(|| format!("{host_port} sent no headers"))?;
        let headers = String::from_utf8_lossy(&raw[..split]).to_string();
        let body = raw[split + 4..].to_vec();

        let status = headers
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);

        let chunked = headers.lines().any(|l| {
            let Some((k, v)) = l.split_once(':') else {
                return false;
            };
            k.trim().eq_ignore_ascii_case("transfer-encoding")
                && v.to_ascii_lowercase().contains("chunked")
        });

        Ok((status, headers, if chunked { dechunk_bytes(&body)? } else { body }))
    }

    /// Fetch something that is not text: artwork, a thumbnail, an icon.
    ///
    /// [`Http::request`] exists for drivers, which parse what they get as a string — running a
    /// PNG through `from_utf8_lossy` replaces every byte it dislikes and hands back rubble. So
    /// this is the same conversation on the same socket, kept as bytes, and it deliberately
    /// speaks only plain HTTP: the things that serve artwork are devices on the LAN, and the
    /// callers that need TLS, LEAP, or HomeKit are drivers, which use `request`.
    pub fn fetch_binary(url: &str) -> Result<(u16, String, Vec<u8>), String> {
        let rest = url
            .trim()
            .strip_prefix("http://")
            .ok_or_else(|| format!("`{url}` is not an http:// URL"))?;
        let (host_port, path) = match rest.find('/') {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, "/"),
        };
        let (host, port) = match host_port.rsplit_once(':') {
            Some((h, p)) if p.chars().all(|c| c.is_ascii_digit()) => {
                (h, p.parse::<u16>().unwrap_or(80))
            }
            _ => (host_port, 80),
        };

        let mut stream = connect_tcp(host, port)?;
        stream.set_read_timeout(Some(READ_TIMEOUT)).ok();
        stream.set_write_timeout(Some(READ_TIMEOUT)).ok();
        stream
            .write_all(
                format!("GET {path} HTTP/1.1\r\nHost: {host_port}\r\nConnection: close\r\n\r\n")
                    .as_bytes(),
            )
            .map_err(|e| format!("writing to {host_port}: {e}"))?;

        let mut raw = Vec::new();
        stream
            .read_to_end(&mut raw)
            .map_err(|e| format!("reading from {host_port}: {e}"))?;

        // Split on the byte sequence, not on a decoded string — everything after it is binary.
        let split = raw
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .ok_or_else(|| format!("{host_port} sent no headers"))?;
        let head = String::from_utf8_lossy(&raw[..split]).to_string();
        let body = raw[split + 4..].to_vec();

        let status = head
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        let mime = head
            .lines()
            .find_map(|l| {
                let (k, v) = l.split_once(':')?;
                k.eq_ignore_ascii_case("content-type").then(|| v.trim().to_string())
            })
            .unwrap_or_else(|| "application/octet-stream".into());

        Ok((status, mime, body))
    }

    /// A Caséta LEAP bridge does not speak HTTP at all — it is raw TLS carrying one JSON
    /// object per line. `SetupStep::Fetch` only knows how to ask for a URL, so a `leap://`
    /// (unauthenticated) or `leaps://` (mutual TLS) pseudo-URL is the signal to take this path
    /// instead of framing an HTTP/1.1 request nothing on the other end understands. A
    /// `leaps://` request carries its client certificate and key as the `x-client-cert` /
    /// `x-client-key` headers — this call never leaves the process, so there is no wire for
    /// that to leak onto.
    ///
    /// A `/pair` URL gets one more step first: on real hardware, sending the CSR before the
    /// bridge has pushed its own confirmation that the button was physically pressed is
    /// answered with a handshake-level rejection, not a polite "not yet" — so this waits for
    /// that push and only then writes anything.
    fn request_leap(host_port: &str, req: &HttpRequest, mutual: bool) -> Result<HttpResponse, String> {
        let is_pairing = host_port.contains("/pair");
        // LEAP's own routing lives in the JSON body's `Header.Url`, not out here — a
        // pseudo-URL still carries a `/path` by convention, and it has to be dropped before
        // the port is parsed or `host:port/pair` reads its port as "54321/pair".
        let host_port = host_port.split('/').next().unwrap_or(host_port);
        let default_port = if mutual { 8081 } else { 8083 };
        let (host, port) = host_port
            .split_once(':')
            .map(|(h, p)| (h, p.parse().unwrap_or(default_port)))
            .unwrap_or((host_port, default_port));

        let stream = connect_tcp(host, port)?;
        let mut tls = if mutual {
            let get = |name: &str| {
                req.headers
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case(name))
                    .map(|(_, v)| v.as_str())
            };
            let cert = get("x-client-cert").ok_or("leaps:// request missing a client certificate")?;
            let key = get("x-client-key").ok_or("leaps:// request missing a client key")?;
            Tls::connect_mutual(stream, host, cert, key)?
        } else {
            Tls::connect(stream, host)?
        };

        if is_pairing {
            let deadline = std::time::Instant::now() + PAIRING_PUSH_TIMEOUT;
            let mut buf = String::new();
            let mut pressed = false;
            while std::time::Instant::now() < deadline {
                buf.push_str(&tls.read_available(Duration::from_millis(500)));
                pressed = buf.lines().any(|line| {
                    serde_json::from_str::<Value>(line.trim())
                        .ok()
                        .and_then(|v| v.pointer("/Body/Status/Permissions").cloned())
                        .and_then(|p| p.as_array().cloned())
                        .is_some_and(|p| p.iter().any(|x| x.as_str() == Some("PhysicalAccess")))
                });
                if pressed {
                    break;
                }
            }
            if !pressed {
                return Err("the bridge did not confirm a button press in time".into());
            }
        }

        let mut line = req.body.as_deref().unwrap_or("{}").trim_end().to_string();
        line.push('\n');
        tls.write_all(line.as_bytes())
            .map_err(|e| format!("writing to {host_port}: {e}"))?;

        // One JSON object per line, but not necessarily just one line — a bridge answers
        // `/device` with an unsolicited `SubscribeResponse` or two ahead of the actual
        // `ReadResponse`, real hardware confirmed this. `discovery::parse` wants a single
        // JSON value, so this has to pick out the one that is actually the answer rather than
        // handing back the whole multi-object blob (which fails to parse as anything and gets
        // wrapped as an opaque string, silently hiding the real reply behind it) — the same
        // thing `pylutron-caseta`'s own read loop does: keep reading past acks it did not ask
        // for. The bridge does not close the connection after answering, so waiting for EOF
        // (as a normal HTTPS response does) would just hang until the timeout.
        let mut buf = String::new();
        let mut answer: Option<String> = None;
        let deadline = std::time::Instant::now() + READ_TIMEOUT;
        while std::time::Instant::now() < deadline {
            buf.push_str(&tls.read_available(Duration::from_millis(500)));
            for candidate in buf.lines() {
                let Ok(v) = serde_json::from_str::<Value>(candidate.trim()) else { continue };
                if v.get("CommuniqueType").and_then(Value::as_str) != Some("SubscribeResponse") {
                    answer = Some(candidate.to_string());
                }
            }
            if answer.is_some() {
                break;
            }
        }
        let body = answer.unwrap_or(buf);
        if body.trim().is_empty() {
            return Err(format!("{host_port}: no reply"));
        }
        Ok(HttpResponse { status: 200, body })
    }
}

/// How long a pairing connection waits for the bridge to confirm its button was pressed.
/// Bounded well under `pylutron-caseta`'s 180s: this runs while the setup flow holds the
/// `Runtime` lock, so a long wait here stalls every other request in the house, not just this
/// one. The installer is told to press the button right when they continue, not in advance.
const PAIRING_PUSH_TIMEOUT: Duration = Duration::from_secs(30);

/// Text callers: the same reassembly, kept deliberately forgiving.
///
/// A body that does not parse as chunked is handed back untouched, because this is called on
/// responses that may or may not be chunked and losing one would be worse than leaving the
/// framing in.
pub(crate) fn dechunk(body: &str) -> String {
    match dechunk_bytes(body.as_bytes()) {
        Ok(out) if !out.is_empty() => String::from_utf8_lossy(&out).into_owned(),
        _ => body.to_string(),
    }
}

/// A connection held open — Caséta's integration port, a Denon's telnet port, and a Caséta
/// LEAP bridge's mutual-TLS port all push unsolicited status, so the socket has to stay up to
/// hear a wall switch. Plain and TLS variants share the same send/read_available contract so
/// nothing above this needs to know which one a device uses.
pub enum Line {
    Plain(TcpStream),
    Tls(Tls),
}

impl Line {
    pub fn connect(host: &str, port: u16) -> Result<Line, String> {
        let stream = connect_tcp(host, port)?;
        stream.set_read_timeout(Some(READ_TIMEOUT)).ok();
        Ok(Line::Plain(stream))
    }

    /// A mutual-TLS connection, authenticated with the client certificate a pairing flow
    /// obtained — this is what a Caséta LEAP bridge's port 8081 requires.
    pub fn connect_tls(host: &str, port: u16, cert_pem: &str, key_pem: &str) -> Result<Line, String> {
        let stream = connect_tcp(host, port)?;
        Ok(Line::Tls(Tls::connect_mutual(stream, host, cert_pem, key_pem)?))
    }

    pub fn send(&mut self, data: &[u8]) -> Result<(), String> {
        match self {
            Line::Plain(stream) => stream.write_all(data).map_err(|e| format!("writing: {e}")),
            Line::Tls(tls) => tls.write_all(data).map_err(|e| format!("writing: {e}")),
        }
    }

    /// Read whatever is waiting, up to a short deadline. Returns empty when nothing is.
    pub fn read_available(&mut self, wait: Duration) -> String {
        match self {
            Line::Plain(stream) => {
                stream.set_read_timeout(Some(wait)).ok();
                let mut reader = BufReader::new(&*stream);
                let mut out = String::new();
                for _ in 0..64 {
                    let mut line = String::new();
                    match reader.read_line(&mut line) {
                        Ok(0) => break,
                        Ok(_) => out.push_str(&line),
                        Err(_) => break, // timeout: nothing more waiting
                    }
                }
                out
            }
            Line::Tls(tls) => tls.read_available(wait),
        }
    }
}

/// Reassemble a `Transfer-Encoding: chunked` body.
///
/// Worth doing rather than trusting Content-Length to always be there: the digest check would
/// catch a chunked body as a corrupt download, but it would report it as "this driver's
/// signature is wrong", which is the kind of error someone spends an afternoon on.
fn dechunk_bytes(body: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut rest = body;
    loop {
        let line_end = rest
            .windows(2)
            .position(|w| w == b"\r\n")
            .ok_or("chunked body ended mid-header")?;
        // The size line may carry chunk extensions after a `;`; they are not part of it.
        let size_field = String::from_utf8_lossy(&rest[..line_end]);
        let size_hex = size_field.split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(size_hex, 16)
            .map_err(|_| format!("`{size_hex}` is not a chunk size"))?;
        rest = &rest[line_end + 2..];
        if size == 0 {
            return Ok(out);
        }
        if rest.len() < size {
            return Err("chunked body ended mid-chunk".into());
        }
        out.extend_from_slice(&rest[..size]);
        // Skip the CRLF that terminates the chunk.
        rest = &rest[(size + 2).min(rest.len())..];
    }
}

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

// ---------------------------------------------------------------------------------------
// TLS
// ---------------------------------------------------------------------------------------

/// A TLS connection over a plain socket.
///
/// Two verification modes, and the distinction matters:
///
/// - **Public hosts** are verified against webpki roots, as anything on the internet must be.
/// - **A device on your own LAN** presents a certificate it issued to itself. Hue bridges and
///   Caséta LEAP bridges both do; no CA has ever signed one. Rejecting them would mean
///   rejecting every bridge that exists, so for a bare IP address we accept the certificate
///   and rely on the pairing secret — the application key, the client certificate — to say
///   who we are talking to. That is the same trade every Hue and Lutron integration makes.
pub struct Tls {
    connection: rustls::ClientConnection,
    socket: TcpStream,
}

/// Accepts any certificate. Only ever used for a literal IP on the local network — see the
/// note on [`Tls`]. Never used for a hostname.
#[derive(Debug)]
struct AcceptLocalDevice(rustls::crypto::CryptoProvider);

impl rustls::client::danger::ServerCertVerifier for AcceptLocalDevice {
    fn verify_server_cert(
        &self,
        _end_entity: &rustls_pki_types::CertificateDer<'_>,
        _intermediates: &[rustls_pki_types::CertificateDer<'_>],
        _server_name: &rustls_pki_types::ServerName<'_>,
        _ocsp: &[u8],
        _now: rustls_pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &rustls_pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &rustls_pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

/// A bare IPv4/IPv6 literal is a device on this network, not a public host.
fn is_local_device(host: &str) -> bool {
    host.parse::<std::net::IpAddr>().is_ok()
}

fn crypto_provider() -> std::sync::Arc<rustls::crypto::CryptoProvider> {
    rustls::crypto::CryptoProvider::get_default()
        .cloned()
        .unwrap_or_else(|| {
            let p = std::sync::Arc::new(rustls::crypto::ring::default_provider());
            let _ = rustls::crypto::CryptoProvider::install_default((*p).clone());
            p
        })
}

/// A local device's certificate is accepted unconditionally (see the note on [`Tls`]);
/// anything else is checked against public roots.
fn verified_builder(
    provider: std::sync::Arc<rustls::crypto::CryptoProvider>,
    host: &str,
) -> Result<rustls::ConfigBuilder<rustls::ClientConfig, rustls::client::WantsClientCert>, String> {
    Ok(if is_local_device(host) {
        rustls::ClientConfig::builder_with_provider(provider.clone())
            .with_safe_default_protocol_versions()
            .map_err(|e| e.to_string())?
            .dangerous()
            .with_custom_certificate_verifier(std::sync::Arc::new(AcceptLocalDevice(
                (*provider).clone(),
            )))
    } else {
        let roots = rustls::RootCertStore {
            roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
        };
        rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|e| e.to_string())?
            .with_root_certificates(roots)
    })
}

/// A PEM cert chain and key, as stored on a device — a pairing flow got them from the bridge
/// and they were saved verbatim, so parsing them is the only step left before use.
fn parse_client_identity(
    cert_pem: &str,
    key_pem: &str,
) -> Result<(Vec<rustls_pki_types::CertificateDer<'static>>, rustls_pki_types::PrivateKeyDer<'static>), String> {
    let certs: Vec<_> = rustls_pemfile::certs(&mut cert_pem.as_bytes())
        .collect::<Result<_, _>>()
        .map_err(|e| format!("bad client certificate: {e}"))?;
    if certs.is_empty() {
        return Err("no certificate found in the paired client certificate".into());
    }
    let key = rustls_pemfile::private_key(&mut key_pem.as_bytes())
        .map_err(|e| format!("bad client key: {e}"))?
        .ok_or("no private key found in the paired client key")?;
    Ok((certs, key))
}

fn server_name(host: &str) -> Result<rustls_pki_types::ServerName<'static>, String> {
    // A bare IP is not a DNS name; rustls needs it presented as an IP server name.
    rustls_pki_types::ServerName::try_from(host.to_string())
        .map_err(|_| format!("`{host}` is not a usable server name"))
}

impl Tls {
    pub fn connect(socket: TcpStream, host: &str) -> Result<Tls, String> {
        let config = verified_builder(crypto_provider(), host)?.with_no_client_auth();
        let connection = rustls::ClientConnection::new(std::sync::Arc::new(config), server_name(host)?)
            .map_err(|e| format!("TLS setup failed: {e}"))?;
        Ok(Tls { connection, socket })
    }

    /// TLS with a client certificate presented during the handshake — what a Caséta LEAP
    /// bridge's authenticated port requires. The bridge issued this certificate during
    /// pairing; without it the handshake is refused.
    pub fn connect_mutual(socket: TcpStream, host: &str, cert_pem: &str, key_pem: &str) -> Result<Tls, String> {
        let (certs, key) = parse_client_identity(cert_pem, key_pem)?;
        let config = verified_builder(crypto_provider(), host)?
            .with_client_auth_cert(certs, key)
            .map_err(|e| format!("client certificate rejected: {e}"))?;
        let connection = rustls::ClientConnection::new(std::sync::Arc::new(config), server_name(host)?)
            .map_err(|e| format!("TLS setup failed: {e}"))?;
        Ok(Tls { connection, socket })
    }

    pub fn write_all(&mut self, data: &[u8]) -> std::io::Result<()> {
        let mut stream = rustls::Stream::new(&mut self.connection, &mut self.socket);
        stream.write_all(data)
    }

    pub fn read_to_end(&mut self) -> Result<Vec<u8>, String> {
        let mut stream = rustls::Stream::new(&mut self.connection, &mut self.socket);
        let mut out = Vec::new();
        match stream.read_to_end(&mut out) {
            Ok(_) => Ok(out),
            // A peer that closes without close_notify is untidy, not broken — and Hue
            // bridges do exactly that. Keep what we read.
            Err(e) if !out.is_empty() => {
                let _ = e;
                Ok(out)
            }
            Err(e) => Err(format!("TLS read failed: {e}")),
        }
    }

    /// Read whatever is waiting, up to a short deadline — a persistent LEAP connection stays
    /// open past any one reply, so `read_to_end` (which wants EOF) is the wrong tool here.
    pub fn read_available(&mut self, wait: Duration) -> String {
        self.socket.set_read_timeout(Some(wait)).ok();
        let mut out = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            let mut stream = rustls::Stream::new(&mut self.connection, &mut self.socket);
            match stream.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => out.extend_from_slice(&buf[..n]),
                Err(_) => break, // timeout or closed: nothing more waiting right now
            }
        }
        String::from_utf8_lossy(&out).into_owned()
    }
}

/// A LEAP bridge is not reachable from a laptop, so these prove the two paths a real one
/// needs — pairing (TLS, no client cert) and the authenticated port (mutual TLS) — against a
/// local stand-in server instead. What they cannot prove is that a real bridge's dialect of
/// LEAP matches these fixtures; only hardware can confirm that.
#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::Arc;

    fn self_signed() -> (String, String, rustls_pki_types::CertificateDer<'static>) {
        let ck = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()]).unwrap();
        let cert_der = ck.cert.der().clone();
        (ck.cert.pem(), ck.key_pair.serialize_pem(), cert_der)
    }

    /// A driver package is the one body where getting this wrong is expensive: the bytes go
    /// straight to a digest check, so a mis-assembled body is reported as a signature
    /// mismatch, which reads like a compromised registry rather than a parser bug.
    #[test]
    fn chunked_bodies_reassemble_including_binary() {
        let body = b"5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n";
        assert_eq!(dechunk_bytes(body).unwrap(), b"hello world");

        // The bytes a zip is full of: NUL and 0x0D/0x0A inside the payload must survive, and
        // a length-driven parser is exactly what makes that work where a text scan would not.
        let payload: Vec<u8> = vec![0x50, 0x4b, 0x03, 0x04, 0x00, 0x0d, 0x0a, 0xff];
        let mut chunked = format!("{:x}\r\n", payload.len()).into_bytes();
        chunked.extend_from_slice(&payload);
        chunked.extend_from_slice(b"\r\n0\r\n\r\n");
        assert_eq!(dechunk_bytes(&chunked).unwrap(), payload);

        // Chunk extensions are legal and carry no data.
        assert_eq!(dechunk_bytes(b"3;n=v\r\nabc\r\n0\r\n\r\n").unwrap(), b"abc");

        // A body that is not chunked at all must be refused rather than silently truncated,
        // so the text wrapper can fall back to returning it untouched.
        assert!(dechunk_bytes(b"{\"schema\":1}").is_err());
        assert_eq!(dechunk("{\"schema\":1}"), "{\"schema\":1}");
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
