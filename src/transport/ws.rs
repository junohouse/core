//! A websocket held open.
//!
//! A Sonos player publishes its whole household — every group, every volume change, every
//! track — on one long-lived websocket, and it is the only way to hear a speaker somebody
//! changed in the Sonos app.
//!
//! **What this file is and is not.** The protocol is `tungstenite`'s: handshake, masking,
//! fragmentation, ping/pong, the close sequence, and the UTF-8 validation a text frame
//! requires are all things RFC 6455 is fussy about, and hand-rolling them buys nothing but a
//! second implementation to get subtly wrong. What is left here is the Juno shape — framing
//! over [`Line`] so a device inherits [`super::Tls::LOCAL`], and a drain-what-is-waiting read
//! that matches how [`super::Io`] pumps everything else.
//!
//! **Why over `Line` rather than tungstenite's own TLS.** A Sonos player, like every Hue and
//! Caséta bridge here, presents a self-signed certificate no public CA has heard of. Letting
//! that crate open the connection would verify against webpki roots and reject every one of
//! them; handing it a stream we opened keeps the local-device exception in one place.
//!
//! It is not a device protocol, which is the line the architecture draws. What the messages
//! *mean* — that this JSON is a `groupVolume` event and that uuid is the kitchen — stays in
//! the driver, where a vendor's vocabulary belongs.

use super::Line;
use std::time::Duration;
use tungstenite::client::client_with_config;
use tungstenite::error::Error as WsError;
use tungstenite::handshake::HandshakeError;
use tungstenite::handshake::client::generate_key;
use tungstenite::{Message, WebSocket};

/// What a driver asked for, read out of the handshake bytes it sent.
///
/// A driver opens a websocket the same way it opens an event stream: by sending the request
/// it wants made. [`super::Io`] recognizes it and takes over the protocol from there, exactly
/// as [`super::sse::is_stream_request`] does. Doing it this way rather than declaring it in
/// the manifest keeps the vendor's specifics — Sonos's path, its subprotocol, its API key
/// header — in the driver that knows them, and needs no new transport kind and no ABI change.
#[derive(Debug, PartialEq)]
pub struct Handshake {
    pub path: String,
    pub subprotocol: Option<String>,
    /// Everything except the ones tungstenite mints itself.
    pub headers: Vec<(String, String)>,
}

/// Is this an attempt to open a websocket, and if so what kind?
pub fn is_handshake(request: &str) -> Option<Handshake> {
    let mut lines = request.lines();
    let path = lines.next()?.split_whitespace().nth(1)?.to_string();

    let mut subprotocol = None;
    let mut headers = Vec::new();
    let mut upgrading = false;

    for line in lines {
        if line.is_empty() {
            break;
        }
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let (name, value) = (name.trim(), value.trim());
        match name.to_ascii_lowercase().as_str() {
            "upgrade" if value.eq_ignore_ascii_case("websocket") => upgrading = true,
            "sec-websocket-protocol" => subprotocol = Some(value.to_string()),
            // Minted per connection by the handshake itself; carrying a driver's copy across
            // would fail the accept check it exists to satisfy.
            "connection" | "sec-websocket-key" | "sec-websocket-version" | "host" => {}
            _ => headers.push((name.to_string(), value.to_string())),
        }
    }

    upgrading.then_some(Handshake {
        path,
        subprotocol,
        headers,
    })
}

/// One open websocket.
pub struct Ws {
    sock: WebSocket<Line>,
    /// The far end has gone. Kept because a closed socket must stop being read rather than
    /// reporting an error on every pump.
    closed: bool,
}

impl Ws {
    /// Open one, blocking for the handshake.
    ///
    /// `subprotocol` goes out as `Sec-WebSocket-Protocol` — Sonos requires
    /// `v1.api.smartspeaker.audio` and hangs up without it. `headers` are extra lines as
    /// `(name, value)`, which is where an API key goes.
    pub fn connect(
        line: Line,
        host: &str,
        path: &str,
        subprotocol: Option<&str>,
        headers: &[(String, String)],
    ) -> Result<Ws, String> {
        let mut req = tungstenite::http::Request::builder()
            .method("GET")
            .uri(format!("ws://{host}{path}"))
            .header("Host", host)
            .header("Connection", "Upgrade")
            .header("Upgrade", "websocket")
            .header("Sec-WebSocket-Version", "13")
            .header("Sec-WebSocket-Key", generate_key());
        if let Some(p) = subprotocol {
            req = req.header("Sec-WebSocket-Protocol", p);
        }
        for (name, value) in headers {
            req = req.header(name.as_str(), value.as_str());
        }
        let req = req
            .body(())
            .map_err(|e| format!("building handshake: {e}"))?;

        let mut line = line;
        // The handshake is a request and an answer, so it needs a deadline long enough for a
        // round trip — not the drain timeout the pump uses afterwards.
        line.set_read_timeout(super::READ_TIMEOUT);

        let (sock, _response) = client_with_config(req, line, None).map_err(|e| match e {
            // The distinction worth keeping: a device that answered, but not with an upgrade,
            // is misconfigured or is not the thing we think it is. A device that never
            // answered is off or unreachable. They send someone looking in different places.
            HandshakeError::Failure(WsError::Http(r)) => {
                format!("websocket refused: HTTP {}", r.status())
            }
            HandshakeError::Failure(other) => format!("websocket handshake: {other}"),
            // Only reachable on a non-blocking socket, which this never is: the handshake runs
            // with a read deadline long enough for the round trip, set just above.
            HandshakeError::Interrupted(_) => "websocket handshake did not complete".to_string(),
        })?;

        Ok(Ws {
            sock,
            closed: false,
        })
    }

