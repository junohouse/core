//! HomeKit Accessory Protocol, controller side — the transport an ecobee speaks on the LAN.
//!
//! This is here rather than in a driver for the reason §2 gives: **a driver never owns its
//! transport.** HAP is not a vendor protocol, it is a link. An ecobee, a Nanoleaf panel, and a
//! HomeKit-capable door lock all speak it, and none of them should each ship their own copy of
//! SRP and ChaCha20.
//!
//! Two pseudo-URLs, the same trick a driver uses for any protocol that is not HTTP:
//!
//! - `hap-pair://host:port/` with an `x-hap-code` header — runs Pair Setup with the accessory's
//!   8-digit code and answers with the long-term pairing material as JSON, for the driver to
//!   store as device properties. Done once.
//! - `hap://host:port/path` with the `x-hap-*` headers that flow back out of that — runs Pair
//!   Verify and then the actual request inside the encrypted session.
//!
//! So a driver keeps using `SetupStep::Fetch` and `HostCall::Http` and never learns any of this
//! is happening, which is the whole point.
//!
//! # The parts that are easy to get subtly wrong
//!
//! - **SRP here is the spec version, not the common one.** The `srp` crate says in its own
//!   source that its `M1` "doesn't follow the spec but apparently no one does". HAP does. So
//!   `u`, `M1`, and `M2` are computed here, against `PAD`ded values, and the crate is used only
//!   for the 3072-bit group and the modular exponentiation. Skipping the padding works ~255
//!   times in 256 and then fails to pair for no visible reason.
//! - **`K` is `H(S)`, not `S`.** Every HKDF below keys off the hash of the premaster secret.
//!
//! ponytail: a `hap://` request runs a full Pair Verify handshake, makes one request, and
//! closes — no session is kept. That fits `Http::request`'s one-shot shape with no new
//! plumbing, and for one thermostat it is two extra round trips per poll, which is nothing.
//! The cost is per *device*, though, and every bridged room sensor polls for itself, so a
//! thermostat with five sensors is six handshakes a cycle rather than one. Cache verified
//! sessions in `Io` beside `Line` when that starts to matter, or when something needs the
//! event push a held-open session would also give (state only arrives when polled today).

use crate::driver::host::HttpRequest;
use crate::transport::{HttpResponse, READ_TIMEOUT, connect_tcp};
use num_bigint::BigUint;
use ring::rand::SecureRandom;
use ring::signature::KeyPair;
use serde::{Deserialize, Serialize};
use std::io::{BufReader, Read, Write};
use std::net::TcpStream;

// TLV8 types, from the HAP specification's pairing table.
const T_METHOD: u8 = 0x00;
const T_IDENTIFIER: u8 = 0x01;
const T_SALT: u8 = 0x02;
const T_PUBLIC_KEY: u8 = 0x03;
const T_PROOF: u8 = 0x04;
const T_ENCRYPTED_DATA: u8 = 0x05;
const T_STATE: u8 = 0x06;
const T_ERROR: u8 = 0x07;
const T_SIGNATURE: u8 = 0x0a;

/// What Pair Setup produces and Pair Verify consumes. The driver stores it as device
/// properties; nothing here is a secret the accessory does not already know except
/// `controller_sk`, which is why it lives in a `password` property.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Pairing {
    pub accessory_id: String,
    /// The accessory's Ed25519 long-term public key, hex.
    pub accessory_ltpk: String,
    pub controller_id: String,
    /// Our Ed25519 seed, hex. Proves we are the controller it paired with.
    pub controller_sk: String,
}

// ---------------------------------------------------------------------------------------
// Entry points — what `Http::request` dispatches to.
// ---------------------------------------------------------------------------------------

/// `hap-pair://` — run Pair Setup and answer with the pairing material as a JSON body.
pub fn pair(host_port: &str, req: &HttpRequest) -> Result<HttpResponse, String> {
    let code = header(req, "x-hap-code")
        .ok_or("hap-pair:// request has no x-hap-code header")?
        .to_string();
    let (host, port) = split_host_port(host_port);
    let pairing = pair_setup(&host, port, &code)?;
    Ok(HttpResponse {
        status: 200,
        body: serde_json::to_string(&pairing).map_err(|e| e.to_string())?,
        ..Default::default()
    })
}

/// `hap://` — verify against a stored pairing, then make the request inside the session.
pub fn request(host_port: &str, req: &HttpRequest) -> Result<HttpResponse, String> {
    let pairing = Pairing {
        accessory_id: need(req, "x-hap-accessory-id")?,
        accessory_ltpk: need(req, "x-hap-accessory-ltpk")?,
        controller_id: need(req, "x-hap-controller-id")?,
        controller_sk: need(req, "x-hap-controller-sk")?,
    };
    let (host, port) = split_host_port(host_port);
    let path = path_of(&req.url);

    let mut session = Session::open(&host, port, &pairing)?;
    session.http(&req.method, &path, req.body.as_deref())
}

fn need(req: &HttpRequest, name: &str) -> Result<String, String> {
    header(req, name)
        .map(str::to_string)
        .ok_or_else(|| format!("hap:// request has no {name} header"))
}

fn header<'a>(req: &'a HttpRequest, name: &str) -> Option<&'a str> {
    req.headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

/// The path a `hap://host:port/path?query` carries, defaulting to `/`.
fn path_of(url: &str) -> String {
    let rest = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
    match rest.find('/') {
        Some(i) => rest[i..].to_string(),
        None => "/".into(),
    }
}

