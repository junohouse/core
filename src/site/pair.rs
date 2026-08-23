//! Pairing a phone, and proving to be one afterwards.
//!
//! ```text
//!   POST /pair/begin      -> { pin, expires }         someone standing at the configurator
//!   POST /pair/complete   { pubkey, pin, label }
//!                         -> { controller_pubkey, site_id, fingerprint }
//!
//!   POST /session/begin   { fingerprint } -> { challenge, expires }
//!   POST /session/complete{ fingerprint, signature } -> { ticket, exp }
//! ```
//!
//! # The PIN is the out-of-band channel, and that is the whole security argument
//!
//! mDNS says *where* the controller is. It cannot say *which* controller, because anything on
//! the LAN can announce the same service type with the same TXT record. So the exchange is
//! bound to something an attacker on the network cannot see: six digits shown on a screen in
//! the house, that somebody reads and types into the phone in their hand.
//!
//! Which is why the PIN is single-use and short-lived. A PIN that can be used twice pairs the
//! person who was looking over the shoulder as well as the person holding the phone, and there
//! is no later moment at which that is discovered — a second pinned key looks exactly like a
//! second family member's tablet.
//!
//! # And why pairing is not authentication
//!
//! Pairing pins a key. It does not hand out a grant. Afterwards a peer proves it holds the
//! private half by signing a challenge this controller made, and *that* produces a ticket
//! ([`super::ticket`]). Two steps rather than one, because a long-lived bearer credential
//! handed out at pairing time would be the thing on the phone's disk that never expires.

use super::{Identity, fingerprint_of, now, ticket};
use crate::house::store::Store;
use anyhow::{Result, anyhow, bail};
use serde::{Deserialize, Serialize};

/// How long a PIN is good for. Long enough to walk from the controller to the phone, short
/// enough that one left on a screen overnight is not a way in.
pub const PIN_TTL: i64 = 300;

/// How long a challenge is good for. This is a round trip, not a human action.
pub const CHALLENGE_TTL: i64 = 60;

#[derive(Debug, Serialize)]
pub struct Begun {
    pub pin: String,
    pub expires: i64,
}

#[derive(Debug, Deserialize)]
pub struct Complete {
    /// The phone's Ed25519 public key, hex.
    pub pubkey: String,
    pub pin: String,
    #[serde(default)]
    pub label: String,
}

#[derive(Debug, Serialize)]
pub struct Paired {
    pub controller_pubkey: String,
    pub site_id: String,
    /// What this peer will be known as. The phone should keep it — it is what `/session/begin`
    /// is asked for, and re-deriving it needs a SHA-256 the app may not want to implement.
    pub fingerprint: String,
}

/// Open a pairing window and produce the number to show on the configurator.
///
/// `person` is who is being paired, when the configurator knows — the phone then arrives
/// already belonging to somebody, rather than as an anonymous device that has to be assigned
/// afterwards and usually is not.
pub fn begin(store: &Store, person: Option<i64>, label: &str) -> Result<Begun> {
    // Tidy first. Not for space — for the property that a PIN is unique while it is live, which
    // a stale row could otherwise collide with.
    store.expire_pairings(now())?;

    let mut bytes = [0u8; 4];
    ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut bytes)
        .map_err(|_| anyhow!("no secure randomness available"))?;
    // Six digits, from real randomness rather than a clock or a counter. A PIN derived from
    // the time is guessable by anything that knows roughly when the button was pressed.
    let pin = format!("{:06}", u32::from_be_bytes(bytes) % 1_000_000);
    let expires = now() + PIN_TTL;
    store.begin_pairing(&pin, expires, person, label)?;
    Ok(Begun { pin, expires })
}

