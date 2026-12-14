//! HTTP and HTTPS, both directions of the boundary.
//!
//! [`ureq`] speaks the protocol — blocking, rustls, no async runtime, which is the same shape
//! the rest of this module already had. What is left here is the two decisions a general HTTP
//! client cannot make for us:
//!
//! - **Which certificates to trust.** A LAN device presents one it issued to itself, so a bare
//!   IP or Tailscale MagicDNS device name is talked to by an agent that does not verify;
//!   other hostnames are verified against the public roots. See [`super::tls`] for why that
//!   is the only workable reading.
//! - **What is not actually HTTP.** A `hap://` pseudo-URL means HomeKit, and is handed to
//!   [`super::hap`] rather than put on the wire.
//!
//! Three entry points, because the callers want different things back:
//!
//! - [`Http::request`] is what a driver's `HostCall::Http` becomes. Its shared agent keeps LAN
//!   connections warm, which matters for a group command that sends several requests to one
//!   bridge.
//! - [`Http::fetch_url`] is what the controller uses to reach the driver registry: verified,
//!   redirects followed, and patient enough for a package over home broadband.
//! - [`Http::fetch_binary`] is the third case — plain HTTP, kept as bytes, for LAN devices
//!   serving artwork.

use super::{CONNECT_TIMEOUT, READ_TIMEOUT};
use crate::driver::host::HttpRequest;
use std::io::Read;
use std::sync::OnceLock;
use std::time::Duration;

#[derive(Default)]
pub struct HttpResponse {
    pub status: u16,
    pub body: String,
    /// The same answer undecoded, for a request that asked for bytes. Empty otherwise —
    /// keeping both would double every artwork-sized body in memory for nobody.
    pub bytes: Vec<u8>,
    /// What the device sent back, in the order it sent them and with the names lowercased.
    ///
    /// A list rather than a map because `Set-Cookie` is legitimately repeated, and a map would
    /// silently keep one of them — which is the header a driver is most likely to be here for.
    ///
    /// Empty from the pseudo-URL transports (`hap://`, and anything else that is not HTTP on
    /// the wire): there is no header section to report, and inventing one would be a lie a
    /// driver could not tell apart from a device that sent none.
    pub headers: Vec<(String, String)>,
}

pub struct Http;

/// The largest body we will hold in memory.
///
/// Sized for what actually arrives: a driver package is around a megabyte, and a project
/// exported with its drivers bundled in is a few tens. ureq defaults to 10 MB and *truncates*
/// at it rather than failing, which the second of those would meet silently.
const MAX_BODY: u64 = 128 * 1024 * 1024;

/// A registry download is on the internet, behind a CDN, over someone's home broadband. The
/// six seconds a LAN device gets is not enough, and a total cap rather than a per-read one
/// means a stalled transfer ends rather than hanging the installer.
const DOWNLOAD_HEADERS: Duration = Duration::from_secs(60);
const DOWNLOAD_BODY: Duration = Duration::from_secs(300);

/// One agent per certificate policy, built once and shared — an agent owns the connection
/// pool, so building one per request would throw the pooling away.
fn build(accept_any_cert: bool, headers: Duration, body: Duration, redirects: u32) -> ureq::Agent {
    ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .timeout_connect(Some(CONNECT_TIMEOUT))
            .timeout_recv_response(Some(headers))
            .timeout_recv_body(Some(body))
            .max_redirects(redirects)
            // A redirect we will not follow is an answer to report, and so is a 404: every
            // caller here reads the status itself and a driver is expected to handle its own.
            .max_redirects_will_error(false)
            .http_status_as_error(false)
            .user_agent("juno-controller")
            .tls_config(
                ureq::tls::TlsConfig::builder()
                    .disable_verification(accept_any_cert)
                    .build(),
            )
            .build(),
    )
}

/// The agent for talking to a device: short deadlines, no redirects, and the certificate
/// policy that host's address implies.
fn device(host: &str) -> &'static ureq::Agent {
    static VERIFIED: OnceLock<ureq::Agent> = OnceLock::new();
    static LOCAL: OnceLock<ureq::Agent> = OnceLock::new();
    if super::tls::is_local_device(host) {
        LOCAL.get_or_init(|| build(true, READ_TIMEOUT, READ_TIMEOUT, 0))
    } else {
        VERIFIED.get_or_init(|| build(false, READ_TIMEOUT, READ_TIMEOUT, 0))
    }
}

