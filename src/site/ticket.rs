//! Short-lived, scoped grants, signed by the controller.
//!
//! A ticket is what a request carries once it has proved who it is. It is issued by the thing
//! holding the key — this controller — and it is checked by whatever the request reaches:
//! the media path in `ai`, the skills runtime, the device proxy. Those checkers hold the
//! controller's *public* key and nothing else, which is the point. Nothing downstream needs a
//! secret, so nothing downstream can mint a grant.
//!
//! ```text
//!   v1.<hex of the claims JSON>.<hex of the Ed25519 signature over those bytes>
//! ```
//!
//! Hex rather than base64 because `hex` is already a dependency and base64 is not, and because
//! nothing here is size-constrained: a ticket is a few hundred bytes on a header, once per
//! session. Do not "fix" this by adding a crate.
//!
//! # Why the signature is over the encoded bytes and not the parsed claims
//!
//! Re-serializing and signing the result is the classic way to build a token that verifies
//! something other than what it says. Two encoders disagree on field order or on how a float
//! is written, the bytes that were signed and the bytes that were read differ, and either the
//! token stops verifying (visible) or two different claim sets produce the same signature
//! (not). So: the payload is bytes, the signature covers those bytes, and parsing happens
//! *after* the signature checks out.

use super::{Identity, verify};
use anyhow::{Result, anyhow, bail};
use serde::{Deserialize, Serialize};

/// How long a ticket lasts unless the caller says otherwise.
///
/// Hours, not minutes: this is the whole revocation story (see the module note on [`super`]),
/// so it has to be short enough that a stolen one goes stale before it is useful and long
/// enough that a phone in a pocket is not re-handshaking through the evening.
pub const DEFAULT_TTL: i64 = 6 * 3600;

/// What a ticket grants, and to whom.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Claims {
    /// Who is asking. A peer fingerprint for a paired device, `dealer:<id>` for a technician,
    /// `skill:<name>` for a spawned skill.
    pub sub: String,
    /// What they may do. Checked by whoever consumes the ticket, not here — this module knows
    /// the grant is authentic, not whether it is sufficient.
    ///
    /// Known scopes: `control` (the house), `media` (a voice session), `inventory`,
    /// `proxy` (reach a device's own web UI), `terminal` (SSH/telnet to one), `admin`.
    pub scope: Vec<String>,
    /// What it is aimed at, when it is aimed at one thing: a LiveKit room, a device address, a
    /// skill's state prefix. Empty when the scope is not targeted.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub target: String,
    /// Unix seconds.
    pub exp: i64,
    /// The site that issued it. Checked, so a ticket from one house cannot be presented to
    /// another — which matters the moment a dealer's browser holds several at once.
    pub iss: String,
    /// Which person in the household this is being done *as*.
    ///
    /// The whole reason the assistant can say "you usually turn this off around now" to the
    /// right person. A phone is not a person — two people share a tablet in the kitchen — so
    /// this is the household identity, resolved at issue time from the peer, and it travels
    /// with the grant rather than being looked up again by everything downstream.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub person: Option<i64>,
}

impl Claims {
    pub fn has(&self, scope: &str) -> bool {
        self.scope.iter().any(|s| s == scope)
    }
}

/// Mint one. `ttl` is seconds from now.
pub fn issue(identity: &Identity, mut claims: Claims, ttl: i64) -> String {
    claims.iss = identity.site_id.clone();
    claims.exp = super::now() + ttl.clamp(60, 7 * 86_400);
    let payload = serde_json::to_vec(&claims).expect("claims are plain data");
    let signature = identity.sign(&payload);
    format!("v1.{}.{}", hex::encode(&payload), hex::encode(signature))
}