    /// Whether the far end has gone.
    pub fn is_closed(&self) -> bool {
        self.closed
    }

    /// Send one text frame.
    pub fn send(&mut self, text: &str) -> Result<(), String> {
        if self.closed {
            return Err("websocket is closed".into());
        }
        self.sock
            .send(Message::Text(text.into()))
            .map_err(|e| self.note(e, "sending"))
    }

    /// Take whatever whole messages are waiting, up to a short deadline.
    ///
    /// Returns empty when nothing is, which is the same contract as
    /// [`Line::read_available`] and lets [`super::Io`] treat every held-open transport alike.
    /// Pings are answered inside `tungstenite` and never surface here; a close is reported by
    /// [`Self::is_closed`] rather than as a message, because "the speaker went away" is not
    /// something a driver should have to parse out of a payload.
    pub fn read_available(&mut self, wait: Duration) -> Vec<String> {
        let mut out = Vec::new();
        if self.closed {
            return out;
        }
        self.sock.get_mut().set_read_timeout(wait);

        loop {
            match self.sock.read() {
                Ok(Message::Text(t)) => out.push(t.to_string()),
                // Every device here speaks JSON; one that sends it in a binary frame has still
                // said something, and dropping it would look like a dead socket.
                Ok(Message::Binary(b)) => out.push(String::from_utf8_lossy(&b).into_owned()),
                Ok(Message::Close(_)) => {
                    self.closed = true;
                    break;
                }
                // Answered by tungstenite; queued into the same socket and flushed below.
                Ok(Message::Ping(_) | Message::Pong(_) | Message::Frame(_)) => {}
                Err(WsError::Io(e))
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    break; // the deadline, not a failure: nothing more is waiting
                }
                Err(WsError::ConnectionClosed | WsError::AlreadyClosed) => {
                    self.closed = true;
                    break;
                }
                Err(_) => {
                    self.closed = true;
                    break;
                }
            }
            // One pump must not sit here forever on a chatty household.
            if out.len() >= 256 {
                break;
            }
        }

