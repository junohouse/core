//! A connection held open.
//!
//! Caseta's integration port, a Denon's telnet port, and a Caseta LEAP bridge's mutual-TLS
//! port all push unsolicited status, so the socket has to stay up to hear a wall switch. The
//! plain and TLS variants share one send/read_available contract, so nothing above this needs
//! to know which one a device uses.

use super::{READ_TIMEOUT, Tls, connect_tcp};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::time::Duration;

pub enum Line {
    Plain(TcpStream),
    Tls(Tls),
}

impl Line {
    pub fn connect(host: &str, port: u16) -> Result<Line, String> {
        let stream = connect_tcp(host, port)?;
        stream.set_read_timeout(Some(READ_TIMEOUT)).ok();
        Ok(Line::Plain(stream))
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

    pub fn send(&mut self, data: &[u8]) -> Result<(), String> {
        match self {
            Line::Plain(stream) => stream.write_all(data).map_err(|e| format!("writing: {e}")),
            Line::Tls(tls) => tls.write_all(data).map_err(|e| format!("writing: {e}")),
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
                        Ok(_) => out.push_str(&line),
                        Err(_) => break, // timeout: nothing more waiting
                    }
                }
                out
            }
            Line::Tls(tls) => tls.read_available(wait),
        }
    }
}