/// Plain-HTTP binary protocols have one extra compatibility constraint: a few embedded HTTP
/// parsers treat `Content-Length` as case-sensitive. HTTP says header names are not, and ureq 3
/// therefore writes them in lowercase; ureq 2 retained the conventional spelling those devices
/// require. Keep this agent deliberately HTTP-only and narrowly behind `HttpRequest::binary`.
fn binary_device() -> &'static ureq_legacy::Agent {
    static AGENT: OnceLock<ureq_legacy::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        ureq_legacy::AgentBuilder::new()
            .timeout_connect(CONNECT_TIMEOUT)
            .timeout_read(READ_TIMEOUT)
            .timeout_write(READ_TIMEOUT)
            .redirects(0)
            .user_agent("juno-controller")
            .build()
    })
}

/// The agent for reaching the registry. Always verified — the registry is on the internet —
/// and it follows redirects, because a release asset URL always lands on a CDN and a fetcher
/// that stopped at the redirect would hand the installer the redirect page as if it were a
/// driver. Few enough hops that a loop ends rather than spinning.
fn registry() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| build(false, DOWNLOAD_HEADERS, DOWNLOAD_BODY, 5))
}

/// The host in a URL we are willing to talk to, or why we are not.
fn host_of(url: &str) -> Result<String, String> {
    let uri: ureq::http::Uri = url
        .parse()
        .map_err(|_| format!("`{url}` is not a usable URL"))?;
    match uri.scheme_str() {
        Some("http" | "https") => Ok(uri.host().unwrap_or_default().to_string()),
        _ => Err(format!("`{url}` is not an http(s):// URL")),
    }
}

impl Http {
    /// Perform one request. Returns the status and body, or why it could not.
    pub fn request(req: &HttpRequest) -> Result<HttpResponse, String> {
        let url = req.url.trim();
        // HomeKit. Same idea as LEAP: not HTTP on the wire, so the pseudo-URL is what tells us
        // to hand it to a transport that knows the protocol. See `crate::transport::hap`.
        if let Some(rest) = url.strip_prefix("hap-pair://") {
            return crate::transport::hap::pair(rest, req);
        }
        if let Some(rest) = url.strip_prefix("hap://") {
            return crate::transport::hap::request(rest, req);
        }

        let host = host_of(url)?;
        let mut build = ureq::http::Request::builder()
            .method(req.method.to_uppercase().as_str())
            .uri(url);
        for (k, v) in &req.headers {
            build = build.header(k, v);
        }
        // `body_bytes` wins where it is set — see `HttpRequest::body_bytes` for why the two are
        // separate fields rather than one field and a flag.
        let outgoing: Vec<u8> = if req.body_bytes.is_empty() {
            req.body.clone().unwrap_or_default().into_bytes()
        } else {
            req.body_bytes.clone()
        };

        // KLAP and similar device protocols are binary over ordinary HTTP. Some firmware rejects
        // ureq 3's valid lowercase `content-length` before it even reaches authentication, so use
        // the serializer that emits conventional HTTP/1 spelling for this one transport shape.
        if req.binary && url.starts_with("http://") {
            let method = req.method.to_uppercase();
            let mut request = binary_device().request(&method, url);
            for (name, value) in &req.headers {
                request = request.set(name, value);
            }
            let result = if outgoing.is_empty() {
                request.call()
            } else {
                request.send_bytes(&outgoing)
            };
            let response = match result {
                Ok(response) | Err(ureq_legacy::Error::Status(_, response)) => response,
                Err(error) => return Err(format!("{url}: {error}")),
            };
            let status = response.status();
            let mut headers = Vec::new();
            for name in response.headers_names() {
                for value in response.all(&name) {
                    headers.push((name.to_ascii_lowercase(), value.to_string()));
                }
            }
            let mut bytes = Vec::new();
            response
                .into_reader()
                .take(MAX_BODY + 1)
                .read_to_end(&mut bytes)
                .map_err(|error| format!("reading from {url}: {error}"))?;
            if bytes.len() as u64 > MAX_BODY {
                return Err(format!(
                    "reading from {url}: response exceeded {MAX_BODY} bytes"
                ));
            }
            return Ok(HttpResponse {
                status,
                body: String::new(),
                bytes,
                headers,
            });
        }
        let request = build
            .body(outgoing)
            .map_err(|e| format!("`{url}` is not a usable request: {e}"))?;

        let mut response = device(&host)
            .run(request)
            .map_err(|e| format!("{url}: {e}"))?;
        let status = response.status().as_u16();
        // Read before the body: `body_mut()` borrows the response, and the headers are half of
        // what a binary caller came for.
        let headers = response
            .headers()
            .iter()
            .filter_map(|(name, value)| {
                Some((
                    name.as_str().to_ascii_lowercase(),
                    value.to_str().ok()?.to_string(),
                ))
            })
            .collect();

        // Bytes or text, never both. A driver that asked for one has no use for the other, and
        // a ciphertext run through the lossy decode below comes back as rubble.
        if req.binary {
            let bytes = response
                .body_mut()
                .with_config()
                .limit(MAX_BODY)
                .read_to_vec()
                .map_err(|e| format!("reading from {url}: {e}"))?;
            return Ok(HttpResponse {
                status,
                body: String::new(),
                bytes,
                headers,
            });
        }

        // Lossy because a driver's contract is a `String` and half a body is more use to it
        // than an error — the same thing `from_utf8_lossy` did here before.
        let body = response
            .body_mut()
            .with_config()
            .limit(MAX_BODY)
            .lossy_utf8(true)
            .read_to_string()
            .map_err(|e| format!("reading from {url}: {e}"))?;

        Ok(HttpResponse {
            status,
            body,
            bytes: Vec::new(),
            headers,
        })
    }