        // Flush whatever reading queued — the pong for a ping, the echo of a close. Without
        // this a quiet connection is dropped by the far end for missing its keepalive.
        if let Err(e) = self.sock.flush() {
            if !matches!(e, WsError::Io(ref io)
                if matches!(io.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut))
            {
                self.closed = true;
            }
        }
        out
    }

    /// Close deliberately, rather than dropping the socket and leaving the far end waiting.
    pub fn close(&mut self) {
        if !self.closed {
            self.sock.close(None).ok();
            self.sock.flush().ok();
            self.closed = true;
        }
    }

    fn note(&mut self, e: WsError, doing: &str) -> String {
        if matches!(e, WsError::ConnectionClosed | WsError::AlreadyClosed) {
            self.closed = true;
        }
        format!("{doing}: {e}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{TcpListener, TcpStream};
    use std::thread;

    /// A real server on a real socket. The point is to exercise the actual handshake and
    /// framing rather than a model of them — a mock would only prove this file agrees with
    /// itself, and the handshake is where a websocket usually goes wrong.
    fn serve(script: impl FnOnce(&mut tungstenite::WebSocket<TcpStream>) + Send + 'static) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut sock = tungstenite::accept(stream).unwrap();
            script(&mut sock);
        });
        port
    }

    fn client(port: u16) -> Ws {
        let line = Line::connect("127.0.0.1", port).unwrap();
        Ws::connect(
            line,
            &format!("127.0.0.1:{port}"),
            "/websocket/api",
            None,
            &[],
        )
        .unwrap()
    }

    #[test]
    fn a_sonos_handshake_is_recognized_and_taken_apart() {
        let h = is_handshake(
            "GET /websocket/api HTTP/1.1\r\n\
             Host: 192.0.2.1:1443\r\n\
             Connection: Upgrade\r\n\
             Upgrade: websocket\r\n\
             Sec-WebSocket-Version: 13\r\n\
             Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
             Sec-WebSocket-Protocol: v1.api.smartspeaker.audio\r\n\
             X-Sonos-Api-Key: abc-123\r\n\r\n",
        )
        .expect("this is a websocket handshake");

        assert_eq!(h.path, "/websocket/api");
        assert_eq!(h.subprotocol.as_deref(), Some("v1.api.smartspeaker.audio"));
        // The driver's key is carried; the per-connection ones are dropped so the handshake
        // can mint its own and still pass its own accept check.
        assert_eq!(
            h.headers,
            vec![("X-Sonos-Api-Key".into(), "abc-123".into())]
        );
    }

    #[test]
    fn an_ordinary_request_is_not_a_handshake() {
        assert_eq!(
            is_handshake("GET /status HTTP/1.1\r\nHost: h\r\n\r\n"),
            None
        );
        assert_eq!(
            is_handshake("GET /eventstream/clip/v2 HTTP/1.1\r\nAccept: text/event-stream\r\n\r\n"),
            None
        );
        assert_eq!(is_handshake("MAIN:VOL 40\r"), None);
    }

    #[test]
    fn a_message_makes_it_across() {
        let port = serve(|sock| {
            sock.send(Message::Text(r#"{"namespace":"groups"}"#.into()))
                .unwrap();
            // Hold the connection open long enough for the client to read.
            thread::sleep(Duration::from_millis(200));
        });

        let mut ws = client(port);
        // The server may not have written yet; the drain is not a synchronisation point.
        let mut seen = Vec::new();
        for _ in 0..40 {
            seen.extend(ws.read_available(Duration::from_millis(50)));
            if !seen.is_empty() {
                break;
            }
        }
        assert_eq!(seen, vec![r#"{"namespace":"groups"}"#]);
    }

    #[test]
    fn several_messages_drain_in_order() {
        let port = serve(|sock| {
            for n in ["one", "two", "three"] {
                sock.send(Message::Text(n.into())).unwrap();
            }
            thread::sleep(Duration::from_millis(200));
        });

        let mut ws = client(port);
        let mut seen: Vec<String> = Vec::new();
        for _ in 0..40 {
            seen.extend(ws.read_available(Duration::from_millis(50)));
            if seen.len() >= 3 {
                break;
            }
        }
        assert_eq!(seen, vec!["one", "two", "three"]);
    }

    #[test]
    fn a_quiet_socket_reports_nothing_rather_than_failing() {
        let port = serve(|_sock| {
            thread::sleep(Duration::from_millis(300));
        });

        let mut ws = client(port);
        assert!(ws.read_available(Duration::from_millis(20)).is_empty());
        assert!(!ws.is_closed(), "quiet is not closed");
    }

    #[test]
    fn what_the_client_sends_arrives_as_text() {
        let (tx, rx) = std::sync::mpsc::channel();
        let port = serve(move |sock| {
            if let Ok(Message::Text(t)) = sock.read() {
                tx.send(t.to_string()).ok();
            }
        });

        let mut ws = client(port);
        ws.send(r#"{"cmd":"play"}"#).unwrap();
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)).unwrap(),
            r#"{"cmd":"play"}"#
        );
    }

    /// The far end going away has to be visible without a driver parsing it out of a payload.
    #[test]
    fn a_close_is_reported_as_closed_and_not_as_a_message() {
        let port = serve(|sock| {
            sock.close(None).ok();
            sock.flush().ok();
            thread::sleep(Duration::from_millis(200));
        });

        let mut ws = client(port);
        let mut msgs = Vec::new();
        for _ in 0..40 {
            msgs.extend(ws.read_available(Duration::from_millis(50)));
            if ws.is_closed() {
                break;
            }
        }
        assert!(ws.is_closed());
        assert!(msgs.is_empty(), "a close is not a message");
        assert!(
            ws.send("anything").is_err(),
            "and nothing goes out after it"
        );
    }

    /// Something that answers, but not with an upgrade, is a different problem from something
    /// that does not answer at all — and the error has to say which.
    #[test]
    fn a_plain_http_answer_is_refused_with_its_status() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            use std::io::{Read, Write};
            let mut buf = [0u8; 1024];
            stream.read(&mut buf).ok();
            stream
                .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n")
                .ok();
            thread::sleep(Duration::from_millis(100));
        });

        let line = Line::connect("127.0.0.1", port).unwrap();
        let err = match Ws::connect(line, &format!("127.0.0.1:{port}"), "/", None, &[]) {
            Err(e) => e,
            Ok(_) => panic!("404 is not an upgrade"),
        };
        assert!(
            err.contains("404"),
            "the status belongs in the message: {err}"
        );
    }
}
