//! TLS, and the one place a certificate is deliberately not verified.
//!
//! **A LAN device's certificate is not a public one.** A Hue bridge and a Caseta LEAP bridge
//! both present self-signed certificates issued to themselves; no public CA has ever heard of
//! them. Verifying against webpki roots would reject every bridge on earth, so a device on
//! your own network is accepted on the strength of the pairing secret it gave you, not its
//! certificate. Tailscale MagicDNS device names receive the same treatment: they identify a
//! node inside the paired tailnet, even when that node is proxying a LAN device. Anything else
//! on the internet is verified normally.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

/// Hue may send one scene recall as a single HTTP chunk containing updates for many lights.
/// Four KiB is small enough to bisect those ordinary packets; keep a comfortably larger read
/// buffer so the SSE decoder receives a useful amount of a burst at once. The decoder still
/// handles arbitrary network segmentation below this size.
const STREAM_READ_BUFFER_BYTES: usize = 64 * 1024;

// ---------------------------------------------------------------------------------------
// TLS
// ---------------------------------------------------------------------------------------

/// A TLS connection over a plain socket.
///
/// Two verification modes, and the distinction matters:
///
/// - **Public hosts** are verified against webpki roots, as anything on the internet must be.
/// - **A device on your own LAN or tailnet** presents a certificate it issued to itself. Hue bridges and
///   Caséta LEAP bridges both do; no CA has ever signed one. Rejecting them would mean
///   rejecting every bridge that exists, so for a bare IP address or a Tailscale MagicDNS
///   device name we accept the certificate and rely on the pairing secret — the application
///   key, the client certificate — to say who we are talking to. That is the same trade every
///   Hue and Lutron integration makes.
pub struct Tls {
    inner: Inner,
}

/// Which stack is underneath. Held here rather than at every caller, because nothing above
/// this file has any business knowing — a `Line` is a `Line`.
enum Inner {
    /// rustls, for everything that is not ancient.
    ///
    /// Either direction. `rustls::Connection` is the enum over both, and both work with
    /// `rustls::Stream`, so holding it here is what lets `Line` — and everything above it —
    /// stay unaware of which end of the handshake this was.
    ///
    /// Core is the client for every device it dials. It is the *server* for exactly one thing:
    /// a pairing flow where the device connects to us, which is how a Qolsys panel pairs a
    /// touchscreen. See `SetupStep`'s `Accept`.
    Modern {
        connection: rustls::Connection,
        socket: TcpStream,
    },
    /// OpenSSL, for a device whose cipher suites predate forward secrecy — see
    /// `ControlDecl::legacy_tls`. It owns its socket, which is the only reason this is an enum
    /// of two shapes rather than one shape with two crates in it.
    Legacy(Box<openssl::ssl::SslStream<TcpStream>>),
}

/// Accepts any certificate. Only ever used for a literal device IP or a Tailscale MagicDNS
/// device name — see the note on [`Tls`].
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