    /// Fetch a URL over TLS, following redirects, and return the body.
    pub fn fetch_url(url: &str) -> Result<Vec<u8>, String> {
        Self::fetch_url_with(url, &[])
    }

    /// The same, with request headers — what a private GitHub repository's release needs.
    ///
    /// Header *values* never reach an error: one of them is a token, and every error here ends
    /// up in a log line or a toast. An `Authorization` header is not carried across a redirect
    /// either — ureq's default, and the one that matters, because a release asset redirects to
    /// a signed URL on another host that must never see the token.
    pub fn fetch_url_with(url: &str, headers: &[(String, String)]) -> Result<Vec<u8>, String> {
        let url = url.trim();
        // Parsed for the error message rather than the host: this always goes out verified.
        host_of(url)?;
        let mut request = registry().get(url);
        for (name, value) in headers {
            request = request.header(name.as_str(), value.as_str());
        }
        let mut response = request
            .call()
            .map_err(|e| format!("{url}: {e}"))?;
        let status = response.status().as_u16();
        if status != 200 {
            return Err(format!("{url} returned HTTP {status}"));
        }
        response
            .body_mut()
            .with_config()
            .limit(MAX_BODY)
            .read_to_vec()
            .map_err(|e| format!("reading from {url}: {e}"))
    }

    /// Fetch something that is not text: artwork, a thumbnail, an icon.
    ///
    /// [`Http::request`] exists for drivers, which parse what they get as a string — running a
    /// PNG through a lossy UTF-8 decode replaces every byte it dislikes and hands back rubble.
    /// So this is the same conversation kept as bytes, and it deliberately speaks only plain
    /// HTTP: the things that serve artwork are devices on the LAN, and the callers that need
    /// TLS, LEAP, or HomeKit are drivers, which use `request`.
    pub fn fetch_binary(url: &str) -> Result<(u16, String, Vec<u8>), String> {
        Self::fetch_binary_as(url, None)
    }

    /// The same, signed in: `authorization` is the whole header value, `Basic …`. For a camera,
    /// whose login is a device property the controller holds — see `house::camera`.
    pub fn fetch_binary_as(
        url: &str,
        authorization: Option<&str>,
    ) -> Result<(u16, String, Vec<u8>), String> {
        let url = url.trim();
        let host = match url.strip_prefix("http://") {
            Some(_) => host_of(url)?,
            None => return Err(format!("`{url}` is not an http:// URL")),
        };
        Self::binary(url, device(&host), authorization)
    }