fn split_host_port(host_port: &str) -> (String, u16) {
    // The HAP port is whatever the accessory advertised over mDNS; there is no default worth
    // guessing, but 80 keeps a missing one from being a parse error.
    let host_port = host_port.split(['/', '?']).next().unwrap_or(host_port);
    match host_port.rsplit_once(':') {
        Some((h, p)) if p.chars().all(|c| c.is_ascii_digit()) => {
            (h.to_string(), p.parse().unwrap_or(80))
        }
        _ => (host_port.to_string(), 80),
    }
}

// ---------------------------------------------------------------------------------------
// TLV8
// ---------------------------------------------------------------------------------------

/// Encode type/value pairs, fragmenting anything over 255 bytes.
///
/// `hap-tlv8`'s, not ours. The fragmentation rule has a corner that the hand-written version
/// got wrong: a 255-byte item means *more of this type follows*, so a value whose length is a
/// non-zero exact multiple of 255 has to be terminated by a zero-length item — and without it
/// the accessory sits waiting for a continuation that never arrives. Our own decoder could not
/// see the mistake, because it merges consecutive items of the same type and is happy either
/// way; only a real accessory would have noticed, one time in 255, as flaky hardware.
///
/// That is the argument for the crate in one line: this is a published format with corners,
/// and a corner we get wrong in private is a corner we find out about in somebody's house.
pub fn tlv_encode(items: &[(u8, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut writer = hap_tlv8::Tlv8Writer::new(&mut out);
    for (ty, value) in items {
        writer.push(*ty, value);
    }
    out
}

/// Decode, rejoining the fragments of any value that was split.
///
/// A malformed frame comes back empty rather than as an error: this is fed by a socket, every
/// caller already has to handle "the accessory said nothing useful", and the alternative is an
/// error type threaded through the whole pairing flow to say the same thing.
pub fn tlv_decode(bytes: &[u8]) -> Vec<(u8, Vec<u8>)> {
    hap_tlv8::Tlv8Reader::parse(bytes).unwrap_or_default()
}

fn tlv_get(items: &[(u8, Vec<u8>)], ty: u8) -> Option<&[u8]> {
    items
        .iter()
        .find(|(t, _)| *t == ty)
        .map(|(_, v)| v.as_slice())
}

/// A HAP error code in a TLV, turned into something a person could act on.
fn tlv_error(items: &[(u8, Vec<u8>)]) -> Option<String> {
    let code = tlv_get(items, T_ERROR)?.first().copied()?;
    if code == 0 {
        return None;
    }
    Some(match code {
        0x01 => "the accessory rejected the request".into(),
        0x02 => "wrong setup code".into(),
        0x03 => {
            "the accessory refused pairing — if it is already in Apple Home, remove it there first"
                .into()
        }
        0x04 => "the accessory is out of pairing slots".into(),
        0x05 => "the accessory does not know this controller — pair again".into(),
        0x06 => "the accessory is busy with another pairing; try again in a moment".into(),
        0x07 => "too many failed attempts — power-cycle the accessory".into(),
        other => format!("the accessory returned pairing error {other:#04x}"),
    })
}

// ---------------------------------------------------------------------------------------
// Crypto helpers
// ---------------------------------------------------------------------------------------

/// HKDF-SHA512 to 32 bytes. Every key HAP derives is one expand block, so the general form is
/// more machinery than this needs.
fn hkdf(salt: &[u8], info: &[u8], ikm: &[u8]) -> [u8; 32] {
    // `ring`'s, not ours. This was extract-and-expand written out by hand — an HMAC for the
    // pseudo-random key, then a second over `info || 0x01` for the one block HAP needs. It was
    // correct, and it was still a cryptographic primitive implemented in this file when the
    // crate already in use implements it: the counter, the block boundary and the truncation
    // are all places to be quietly wrong, and being quietly wrong here means keys that look
    // fine and decrypt nothing.
    let prk = ring::hkdf::Salt::new(ring::hkdf::HKDF_SHA512, salt).extract(ikm);
    let info = [info];
    let okm = prk
        .expand(&info, HkdfOut)
        .expect("a 32-byte output is within HKDF-SHA-512's limit");
    let mut out = [0u8; 32];
    okm.fill(&mut out)
        .expect("the buffer is exactly the length asked for");
    out
}

/// HAP wants 32 bytes out of HKDF-SHA-512, which `ring` expresses as the type of the key you
/// are deriving rather than as a number.
#[derive(Debug, Clone, Copy)]
struct HkdfOut;

impl ring::hkdf::KeyType for HkdfOut {
    fn len(&self) -> usize {
        32
    }
}

fn sha512(parts: &[&[u8]]) -> Vec<u8> {
    let mut ctx = ring::digest::Context::new(&ring::digest::SHA512);
    for p in parts {
        ctx.update(p);
    }
    ctx.finish().as_ref().to_vec()
}

/// 12-byte nonce: four zero bytes, then the 8-byte label or counter HAP specifies.
fn nonce(tail: &[u8]) -> ring::aead::Nonce {
    let mut n = [0u8; 12];
    n[12 - tail.len()..].copy_from_slice(tail);
    ring::aead::Nonce::assume_unique_for_key(n)
}

fn seal(key: &[u8; 32], n: ring::aead::Nonce, aad: &[u8], plain: &[u8]) -> Result<Vec<u8>, String> {
    let k = ring::aead::LessSafeKey::new(
        ring::aead::UnboundKey::new(&ring::aead::CHACHA20_POLY1305, key)
            .map_err(|_| "bad chacha key")?,
    );
    let mut buf = plain.to_vec();
    k.seal_in_place_append_tag(n, ring::aead::Aad::from(aad), &mut buf)
        .map_err(|_| "could not encrypt")?;
    Ok(buf)
}

fn open(
    key: &[u8; 32],
    n: ring::aead::Nonce,
    aad: &[u8],
    sealed: &[u8],
) -> Result<Vec<u8>, String> {
    let k = ring::aead::LessSafeKey::new(
        ring::aead::UnboundKey::new(&ring::aead::CHACHA20_POLY1305, key)
            .map_err(|_| "bad chacha key")?,
    );
    let mut buf = sealed.to_vec();
    let plain = k
        .open_in_place(n, ring::aead::Aad::from(aad), &mut buf)
        .map_err(|_| "the accessory's reply did not decrypt — wrong key or a tampered message")?;
    Ok(plain.to_vec())
}

fn random(len: usize) -> Result<Vec<u8>, String> {
    let mut buf = vec![0u8; len];
    ring::rand::SystemRandom::new()
        .fill(&mut buf)
        .map_err(|_| "no system randomness")?;
    Ok(buf)
}

/// Stored keys are hex in the project file, so decoding tolerates the surrounding whitespace
/// a hand-edited one picks up.
fn from_hex(s: &str) -> Result<Vec<u8>, String> {
    hex::decode(s.trim()).map_err(|e| e.to_string())
}

/// Ed25519 from a 32-byte seed. The seed is what we store; the keypair is derived each time.
fn keypair(seed: &[u8]) -> Result<ring::signature::Ed25519KeyPair, String> {
    ring::signature::Ed25519KeyPair::from_seed_unchecked(seed)
        .map_err(|_| "stored controller key is not a valid Ed25519 seed".into())
}

fn verify_ed25519(public: &[u8], msg: &[u8], sig: &[u8]) -> Result<(), String> {
    ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, public)
        .verify(msg, sig)
        .map_err(|_| "the accessory's signature did not verify".into())
}

// ---------------------------------------------------------------------------------------
// Pair Setup — SRP with the 8-digit code, once per accessory.
// ---------------------------------------------------------------------------------------

/// Left-pad to the modulus width. HAP hashes `PAD(A)` and `PAD(B)`, and a big-endian integer
/// drops its leading zero byte roughly one time in 256 — which is exactly the kind of bug that
/// looks like flaky hardware.
fn pad(value: &BigUint, width: usize) -> Vec<u8> {
    let raw = value.to_bytes_be();
    let mut out = vec![0u8; width.saturating_sub(raw.len())];
    out.extend_from_slice(&raw);
    out
}

pub fn pair_setup(host: &str, port: u16, code: &str) -> Result<Pairing, String> {
    // The code is entered as it is printed on the accessory. Both forms reach the same secret.
    let code = code.trim().replace('-', "");
    if code.len() != 8 || !code.chars().all(|c| c.is_ascii_digit()) {
        return Err("a HomeKit setup code is 8 digits, like 123-45-678".into());
    }
    let password = format!("{}-{}-{}", &code[0..3], &code[3..5], &code[5..8]);

    let stream = connect_tcp(host, port)?;
    stream.set_read_timeout(Some(READ_TIMEOUT)).ok();
    let mut wire = Wire::new(stream)?;

    // --- M1/M2: ask to start, receive the salt and the accessory's public value -----------
    let m2 = wire.pairing_post(
        "/pair-setup",
        &tlv_encode(&[(T_STATE, vec![1]), (T_METHOD, vec![0])]),
    )?;
    if let Some(e) = tlv_error(&m2) {
        return Err(e);
    }
    let salt = tlv_get(&m2, T_SALT)
        .ok_or("the accessory sent no salt")?
        .to_vec();
    let b_pub_bytes = tlv_get(&m2, T_PUBLIC_KEY)
        .ok_or("the accessory sent no public key")?
        .to_vec();

    // --- SRP-6a, the specification's version ---------------------------------------------
    let group = &*srp::groups::G_3072;
    let width = group.n.to_bytes_be().len();
    let client = srp::client::SrpClient::<sha2::Sha512>::new(group);

    let a = BigUint::from_bytes_be(&random(32)?);
    let a_pub = client.compute_a_pub(&a);
    let b_pub = BigUint::from_bytes_be(&b_pub_bytes);
    if &b_pub % &group.n == BigUint::default() {
        return Err("the accessory sent an invalid SRP public key".into());
    }

    let a_padded = pad(&a_pub, width);
    let b_padded = pad(&b_pub, width);
    let u = BigUint::from_bytes_be(&sha512(&[&a_padded, &b_padded]));
    let k = srp::utils::compute_k::<sha2::Sha512>(group);
    let identity = srp::client::SrpClient::<sha2::Sha512>::compute_identity_hash(
        b"Pair-Setup",
        password.as_bytes(),
    );
    let x = srp::client::SrpClient::<sha2::Sha512>::compute_x(identity.as_slice(), &salt);
    let premaster = client.compute_premaster_secret(&b_pub, &k, &x, &a, &u);

    // K = H(S). Everything downstream keys off this, not off S.
    let session_key = sha512(&[&premaster.to_bytes_be()]);

    // M1 = H(H(N) XOR H(g) | H(I) | s | A | B | K)
    let h_n = sha512(&[&group.n.to_bytes_be()]);
    let h_g = sha512(&[&group.g.to_bytes_be()]);
    let xor: Vec<u8> = h_n.iter().zip(&h_g).map(|(a, b)| a ^ b).collect();
    let h_i = sha512(&[b"Pair-Setup"]);
    let proof = sha512(&[&xor, &h_i, &salt, &a_padded, &b_padded, &session_key]);

    // --- M3/M4: prove we know the code, check the accessory proves it back ----------------
    let m4 = wire.pairing_post(
        "/pair-setup",
        &tlv_encode(&[
            (T_STATE, vec![3]),
            (T_PUBLIC_KEY, a_padded.clone()),
            (T_PROOF, proof.clone()),
        ]),
    )?;
    if let Some(e) = tlv_error(&m4) {
        return Err(e);
    }
    let their_proof = tlv_get(&m4, T_PROOF).ok_or("the accessory sent no proof")?;
    // M2 = H(A | M1 | K). Skipping this check would accept anything that could echo a salt.
    let expect = sha512(&[&a_padded, &proof, &session_key]);
    if their_proof != expect.as_slice() {
        return Err("the accessory's proof did not match — wrong setup code".into());
    }

    // --- M5/M6: exchange long-term identities inside a key derived from the SRP secret ----
    let encrypt_key = hkdf(
        b"Pair-Setup-Encrypt-Salt",
        b"Pair-Setup-Encrypt-Info",
        &session_key,
    );

    let controller_seed = random(32)?;
    let controller_pair = keypair(&controller_seed)?;
    let controller_ltpk = controller_pair.public_key().as_ref().to_vec();
    // Uppercase because that is the shape HAP wants for a controller's pairing identifier.
    let controller_id = uuid::Uuid::new_v4().to_string().to_uppercase();

    let controller_x = hkdf(
        b"Pair-Setup-Controller-Sign-Salt",
        b"Pair-Setup-Controller-Sign-Info",
        &session_key,
    );
    let mut to_sign = controller_x.to_vec();
    to_sign.extend_from_slice(controller_id.as_bytes());
    to_sign.extend_from_slice(&controller_ltpk);
    let signature = controller_pair.sign(&to_sign).as_ref().to_vec();

    let sub = tlv_encode(&[
        (T_IDENTIFIER, controller_id.as_bytes().to_vec()),
        (T_PUBLIC_KEY, controller_ltpk),
        (T_SIGNATURE, signature),
    ]);
    let sealed = seal(&encrypt_key, nonce(b"PS-Msg05"), &[], &sub)?;

    let m6 = wire.pairing_post(
        "/pair-setup",
        &tlv_encode(&[(T_STATE, vec![5]), (T_ENCRYPTED_DATA, sealed)]),
    )?;
    if let Some(e) = tlv_error(&m6) {
        return Err(e);
    }
    let sealed_back = tlv_get(&m6, T_ENCRYPTED_DATA).ok_or("the accessory sent no identity")?;
    let plain = open(&encrypt_key, nonce(b"PS-Msg06"), &[], sealed_back)?;
    let inner = tlv_decode(&plain);

    let accessory_id = String::from_utf8_lossy(
        tlv_get(&inner, T_IDENTIFIER).ok_or("the accessory sent no identifier")?,
    )
    .to_string();
    let accessory_ltpk = tlv_get(&inner, T_PUBLIC_KEY)
        .ok_or("the accessory sent no long-term public key")?
        .to_vec();
    let accessory_sig = tlv_get(&inner, T_SIGNATURE).ok_or("the accessory sent no signature")?;

    let accessory_x = hkdf(
        b"Pair-Setup-Accessory-Sign-Salt",
        b"Pair-Setup-Accessory-Sign-Info",
        &session_key,
    );
    let mut signed = accessory_x.to_vec();
    signed.extend_from_slice(accessory_id.as_bytes());
    signed.extend_from_slice(&accessory_ltpk);
    verify_ed25519(&accessory_ltpk, &signed, accessory_sig)?;

    Ok(Pairing {
        accessory_id,
        accessory_ltpk: hex::encode(&accessory_ltpk),
        controller_id,
        controller_sk: hex::encode(&controller_seed),
    })
}

// ---------------------------------------------------------------------------------------
// Pair Verify and the encrypted session.
// ---------------------------------------------------------------------------------------

pub struct Session {
    wire: Wire,
    read_key: [u8; 32],
    write_key: [u8; 32],
    read_count: u64,
    write_count: u64,
}

impl Session {
    /// Connect and run Pair Verify against a stored pairing.
    pub fn open(host: &str, port: u16, pairing: &Pairing) -> Result<Session, String> {
        let accessory_ltpk = from_hex(&pairing.accessory_ltpk)?;
        let controller_seed = from_hex(&pairing.controller_sk)?;
        let controller_pair = keypair(&controller_seed)?;

        let stream = connect_tcp(host, port)?;
        stream.set_read_timeout(Some(READ_TIMEOUT)).ok();
        let mut wire = Wire::new(stream)?;

        // --- M1: our ephemeral X25519 public key ------------------------------------------
        let rng = ring::rand::SystemRandom::new();
        let secret = ring::agreement::EphemeralPrivateKey::generate(&ring::agreement::X25519, &rng)
            .map_err(|_| "could not generate an ephemeral key")?;
        let our_pk = secret
            .compute_public_key()
            .map_err(|_| "could not derive an ephemeral public key")?
            .as_ref()
            .to_vec();

        let m2 = wire.pairing_post(
            "/pair-verify",
            &tlv_encode(&[(T_STATE, vec![1]), (T_PUBLIC_KEY, our_pk.clone())]),
        )?;
        if let Some(e) = tlv_error(&m2) {
            return Err(e);
        }
        let their_pk = tlv_get(&m2, T_PUBLIC_KEY)
            .ok_or("the accessory sent no ephemeral key")?
            .to_vec();
        let sealed = tlv_get(&m2, T_ENCRYPTED_DATA)
            .ok_or("the accessory sent no verification data")?
            .to_vec();

        let shared = ring::agreement::agree_ephemeral(
            secret,
            &ring::agreement::UnparsedPublicKey::new(&ring::agreement::X25519, their_pk.clone()),
            |material| material.to_vec(),
        )
        .map_err(|_| "the accessory's ephemeral key was rejected")?;

        let encrypt_key = hkdf(
            b"Pair-Verify-Encrypt-Salt",
            b"Pair-Verify-Encrypt-Info",
            &shared,
        );

        // --- M2: the accessory proves it is the one we paired with ------------------------
        let plain = open(&encrypt_key, nonce(b"PV-Msg02"), &[], &sealed)?;
        let inner = tlv_decode(&plain);
        let their_id = tlv_get(&inner, T_IDENTIFIER).ok_or("the accessory sent no identifier")?;
        let their_sig = tlv_get(&inner, T_SIGNATURE).ok_or("the accessory sent no signature")?;

        if their_id != pairing.accessory_id.as_bytes() {
            return Err(format!(
                "expected accessory `{}` but reached `{}` — the address is wrong or it was re-paired",
                pairing.accessory_id,
                String::from_utf8_lossy(their_id)
            ));
        }
        let mut signed = their_pk.clone();
        signed.extend_from_slice(their_id);
        signed.extend_from_slice(&our_pk);
        verify_ed25519(&accessory_ltpk, &signed, their_sig)?;

        // --- M3: prove we are the controller it paired with --------------------------------
        let mut to_sign = our_pk.clone();
        to_sign.extend_from_slice(pairing.controller_id.as_bytes());
        to_sign.extend_from_slice(&their_pk);
        let sub = tlv_encode(&[
            (T_IDENTIFIER, pairing.controller_id.as_bytes().to_vec()),
            (
                T_SIGNATURE,
                controller_pair.sign(&to_sign).as_ref().to_vec(),
            ),
        ]);
        let sealed = seal(&encrypt_key, nonce(b"PV-Msg03"), &[], &sub)?;

        let m4 = wire.pairing_post(
            "/pair-verify",
            &tlv_encode(&[(T_STATE, vec![3]), (T_ENCRYPTED_DATA, sealed)]),
        )?;
        if let Some(e) = tlv_error(&m4) {
            return Err(e);
        }

        Ok(Session {
            wire,
            // Named from the accessory's point of view in the spec, so they read backwards
            // here: what it writes, we read.
            read_key: hkdf(b"Control-Salt", b"Control-Read-Encryption-Key", &shared),
            write_key: hkdf(b"Control-Salt", b"Control-Write-Encryption-Key", &shared),
            read_count: 0,
            write_count: 0,
        })
    }

    /// One HTTP request inside the session.
    pub fn http(
        &mut self,
        method: &str,
        path: &str,
        body: Option<&str>,
    ) -> Result<HttpResponse, String> {
        let body = body.unwrap_or("");
        let mut message = format!(
            "{} {path} HTTP/1.1\r\nHost: hap\r\nContent-Type: application/hap+json\r\n\
             Content-Length: {}\r\n\r\n",
            method.to_uppercase(),
            body.len()
        );
        message.push_str(body);
        self.send(message.as_bytes())?;

        let raw = self.receive()?;
        let text = String::from_utf8_lossy(&raw).to_string();
        let status = text
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        let (head, body) = match text.find("\r\n\r\n") {
            Some(i) => (text[..i].to_lowercase(), text[i + 4..].to_string()),
            None => (String::new(), String::new()),
        };
        // An ecobee answers `/accessories` chunked — its accessory database is several
        // kilobytes — so the size prefixes have to come off before anyone tries to parse it.
        let body = if is_chunked(&head) {
            crate::transport::http::dechunk(&body)
        } else {
            body
        };
        Ok(HttpResponse {
            status,
            body,
            ..Default::default()
        })
    }

    /// Frame and encrypt. Each frame is a 2-byte little-endian length, which doubles as the
    /// additional authenticated data, then the ciphertext and its tag.
    fn send(&mut self, plain: &[u8]) -> Result<(), String> {
        let mut out = Vec::new();
        for chunk in plain.chunks(1024) {
            let aad = (chunk.len() as u16).to_le_bytes();
            let sealed = seal(
                &self.write_key,
                nonce(&self.write_count.to_le_bytes()),
                &aad,
                chunk,
            )?;
            self.write_count += 1;
            out.extend_from_slice(&aad);
            out.extend_from_slice(&sealed);
        }
        self.wire.write(&out)
    }

    /// Read frames until a complete HTTP message has arrived.
    fn receive(&mut self) -> Result<Vec<u8>, String> {
        let mut plain = Vec::new();
        loop {
            let mut len = [0u8; 2];
            self.wire.read_exact(&mut len)?;
            let want = u16::from_le_bytes(len) as usize + 16; // + Poly1305 tag
            let mut sealed = vec![0u8; want];
            self.wire.read_exact(&mut sealed)?;

            plain.extend_from_slice(&open(
                &self.read_key,
                nonce(&self.read_count.to_le_bytes()),
                &len,
                &sealed,
            )?);
            self.read_count += 1;

            if http_complete(&plain) {
                return Ok(plain);
            }
        }
    }
}

/// Has a whole HTTP message arrived? Headers, plus whatever `Content-Length` promised.
fn http_complete(buf: &[u8]) -> bool {
    let text = String::from_utf8_lossy(buf);
    let Some(head_end) = text.find("\r\n\r\n") else {
        return false;
    };
    let head = text[..head_end].to_lowercase();
    if is_chunked(&head) {
        // A chunked body ends with a zero-length chunk, and nothing before that says how much
        // is still coming. Treating "headers have arrived" as done here is what truncated a
        // real ecobee's accessory database mid-object.
        return text[head_end + 4..].contains("\r\n0\r\n")
            || text[head_end + 4..].starts_with("0\r\n");
    }
    let declared = head
        .lines()
        .find_map(|l| l.strip_prefix("content-length:"))
        .and_then(|v| v.trim().parse::<usize>().ok());
    match declared {
        Some(n) => buf.len() >= head_end + 4 + n,
        // Neither a length nor chunking: the accessory said all it is going to say.
        None => true,
    }
}

/// Does this response head announce a chunked body? Lower-cased head expected.
fn is_chunked(head: &str) -> bool {
    head.lines()
        .filter_map(|l| l.strip_prefix("transfer-encoding:"))
        .any(|v| v.contains("chunked"))
}

// ---------------------------------------------------------------------------------------
// The socket underneath both phases.
// ---------------------------------------------------------------------------------------

/// A TCP connection that stays open across several exchanges. HAP keeps the socket up between
/// M1..M6, so each phase cannot just read to EOF the way a one-shot HTTPS request does.
struct Wire {
    write: TcpStream,
    read: BufReader<TcpStream>,
}

impl Wire {
    fn new(stream: TcpStream) -> Result<Wire, String> {
        let read = stream
            .try_clone()
            .map_err(|e| format!("cannot split the connection: {e}"))?;
        Ok(Wire {
            write: stream,
            read: BufReader::new(read),
        })
    }

    fn write(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.write
            .write_all(bytes)
            .map_err(|e| format!("writing to the accessory: {e}"))
    }

    fn read_exact(&mut self, buf: &mut [u8]) -> Result<(), String> {
        self.read
            .read_exact(buf)
            .map_err(|e| format!("reading from the accessory: {e}"))
    }

    /// One unencrypted `application/pairing+tlv8` POST, answered with a decoded TLV.
    fn pairing_post(&mut self, path: &str, body: &[u8]) -> Result<Vec<(u8, Vec<u8>)>, String> {
        let head = format!(
            "POST {path} HTTP/1.1\r\nHost: hap\r\nContent-Type: application/pairing+tlv8\r\n\
             Content-Length: {}\r\n\r\n",
            body.len()
        );
        self.write(head.as_bytes())?;
        self.write(body)?;

        let (status, payload) = self.read_response()?;
        if status != 200 {
            return Err(format!("the accessory answered {status} to {path}"));
        }
        Ok(tlv_decode(&payload))
    }

    /// Read one HTTP response, honouring `Content-Length` rather than waiting for a close.
    fn read_response(&mut self) -> Result<(u16, Vec<u8>), String> {
        let (start_line, body) = self.read_message()?;
        let status = start_line
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        Ok((status, body))
    }

    /// One HTTP message: the start line, and the body `Content-Length` promised. HAP holds the
    /// socket open, so reading to EOF would just wait for the timeout.
    fn read_message(&mut self) -> Result<(String, Vec<u8>), String> {
        let mut head = Vec::new();
        loop {
            let mut byte = [0u8; 1];
            self.read_exact(&mut byte)?;
            head.push(byte[0]);
            if head.ends_with(b"\r\n\r\n") {
                break;
            }
            if head.len() > 8192 {
                return Err("the accessory sent an oversized header".into());
            }
        }
        let text = String::from_utf8_lossy(&head).to_string();
        let len = text
            .to_lowercase()
            .lines()
            .find_map(|l| l.strip_prefix("content-length:"))
            .and_then(|v| v.trim().parse::<usize>().ok())
            .unwrap_or(0);

        let mut body = vec![0u8; len];
        if len > 0 {
            self.read_exact(&mut body)?;
        }
        let start_line = text.lines().next().unwrap_or("").to_string();
        Ok((start_line, body))
    }

    /// The accessory side of the same framing — only the tests play accessory, but sharing the
    /// parsing is what makes the test evidence about this code rather than about a copy of it.
    #[cfg(test)]
    fn read_request(&mut self) -> Result<(String, Vec<u8>), String> {
        self.read_message()
    }

    #[cfg(test)]
    fn respond(&mut self, body: &[u8]) -> Result<(), String> {
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/pairing+tlv8\r\n\
             Content-Length: {}\r\n\r\n",
            body.len()
        );
        self.write(head.as_bytes())?;
        self.write(body)
    }
}