/// Finish pairing: consume the PIN, pin the key.
pub fn complete(store: &Store, identity: &Identity, request: &Complete) -> Result<Paired> {
    let public =
        hex::decode(request.pubkey.trim()).map_err(|_| anyhow!("the public key is not hex"))?;
    if public.len() != 32 {
        bail!(
            "an Ed25519 public key is 32 bytes; this one is {}",
            public.len()
        );
    }

    // Consumes the row. A wrong or expired PIN is indistinguishable from here on purpose:
    // telling somebody which of the two it was tells them whether they are guessing in the
    // right window.
    let Some((person, opened_for)) = store.take_pairing(request.pin.trim(), now())? else {
        bail!("that PIN is not valid");
    };

    let fingerprint = fingerprint_of(&public);
    let label = if request.label.trim().is_empty() {
        opened_for
    } else {
        request.label.trim().to_string()
    };
    store.save_peer(&fingerprint, &hex::encode(&public), &label, person)?;

    Ok(Paired {
        controller_pubkey: identity.public_hex(),
        site_id: identity.site_id.clone(),
        fingerprint,
    })
}

#[derive(Debug, Serialize)]
pub struct Challenge {
    /// Random bytes, hex. Signed by the peer and handed straight back.
    pub challenge: String,
    pub expires: i64,
}

/// Start a handshake: a nonce for a known peer to sign.
///
/// The challenge is signed by *this controller* and handed to the caller rather than stored, so
/// nothing has to be remembered between the two halves of a handshake — no table, no eviction,
/// no way for a controller under load to forget a challenge it issued a moment ago. It carries
/// its own expiry and its own subject, and it cannot be edited because the signature covers
/// both.
pub fn challenge(store: &Store, identity: &Identity, fingerprint: &str) -> Result<Challenge> {
    // A challenge for a peer we have never seen is refused here rather than at the second step.
    // There is nothing secret about which fingerprints are paired — the caller supplied it —
    // and failing now saves a signature verification against a key that does not exist.
    if store.peer(fingerprint)?.is_none() {
        bail!("that device is not paired with this controller");
    }
    let mut nonce = [0u8; 24];
    ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut nonce)
        .map_err(|_| anyhow!("no secure randomness available"))?;

    let expires = now() + CHALLENGE_TTL;
    let body = challenge_body(fingerprint, &hex::encode(nonce), expires);
    let signature = identity.sign(body.as_bytes());
    Ok(Challenge {
        challenge: format!("{body}.{}", hex::encode(signature)),
        expires,
    })
}

/// What the peer actually signs, and what this controller signed to prove it issued it.
///
/// The fingerprint is in here, which is what stops a challenge issued to one device being
/// completed by another — otherwise anything that could observe one handshake could replay its
/// nonce as its own.
fn challenge_body(fingerprint: &str, nonce: &str, expires: i64) -> String {
    format!("juno-challenge.{fingerprint}.{nonce}.{expires}")
}

#[derive(Debug, Deserialize)]
pub struct Answer {
    pub challenge: String,
    /// The peer's Ed25519 signature over the challenge, hex.
    pub signature: String,
    /// What the ticket is being asked for. Narrowed to what this peer is allowed — asking for
    /// `admin` does not make it so.
    #[serde(default)]
    pub scope: Vec<String>,
}

