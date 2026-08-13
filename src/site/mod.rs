//! Who this controller is, and who is allowed to talk to it.
//!
//! Everything that reaches the house from outside the LAN authenticates against what is in
//! here. It is deliberately small and deliberately offline: a controller in a house with a
//! dead uplink must still let the family in, and must still let a dealer in if the dealer was
//! given a capability before the line went down.
//!
//! ```text
//!   identity   one long-lived Ed25519 key, made on first boot and never sent anywhere
//!   pair       a PIN shown on the controller, exchanged for pinned public keys
//!   ticket     short-lived, scoped, signed by the controller — the thing requests carry
//!   capability short-lived, scoped, signed by *the cloud* — how a dealer gets in
//!   people     who lives here, and which of them a request is acting as
//! ```
//!
//! # Why the cloud is not in the pairing path
//!
//! Pairing is the one moment where a controller and a phone decide to trust each other
//! forever. Routing that through a service means the service can insert itself into it, and
//! means a house with no internet cannot set up the app it just bought. So pairing is mDNS to
//! find it, a PIN read off the configurator to prove the person is standing there, and a public
//! key each way. The cloud finds out later, or never.
//!
//! # Why revocation is expiry
//!
//! There is no revocation list, and there should not be one: a list has to be *reachable* to be
//! consulted, which puts the network back in the path of every check. Tickets last hours,
//! capabilities last a day, and both are re-issued by something that had to authenticate to
//! issue them. Taking access away is refusing the next issue.
//!
//! The one exception is a peer: unpairing a phone deletes its pinned key here, immediately, and
//! that is a local write.

pub mod capability;
pub mod link;
pub mod network;
pub mod pair;
pub mod people;
pub mod ticket;

use crate::house::store::Store;
use anyhow::{Context, Result, anyhow};
use ring::signature::KeyPair;

/// Where the seed lives in `config.db`'s `meta` table.
///
/// In `config.db` rather than a file beside it because `config.db` is the backup artifact —
/// §7. A restore that brings back the house but not its identity is a restore where every
/// paired phone stops working and every dealer capability is addressed to a site that no
/// longer exists.
const SEED_KEY: &str = "site.seed";
const SITE_KEY: &str = "site.id";
/// The cloud's signing key, pinned. Set once at registration; see [`capability`].
pub const CLOUD_KEY: &str = "site.cloud_pubkey";

/// This controller's long-lived identity.
///
/// Cheap to build — deriving an Ed25519 keypair from a stored seed is microseconds — so it is
/// loaded per request rather than held somewhere and threaded through every call site. That is
/// not an optimisation deferred; it is the reason there is no `Arc<Mutex<Identity>>` anywhere.
pub struct Identity {
    /// Never leaves this struct, never leaves the process, never goes in a log line.
    keypair: ring::signature::Ed25519KeyPair,
    /// Stable across restarts and across a restore. What a capability is addressed to.
    pub site_id: String,
}

impl Identity {
    /// Load the controller's identity, making one the first time.
    ///
    /// The seed is generated here and immediately written; a controller that generated a key,
    /// answered one request with it and then failed to save it would hand out tickets nothing
    /// could verify after a restart.
    pub fn load_or_create(store: &Store) -> Result<Self> {
        let seed = match store.meta(SEED_KEY)? {
            Some(hex) => hex::decode(hex).context("site.seed is not hex")?,
            None => {
                let mut seed = [0u8; 32];
                ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut seed)
                    .map_err(|_| anyhow!("no secure randomness available"))?;
                store.set_meta(SEED_KEY, &hex::encode(seed))?;
                seed.to_vec()
            }
        };
        let keypair = ring::signature::Ed25519KeyPair::from_seed_unchecked(&seed)
            .map_err(|_| anyhow!("the stored site seed is not a valid Ed25519 seed"))?;