    /// The same, for artwork that is published rather than served by a device: an app catalog
    /// entry's logo. Verified TLS and no host exception, exactly like [`Self::fetch_url`] —
    /// [`Self::fetch_binary`]'s agent is the one that tolerates a device's self-signed
    /// certificate, and tolerating one from the open internet is a different thing entirely.
    pub fn fetch_published_binary(url: &str) -> Result<(u16, String, Vec<u8>), String> {
        let url = url.trim();
        if !url.starts_with("https://") {
            return Err(format!("`{url}` is not an https:// URL"));
        }
        host_of(url)?;
        Self::binary(url, registry(), None)
    }

    fn binary(
        url: &str,
        agent: &ureq::Agent,
        authorization: Option<&str>,
    ) -> Result<(u16, String, Vec<u8>), String> {
        let mut request = agent.get(url);
        if let Some(authorization) = authorization {
            request = request.header("authorization", authorization);
        }
        let mut response = request.call().map_err(|e| format!("{url}: {e}"))?;
        let status = response.status().as_u16();
        let mime = response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("application/octet-stream")
            .to_string();
        let bytes = response
            .body_mut()
            .with_config()
            .limit(MAX_BODY)
            .read_to_vec()
            .map_err(|e| format!("reading from {url}: {e}"))?;

        Ok((status, mime, bytes))
    }

    /// One hop of a reverse proxy: forward a request to a device and hand back everything it
    /// said, headers included.
    ///
    /// The other three entry points here all throw the response headers away, because a driver
    /// wants a body and a status. A proxy cannot: `Content-Type`, `Location`, `Set-Cookie` and
    /// `WWW-Authenticate` are the difference between a device's login page working in a browser
    /// and a blank tab.
    ///
    /// It inherits [`device`]'s certificate policy, which is the whole reason this lives here
    /// rather than in `site::link`. Legacy hardware serves its own web UI over TLS with a
    /// certificate it issued to itself in 2014 — no CA has heard of it and no CA ever will —
    /// and a proxy that verified would refuse every device it exists to reach. What vouches for
    /// the address is that it answered a scan on the customer's own LAN and appears in the
    /// inventory; see `site::network`.
    pub fn proxy(
        method: &str,
        url: &str,
        headers: &[(String, String)],
        body: &[u8],
    ) -> Result<(u16, Vec<(String, String)>, Vec<u8>), String> {
        let host = host_of(url)?;
        let mut build = ureq::http::Request::builder()
            .method(method.to_uppercase().as_str())
            .uri(url);
        for (name, value) in headers {
            build = build.header(name, value);
        }
        let request = build
            .header("connection", "close")
            .body(body.to_vec())
            .map_err(|e| format!("`{url}` is not a usable request: {e}"))?;

        let mut response = device(&host)
            .run(request)
            .map_err(|e| format!("{url}: {e}"))?;
        let status = response.status().as_u16();
        let out = response
            .headers()
            .iter()
            .filter_map(|(name, value)| {
                let name = name.as_str().to_ascii_lowercase();
                // Hop-by-hop headers describe *this* connection, not the message. Forwarding
                // `content-length` alongside a body the far end will re-frame, or `connection:
                // keep-alive` onto a connection that is about to close, is how a proxied page
                // arrives truncated.
                if matches!(
                    name.as_str(),
                    "connection"
                        | "content-length"
                        | "keep-alive"
                        | "transfer-encoding"
                        | "upgrade"
                        | "proxy-authenticate"
                        | "proxy-authorization"
                        | "te"
                        | "trailer"
                ) {
                    return None;
                }
                Some((name, value.to_str().ok()?.to_string()))
            })
            .collect();
        let bytes = response
            .body_mut()
            .with_config()
            .limit(MAX_BODY)
            .read_to_vec()
            .map_err(|e| format!("reading from {url}: {e}"))?;
        Ok((status, out, bytes))
    }
}