/// Finish a handshake and issue a ticket.
pub fn session(store: &Store, identity: &Identity, answer: &Answer) -> Result<(String, i64)> {
    let (body, signature) = answer
        .challenge
        .rsplit_once('.')
        .ok_or_else(|| anyhow!("that is not a challenge from this controller"))?;
    let signature = hex::decode(signature).map_err(|_| anyhow!("the challenge is malformed"))?;

    // Ours, first. Everything parsed out of `body` below is attacker-supplied until this line
    // has run — including the fingerprint the peer is claiming to be.
    super::verify(identity.public_key(), body.as_bytes(), &signature)
        .map_err(|_| anyhow!("that challenge was not issued by this controller"))?;

    let mut parts = body.split('.');
    if parts.next() != Some("juno-challenge") {
        bail!("that is not a challenge");
    }
    let fingerprint = parts.next().unwrap_or_default().to_string();
    let _nonce = parts.next();
    let expires: i64 = parts
        .next()
        .and_then(|e| e.parse().ok())
        .ok_or_else(|| anyhow!("the challenge has no expiry"))?;
    if expires <= now() {
        bail!("that challenge has expired");
    }

    let Some(peer) = store.peer(&fingerprint)? else {
        bail!("that device is not paired with this controller");
    };
    let public = hex::decode(&peer.pubkey).map_err(|_| anyhow!("the pinned key is not hex"))?;
    let peer_signature =
        hex::decode(answer.signature.trim()).map_err(|_| anyhow!("the signature is not hex"))?;
    super::verify(&public, answer.challenge.as_bytes(), &peer_signature)
        .map_err(|_| anyhow!("that device did not sign this challenge"))?;

    store.touch_peer(&fingerprint)?;

    let scope = granted(store, &peer, &answer.scope)?;
    let claims = ticket::Claims {
        sub: format!("peer:{fingerprint}"),
        scope,
        target: String::new(),
        exp: 0,
        iss: String::new(),
        person: peer.person,
    };
    let token = ticket::issue(identity, claims, ticket::DEFAULT_TTL);
    Ok((token, now() + ticket::DEFAULT_TTL))
}