/// Check one against a public key, and return what it says.
///
/// `site_id` is compared against the issuer. Pass this controller's own id when checking a
/// ticket it issued; the check exists so that a browser holding grants for four houses cannot
/// have one of them replayed against another.
pub fn check(public_key: &[u8], site_id: &str, token: &str) -> Result<Claims> {
    let mut parts = token.split('.');
    match parts.next() {
        Some("v1") => {}
        _ => bail!("not a Juno ticket"),
    }
    let payload = hex::decode(
        parts
            .next()
            .ok_or_else(|| anyhow!("ticket has no claims"))?,
    )
    .map_err(|_| anyhow!("ticket claims are not hex"))?;
    let signature = hex::decode(
        parts
            .next()
            .ok_or_else(|| anyhow!("ticket is not signed"))?,
    )
    .map_err(|_| anyhow!("ticket signature is not hex"))?;
    if parts.next().is_some() {
        bail!("ticket has trailing rubbish");
    }

    // Signature first, always. Everything below this line is reading attacker-supplied bytes,
    // and it is only safe to do that once they are known to have come from the key.
    verify(public_key, &payload, &signature)?;

    let claims: Claims = serde_json::from_slice(&payload)
        .map_err(|e| anyhow!("ticket claims are not readable: {e}"))?;
    if claims.exp <= super::now() {
        bail!("ticket expired");
    }
    if claims.iss != site_id {
        bail!("ticket was issued for site {}, not {site_id}", claims.iss);
    }
    Ok(claims)
}

/// Read a `Authorization: Bearer <ticket>` header value.
pub fn from_header(value: &str) -> Option<&str> {
    value
        .strip_prefix("Bearer ")
        .or_else(|| value.strip_prefix("bearer "))
        .map(str::trim)
        .filter(|t| !t.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::house::store::Store;

    fn claims(sub: &str) -> Claims {
        Claims {
            sub: sub.into(),
            scope: vec!["control".into()],
            target: String::new(),
            exp: 0,
            iss: String::new(),
            person: Some(3),
        }
    }

    #[test]
    fn a_ticket_verifies_only_as_itself() {
        let store = Store::memory().unwrap();
        let identity = Identity::load_or_create(&store).unwrap();
        let token = issue(&identity, claims("peer:abc"), DEFAULT_TTL);

        let read = check(identity.public_key(), &identity.site_id, &token).unwrap();
        assert_eq!(read.sub, "peer:abc");
        assert_eq!(read.person, Some(3));
        assert!(read.has("control") && !read.has("admin"));

        // A ticket for one house presented to another. This is not hypothetical — a dealer's
        // browser holds several at once and they differ only in the claims.
        check(identity.public_key(), "some-other-site", &token)
            .expect_err("issuer must be checked");

        // Tampering with the claims without the key.
        let (head, tail) = token.rsplit_once('.').unwrap();
        let forged = format!("{}00.{tail}", &head[..head.len() - 2]);
        check(identity.public_key(), &identity.site_id, &forged)
            .expect_err("edited claims must not verify");

        // Somebody else's key.
        let other = Store::memory().unwrap();
        let other = Identity::load_or_create(&other).unwrap();
        check(other.public_key(), &identity.site_id, &token)
            .expect_err("a different controller must not verify this");
    }

    #[test]
    fn an_expired_ticket_is_refused() {
        let store = Store::memory().unwrap();
        let identity = Identity::load_or_create(&store).unwrap();
        // `issue` clamps the TTL upward, so an expired one has to be built by hand — which is
        // exactly the shape an attacker would use, and the reason `check` does not trust `exp`
        // to have been produced by `issue`.
        let mut expired = claims("peer:abc");
        expired.exp = super::super::now() - 1;
        expired.iss = identity.site_id.clone();
        let payload = serde_json::to_vec(&expired).unwrap();
        let token = format!(
            "v1.{}.{}",
            hex::encode(&payload),
            hex::encode(identity.sign(&payload))
        );
        let refused = check(identity.public_key(), &identity.site_id, &token).unwrap_err();
        assert!(refused.to_string().contains("expired"));
    }

    #[test]
    fn a_header_yields_the_ticket_and_nothing_else_does() {
        assert_eq!(from_header("Bearer v1.aa.bb"), Some("v1.aa.bb"));
        assert_eq!(from_header("Basic dXNlcjpwdw=="), None);
        assert_eq!(from_header("Bearer "), None);
    }
}