// ---------------------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    /// The case a round trip through our own decoder cannot see, because it merges consecutive
    /// items of the same type and so is happy either way. What matters is the *wire*: a
    /// 255-byte item means "more of this type follows", so a value whose length is an exact
    /// multiple of 255 has to be terminated by a zero-length item of the same type — otherwise
    /// the accessory is still waiting for a continuation that never comes.
    ///
    /// The same shape of bug as the `PAD` note above: wrong about one time in 256, and it
    /// presents as flaky hardware.
    #[test]
    fn a_value_that_is_an_exact_multiple_of_255_is_terminated() {
        let wire = tlv_encode(&[(T_PUBLIC_KEY, vec![7u8; 255])]);
        assert_eq!(
            wire.len(),
            2 + 255 + 2,
            "expected a 255-byte item and a zero-length terminator, got {} bytes",
            wire.len()
        );
        assert_eq!(&wire[..2], &[T_PUBLIC_KEY, 255]);
        assert_eq!(
            &wire[257..],
            &[T_PUBLIC_KEY, 0],
            "a 255-byte item says more follows; without a terminator the peer waits forever"
        );
    }

    #[test]
    fn a_tlv_value_longer_than_255_bytes_survives_the_round_trip() {
        // An SRP public key is 384 bytes, so this is the ordinary case, not a corner.
        let long: Vec<u8> = (0..384u32).map(|i| (i % 251) as u8).collect();
        let encoded = tlv_encode(&[
            (T_STATE, vec![3]),
            (T_PUBLIC_KEY, long.clone()),
            (T_PROOF, vec![7; 64]),
        ]);
        let back = tlv_decode(&encoded);

        assert_eq!(tlv_get(&back, T_STATE), Some([3u8].as_slice()));
        assert_eq!(tlv_get(&back, T_PUBLIC_KEY), Some(long.as_slice()));
        assert_eq!(tlv_get(&back, T_PROOF), Some([7u8; 64].as_slice()));
    }

    /// A fixed vector, and the reason it is fixed rather than a round trip.
    ///
    /// Both sides of the pairing test derive their keys with *this* function, so they would go
    /// on agreeing with each other even if the derivation changed — a round trip cannot see a
    /// mistake it makes twice. A real accessory does not use our code, so what has to hold is
    /// the value itself. Captured from the implementation that shipped, and it is HAP's
    /// arrangement of HKDF-SHA-512: extract with the salt, expand one block with the info.
    #[test]
    fn key_derivation_stays_bit_for_bit_what_it_was() {
        let got = hkdf(
            b"Pair-Setup-Encrypt-Salt",
            b"Pair-Setup-Encrypt-Info",
            b"secret",
        );
        assert_eq!(
            hex::encode(got),
            "9ba61fd9bf136fa77d322023e40aa03824f6d4d1b2524654e5342ef8ec94d468",
            "the session keys changed — every accessory already paired with this controller \
             would stop decrypting, and the only way back is a factory reset"
        );
    }

    #[test]
    fn padding_keeps_a_short_big_endian_value_at_the_modulus_width() {
        // The one-in-256 case that would otherwise pair intermittently.
        let small = BigUint::from(1u8);
        assert_eq!(pad(&small, 384).len(), 384);
        assert_eq!(pad(&small, 384)[383], 1);
    }

    /// The accessory half of Pair Verify, plus one encrypted request. If any of the key
    /// derivation, the signature order, the nonces, or the frame layout is wrong, this hangs
    /// or fails to decrypt — which is exactly what a real ecobee would do, only slower.
    fn fake_accessory(listener: TcpListener, acc_seed: [u8; 32], acc_id: String, reply: String) {
        let acc_pair = keypair(&acc_seed).unwrap();
        let (stream, _) = listener.accept().unwrap();
        let mut wire = Wire::new(stream).unwrap();

        // --- M1 -> M2 ---------------------------------------------------------------------
        let (_, body) = wire.read_request().unwrap();
        let m1 = tlv_decode(&body);
        let ctrl_eph = tlv_get(&m1, T_PUBLIC_KEY).unwrap().to_vec();

        let rng = ring::rand::SystemRandom::new();
        let secret =
            ring::agreement::EphemeralPrivateKey::generate(&ring::agreement::X25519, &rng).unwrap();
        let acc_eph = secret.compute_public_key().unwrap().as_ref().to_vec();
        let shared = ring::agreement::agree_ephemeral(
            secret,
            &ring::agreement::UnparsedPublicKey::new(&ring::agreement::X25519, ctrl_eph.clone()),
            |m| m.to_vec(),
        )
        .unwrap();

        let encrypt_key = hkdf(
            b"Pair-Verify-Encrypt-Salt",
            b"Pair-Verify-Encrypt-Info",
            &shared,
        );
        let mut signed = acc_eph.clone();
        signed.extend_from_slice(acc_id.as_bytes());
        signed.extend_from_slice(&ctrl_eph);
        let sub = tlv_encode(&[
            (T_IDENTIFIER, acc_id.as_bytes().to_vec()),
            (T_SIGNATURE, acc_pair.sign(&signed).as_ref().to_vec()),
        ]);
        let sealed = seal(&encrypt_key, nonce(b"PV-Msg02"), &[], &sub).unwrap();
        wire.respond(&tlv_encode(&[
            (T_STATE, vec![2]),
            (T_PUBLIC_KEY, acc_eph.clone()),
            (T_ENCRYPTED_DATA, sealed),
        ]))
        .unwrap();

        // --- M3 -> M4: check the controller signs what it should --------------------------
        let (_, body) = wire.read_request().unwrap();
        let m3 = tlv_decode(&body);
        let plain = open(
            &encrypt_key,
            nonce(b"PV-Msg03"),
            &[],
            tlv_get(&m3, T_ENCRYPTED_DATA).unwrap(),
        )
        .unwrap();
        let inner = tlv_decode(&plain);
        let ctrl_id = tlv_get(&inner, T_IDENTIFIER).unwrap().to_vec();
        let ctrl_sig = tlv_get(&inner, T_SIGNATURE).unwrap().to_vec();
        // The controller's long-term key is what a real accessory stored at pair time; here it
        // is recomputed from the same seed the test handed the controller.
        let ctrl_ltpk = keypair(&from_hex(CONTROLLER_SEED_HEX).unwrap())
            .unwrap()
            .public_key()
            .as_ref()
            .to_vec();
        let mut expect = ctrl_eph.clone();
        expect.extend_from_slice(&ctrl_id);
        expect.extend_from_slice(&acc_eph);
        verify_ed25519(&ctrl_ltpk, &expect, &ctrl_sig).expect("controller proved itself");
        wire.respond(&tlv_encode(&[(T_STATE, vec![4])])).unwrap();

        // --- The encrypted session --------------------------------------------------------
        let read_key = hkdf(b"Control-Salt", b"Control-Write-Encryption-Key", &shared);
        let write_key = hkdf(b"Control-Salt", b"Control-Read-Encryption-Key", &shared);

        let mut len = [0u8; 2];
        wire.read_exact(&mut len).unwrap();
        let mut sealed = vec![0u8; u16::from_le_bytes(len) as usize + 16];
        wire.read_exact(&mut sealed).unwrap();
        let request = open(&read_key, nonce(&0u64.to_le_bytes()), &len, &sealed).unwrap();
        assert!(
            String::from_utf8_lossy(&request).starts_with("GET /accessories "),
            "{}",
            String::from_utf8_lossy(&request)
        );

        // Answer the way a real ecobee does: `Transfer-Encoding: chunked`, split over several
        // encrypted frames. Both halves of that caught this code out on real hardware — the
        // chunk-size prefixes were handed to the JSON parser, and the reader stopped after the
        // first frame because there was no `Content-Length` telling it to wait.
        let half = reply.len() / 2;
        let message = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/hap+json\r\n\
             Transfer-Encoding: chunked\r\n\r\n{:X}\r\n{}\r\n{:X}\r\n{}\r\n0\r\n\r\n",
            half,
            &reply[..half],
            reply.len() - half,
            &reply[half..],
        );
        for (i, chunk) in message.as_bytes().chunks(1024).enumerate() {
            let aad = (chunk.len() as u16).to_le_bytes();
            let sealed = seal(&write_key, nonce(&(i as u64).to_le_bytes()), &aad, chunk).unwrap();
            let mut frame = aad.to_vec();
            frame.extend_from_slice(&sealed);
            wire.write(&frame).unwrap();
        }
    }

    const CONTROLLER_SEED_HEX: &str =
        "4242424242424242424242424242424242424242424242424242424242424242";

    #[test]
    fn pair_verify_opens_a_session_and_carries_a_real_request() {
        let acc_seed = [7u8; 32];
        let acc_id = "AA:BB:CC:DD:EE:FF".to_string();
        // Big enough to span several encrypted frames, the way a real accessory database does.
        // A one-frame reply passed even while the chunked handling was broken.
        let services: Vec<String> = (0..40)
            .map(|i| format!(r#"{{"iid":{i},"type":"8A","characteristics":[{{"iid":{i},"type":"11","value":21.5}}]}}"#))
            .collect();
        let reply = format!(
            r#"{{"accessories":[{{"aid":1,"services":[{}]}}]}}"#,
            services.join(",")
        );
        assert!(
            reply.len() > 2048,
            "the reply must span frames to be worth testing"
        );

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let accessory = {
            let (id, reply) = (acc_id.clone(), reply.clone());
            std::thread::spawn(move || fake_accessory(listener, acc_seed, id, reply))
        };

        let pairing = Pairing {
            accessory_id: acc_id,
            accessory_ltpk: hex::encode(keypair(&acc_seed).unwrap().public_key().as_ref()),
            controller_id: "6E1B0F4A-0000-4000-8000-000000000001".into(),
            controller_sk: CONTROLLER_SEED_HEX.into(),
        };

        let mut session = Session::open("127.0.0.1", port, &pairing).expect("pair verify");
        let response = session.http("GET", "/accessories", None).expect("request");

        assert_eq!(response.status, 200);
        assert_eq!(response.body, reply);
        accessory.join().unwrap();
    }

    #[test]
    fn a_session_refuses_an_accessory_that_is_not_the_one_we_paired_with() {
        // A different accessory at the same address must not silently be accepted — that is
        // the whole reason the long-term key is checked at all.
        let acc_seed = [7u8; 32];
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                fake_accessory(listener, acc_seed, "AA:BB:CC:DD:EE:FF".into(), "{}".into())
            }));
        });

        let pairing = Pairing {
            accessory_id: "11:22:33:44:55:66".into(), // not who answers
            accessory_ltpk: hex::encode(keypair(&acc_seed).unwrap().public_key().as_ref()),
            controller_id: "6E1B0F4A-0000-4000-8000-000000000001".into(),
            controller_sk: CONTROLLER_SEED_HEX.into(),
        };

        // `.err()` rather than `unwrap_err()`: a Session holds session keys and deliberately
        // has no Debug, so there is nothing for a panic message to print them from.
        let err = Session::open("127.0.0.1", port, &pairing)
            .err()
            .expect("a mismatched accessory id must be refused");
        assert!(err.contains("11:22:33:44:55:66"), "{err}");
    }
}
