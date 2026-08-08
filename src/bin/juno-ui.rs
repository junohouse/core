//! Serves the configurator, and forwards everything else to a controller.
//!
//! One page: the built React app in `ui/`, which is the installer's tool — rooms, devices,
//! drivers, the floorplan. It lives in this repo because it is versioned with the API it
//! draws; it is served by *this* binary rather than by `junod` because a page server has no
//! business in the process holding the pairing keys. Same repo, different process.
//!
//! The resident-facing screen is not here and never will be; that is **webui**, which ships
//! on its own.
//!
//! # Why the forwarding half exists
//!
//! The configurator asks for `/project`, `/snapshot`, `/drivers` and the rest as **relative**
//! paths, so it works unchanged whether the Vite dev server or this is in front of it.
//! Forwarding rather than pointing it at the controller's own port is what keeps it that way:
//! no build flag for an API base, no CORS, and no second address to get wrong. It is the same
//! job the dev server does in development, which is the point — one shape, both environments.
//!
//! # Why it is not the controller
//!
//! The controller holds the pairing keys and is the thing that must be up. Shipping a CSS
//! change should not restart it, and a static file server has no business in that address
//! space. So: separate process, and nothing here can touch the house except by asking the
//! controller over HTTP like any other client.
//!
//! ```text
//!   JUNO_LISTEN   where to listen             (default 127.0.0.1:7421)
//!   JUNO_CORE     the controller              (default http://127.0.0.1:7420)
//!   JUNO_UI       the configurator build dir  (default ui/dist, like junod's own defaults)
//!   JUNO_CONTROL  where `/` and the app's "Control →" link go — point it at webui
//!                 (default /ui/, which is not a dead end but is not the resident screen)
//! ```
//!
//! ponytail: no TLS, no auth, no caching headers on the app itself. A LAN service in front of
//! a LAN service. Put a real reverse proxy in front of it the day this faces the internet.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use tiny_http::{Header, Request, Response, Server};

/// Bodies we will hold in memory. Generous: `POST /import` carries a whole exported project,
/// drivers bundled in, and the controller's own limit is the one that should refuse it.
const MAX_BODY: usize = 128 * 1024 * 1024;

fn env_or(key: &str, fallback: impl Into<String>) -> String {
    std::env::var(key)
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| fallback.into())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let listen = env_or("JUNO_LISTEN", "127.0.0.1:7421");
    let core = env_or("JUNO_CORE", "http://127.0.0.1:7420")
        .trim_end_matches('/')
        .to_string();
    let configurator = PathBuf::from(env_or("JUNO_UI", "ui/dist"));
    // The configurator's "Control →" link is a built-in `href="/"`, from when the resident
    // screen was served here. It is `webui` now, and where that lives is a deployment's
    // business — so `/` is a redirect, and this is what it points at. Unset, it goes back to
    // the configurator, which is at least not a dead end.
    let control = env_or("JUNO_CONTROL", "/ui/");

    // Said plainly at startup rather than discovered as a blank page: this is an ordinary
    // path that is easy to get wrong, and a missing build is not fatal on its own.
    println!("Juno configurator on http://{listen}/ui  —  forwarding to {core}");
    println!("  \"Control →\" and / go to {control}");
    if !configurator.is_dir() {
        println!(
            "  no build at {} — run `npm run build` in ui/",
            configurator.display()
        );
    }

    let server = Server::http(&listen).map_err(|e| format!("cannot listen on {listen}: {e}"))?;
    for request in server.incoming_requests() {
        let (core, configurator, control) = (core.clone(), configurator.clone(), control.clone());
        // A panic serving one page must not take the rest down with it.
        std::thread::spawn(move || {
            if let Err(e) = handle(request, &core, &configurator, &control) {
                eprintln!("juno-ui: {e}");
            }
        });
    }
    Ok(())
}

