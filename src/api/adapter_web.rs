//! An adapter's own web interface, carried by the controller.
//!
//! ```text
//!   GET /adapter/web/{device}/          the service's own page
//!   GET /adapter/web/{device}/assets/…  and everything it asks for
//!   GET /adapter/web/{device}/ws        upgraded, and relayed
//! ```
//!
//! # Why the controller carries it
//!
//! Some adapters front software that already has a good screen: Music Assistant's providers, its
//! library, its scan of a folder. Re-drawing that in the configurator would mean re-drawing
//! somebody else's application badly, and again after every one of their releases. So the driver's
//! own page frames it.
//!
//! Framing it *directly* only works from a browser that can already reach the service, and there
//! are two ordinary cases where that is false. A controller that runs the service in a container
//! reaches it on loopback, where nothing else can. And a configurator opened from outside the
//! house reaches the controller through `site::link` and the LAN through nothing at all. The
//! controller can reach it in both, so the controller is what carries it — the same argument
//! `/artwork` and `/terminal` already make, with a whole application on the end instead of a
//! picture or a socket.
//!
//! # What stops this being an open proxy
//!
//! The caller supplies a **device id and a path, never an address**. The address is built from
//! that device's own properties and the `web_port` its driver's manifest declared, so the set of
//! things this can be pointed at is exactly the set of adapters in the project that asked for it.
//! A request naming a device that is not one gets a 404 and reaches nothing.
//!
//! # Why a path prefix works at all
//!
//! Because the applications worth framing already have to work under one — a Home Assistant
//! add-on is served under `/api/hassio_ingress/<token>/`, so their assets are relative and their
//! websocket URL is built from `location.pathname`. That is checked rather than assumed: see the
//! trailing-slash redirect below, which is what makes `./assets/…` resolve under the prefix
//! instead of one level above it.

use axum::body::Body;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, RawQuery, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use std::time::Duration;

use crate::api::App;

/// An address reduced to a host this can put in an authority.
///
/// A property somebody filled in by hand carries whatever they typed — a whole URL, a port that is
/// already accounted for, brackets round an IPv6 literal. Any of those pasted straight into
/// `{host}:{port}` produces an address that resolves to nothing.
fn host_of(raw: &str) -> Option<String> {
    let host = raw
        .rsplit("://")
        .next()
        .unwrap_or(raw)
        .split('/')
        .next()
        .unwrap_or(raw);
    let host = match host.starts_with('[') {
        true => host.split(']').next().map(|h| format!("{h}]"))?,
        false => host.split(':').next()?.to_string(),
    };
    (!host.is_empty() && host != "[]").then_some(host)
}

/// How long the blocking half waits on its socket before looking for something to send.
const TURN: Duration = Duration::from_millis(50);

enum Frame {
    Text(String),
    Binary(Vec<u8>),
}

/// Where one device's service is, as `host:port`.
///
/// `None` for anything that is not an adapter which asked for this — which is every device in an
/// ordinary house, and is what keeps the reachable set closed.
fn upstream(rt: &crate::runtime::Runtime, device: u32) -> Option<String> {
    let driver_id = rt.project.device(device)?.driver_id.clone();
    let port_property = rt
        .drivers
        .get(&driver_id)?
        .manifest
        .adapter
        .as_ref()?
        .web_port
        .clone()?;

    let properties = rt.project.resolved_properties(device);
    let port = properties
        .get(&port_property)
        .and_then(|value| {
            value
                .as_u64()
                .or_else(|| value.as_str().and_then(|text| text.trim().parse().ok()))
        })
        .filter(|port| *port > 0 && *port < 65536)?;

    // Blank means the controller runs the service itself, which is the normal case for anything
    // with a container behind it. Loopback rather than this controller's LAN address: it is the
    // same machine, and a service bound only to loopback is one nothing else could reach anyway.
    let host = properties
        .get("Address")
        .and_then(|value| value.as_str())
        .map(str::trim)
        .filter(|host| !host.is_empty())
        .unwrap_or("127.0.0.1");
    Some(format!("{}:{port}", host_of(host)?))
}

