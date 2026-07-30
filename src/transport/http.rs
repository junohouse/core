//! HTTP and HTTPS, both directions of the boundary.
//!
//! Two fetchers, deliberately, because they answer different questions:
//!
//! - [`Http::request`] is what a driver's `HostCall::Http` becomes. It also recognises the
//!   pseudo-URLs that mean "this is not HTTP at all" and hands those to [`super::leap`] or
//!   [`super::hap`].
//! - [`Http::fetch_url`] is what the controller itself uses to reach the driver registry:
//!   TLS verified against the public roots, redirects followed, chunked bodies reassembled.
//!   [`Http::fetch_binary`] is the third case — plain HTTP, for LAN devices serving artwork.

use super::{CONNECT_TIMEOUT, READ_TIMEOUT, Tls, connect_tcp};
use crate::driver::host::HttpRequest;
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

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
            return super::leap::request(rest, req, true);
        }
        if let Some(rest) = url.strip_prefix("leap://") {
            return super::leap::request(rest, req, false);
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

}

pub(crate) fn dechunk(body: &str) -> String {
    match dechunk_bytes(body.as_bytes()) {
        Ok(out) if !out.is_empty() => String::from_utf8_lossy(&out).into_owned(),
        _ => body.to_string(),
    }
}

/// A connection held open — Caséta's integration port, a Denon's telnet port, and a Caséta
/// LEAP bridge's mutual-TLS port all push unsolicited status, so the socket has to stay up to
/// hear a wall switch. Plain and TLS variants share the same send/read_available contract so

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

#[cfg(test)]
mod tests {
    use super::*;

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
}