fn handle(
    mut request: Request,
    core: &str,
    configurator: &Path,
    control: &str,
) -> std::io::Result<()> {
    let method = request.method().as_str().to_string();
    let target = request.url().to_string();
    let path = target.split(['?', '#']).next().unwrap_or("/").to_string();

    // The app is built with `base: "/ui/"`, so it stays there, and the bare address means the
    // resident screen — see `JUNO_CONTROL`.
    if method == "GET" && (path == "/" || path == "/index.html") {
        return request
            .respond(page(302, Vec::new(), "text/plain").with_header(header("location", control)));
    }

    if method == "GET" && (path == "/ui" || path.starts_with("/ui/")) {
        return match static_file(configurator, &path) {
            Some((body, mime)) => request.respond(page(200, body, mime)),
            None => request.respond(page(
                404,
                format!("no configurator build at {}", configurator.display()).into_bytes(),
                "text/plain; charset=utf-8",
            )),
        };
    }

    // Everything else is the controller's. Read the body first — `respond` consumes the
    // request, and the body has to be in hand before then.
    let mut body = Vec::new();
    request
        .as_reader()
        .take(MAX_BODY as u64 + 1)
        .read_to_end(&mut body)?;
    if body.len() > MAX_BODY {
        return request.respond(page(413, b"body too large".to_vec(), "text/plain"));
    }

    // A held stream — `/events` — has no end to buffer to. Reading it to a `Vec` the way an
    // ordinary reply is read waits for a body that never finishes, so the page gets nothing at
    // all: the whole point of the stream, silently swallowed by the thing in front of it.
    // Recognised by what the controller says it is rather than by path, so anything else that
    // streams later works without this having to be told about it.
    match open(core, &method, &target, &request, body) {
        Ok(mut answer) if answer.mime.starts_with("text/event-stream") => {
            let mut out = request.into_writer();
            write!(
                out,
                "HTTP/1.1 {} OK\r\nContent-Type: {}\r\nCache-Control: no-cache\r\n\
                 Connection: close\r\n\r\n",
                answer.status, answer.mime
            )?;
            out.flush()?;
            relay(&mut answer.body, &mut out);
            Ok(())
        }
        Ok(mut answer) => {
            let mut bytes = Vec::new();
            let read = answer
                .body
                .by_ref()
                .take(MAX_BODY as u64)
                .read_to_end(&mut bytes);
            let response = match read {
                Ok(_) => page(answer.status, bytes, &answer.mime),
                Err(e) => page(
                    502,
                    format!("the controller stopped mid-answer: {e}").into_bytes(),
                    "text/plain; charset=utf-8",
                ),
            };
            request.respond(response)
        }
        // The controller being down is the common case here — it restarts, this does not — so
        // say which address failed rather than just "error".
        Err(e) => request.respond(page(
            502,
            format!("cannot reach the controller at {core}: {e}").into_bytes(),
            "text/plain; charset=utf-8",
        )),
    }
}

/// A reply from the controller, headers read and body not yet touched.
struct Answer {
    status: u16,
    mime: String,
    body: ureq::BodyReader<'static>,
}

/// One request passed through to the controller, answered but not yet read.
///
/// Bytes rather than text on purpose: `/artwork` answers with a JPEG, and a decode-and-reencode
/// in the middle of a proxy turns a channel logo into rubble. A reader rather than a `Vec` so
/// the caller can decide — some answers end and some do not.
fn open(
    core: &str,
    method: &str,
    target: &str,
    request: &Request,
    body: Vec<u8>,
) -> Result<Answer, String> {
    let mut out = ureq::http::Request::builder()
        .method(method)
        .uri(format!("{core}{target}"));
    // Content-type carries through because the controller reads it; hop-by-hop headers and
    // `host` do not, because they describe *this* connection, not the one being made.
    for h in request.headers() {
        let name = h.field.as_str().as_str().to_ascii_lowercase();
        if matches!(
            name.as_str(),
            "content-type" | "accept" | "mcp-protocol-version"
        ) {
            out = out.header(name, h.value.as_str());
        }
    }
    let out = out
        .body(body)
        .map_err(|e| format!("`{target}` is not a usable request: {e}"))?;

    let response = agent().run(out).map_err(|e| e.to_string())?;
    let status = response.status().as_u16();
    let mime = response
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/octet-stream")
        .to_string();
    Ok(Answer {
        status,
        mime,
        body: response.into_body().into_reader(),
    })
}

/// Built once and shared, so the connection to the controller is pooled rather than
/// re-handshaken for every poll of `/snapshot`.
fn agent() -> &'static ureq::Agent {
    static AGENT: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
    AGENT.get_or_init(|| {
        ureq::Agent::new_with_config(
            ureq::Agent::config_builder()
                // A status is something to pass on, not an error to swallow: a 404 from the
                // controller has to reach the page as a 404.
                .http_status_as_error(false)
                .max_redirects(0)
                .max_redirects_will_error(false)
                // Long enough for a driver install or a network scan, which are the slow ones.
                .timeout_recv_response(Some(std::time::Duration::from_secs(120)))
                // No deadline on the body: `/events` is meant to stay open for as long as the
                // screen is. A stalled ordinary reply costs one parked thread, which is the
                // cheaper of the two mistakes.
                .timeout_recv_body(None)
                .user_agent("juno-ui")
                .build(),
        )
    })
}