/// A bare IPv4/IPv6 literal or Tailscale MagicDNS name is a paired-network device, not a
/// public service.
///
/// The same question [`super::http`] asks to pick which agent a URL goes out on, so it lives
/// here with the rest of the certificate policy rather than being decided twice.
pub(crate) fn is_local_device(host: &str) -> bool {
    let host = host.trim_end_matches('.');
    host.parse::<std::net::IpAddr>().is_ok() || host.ends_with(".ts.net")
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
    // `rustls-pki-types`' own PEM reader rather than `rustls-pemfile`, which was declared
    // unmaintained (RUSTSEC-2025-0134) and whose job this crate absorbed. One dependency fewer
    // and the same types out the other end.
    use rustls_pki_types::pem::PemObject;

    let certs: Vec<rustls_pki_types::CertificateDer<'static>> =
        rustls_pki_types::CertificateDer::pem_slice_iter(cert_pem.as_bytes())
            .collect::<Result<_, _>>()
            .map_err(|e| format!("bad client certificate: {e}"))?;
    if certs.is_empty() {
        return Err("no certificate found in the paired client certificate".into());
    }
    let key = rustls_pki_types::PrivateKeyDer::from_pem_slice(key_pem.as_bytes())
        .map_err(|_| "no private key found in the paired client key")?;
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
        Ok(Tls {
            inner: Inner::Modern {
                connection: connection.into(),
                socket,
            },
        })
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
        Ok(Tls {
            inner: Inner::Modern {
                connection: connection.into(),
                socket,
            },
        })
    }

    /// The same handshake on OpenSSL, for a device that offers rustls nothing it will speak.
    ///
    /// An IQ Panel's MQTT broker accepts only the RSA key-exchange suites. rustls implements
    /// none of them — deliberately, they have no forward secrecy — so its ClientHello contains
    /// nothing the panel will take and the panel replies `HandshakeFailure`, before the client
    /// certificate is looked at. It reads as a rejected certificate and is not one.
    ///
    /// Not the platform's stack: on macOS that means importing the client key into a keychain,
    /// and the first use of it raises a password prompt. A controller cannot answer one, so the
    /// handshake fails `errSSLInternal` and the reconnect loop asks again for ever. OpenSSL
    /// reads the key from memory, which is where it already is.
    ///
    /// Only for a connection whose manifest declares it. See `ControlDecl::legacy_tls`.
    pub fn connect_mutual_legacy(
        socket: TcpStream,
        host: &str,
        cert_pem: &str,
        key_pem: &str,
    ) -> Result<Tls, String> {
        use openssl::ssl::{SslConnector, SslMethod, SslVerifyMode};

        let cert = openssl::x509::X509::from_pem(cert_pem.as_bytes())
            .map_err(|e| format!("bad client certificate: {e}"))?;
        let key = openssl::pkey::PKey::private_key_from_pem(key_pem.as_bytes())
            .map_err(|e| format!("bad client key: {e}"))?;
        let mut builder = SslConnector::builder(SslMethod::tls_client())
            .map_err(|e| format!("TLS setup failed: {e}"))?;
        // Everything about this device is below OpenSSL's floor, and the floor is right for
        // anything with a choice. This one has none: the panel signs with a digest OpenSSL
        // calls too weak — it refuses the certificate outright, before any of it reaches the
        // wire — and offers only key exchange without forward secrecy. Set once, on the one
        // connection whose manifest asked for it.
        builder.set_security_level(0);
        builder
            .set_certificate(&cert)
            .map_err(|e| format!("client certificate rejected: {e}"))?;
        builder
            .set_private_key(&key)
            .map_err(|e| format!("client key rejected: {e}"))?;
        // The suites this whole path exists for are in the default list; what kept them out was
        // the security level above.
        builder
            .set_cipher_list("DEFAULT")
            .map_err(|e| format!("TLS setup failed: {e}"))?;
        let connector = builder.build();
        let mut session = connector
            .configure()
            .map_err(|e| format!("TLS setup failed: {e}"))?;
        // The same trade the modern path makes, and only where it makes it: a device on your
        // own network presents a certificate no CA has heard of, issued to a name that is not
        // the address you dialled, and the pairing secret is what says who it is. See `Tls`.
        if is_local_device(host) {
            session.set_verify(SslVerifyMode::NONE);
            session.set_verify_hostname(false);
        }
        let stream = session
            .connect(host, socket)
            .map_err(|e| format!("TLS handshake failed: {e}"))?;
        Ok(Tls {
            inner: Inner::Legacy(Box::new(stream)),
        })
    }

    /// The other side of the handshake: a device dialled *us*.
    ///
    /// Only a pairing flow does this, and it is not symmetry for its own sake — some devices
    /// pair by connecting to the thing being paired. No client certificate is asked for, because
    /// the device has not been given one: in these flows it is about to issue one to us.
    ///
    /// The certificate presented is ours to choose and the far side does not verify it, so an
    /// ephemeral self-signed one is the honest default — see `self_signed`.
    pub fn accept(socket: TcpStream, cert_pem: &str, key_pem: &str) -> Result<Tls, String> {
        let (certs, key) = parse_client_identity(cert_pem, key_pem)?;
        let config = rustls::ServerConfig::builder_with_provider(crypto_provider())
            .with_safe_default_protocol_versions()
            .map_err(|e| format!("TLS setup failed: {e}"))?
            .with_no_client_auth()
            .with_single_cert(certs, key)
            .map_err(|e| format!("that certificate cannot be presented: {e}"))?;
        let connection = rustls::ServerConnection::new(std::sync::Arc::new(config))
            .map_err(|e| format!("TLS setup failed: {e}"))?;
        Ok(Tls {
            inner: Inner::Modern {
                connection: connection.into(),
                socket,
            },
        })
    }

    pub fn write_all(&mut self, data: &[u8]) -> std::io::Result<()> {
        match &mut self.inner {
            // Through the connection's own writer and `complete_io` rather than
            // `rustls::Stream`, because `Stream` is generic over one direction and this holds
            // either. `complete_io` is what drives the handshake as well as the flush, so a
            // first write is also the handshake — which is exactly what it was before.
            Inner::Modern { connection, socket } => {
                connection.writer().write_all(data)?;
                connection.complete_io(socket).map(|_| ())
            }
            // Handshaken already: the platform's connector does it while connecting.
            Inner::Legacy(stream) => stream.write_all(data),
        }
    }

    /// Read whatever is waiting, up to a short deadline — a persistent LEAP connection stays
    /// open past any one reply, so `read_to_end` (which wants EOF) is the wrong tool here.
    pub fn read_available(&mut self, wait: Duration) -> String {
        String::from_utf8_lossy(&self.read_bytes_available(wait)).into_owned()
    }

    /// The same read without the lossy conversion.
    ///
    /// A websocket frame header is not text — `81 7E 01 2C` is a perfectly ordinary one — and
    /// `from_utf8_lossy` would replace every byte of it that is not valid UTF-8 with U+FFFD,
    /// destroying the length field before anything could read it.
    pub fn read_bytes_available(&mut self, wait: Duration) -> Vec<u8> {
        let mut out = Vec::new();
        let mut buf = [0u8; STREAM_READ_BUFFER_BYTES];
        let mut heard = false;
        // The same shape as below — wait for the first byte, then drain what is behind it —
        // without rustls's buffer to check first, because the platform's stream keeps its own.
        if let Inner::Legacy(stream) = &mut self.inner {
            loop {
                stream
                    .get_ref()
                    .set_read_timeout(Some(if heard {
                        Duration::from_millis(1)
                    } else {
                        wait
                    }))
                    .ok();
                match stream.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        out.extend_from_slice(&buf[..n]);
                        heard = true;
                    }
                    // A deadline, or a closed socket. Either way nothing more is waiting.
                    Err(_) => break,
                }
            }
            return out;
        }
        let Inner::Modern { connection, socket } = &mut self.inner else {
            return out;
        };
        loop {
            // Wait for the first byte, then only drain what is already following it. Using the
            // full listen window after an SSE event was complete added that window to every
            // button automation while asking a quiet socket a question it had just answered.
            socket
                .set_read_timeout(Some(if heard {
                    Duration::from_millis(1)
                } else {
                    wait
                }))
                .ok();
            // Pull whatever rustls already has decrypted before touching the socket: after a
            // handshake there is usually a record sitting in its buffer, and going to the socket
            // first would block for the whole deadline to find that out.
            match connection.reader().read(&mut buf) {
                Ok(0) => {}
                Ok(n) => {
                    out.extend_from_slice(&buf[..n]);
                    heard = true;
                    continue;
                }
                Err(e) if e.kind() != std::io::ErrorKind::WouldBlock => break,
                Err(_) => {}
            }
            match connection.complete_io(socket) {
                // Nothing moved in either direction: the deadline passed with the socket quiet.
                Ok((0, 0)) => break,
                Ok(_) => continue,
                Err(_) => break, // timeout or closed: nothing more waiting right now
            }
        }
        out
    }

    /// Whether the far side has hung up.
    ///
    /// Peeked rather than read: the byte stays in the socket for the next real read, so asking
    /// costs nothing. `Ok(0)` from a peek is an orderly shutdown and nothing else — a quiet
    /// socket answers `WouldBlock`, and a socket with something waiting answers with a length.
    ///
    /// Asked of the socket rather than of rustls on purpose. A Caséta bridge closes an idle
    /// connection at TCP level without a `close_notify`, which is exactly the case a TLS-layer
    /// answer would miss.
    pub fn is_closed(&mut self) -> bool {
        let socket = match &self.inner {
            Inner::Modern { socket, .. } => socket,
            Inner::Legacy(stream) => stream.get_ref(),
        };
        socket.set_read_timeout(Some(Duration::from_millis(1))).ok();
        let mut probe = [0u8; 1];
        matches!(socket.peek(&mut probe), Ok(0))
    }

    /// Set the read deadline for the reads a borrowed `Read` impl will do.
    pub fn set_read_timeout(&mut self, wait: Duration) {
        match &self.inner {
            Inner::Modern { socket, .. } => socket.set_read_timeout(Some(wait)).ok(),
            Inner::Legacy(stream) => stream.get_ref().set_read_timeout(Some(wait)).ok(),
        };
    }
}