/// Headers worth passing on.
///
/// An allowlist rather than a strip-list, and that is the security decision in this file. What
/// arrives here carries the *configurator's* session — cookies, an `Authorization`, whatever
/// `site::link` added — and none of it is the service's business. Handing a media server a
/// credential for the house would be handing it to whatever that service logs.
///
/// `Host` is deliberately absent: the far end must see its own address, or it builds redirects
/// back to the controller.
fn forwarded(headers: &HeaderMap) -> Vec<(String, String)> {
    const PASS: &[&str] = &[
        "accept",
        "accept-encoding",
        "accept-language",
        "content-type",
        "if-modified-since",
        "if-none-match",
        "range",
        "user-agent",
    ];
    headers
        .iter()
        .filter(|(name, _)| PASS.contains(&name.as_str()))
        .filter_map(|(name, value)| Some((name.as_str().to_string(), value.to_str().ok()?.to_string())))
        .collect()
}

/// `/adapter/web/{device}` — the service's own page, once the path has a trailing slash.
pub async fn page(
    State(app): State<App>,
    Path(device): Path<u32>,
    RawQuery(query): RawQuery,
    method: axum::http::Method,
    uri: Uri,
    headers: HeaderMap,
    body: Body,
) -> Response {
    // `/adapter/web/1` and `/adapter/web/1/` are different pages to a browser, and the difference
    // is every relative URL on them: `./assets/x` under the first resolves to
    // `/adapter/web/assets/x`, one level above where it is. A redirect rather than a `<base>` tag,
    // because a `<base>` only fixes the document and this has to fix the websocket URL too — which
    // the application builds from `location.pathname`.
    if !uri.path().ends_with('/') {
        return Response::builder()
            .status(StatusCode::TEMPORARY_REDIRECT)
            .header("location", format!("{}/", uri.path()))
            .body(Body::empty())
            .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
    }
    forward(app, device, String::new(), query, method, headers, body).await
}

/// `/adapter/web/{device}/{*rest}` — and everything the page asks for.
pub async fn asset(
    State(app): State<App>,
    Path((device, rest)): Path<(u32, String)>,
    RawQuery(query): RawQuery,
    method: axum::http::Method,
    headers: HeaderMap,
    body: Body,
) -> Response {
    forward(app, device, rest, query, method, headers, body).await
}

/// `/adapter/web/{device}/ws` — the one path that is upgraded rather than fetched.
///
/// A route of its own because axum decides between a websocket and a request by *which extractor
/// a handler asks for*, and one handler cannot ask conditionally. `/ws` is where every application
/// this carries puts it; a driver that puts it elsewhere needs a manifest field saying so, and
/// there is no such driver yet.
pub async fn socket(
    State(app): State<App>,
    Path(device): Path<u32>,
    upgrade: WebSocketUpgrade,
) -> Response {
    let Some(target) = upstream(&app.rt.lock(), device) else {
        return (StatusCode::NOT_FOUND, "no web interface there").into_response();
    };
    upgrade.on_upgrade(move |socket| relay(socket, format!("ws://{target}/ws")))
}

async fn forward(
    app: App,
    device: u32,
    rest: String,
    query: Option<String>,
    method: axum::http::Method,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let Some(target) = upstream(&app.rt.lock(), device) else {
        return (
            StatusCode::NOT_FOUND,
            "that device has no web interface for this controller to carry",
        )
            .into_response();
    };

    let url = match &query {
        Some(query) if !query.is_empty() => format!("http://{target}/{rest}?{query}"),
        _ => format!("http://{target}/{rest}"),
    };
    let method = method.to_string();
    let sent = forwarded(&headers);
    let Ok(body) = axum::body::to_bytes(body, 8 * 1024 * 1024).await else {
        return (StatusCode::PAYLOAD_TOO_LARGE, "that request is too large").into_response();
    };

    // Off the async thread: the client here is blocking, and a slow service must not hold a
    // runtime worker.
    let fetched = tokio::task::spawn_blocking(move || {
        crate::transport::Http::proxy(&method, &url, &sent, &body)
    })
    .await;

    match fetched {
        Ok(Ok((status, out, bytes))) => {
            let mut response = Response::builder()
                .status(StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_GATEWAY));
            for (name, value) in out {
                response = response.header(name, value);
            }
            response
                .body(Body::from(bytes))
                .unwrap_or_else(|_| StatusCode::BAD_GATEWAY.into_response())
        }
        Ok(Err(e)) => (StatusCode::BAD_GATEWAY, e).into_response(),
        Err(_) => (StatusCode::BAD_GATEWAY, "the request was dropped").into_response(),
    }
}