        let site_id = match store.meta(SITE_KEY)? {
            Some(id) => id,
            None => {
                // Derived from the key rather than random, so it is the same site id on both
                // sides of a restore even if the meta row were somehow lost. Twelve hex
                // characters: long enough that two houses will not collide, short enough to
                // read down a phone line to somebody.
                let id = fingerprint_of(keypair.public_key().as_ref())[..12].to_string();
                store.set_meta(SITE_KEY, &id)?;
                id
            }
        };
        Ok(Self { keypair, site_id })
    }

    pub fn public_key(&self) -> &[u8] {
        self.keypair.public_key().as_ref()
    }

    /// Hex of the public key. What a phone pins at pairing time.
    pub fn public_hex(&self) -> String {
        hex::encode(self.public_key())
    }

    /// The short form, for the mDNS TXT record and for reading aloud.
    ///
    /// **A fingerprint in a TXT record is a hint, not authentication.** mDNS is unauthenticated
    /// and trivially spoofable — anything on the LAN can announce this service type with any
    /// TXT it likes. Its only job is to let a phone that has already paired notice "this is
    /// probably my controller" before it spends a handshake finding out. The handshake against
    /// the pinned key is what decides.
    pub fn fingerprint(&self) -> String {
        fingerprint_of(self.public_key())
    }

    pub fn sign(&self, message: &[u8]) -> Vec<u8> {
        self.keypair.sign(message).as_ref().to_vec()
    }
}

/// SHA-256 of a public key, hex. Used for the site id, for peer identity, and for the TXT hint.
pub fn fingerprint_of(public_key: &[u8]) -> String {
    use sha2::Digest;
    hex::encode(sha2::Sha256::digest(public_key))
}

/// Check an Ed25519 signature against a raw 32-byte public key.
pub fn verify(public_key: &[u8], message: &[u8], signature: &[u8]) -> Result<()> {
    ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, public_key)
        .verify(message, signature)
        .map_err(|_| anyhow!("signature does not verify"))
}

/// Unix seconds. Signed, because every expiry comparison here is arithmetic on it and an
/// unsigned clock that goes backwards during an NTP step wraps instead of going negative.
pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// What this controller's own hardware is doing.
///
/// The first caller starts a background sampler; everybody after that reads its latest sample.
/// It has to work that way: CPU percentage and network throughput are differences between two
/// readings, so a function that built a sampler, read it once and returned would report `0.0%`
/// every time — correct by the letter of the API and useless. See [`sysmon`].
///
/// `None` only in the second or two before the first sample lands.
pub fn stats() -> Option<sysmon::Stats> {
    use std::sync::OnceLock;
    static LATEST: OnceLock<std::sync::Arc<parking_lot::Mutex<Option<sysmon::Stats>>>> =
        OnceLock::new();

    let latest = LATEST.get_or_init(|| {
        let latest = std::sync::Arc::new(parking_lot::Mutex::new(None));
        let writer = std::sync::Arc::clone(&latest);
        std::thread::spawn(move || {
            let mut monitor = sysmon::Monitor::new();
            loop {
                let sample = monitor.sample();
                *writer.lock() = Some(sample);
                // Fifteen seconds. This is a house's controller, not a datacentre: nobody is
                // graphing sub-minute CPU, and a tighter loop is work the box does instead of
                // answering a light switch.
                std::thread::sleep(std::time::Duration::from_secs(15));
            }
        });
        latest
    });
    latest.lock().clone()
}

/// What this controller says about itself before anyone has authenticated.
///
/// Served at `/.well-known/juno`. Everything in it is public by design: the site id and the
/// key fingerprint are what a phone compares against what it pinned, and a service list is
/// what a house with `ai` on a second box needs so the app never has to be told which
/// deployment it is talking to (Rule 2).
pub fn well_known(identity: &Identity, services: Vec<serde_json::Value>) -> serde_json::Value {
    serde_json::json!({
        "site_id": identity.site_id,
        "pubkey_fingerprint": identity.fingerprint(),
        "pubkey": identity.public_hex(),
        "services": services,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_identity_survives_a_restart_and_is_the_same_one() {
        let store = Store::memory().unwrap();
        let first = Identity::load_or_create(&store).unwrap();
        let second = Identity::load_or_create(&store).unwrap();
        assert_eq!(first.public_hex(), second.public_hex());
        assert_eq!(first.site_id, second.site_id);
        // The site id is the head of the fingerprint, which is what makes it recoverable from
        // the key alone if the meta row is ever lost.
        assert!(first.fingerprint().starts_with(&first.site_id));

        let signature = first.sign(b"hello");
        verify(second.public_key(), b"hello", &signature).expect("the same key both times");
        verify(second.public_key(), b"goodbye", &signature)
            .expect_err("a signature over one message must not verify another");
    }
}