/// Narrow what was asked for to what this peer's person may actually have.
///
/// A request that asks for nothing gets the ordinary set rather than an empty one, so a simple
/// client does not have to know the vocabulary. A request that asks for `admin` gets it only if
/// the person holding the device is an owner — which is the check that stops a guest's phone
/// from issuing itself the ticket that adds people.
fn granted(
    store: &Store,
    peer: &crate::house::store::Peer,
    asked: &[String],
) -> Result<Vec<String>> {
    let role = match peer.person {
        Some(id) => store.person(id)?.map(|p| p.role).unwrap_or_default(),
        // A shared panel with no person behind it drives the house and nothing else. It cannot
        // be an owner, because nobody can be held to what it did.
        None => "resident".to_string(),
    };
    let mut allowed = vec!["control".to_string(), "media".to_string()];
    if role == "owner" {
        allowed.push("admin".into());
        allowed.push("inventory".into());
        allowed.push("proxy".into());
        allowed.push("terminal".into());
    }
    if asked.is_empty() {
        return Ok(allowed);
    }
    Ok(asked
        .iter()
        .filter(|s| allowed.contains(s))
        .cloned()
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A phone with a key of its own, to pair.
    fn phone() -> (ring::signature::Ed25519KeyPair, Vec<u8>) {
        use ring::signature::KeyPair;
        let mut seed = [0u8; 32];
        ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut seed).unwrap();
        let keypair = ring::signature::Ed25519KeyPair::from_seed_unchecked(&seed).unwrap();
        let public = keypair.public_key().as_ref().to_vec();
        (keypair, public)
    }

    #[test]
    fn a_phone_pairs_once_and_then_authenticates_with_no_cloud_in_sight() {
        let store = Store::memory().unwrap();
        let identity = Identity::load_or_create(&store).unwrap();
        let owner = store.add_person("Sam", "sam@example.com", "owner").unwrap();
        let (keypair, public) = phone();

        let begun = begin(&store, Some(owner), "Sam's iPhone").unwrap();
        assert_eq!(begun.pin.len(), 6);

        let paired = complete(
            &store,
            &identity,
            &Complete {
                pubkey: hex::encode(&public),
                pin: begun.pin.clone(),
                label: String::new(),
            },
        )
        .unwrap();
        assert_eq!(paired.controller_pubkey, identity.public_hex());

        // The PIN is gone. Somebody who read it off the screen a moment later gets nothing —
        // this is the whole out-of-band argument, so it is the assertion that matters most.
        let (_, second) = phone();
        complete(
            &store,
            &identity,
            &Complete {
                pubkey: hex::encode(&second),
                pin: begun.pin,
                label: String::new(),
            },
        )
        .expect_err("a PIN must be single-use");

        // Handshake.
        let issued = challenge(&store, &identity, &paired.fingerprint).unwrap();
        let signature = keypair.sign(issued.challenge.as_bytes());
        let (token, _) = session(
            &store,
            &identity,
            &Answer {
                challenge: issued.challenge.clone(),
                signature: hex::encode(signature.as_ref()),
                scope: Vec::new(),
            },
        )
        .unwrap();

        let claims = ticket::check(identity.public_key(), &identity.site_id, &token).unwrap();
        assert_eq!(claims.sub, format!("peer:{}", paired.fingerprint));
        assert_eq!(claims.person, Some(owner));
        assert!(claims.has("admin"), "an owner's phone may manage the house");

        // A different key answering a challenge issued to this peer.
        let (other, _) = phone();
        let forged = other.sign(issued.challenge.as_bytes());
        session(
            &store,
            &identity,
            &Answer {
                challenge: issued.challenge,
                signature: hex::encode(forged.as_ref()),
                scope: Vec::new(),
            },
        )
        .expect_err("only the pinned key may complete its own challenge");
    }

    #[test]
    fn a_guests_phone_cannot_ask_its_way_into_being_an_owner() {
        let store = Store::memory().unwrap();
        let identity = Identity::load_or_create(&store).unwrap();
        let guest = store.add_person("Alex", "", "guest").unwrap();
        let (keypair, public) = phone();

        let begun = begin(&store, Some(guest), "Alex's phone").unwrap();
        let paired = complete(
            &store,
            &identity,
            &Complete {
                pubkey: hex::encode(&public),
                pin: begun.pin,
                label: String::new(),
            },
        )
        .unwrap();

        let issued = challenge(&store, &identity, &paired.fingerprint).unwrap();
        let signature = keypair.sign(issued.challenge.as_bytes());
        let (token, _) = session(
            &store,
            &identity,
            &Answer {
                challenge: issued.challenge,
                signature: hex::encode(signature.as_ref()),
                scope: vec!["admin".into(), "terminal".into(), "control".into()],
            },
        )
        .unwrap();

        let claims = ticket::check(identity.public_key(), &identity.site_id, &token).unwrap();
        assert!(claims.has("control"));
        assert!(!claims.has("admin"), "asking for admin does not confer it");
        assert!(!claims.has("terminal"));
    }

    #[test]
    fn an_unpaired_device_gets_no_challenge_to_work_with() {
        let store = Store::memory().unwrap();
        let identity = Identity::load_or_create(&store).unwrap();
        challenge(&store, &identity, &"ab".repeat(32)).expect_err("not paired");
    }

    #[test]
    fn unpairing_takes_effect_immediately_rather_than_at_the_next_expiry() {
        let store = Store::memory().unwrap();
        let identity = Identity::load_or_create(&store).unwrap();
        let (keypair, public) = phone();
        let begun = begin(&store, None, "Kitchen panel").unwrap();
        let paired = complete(
            &store,
            &identity,
            &Complete {
                pubkey: hex::encode(&public),
                pin: begun.pin,
                label: String::new(),
            },
        )
        .unwrap();

        let issued = challenge(&store, &identity, &paired.fingerprint).unwrap();
        assert!(store.forget_peer(&paired.fingerprint).unwrap());

        // The challenge is still perfectly valid and still correctly signed. The peer is gone,
        // and that is what makes unpairing mean something before the ticket TTL runs out.
        let signature = keypair.sign(issued.challenge.as_bytes());
        session(
            &store,
            &identity,
            &Answer {
                challenge: issued.challenge,
                signature: hex::encode(signature.as_ref()),
                scope: Vec::new(),
            },
        )
        .expect_err("an unpaired device must not be able to finish a handshake it had started");
    }
}
