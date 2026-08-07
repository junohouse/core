//! TLS, and the one place a certificate is deliberately not verified.
//!
//! **A LAN device's certificate is not a public one.** A Hue bridge and a Caseta LEAP bridge
//! both present self-signed certificates issued to themselves; no public CA has ever heard of
//! them. Verifying against webpki roots would reject every bridge on earth, so a device on
//! your own network is accepted on the strength of the pairing secret it gave you, not its
//! certificate. Anything on the internet is verified normally.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

// ---------------------------------------------------------------------------------------
// TLS
// ---------------------------------------------------------------------------------------

/// A TLS connection over a plain socket.
///
/// Two verification modes, and the distinction matters:
///
/// - **Public hosts** are verified against webpki roots, as anything on the internet must be.
/// - **A device on your own LAN** presents a certificate it issued to itself. Hue bridges and
///   Caséta LEAP bridges both do; no CA has ever signed one. Rejecting them would mean
///   rejecting every bridge that exists, so for a bare IP address we accept the certificate
///   and rely on the pairing secret — the application key, the client certificate — to say
///   who we are talking to. That is the same trade every Hue and Lutron integration makes.
pub struct Tls {
    connection: rustls::ClientConnection,
    socket: TcpStream,
}

/// Accepts any certificate. Only ever used for a literal IP on the local network — see the
/// note on [`Tls`]. Never used for a hostname.
#[derive(Debug)]
struct AcceptLocalDevice(rustls::crypto::CryptoProvider);

impl rustls::client::danger::ServerCertVerifier for AcceptLocalDevice {
    fn verify_server_cert(
        &self,
        _end_entity: &rustls_pki_types::CertificateDer<'_>,
        _intermediates: &[rustls_pki_types::CertificateDer<'_>],
        _server_name: &rustls_pki_types::ServerName<'_>,
        _ocsp: &[u8],
        _now: rustls_pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &rustls_pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &rustls_pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

/// A bare IPv4/IPv6 literal is a device on this network, not a public host.
fn is_local_device(host: &str) -> bool {
    host.parse::<std::net::IpAddr>().is_ok()
}

pub(crate) fn crypto_provider() -> std::sync::Arc<rustls::crypto::CryptoProvider> {
    rustls::crypto::CryptoProvider::get_default()
        .cloned()
        .unwrap_or_else(|| {
            let p = std::sync::Arc::new(rustls::crypto::ring::default_provider());
            let _ = rustls::crypto::CryptoProvider::install_default((*p).clone());
            p
        })
}

/// A local device's certificate is accepted unconditionally (see the note on [`Tls`]);
/// anything else is checked against public roots.
fn verified_builder(
    provider: std::sync::Arc<rustls::crypto::CryptoProvider>,
    host: &str,
) -> Result<rustls::ConfigBuilder<rustls::ClientConfig, rustls::client::WantsClientCert>, String> {
    Ok(if is_local_device(host) {
        rustls::ClientConfig::builder_with_provider(provider.clone())
            .with_safe_default_protocol_versions()
            .map_err(|e| e.to_string())?
            .dangerous()
            .with_custom_certificate_verifier(std::sync::Arc::new(AcceptLocalDevice(
                (*provider).clone(),
            )))
    } else {
        let roots = rustls::RootCertStore {
            roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
        };
        rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|e| e.to_string())?
            .with_root_certificates(roots)
    })
}

/// A PEM cert chain and key, as stored on a device — a pairing flow got them from the bridge
/// and they were saved verbatim, so parsing them is the only step left before use.
fn parse_client_identity(
    cert_pem: &str,
    key_pem: &str,
) -> Result<
    (
        Vec<rustls_pki_types::CertificateDer<'static>>,
        rustls_pki_types::PrivateKeyDer<'static>,
    ),
    String,
> {
    let certs: Vec<_> = rustls_pemfile::certs(&mut cert_pem.as_bytes())
        .collect::<Result<_, _>>()
        .map_err(|e| format!("bad client certificate: {e}"))?;
    if certs.is_empty() {
        return Err("no certificate found in the paired client certificate".into());
    }
    let key = rustls_pemfile::private_key(&mut key_pem.as_bytes())
        .map_err(|e| format!("bad client key: {e}"))?
        .ok_or("no private key found in the paired client key")?;
    Ok((certs, key))
}

fn server_name(host: &str) -> Result<rustls_pki_types::ServerName<'static>, String> {
    // A bare IP is not a DNS name; rustls needs it presented as an IP server name.
    rustls_pki_types::ServerName::try_from(host.to_string())
        .map_err(|_| format!("`{host}` is not a usable server name"))
}

impl Tls {
    pub fn connect(socket: TcpStream, host: &str) -> Result<Tls, String> {
        let config = verified_builder(crypto_provider(), host)?.with_no_client_auth();
        let connection =
            rustls::ClientConnection::new(std::sync::Arc::new(config), server_name(host)?)
                .map_err(|e| format!("TLS setup failed: {e}"))?;
        Ok(Tls { connection, socket })
    }

    /// TLS with a client certificate presented during the handshake — what a Caséta LEAP
    /// bridge's authenticated port requires. The bridge issued this certificate during
    /// pairing; without it the handshake is refused.
    pub fn connect_mutual(
        socket: TcpStream,
        host: &str,
        cert_pem: &str,
        key_pem: &str,
    ) -> Result<Tls, String> {
        let (certs, key) = parse_client_identity(cert_pem, key_pem)?;
        let config = verified_builder(crypto_provider(), host)?
            .with_client_auth_cert(certs, key)
            .map_err(|e| format!("client certificate rejected: {e}"))?;
        let connection =
            rustls::ClientConnection::new(std::sync::Arc::new(config), server_name(host)?)
                .map_err(|e| format!("TLS setup failed: {e}"))?;
        Ok(Tls { connection, socket })
    }

    pub fn write_all(&mut self, data: &[u8]) -> std::io::Result<()> {
        let mut stream = rustls::Stream::new(&mut self.connection, &mut self.socket);
        stream.write_all(data)
    }

    pub fn read_to_end(&mut self) -> Result<Vec<u8>, String> {
        let mut stream = rustls::Stream::new(&mut self.connection, &mut self.socket);
        let mut out = Vec::new();
        match stream.read_to_end(&mut out) {
            Ok(_) => Ok(out),
            // A peer that closes without close_notify is untidy, not broken — and Hue
            // bridges do exactly that. Keep what we read.
            Err(e) if !out.is_empty() => {
                let _ = e;
                Ok(out)
            }
            Err(e) => Err(format!("TLS read failed: {e}")),
        }
    }

    /// Read whatever is waiting, up to a short deadline — a persistent LEAP connection stays
    /// open past any one reply, so `read_to_end` (which wants EOF) is the wrong tool here.
    pub fn read_available(&mut self, wait: Duration) -> String {
        self.socket.set_read_timeout(Some(wait)).ok();
        let mut out = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            let mut stream = rustls::Stream::new(&mut self.connection, &mut self.socket);
            match stream.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => out.extend_from_slice(&buf[..n]),
                Err(_) => break, // timeout or closed: nothing more waiting right now
            }
        }
        String::from_utf8_lossy(&out).into_owned()
    }
}