/// A file out of the configurator build, with the single-page fallback its router needs.
fn static_file(root: &Path, path: &str) -> Option<(Vec<u8>, &'static str)> {
    if !root.is_dir() {
        return None;
    }
    let rel = path.strip_prefix("/ui")?.trim_start_matches('/');
    // A single-page app: anything that is not a real file is the app itself.
    let candidate = root.join(if rel.is_empty() { "index.html" } else { rel });
    let file = if candidate.is_file() {
        candidate
    } else {
        root.join("index.html")
    };

    // Refuse to serve outside the build directory, whatever the request says. Canonicalising
    // both sides is what makes `../` in a URL a 404 rather than a way to read the house file.
    let (Ok(file), Ok(root)) = (file.canonicalize(), root.canonicalize()) else {
        return None;
    };
    if !file.starts_with(&root) {
        return None;
    }

    let mime = match file.extension().and_then(|e| e.to_str()) {
        Some("html") => "text/html; charset=utf-8",
        Some("js") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("webp") => "image/webp",
        Some("woff2") => "font/woff2",
        Some("json") => "application/json",
        _ => "application/octet-stream",
    };
    std::fs::read(file).ok().map(|b| (b, mime))
}

/// Copy a stream through as it arrives, pushing each piece out before waiting for the next.
///
/// By hand rather than with `io::copy`, and the flush is the entire reason. `copy` writes
/// without flushing and the writer underneath buffers, so every event sat in that buffer
/// waiting for a stream that by definition never ends — the page received nothing at all,
/// while everything looked correct from the outside. An event is only delivered once it is
/// pushed.
///
/// Ends when either side goes away, which is the only signal there is: a closed browser tab
/// announces nothing, it just stops accepting writes.
fn relay(from: &mut impl Read, to: &mut impl Write) {
    let mut chunk = [0u8; 1024];
    loop {
        let read = match from.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        if to.write_all(&chunk[..read]).is_err() || to.flush().is_err() {
            break;
        }
    }
}

fn header(name: &str, value: &str) -> Header {
    Header::from_bytes(name, value).expect("a header this module wrote is valid ASCII")
}

fn page(status: u16, body: Vec<u8>, mime: &str) -> Response<std::io::Cursor<Vec<u8>>> {
    Response::from_data(body)
        .with_status_code(status)
        .with_header(header("content-type", mime))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Records what it was asked to do, in order, so a test can tell writing from delivering.
    #[derive(Default)]
    struct Spy {
        log: Vec<String>,
    }

    impl Write for Spy {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.log
                .push(format!("write {}", String::from_utf8_lossy(buf)));
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            self.log.push("flush".into());
            Ok(())
        }
    }

    /// Hands over one piece at a time, the way a held stream does.
    struct Dribble(Vec<&'static [u8]>);

    impl Read for Dribble {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if self.0.is_empty() {
                return Ok(0);
            }
            let piece = self.0.remove(0);
            buf[..piece.len()].copy_from_slice(piece);
            Ok(piece.len())
        }
    }

    /// The bug this exists to prevent, and it is invisible to any test that only looks at the
    /// bytes that eventually arrive: with `io::copy` every one of these was written and none
    /// was flushed, so the whole lot sat in a buffer until a stream that never ends ended.
    /// What matters is that each piece is pushed out *before* the next is waited for.
    #[test]
    fn each_piece_is_delivered_rather_than_buffered() {
        let mut out = Spy::default();
        relay(
            &mut Dribble(vec![b"data: one\n\n", b"data: two\n\n"]),
            &mut out,
        );
        assert_eq!(
            out.log,
            vec![
                "write data: one\n\n".to_string(),
                "flush".to_string(),
                "write data: two\n\n".to_string(),
                "flush".to_string(),
            ],
            "each event must be flushed as it arrives, not left for the end of a stream that \
             has no end"
        );
    }

    /// The guard that stops a URL reading the rest of the disk. `/ui/../../etc/passwd` is the
    /// whole reason `static_file` canonicalises instead of just joining.
    #[test]
    fn a_url_cannot_climb_out_of_the_build_directory() {
        let root = std::env::temp_dir().join("juno-ui-test");
        let _ = std::fs::create_dir_all(root.join("assets"));
        std::fs::write(root.join("index.html"), "<!doctype html>app").unwrap();
        std::fs::write(root.join("assets/app.js"), "console.log(1)").unwrap();
        // Something real, outside the root, that a traversal would be trying to reach.
        std::fs::write(root.parent().unwrap().join("juno-ui-secret"), "sk-1").unwrap();

        let (body, mime) = static_file(&root, "/ui/assets/app.js").expect("a real asset");
        assert_eq!(body, b"console.log(1)");
        assert_eq!(mime, "text/javascript; charset=utf-8");

        // The SPA fallback: an unknown route is the app, not a 404.
        let (body, _) = static_file(&root, "/ui/rooms/kitchen").expect("the app itself");
        assert_eq!(body, b"<!doctype html>app");

        // ...but the fallback must not become a way out of the directory.
        let climb = static_file(&root, "/ui/../juno-ui-secret");
        assert!(
            climb.is_none() || climb.unwrap().0 == b"<!doctype html>app",
            "a traversal must reach the app or nothing, never a file outside the root"
        );
    }
}