/// Browser socket on one side, the service's on the other, in the shape [`super::terminal`] uses
/// and for the same reason: axum's websocket is async and the one client this repo has for
/// *making* one is blocking, so the blocking half runs on a thread and channels join them.
async fn relay(socket: WebSocket, url: String) {
    use futures_util::{SinkExt, StreamExt};

    let (mut sink, mut stream) = socket.split();
    let (to_service, from_browser) = std::sync::mpsc::channel::<Frame>();
    let (to_browser, mut from_service) = tokio::sync::mpsc::unbounded_channel::<Frame>();

    std::thread::spawn(move || {
        let Ok(mut service) = connect(&url) else {
            return;
        };
        loop {
            loop {
                match from_browser.try_recv() {
                    Ok(frame) => {
                        let message = match frame {
                            Frame::Text(text) => tungstenite::Message::Text(text.into()),
                            Frame::Binary(bytes) => tungstenite::Message::Binary(bytes.into()),
                        };
                        if service.send(message).is_err() {
                            return;
                        }
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    // The tab is gone. Closing now rather than at the next read timeout is what
                    // stops a service holding a session for a page nobody is looking at.
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        let _ = service.close(None);
                        return;
                    }
                }
            }

            service.get_mut().set_read_timeout(TURN);
            match service.read() {
                Ok(tungstenite::Message::Text(text)) => {
                    if to_browser.send(Frame::Text(text.to_string())).is_err() {
                        return;
                    }
                }
                Ok(tungstenite::Message::Binary(bytes)) => {
                    if to_browser.send(Frame::Binary(bytes.to_vec())).is_err() {
                        return;
                    }
                }
                Ok(tungstenite::Message::Close(_)) => return,
                Ok(_) => {}
                Err(tungstenite::Error::Io(e))
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) => {}
                Err(_) => return,
            }
        }
    });

    let down = tokio::spawn(async move {
        while let Some(frame) = from_service.recv().await {
            let message = match frame {
                Frame::Text(text) => Message::Text(text.into()),
                Frame::Binary(bytes) => Message::Binary(bytes.into()),
            };
            if sink.send(message).await.is_err() {
                break;
            }
        }
        let _ = sink.close().await;
    });

    while let Some(Ok(message)) = stream.next().await {
        let frame = match message {
            Message::Text(text) => Frame::Text(text.to_string()),
            Message::Binary(bytes) => Frame::Binary(bytes.to_vec()),
            Message::Close(_) => break,
            _ => continue,
        };
        if to_service.send(frame).is_err() {
            break;
        }
    }
    drop(to_service);
    down.abort();
}

fn connect(url: &str) -> Result<tungstenite::WebSocket<crate::transport::Line>, String> {
    let rest = url.trim_start_matches("ws://");
    let (authority, path) = match rest.split_once('/') {
        Some((authority, path)) => (authority, format!("/{path}")),
        None => (rest, "/".to_string()),
    };
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) => (host.to_string(), port.parse().unwrap_or(80)),
        None => (authority.to_string(), 80u16),
    };

    let mut line = crate::transport::Line::connect(&host, port)?;
    line.set_read_timeout(Duration::from_secs(15));

    let request = tungstenite::http::Request::builder()
        .method("GET")
        .uri(format!("ws://{authority}{path}"))
        .header("Host", authority)
        .header("Connection", "Upgrade")
        .header("Upgrade", "websocket")
        .header("Sec-WebSocket-Version", "13")
        .header(
            "Sec-WebSocket-Key",
            tungstenite::handshake::client::generate_key(),
        )
        .body(())
        .map_err(|e| format!("building the handshake: {e}"))?;

    tungstenite::client::client_with_config(request, line, None)
        .map(|(socket, _)| socket)
        .map_err(|e| format!("{url}: {e}"))
}

#[cfg(test)]
mod tests {
    use super::host_of;

    /// The part of `upstream` with a decision in it. A property somebody filled in by hand is
    /// whatever they typed, and every one of these has been typed into an address field.
    #[test]
    fn an_address_is_reduced_to_a_host() {
        assert_eq!(host_of("192.168.1.20").as_deref(), Some("192.168.1.20"));
        assert_eq!(host_of("192.168.1.20:8095").as_deref(), Some("192.168.1.20"));
        assert_eq!(host_of("http://mass.local:8095/ui").as_deref(), Some("mass.local"));
        assert_eq!(host_of("[2001:db8::1]:8095").as_deref(), Some("[2001:db8::1]"));
        assert_eq!(host_of("").as_deref(), None, "an empty address reaches nothing");
        assert_eq!(host_of(":8095").as_deref(), None, "and neither does a port on its own");
    }
}
