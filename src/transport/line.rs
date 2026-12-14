//! A connection held open.
//!
//! Caseta's integration port, a Denon's telnet port, and a Caseta LEAP bridge's mutual-TLS
//! port all push unsolicited status, so the socket has to stay up to hear a wall switch. The
//! plain and TLS variants share one send/read_available contract, so nothing above this needs
//! to know which one a device uses.
//!
//! A UDP control port fits the same contract: one socket per device, connected to its address,
//! so `send` is one datagram and every datagram back reads like a line.

use super::{READ_TIMEOUT, Tls, connect_tcp};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs, UdpSocket};
use std::time::Duration;

pub enum Line {
    Plain(TcpStream),
    Tls(Tls),
    Udp(UdpSocket),
}

impl Line {
    pub fn connect(host: &str, port: u16) -> Result<Line, String> {
        let stream = connect_tcp(host, port)?;
        stream.set_read_timeout(Some(READ_TIMEOUT)).ok();
        Ok(Line::Plain(stream))
    }

    /// A datagram socket of this device's own, bound to an ephemeral port and connected to
    /// `host:port` — so it hears only that device, which answers to the port it was sent from.
    pub fn connect_udp(host: &str, port: u16) -> Result<Line, String> {
        let addr = (host, port)
            .to_socket_addrs()
            .map_err(|e| format!("cannot resolve {host}: {e}"))?
            .next()
            .ok_or_else(|| format!("cannot resolve {host}"))?;
        let local = if addr.is_ipv4() {
            "0.0.0.0:0"
        } else {
            "[::]:0"
        };
        let socket = UdpSocket::bind(local).map_err(|e| format!("binding a UDP socket: {e}"))?;
        socket
            .connect(addr)
            .map_err(|e| format!("cannot reach {host}:{port}: {e}"))?;
        socket.set_read_timeout(Some(READ_TIMEOUT)).ok();
        Ok(Line::Udp(socket))
    }

    /// TLS without presenting a client certificate — the pairing port of a bridge that has
    /// not issued you one yet.
    pub fn connect_secure(host: &str, port: u16) -> Result<Line, String> {
        let stream = connect_tcp(host, port)?;
        Ok(Line::Tls(Tls::connect(stream, host)?))
    }

    /// A mutual-TLS connection, authenticated with the client certificate a pairing flow
    /// obtained — this is what a Caséta LEAP bridge's port 8081 requires.
    pub fn connect_tls(
        host: &str,
        port: u16,
        cert_pem: &str,
        key_pem: &str,
    ) -> Result<Line, String> {
        let stream = connect_tcp(host, port)?;
        Ok(Line::Tls(Tls::connect_mutual(
            stream, host, cert_pem, key_pem,
        )?))
    }

    /// The same, over the platform's TLS, for a device whose cipher suites predate forward
    /// secrecy — see `ControlDecl::legacy_tls` and [`Tls::connect_mutual_legacy`].
    pub fn connect_tls_legacy(
        host: &str,
        port: u16,
        cert_pem: &str,
        key_pem: &str,
    ) -> Result<Line, String> {
        let stream = connect_tcp(host, port)?;
        Ok(Line::Tls(Tls::connect_mutual_legacy(
            stream, host, cert_pem, key_pem,
        )?))
    }

    /// Wrap a socket somebody else accepted. For a pairing flow where the device dialled us.
    pub fn from_stream(stream: TcpStream) -> Line {
        stream.set_read_timeout(Some(READ_TIMEOUT)).ok();
        Line::Plain(stream)
    }

    /// The same, with TLS, presenting `cert`/`key`. See [`Tls::accept`].
    pub fn accept_tls(stream: TcpStream, cert_pem: &str, key_pem: &str) -> Result<Line, String> {
        Ok(Line::Tls(Tls::accept(stream, cert_pem, key_pem)?))
    }