/// So a protocol implementation can sit directly on the socket.
///
/// [`super::ws`] hands this to `tungstenite`, which frames over any `Read + Write`. Doing it
/// this way rather than letting that crate open its own TLS is what keeps [`Tls::LOCAL`] in
/// the path: a Sonos player, like every other LAN device here, presents a certificate no
/// public CA has heard of.
impl Read for Tls {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let (connection, socket) = match &mut self.inner {
            Inner::Modern { connection, socket } => (connection, socket),
            Inner::Legacy(stream) => return stream.read(buf),
        };
        // `rustls::Stream` is generic over one direction and this holds either, so the pumping
        // it would have done is done here: fill from what rustls has already decrypted, and go
        // to the socket only when that is empty.
        loop {
            match connection.reader().read(buf) {
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                other => return other,
            }
            if connection.complete_io(socket)? == (0, 0) {
                return Ok(0);
            }
        }
    }
}

impl Write for Tls {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let (connection, socket) = match &mut self.inner {
            Inner::Modern { connection, socket } => (connection, socket),
            Inner::Legacy(stream) => return stream.write(buf),
        };
        let n = connection.writer().write(buf)?;
        connection.complete_io(socket)?;
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        let (connection, socket) = match &mut self.inner {
            Inner::Modern { connection, socket } => (connection, socket),
            Inner::Legacy(stream) => return stream.flush(),
        };
        connection.writer().flush()?;
        connection.complete_io(socket).map(|_| ())
    }
}
