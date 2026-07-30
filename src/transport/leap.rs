//! Lutron LEAP — raw TLS carrying one JSON object per line.
//!
//! Not HTTP, despite arriving here as a `leap://` or `leaps://` URL. A driver's setup flow
//! can only ask for a URL, so the scheme is the signal to take this path rather than framing
//! an HTTP/1.1 request nothing on the other end understands.

use super::{PAIRING_PUSH_TIMEOUT, READ_TIMEOUT, Tls, connect_tcp};
use crate::driver::host::HttpRequest;
use crate::transport::HttpResponse;
use serde_json::Value;
use std::time::Duration;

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
pub(crate) fn request(host_port: &str, req: &HttpRequest, mutual: bool) -> Result<HttpResponse, String> {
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
