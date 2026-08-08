//! Server-sent events, framed once here rather than in every driver.
//!
//! A Hue bridge publishes every light in the house on one long-lived `text/event-stream`, and
//! it is the only way to hear a bulb somebody changed in the Hue app or at a wall switch. The
//! socket is [`super::Line`]'s job; turning the bytes that arrive on it into whole events is
//! this file's.
//!
//! **Why core owns this and a driver does not.** Reads land wherever the network cuts them: a
//! frame arrives in three pieces, or two frames arrive together, and the split moves every
//! time. A driver handed raw chunks would have to buffer, hunt for the blank line that ends an
//! event, skip the HTTP response headers the stream opens with, and drop the keep-alive
//! comments — and every driver that speaks SSE would carry its own copy of that, each wrong in
//! a different way. The same argument that keeps the HTTP client in core keeps this here: one
//! implementation, one place to fix it.
//!
//! It is not a device protocol, which is the line the architecture actually draws. What the
//! events *mean* — that this rid is that bulb and `dimming.brightness` is a level — stays in
//! the driver, where a vendor's vocabulary belongs.
//!
//! ```text
//! HTTP/1.1 200 OK                     ← the headers, read once and dropped
//! Content-Type: text/event-stream
//!                                     ← blank line: the stream starts here
//! : hi                                ← a comment. Keep-alive, not an event
//!
//! id: 1756...
//! data: [{"type":"update", …}]        ← this is what the driver gets
//!
//! ```

/// Reassembles one connection's event stream.
///
/// Fed whatever [`super::Line::read_available`] returned, hands back only whole events. Holds a
/// partial event until the rest of it turns up.
#[derive(Debug, Default)]
pub struct Sse {
    buf: String,
    /// The response headers are still going past.
    headers_done: bool,
    /// The other end really did answer with an event stream.
    event_stream: bool,
    /// The headers said something other than `text/event-stream`, so this is not a stream and
    /// never will be. Remembered so the bytes are handed on untouched rather than swallowed.
    refused: bool,
}

/// The blank line that ends an event. A server may use either ending, and a proxy in between
/// may rewrite them, so both are understood.
fn split_event(buf: &str) -> Option<(String, usize)> {
    let (at, len) = match (buf.find("\r\n\r\n"), buf.find("\n\n")) {
        (Some(a), Some(b)) if a <= b => (a, 4),
        (Some(a), None) => (a, 4),
        (_, Some(b)) => (b, 2),
        (None, None) => return None,
    };
    Some((buf[..at].to_string(), at + len))
}

impl Sse {
    pub fn new() -> Sse {
        Sse::default()
    }

    /// Whether the far end confirmed an event stream. False until the headers have been read.
    pub fn is_event_stream(&self) -> bool {
        self.event_stream
    }

    /// Whether this turned out not to be a stream at all.
    pub fn refused(&self) -> bool {
        self.refused
    }

    /// Feed what just arrived; take away whole events.
    ///
    /// Each returned string is the joined `data:` payload of one event — for Hue, a JSON array.
    /// Comments, `id:` and `event:` lines are dropped: a keep-alive is the server saying the
    /// socket is still there, and delivering it as an event would have every driver in the
    /// house parse a colon.
    pub fn feed(&mut self, chunk: &str) -> Vec<String> {
        if self.refused {
            return Vec::new();
        }
        self.buf.push_str(chunk);

        if !self.headers_done {
            let Some((headers, rest)) = split_event(&self.buf) else {
                return Vec::new(); // still mid-headers
            };
            self.event_stream = headers
                .to_ascii_lowercase()
                .contains("text/event-stream");
            self.headers_done = true;
            if !self.event_stream {
                // Not a stream. Say so once and stop touching the bytes.
                self.refused = true;
                self.buf.clear();
                return Vec::new();
            }
            self.buf = self.buf[rest..].to_string();
        }

        let mut out = Vec::new();
        while let Some((block, rest)) = split_event(&self.buf) {
            self.buf = self.buf[rest..].to_string();
            let data: Vec<&str> = block
                .lines()
                .filter_map(|l| l.strip_prefix("data:"))
                .map(str::trim)
                .collect();
            if !data.is_empty() {
                out.push(data.join("\n"));
            }
        }
        out
    }
}

/// The request that opens a stream, as raw bytes for a held-open socket.
///
/// Written by hand rather than through the HTTP client because that client answers and hangs
/// up, which is the one thing a stream must not do.
pub fn open_request(host: &str, path: &str, headers: &[(String, String)]) -> String {
    let mut req = format!(
        "GET {path} HTTP/1.1\r\nHost: {host}\r\nAccept: text/event-stream\r\nCache-Control: no-cache\r\n"
    );
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    // No `Connection: keep-alive` — HTTP/1.1 is keep-alive already, and a bridge that sees the
    // header from a client that then hangs up has been observed to hold the slot open.
    req.push_str("\r\n");
    req
}

/// Does this look like a driver asking for an event stream?
///
/// The trigger for framing, and deliberately narrow: only a request that says so gets its bytes
/// reassembled. A Denon's telnet and a Caséta's LEAP go past untouched, which is what keeps
/// this from becoming a thing every held-open connection has to survive.
pub fn is_stream_request(data: &str) -> bool {
    data.starts_with("GET ") && data.to_ascii_lowercase().contains("text/event-stream")
}