    pub fn send(&mut self, data: &[u8]) -> Result<(), String> {
        match self {
            Line::Plain(stream) => stream.write_all(data).map_err(|e| format!("writing: {e}")),
            Line::Tls(tls) => tls.write_all(data).map_err(|e| format!("writing: {e}")),
            Line::Udp(socket) => match socket.send(data) {
                Ok(n) if n == data.len() => Ok(()),
                Ok(n) => Err(format!("writing: sent {n} of {} bytes", data.len())),
                Err(e) => Err(format!("writing: {e}")),
            },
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
                        Ok(_) => {
                            out.push_str(&line);
                            // The caller asked whether anything arrived, not to idle for the
                            // whole listen window again after receiving it. Buffered lines remain
                            // immediate; the short deadline only drains a packet split at the
                            // socket boundary without adding visible latency to the event.
                            reader
                                .get_ref()
                                .set_read_timeout(Some(Duration::from_millis(1)))
                                .ok();
                        }
                        Err(_) => break, // timeout: nothing more waiting
                    }
                }
                out
            }
            Line::Tls(tls) => tls.read_available(wait),
            Line::Udp(socket) => {
                socket.set_read_timeout(Some(wait)).ok();
                let mut out = String::new();
                let mut buf = [0u8; 65_536];
                for _ in 0..64 {
                    match socket.recv(&mut buf) {
                        Ok(n) => {
                            out.push_str(&String::from_utf8_lossy(&buf[..n]));
                            // Same as the TCP arm: drain what is queued, do not idle again.
                            socket.set_read_timeout(Some(Duration::from_millis(1))).ok();
                        }
                        Err(_) => break, // timeout, or an ICMP refusal: nothing to hear
                    }
                }
                out
            }
        }
    }

    /// Whether the far side has hung up — the same question [`super::ws::Ws::is_closed`]
    /// answers for a websocket, and for the same reason: a connection left half-open is not
    /// dialled again, and a device behind it goes quiet for ever with nothing to say so.
    ///
    /// A read cannot answer it. An orderly shutdown and a socket with nothing on it both read
    /// as no bytes, so `read_available` returning empty means "nothing right now" either way.
    /// A peek separates them without consuming anything.
    pub fn is_closed(&mut self) -> bool {
        match self {
            Line::Plain(stream) => {
                stream.set_read_timeout(Some(Duration::from_millis(1))).ok();
                let mut probe = [0u8; 1];
                matches!(stream.peek(&mut probe), Ok(0))
            }
            Line::Tls(tls) => tls.is_closed(),
            // Nothing to hang up. A device that has gone shows as writes that fail.
            Line::Udp(_) => false,
        }
    }

    /// Read whatever is waiting, as bytes.
    ///
    /// [`Self::read_available`] is line-oriented and returns a `String`, which is right for
    /// telnet and for SSE and wrong for anything framed. Both exist rather than one being
    /// written in terms of the other: the line-oriented read stops on a newline, which is the
    /// behavior its callers rely on to frame a reply.
    pub fn read_bytes_available(&mut self, wait: Duration) -> Vec<u8> {
        self.set_read_timeout(wait);
        let mut out = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            match self.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => out.extend_from_slice(&buf[..n]),
                Err(_) => break, // timeout: nothing more waiting
            }
        }
        out
    }

    /// How long a read may block before it counts as "nothing waiting".
    pub fn set_read_timeout(&mut self, wait: Duration) {
        match self {
            Line::Plain(stream) => {
                stream.set_read_timeout(Some(wait)).ok();
            }
            Line::Tls(tls) => tls.set_read_timeout(wait),
            Line::Udp(socket) => {
                socket.set_read_timeout(Some(wait)).ok();
            }
        }
    }
}

/// So a protocol implementation can sit on the socket without caring which half it got.
///
/// [`super::ws`] hands this straight to `tungstenite`, which frames over any `Read + Write`.
impl Read for Line {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Line::Plain(stream) => stream.read(buf),
            Line::Tls(tls) => tls.read(buf),
            Line::Udp(socket) => socket.recv(buf),
        }
    }
}

impl Write for Line {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self {
            Line::Plain(stream) => stream.write(buf),
            Line::Tls(tls) => tls.write(buf),
            Line::Udp(socket) => socket.send(buf),
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Line::Plain(stream) => stream.flush(),
            Line::Tls(tls) => tls.flush(),
            Line::Udp(_) => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::time::Instant;

    #[test]
    fn a_received_line_does_not_pay_the_quiet_socket_deadline_again() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream.write_all(b"button\n").unwrap();
            std::thread::sleep(Duration::from_millis(300));
        });

        let mut line = Line::connect("127.0.0.1", port).unwrap();
        let started = Instant::now();
        assert_eq!(line.read_available(Duration::from_millis(250)), "button\n");
        assert!(
            started.elapsed() < Duration::from_millis(100),
            "a complete push waited for the original read deadline"
        );
        server.join().unwrap();
    }
}
