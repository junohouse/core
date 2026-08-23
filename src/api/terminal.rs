//! A terminal in the configurator, relayed to the network monitor.
//!
//! ```text
//!   GET /terminal?target=192.168.1.20:23     upgrades, then bytes both ways
//! ```
//!
//! # Why this hop exists at all
//!
//! `netmon` already serves exactly this websocket, and the configurator is a browser on the same
//! LAN — so the obvious thing is for the page to connect to it directly. It cannot, for a reason
//! that has nothing to do with routing: **the browser WebSocket API cannot set request headers**,
//! so a page has no way to present `netmon`'s bearer token. The alternatives are putting the
//! token in a query string, where it lands in every access log between here and there, or
//! shipping the shared secret to every browser that opens the panel. Neither is acceptable for a
//! credential that authorises reaching every device on the customer's network.
//!
//! So the controller does it. It holds the token, it sets the header, and the browser talks to
//! the thing it already talks to for everything else — which is Rule 2 with a socket instead of
//! a request.
//!
//! # Async on one side, blocking on the other
//!
//! axum's websocket is async; the client this repo has for *making* a websocket is `tungstenite`
//! over [`crate::transport::Line`], which is blocking. Rather than add a second websocket client
//! to the dependency graph, the blocking one runs on its own thread and the two halves are joined
//! by channels. That is the same seam the rest of this module already has — see the note at the
//! top of [`super`] — and it keeps the async edge from ever holding a socket read.
//!
//! # What this deliberately does not check
//!
//! Whether the address is reachable. `netmon` owns the inventory and refuses anything that did
//! not answer a scan, and that check belongs with the data it reads. This relays.
//!
//! ponytail: no authentication on this route, exactly like every other route this process serves
//! on the LAN — see [`super`]. It is a bigger deal here than for a state read, because a terminal
//! is a shell on somebody's switch: when this port stops being LAN-only, this route needs the
//! ticket check *before* the upgrade, not after.

use axum::extract::Query;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::response::{IntoResponse, Response};
use futures_util::{SinkExt, StreamExt};
use std::collections::HashMap;
use std::time::Duration;

/// How long the blocking half waits on its socket before looking for something to send.
const TURN: Duration = Duration::from_millis(50);

/// One frame, in whichever kind it arrived as.
///
/// The distinction is load-bearing in both directions: a device's output is arbitrary bytes and
/// must stay binary, while the SSH credentials frame and `netmon`'s own status lines are text.
/// Collapsing them would either corrupt a telnet negotiation or turn a password into mojibake.
enum Frame {
    Text(String),
    Binary(Vec<u8>),
}

pub async fn route(
    Query(query): Query<HashMap<String, String>>,
    upgrade: WebSocketUpgrade,
) -> Response {
    let Some(target) = query.get("target").cloned() else {
        return (axum::http::StatusCode::BAD_REQUEST, "target is required").into_response();
    };
    let Some(base) = crate::site::agents::find(crate::site::agents::Agent::Network) else {
        return (
            axum::http::StatusCode::SERVICE_UNAVAILABLE,
            "no network monitor was found on this network",
        )
            .into_response();
    };
    upgrade.on_upgrade(move |socket| bridge(socket, base, target))
}

async fn bridge(socket: WebSocket, base: String, target: String) {
    let (mut sink, mut stream) = socket.split();

    // Browser to agent: a std channel, because the thread that drains it is blocking.
    let (to_agent, from_browser) = std::sync::mpsc::channel::<Frame>();
    // Agent to browser: a tokio channel, because the task that drains it is not. Sending into it
    // from a plain thread is fine — `UnboundedSender::send` does not await.
    let (to_browser, mut from_agent) = tokio::sync::mpsc::unbounded_channel::<Frame>();

    let opened = to_browser.clone();
    std::thread::spawn(move || {
        let mut agent = match connect(&base, &target) {
            Ok(agent) => agent,
            Err(e) => {
                let _ = opened.send(Frame::Text(format!("\r\n{e}\r\n")));
                return;
            }
        };

        loop {
            // Anything the person typed since the last turn, first — a keystroke waiting behind
            // a read timeout is a terminal that feels broken.
            loop {
                match from_browser.try_recv() {
                    Ok(frame) => {
                        let message = match frame {
                            Frame::Text(text) => tungstenite::Message::Text(text.into()),
                            Frame::Binary(bytes) => tungstenite::Message::Binary(bytes.into()),
                        };
                        if agent.send(message).is_err() {
                            return;
                        }
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    // The tab is gone. Closing now is what frees the device: a switch that
                    // allows one telnet session at a time stays occupied until this socket
                    // shuts, and a device that has gone quiet would otherwise never trip any
                    // other exit from this loop — the reads just time out forever.
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        let _ = agent.close(None);
                        return;
                    }
                }
            }

            agent.get_mut().set_read_timeout(TURN);
            match agent.read() {
                Ok(tungstenite::Message::Binary(bytes)) => {
                    if to_browser.send(Frame::Binary(bytes.to_vec())).is_err() {
                        return;
                    }
                }
                Ok(tungstenite::Message::Text(text)) => {
                    if to_browser.send(Frame::Text(text.to_string())).is_err() {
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

    // Agent to browser.
    let down = tokio::spawn(async move {
        while let Some(frame) = from_agent.recv().await {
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

    // Browser to agent. Ends when the tab closes, which drops the sender and stops the thread.
    while let Some(Ok(message)) = stream.next().await {
        let frame = match message {
            Message::Binary(bytes) => Frame::Binary(bytes.to_vec()),
            Message::Text(text) => Frame::Text(text.to_string()),
            Message::Close(_) => break,
            _ => continue,
        };
        if to_agent.send(frame).is_err() {
            break;
        }
    }
    drop(to_agent);
    down.abort();
}

/// Open the websocket to `netmon`, carrying this controller's token.
fn connect(
    base: &str,
    target: &str,
) -> Result<tungstenite::WebSocket<crate::transport::Line>, String> {
    let rest = base
        .trim_start_matches("http://")
        .trim_start_matches("https://");
    let (host, port) = match rest.rsplit_once(':') {
        Some((host, port)) => (host.to_string(), port.parse().unwrap_or(7440)),
        None => (rest.to_string(), 7440u16),
    };

    let mut line = crate::transport::Line::connect(&host, port)?;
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
    // The header a browser cannot set. This is the whole reason the relay exists.
    if let Ok(token) = std::env::var("JUNO_NETMON_TOKEN")
        && !token.is_empty()
    {
        request = request.header("Authorization", format!("Bearer {token}"));
    }
    let request = request
        .body(())
        .map_err(|e| format!("building the terminal handshake: {e}"))?;

    tungstenite::client::client_with_config(request, line, None)
        .map(|(socket, _)| socket)
        .map_err(|e| format!("the network monitor refused a terminal: {e}"))
}
