//! The wire. Where `Event::Http` and `Event::Tx` stop being intentions and become packets.
//!
//! Everything here is `std::net`. Two consequences worth stating plainly:
//!
//! - **Plain HTTP only.** Hue's v1 API, Roku's ECP, and Caséta's integration port are all
//!   unencrypted on the LAN, which covers every locally-controlled device Juno ships a driver
//!   for. Anything cloud-hosted (ecobee) needs TLS and is not reachable yet — see
//!   [`Http::request`], which says so rather than pretending.
//! - **Blocking, with timeouts.** A bridge that stops answering must not wedge the house, so
//!   every socket has a deadline and a failure is reported, never swallowed.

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
        if let Some(rest) = url.strip_prefix("https://") {
            let host = rest.split('/').next().unwrap_or(rest);
            return Err(format!(
                "{host} needs TLS, which this build cannot do — local devices (Hue, Roku, \
                 Caséta) all speak plain HTTP on the LAN; cloud services do not"
            ));
        }
        let rest = url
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

        stream
            .write_all(head.as_bytes())
            .and_then(|()| stream.write_all(body.as_bytes()))
            .map_err(|e| format!("writing to {host_port}: {e}"))?;

        let mut raw = Vec::new();
        stream
            .read_to_end(&mut raw)
            .map_err(|e| format!("reading from {host_port}: {e}"))?;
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
}

fn dechunk(body: &str) -> String {
    let mut out = String::new();
    let mut rest = body;
    loop {
        let Some(nl) = rest.find("\r\n") else { break };
        let Ok(size) = usize::from_str_radix(rest[..nl].trim(), 16) else {
            break;
        };
        if size == 0 {
            break;
        }
        let start = nl + 2;
        let end = (start + size).min(rest.len());
        out.push_str(&rest[start..end]);
        rest = rest.get(end + 2..).unwrap_or("");
    }
    if out.is_empty() { body.to_string() } else { out }
}

/// A line-oriented TCP connection held open — Caséta's integration port and a Denon's telnet
/// port both push unsolicited status, so the socket has to stay up to hear a wall switch.
pub struct Line {
    stream: TcpStream,
}

impl Line {
    pub fn connect(host: &str, port: u16) -> Result<Line, String> {
        let addr = (host, port)
            .to_socket_addrs()
            .map_err(|e| format!("cannot resolve {host}: {e}"))?
            .next()
            .ok_or_else(|| format!("cannot resolve {host}"))?;
        let stream = TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT)
            .map_err(|e| format!("cannot reach {host}:{port}: {e}"))?;
        stream.set_read_timeout(Some(READ_TIMEOUT)).ok();
        Ok(Line { stream })
    }

    pub fn send(&mut self, data: &[u8]) -> Result<(), String> {
        self.stream
            .write_all(data)
            .map_err(|e| format!("writing: {e}"))
    }

    /// Read whatever is waiting, up to a short deadline. Returns empty when nothing is.
    pub fn read_available(&mut self, wait: Duration) -> String {
        self.stream.set_read_timeout(Some(wait)).ok();
        let mut reader = BufReader::new(&self.stream);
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
            let port = rt
                .manifest_of(device)
                .and_then(|m| m.transport.first().and_then(|t| t.port))
                .unwrap_or(23);
            self.lines.insert(device, Line::connect(&host, port)?);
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