/// Reassemble a `Transfer-Encoding: chunked` body.
///
/// Still hand-rolled because the one caller left is inside a HomeKit session: those bytes come
/// out of ChaCha20, not off a socket, so no HTTP client is in a position to unchunk them.
pub(crate) fn dechunk(body: &str) -> String {
    match dechunk_bytes(body.as_bytes()) {
        Ok(out) if !out.is_empty() => String::from_utf8_lossy(&out).into_owned(),
        _ => body.to_string(),
    }
}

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

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::{TcpListener, TcpStream};

    fn read_request(reader: &mut BufReader<TcpStream>) -> bool {
        let mut saw_request = false;
        loop {
            let mut line = String::new();
            match reader.read_line(&mut line) {
                Ok(0) | Err(_) => return false,
                Ok(_) if line == "\r\n" || line == "\n" => return saw_request,
                Ok(_) => saw_request = true,
            }
        }
    }

    fn answer(reader: &mut BufReader<TcpStream>) {
        reader
            .get_mut()
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: keep-alive\r\n\r\nok")
            .unwrap();
    }

    #[test]
    fn driver_requests_reuse_a_device_connection() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut first = BufReader::new(stream);
            assert!(read_request(&mut first));
            answer(&mut first);

            if read_request(&mut first) {
                answer(&mut first);
                return 1;
            }

            // Keep the failure readable instead of leaving the second client request waiting:
            // if the first connection was closed, accept and answer the replacement too.
            let (stream, _) = listener.accept().unwrap();
            let mut second = BufReader::new(stream);
            assert!(read_request(&mut second));
            answer(&mut second);
            2
        });

        let request = HttpRequest::new("GET", format!("http://127.0.0.1:{port}/state"));
        assert_eq!(Http::request(&request).unwrap().body, "ok");
        assert_eq!(Http::request(&request).unwrap().body, "ok");
        assert_eq!(
            server.join().unwrap(),
            1,
            "the second request opened another TCP connection"
        );
    }

    /// The HomeKit path this is now the only user of: an accessory's reply arrives decrypted
    /// and chunked, and a half-parsed JSON body reads as a device that answered nonsense.
    #[test]
    fn chunked_bodies_reassemble_including_binary() {
        let body = b"5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n";
        assert_eq!(dechunk_bytes(body).unwrap(), b"hello world");

        // NUL and 0x0D/0x0A inside the payload must survive, and a length-driven parser is
        // exactly what makes that work where a text scan would not.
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

    /// The one decision this module still makes for itself, and the one that would be quiet
    /// and dangerous if it went the wrong way: only device addresses may reach the agent that
    /// accepts a self-signed certificate. Tailscale MagicDNS names are private device routes;
    /// ordinary public hostnames are not.
    #[test]
    fn only_a_device_address_gets_the_unverified_agent() {
        assert!(std::ptr::eq(device("192.168.1.4"), device("10.0.0.9")));
        assert!(std::ptr::eq(
            device("hue-proxy.example-tailnet.ts.net"),
            device("192.168.1.4")
        ));
        assert!(std::ptr::eq(device("api.ecobee.com"), device("github.com")));
        assert!(!std::ptr::eq(
            device("hue-proxy.example-tailnet.ts.net"),
            device("api.ecobee.com")
        ));
    }

    #[test]
    fn a_url_that_is_not_http_is_refused_before_any_socket_is_opened() {
        assert!(host_of("ftp://example.com/x").is_err());
        assert!(host_of("not a url").is_err());
        assert_eq!(
            host_of("https://example.com:8443/x").unwrap(),
            "example.com"
        );
    }

    /// The driver-facing path, end to end against a socket.
    ///
    /// Everything a driver sets has to survive to the wire — a Hue `PUT` sent as a `GET`, or a
    /// body dropped, fails as "the bridge ignored me", which is a long afternoon. So the
    /// stand-in device echoes back the request it was given and the assertions are on that.
    #[test]
    fn a_drivers_request_reaches_the_device_intact_and_its_answer_comes_back() {
        use std::io::{Read, Write};

        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a free port");
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let mut seen = Vec::new();
            let mut buf = [0u8; 1024];
            // Read until the body is in: `Connection: close` is ours, not the device's, so
            // reading to EOF here would wait for a peer that is waiting for us.
            while !seen.windows(4).any(|w| w == b"true") {
                match sock.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => seen.extend_from_slice(&buf[..n]),
                    Err(_) => break,
                }
            }
            let echo = String::from_utf8_lossy(&seen).replace('\r', "");
            let _ = sock.write_all(
                format!(
                    "HTTP/1.1 207 Multi-Status\r\nContent-Length: {}\r\n\r\n{echo}",
                    echo.len()
                )
                .as_bytes(),
            );
        });

        let response = Http::request(&HttpRequest {
            url: format!("http://127.0.0.1:{port}/api/key/lights/3/state"),
            method: "put".into(),
            headers: vec![("x-juno-test".into(), "kitchen".into())],
            body: Some("{\"on\":true}".into()),
            ..Default::default()
        })
        .expect("the device answers");

        // The status is reported, not turned into an error — a driver reads its own.
        assert_eq!(response.status, 207);
        assert!(
            response
                .body
                .starts_with("PUT /api/key/lights/3/state HTTP/1.1"),
            "method and path must reach the device: {:?}",
            response.body
        );
        assert!(
            response.body.contains("x-juno-test: kitchen"),
            "a driver's headers must reach the device: {:?}",
            response.body
        );
        assert!(
            response.body.ends_with("{\"on\":true}"),
            "the body must reach the device: {:?}",
            response.body
        );
        // Headers reach a driver now, and they always did reach *us* — this is the half that
        // used to be thrown away here.
        assert!(
            response
                .headers
                .iter()
                .any(|(k, v)| k == "content-length" && !v.is_empty()),
            "the device's headers must come back: {:?}",
            response.headers
        );
        assert!(response.bytes.is_empty(), "a text request answers as text");
    }

    /// The binary path: a body that is not text, and the header that carries a session.
    ///
    /// Both halves in one test because a protocol that needs one needs the other — KLAP, which
    /// is what forced this, sends raw seeds and is handed its session id in `Set-Cookie`. Sent
    /// down the text path the body arrives with every byte above 0x7F replaced and the cookie
    /// never arrives at all, and neither is detectable by the driver afterwards.
    #[test]
    fn a_binary_request_keeps_its_bytes_and_brings_the_headers_back() {
        use std::io::{Read, Write};

        // Deliberately not valid UTF-8: this is what a seed or a ciphertext looks like, and it
        // is exactly what a lossy decode destroys.
        let seed: Vec<u8> = vec![0x00, 0xFF, 0x80, 0x01, 0xFE, 0x7F];
        let sent = seed.clone();

        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a free port");
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let mut seen = Vec::new();
            let mut buf = [0u8; 1024];
            loop {
                let end = seen
                    .windows(4)
                    .position(|w| w == b"\r\n\r\n")
                    .map(|i| i + 4);
                if end.is_some_and(|e| seen.len() >= e + sent.len()) {
                    break;
                }
                match sock.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => seen.extend_from_slice(&buf[..n]),
                    Err(_) => break,
                }
            }
            let body_at = seen.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
            let prelude = std::str::from_utf8(&seen[..body_at]).unwrap();
            assert!(
                prelude.contains("\r\nContent-Length: 6\r\n"),
                "binary device firmware can require conventional HTTP/1 header spelling: {prelude:?}"
            );
            assert!(!prelude.contains("\r\ncontent-length:"));
            // Echo the body back, so what the device received is what the assertions read.
            let body = &seen[body_at..];
            let mut out = format!(
                "HTTP/1.1 200 OK\r\nSet-Cookie: TP_SESSIONID=ABC123;TIMEOUT=1440\r\n\
                 Content-Length: {}\r\n\r\n",
                body.len()
            )
            .into_bytes();
            out.extend_from_slice(body);
            let _ = sock.write_all(&out);
        });

        let response = Http::request(
            &HttpRequest::new("POST", format!("http://127.0.0.1:{port}/app/handshake1"))
                .bytes(seed.clone()),
        )
        .expect("the device answers");

        assert_eq!(response.status, 200);
        assert_eq!(
            response.bytes, seed,
            "the bytes must survive both directions"
        );
        assert!(
            response.body.is_empty(),
            "a binary request answers in bytes and not both ways"
        );
        assert_eq!(
            response
                .headers
                .iter()
                .find(|(k, _)| k == "set-cookie")
                .map(|(_, v)| v.as_str()),
            Some("TP_SESSIONID=ABC123;TIMEOUT=1440"),
            "the session id lives in a header, so a driver has to be able to see it"
        );
    }
}
