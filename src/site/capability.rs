//! Letting a dealer in, with the cloud unreachable.
//!
//! Two independent claims have to both be true, and they are made by two different parties on
//! purpose:
//!
//! 1. **The cloud** says this technician works for this dealer and may work on this site, until
//!    a stated time. Signed with the cloud's key, which this controller pinned at registration.
//! 2. **The household** says that dealer may come in. Recorded here, by an owner, and never in
//!    the cloud.
//!
//! Collapsing those into one claim is the failure everybody ships: whoever issues the
//! credential can then also decide whose house it opens. Keeping them apart means a compromised
//! cloud can mint a capability for any technician it likes and still cannot get into a house
//! that never consented.
//!
//! # Nothing here touches the network
//!
//! Verification is a signature check against a pinned key and a row read from `config.db`. That
//! is not an optimization — dealer access has to keep working when the uplink is the thing the
//! dealer was called out to fix. It is also why revocation is expiry (see [`super`]): a
//! revocation list would have to be fetched, which puts the uplink back in the path.
//!
//! The escape hatch that does not need the network is the consent row: revoking consent is a
//! local write, and it takes effect on the next request.

use super::{Identity, ticket};
use crate::house::store::Store;
use anyhow::{Result, anyhow, bail};
use serde::{Deserialize, Serialize};

/// How long a ticket minted from a capability lasts. Shorter than a resident's, because a
/// technician's session is a visit rather than a life.
pub const DEALER_TTL: i64 = 3600;

/// What the cloud signs. Same wire shape as a [`ticket`] — `v1.<hex claims>.<hex signature>` —
/// so there is one encoder, one decoder and one set of corners in this system rather than two.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Capability {
    /// The dealer organization. What the household consented to, and what the audit trail names.
    pub dealer: String,
    /// The individual technician, so an audit line names a person and not just a company.
    #[serde(default)]
    pub technician: String,
    /// The site it is addressed to. Checked against this controller's own id, so a capability
    /// for one house cannot be presented to another — the single most likely way a fleet-wide
    /// credential goes wrong.
    pub site: String,
    /// What they may do here: any of the ticket scopes — usually `inventory`, `proxy`,
    /// `terminal`.
    pub permissions: Vec<String>,
    pub exp: i64,
}

/// Pin the cloud's signing key. Done once, at registration.
///
/// Refuses to move a key that is already pinned. Re-pinning is exactly what an attacker needs
/// — swap the key, then sign your own capabilities — and a legitimate key rotation is rare
/// enough to be worth a deliberate `clear_cloud_key` first.
pub fn pin_cloud_key(store: &Store, pubkey_hex: &str) -> Result<()> {
    let key = hex::decode(pubkey_hex.trim()).map_err(|_| anyhow!("the cloud key is not hex"))?;
    if key.len() != 32 {
        bail!(
            "an Ed25519 public key is 32 bytes; this one is {}",
            key.len()
        );
    }
    // A cleared key is stored as an empty string rather than deleted, so `Some("")` has to read
    // as unpinned here or `clear_cloud_key` would make rotation impossible instead of possible.
    match store.meta(super::CLOUD_KEY)?.filter(|k| !k.is_empty()) {
        Some(existing) if existing != pubkey_hex.trim() => {
            bail!("a different cloud key is already pinned; clear it deliberately to rotate")
        }
        _ => store.set_meta(super::CLOUD_KEY, pubkey_hex.trim())?,
    }
    Ok(())
}

pub fn clear_cloud_key(store: &Store) -> Result<()> {
    store.set_meta(super::CLOUD_KEY, "")?;
    Ok(())
}

/// Check a dealer's capability and, if the household agreed, issue a ticket for it.
///
/// The returned ticket is an ordinary controller-signed [`ticket::Claims`], so everything
/// downstream — the proxy, the terminal bridge, the inventory route — checks one kind of
/// credential and never learns that dealers exist.
pub fn admit(store: &Store, identity: &Identity, token: &str) -> Result<(String, Capability)> {
    let pinned = store
        .meta(super::CLOUD_KEY)?
        .filter(|k| !k.is_empty())
        .ok_or_else(|| {
            anyhow!("this controller is not registered, so no dealer can be admitted")
        })?;
    let cloud_key = hex::decode(&pinned).map_err(|_| anyhow!("the pinned cloud key is not hex"))?;

    let capability = read(&cloud_key, &identity.site_id, token)?;

    // The household's half. Deliberately checked after the signature and deliberately separate
    // from it — a valid credential from a real dealer still does not open a house that never
    // said yes.
    let consent = store
        .consent_for(&capability.dealer, super::now())?
        .ok_or_else(|| anyhow!("nobody here has agreed to let {} in", capability.dealer))?;

    // Consent may narrow what the cloud granted, never widen it. Both sides have to allow a
    // scope for it to survive.
    let scope: Vec<String> = if consent.scope.trim().is_empty() {
        capability.permissions.clone()
    } else {
        let agreed: Vec<&str> = consent.scope.split_whitespace().collect();
        capability
            .permissions
            .iter()
            .filter(|p| agreed.contains(&p.as_str()))
            .cloned()
            .collect()
    };
    if scope.is_empty() {
        bail!("that capability grants nothing this household agreed to");
    }

    // The ticket never outlives the capability behind it. Without the `min`, a capability with
    // ten minutes left would mint an hour of access.
    let ttl = DEALER_TTL.min(capability.exp - super::now()).max(60);
    let claims = ticket::Claims {
        sub: format!("dealer:{}", capability.dealer),
        scope,
        target: capability.technician.clone(),
        exp: 0,
        iss: String::new(),
        person: None,
    };
    Ok((ticket::issue(identity, claims, ttl), capability))
}

/// Verify a capability's signature and expiry without consulting consent.
///
/// Split out so a controller can *explain* a refusal — "we know who you are, this house has not
/// agreed" reads very differently to a technician than one flat rejection, and telling them
/// apart needs the two checks to be separable.
pub fn read(cloud_key: &[u8], site_id: &str, token: &str) -> Result<Capability> {
    let mut parts = token.split('.');
    match parts.next() {
        Some("v1") => {}
        _ => bail!("not a Juno capability"),
    }
    let payload = hex::decode(parts.next().ok_or_else(|| anyhow!("no claims"))?)
        .map_err(|_| anyhow!("capability claims are not hex"))?;
    let signature = hex::decode(parts.next().ok_or_else(|| anyhow!("not signed"))?)
        .map_err(|_| anyhow!("capability signature is not hex"))?;

    // Signature before parsing, for the reason given in `ticket`: everything below is
    // attacker-supplied bytes until the key has vouched for them.
    super::verify(cloud_key, &payload, &signature)
        .map_err(|_| anyhow!("that capability was not issued by this controller's cloud"))?;

    let capability: Capability = serde_json::from_slice(&payload)
        .map_err(|e| anyhow!("capability claims are not readable: {e}"))?;
    if capability.exp <= super::now() {
        bail!("that capability has expired");
    }
    if capability.site != site_id {
        bail!(
            "that capability is for site {}, not this one",
            capability.site
        );
    }
    Ok(capability)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::KeyPair;

    /// Stands in for the cloud's signing key.
    fn cloud_key() -> ring::signature::Ed25519KeyPair {
        let mut seed = [0u8; 32];
        ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut seed).unwrap();
        ring::signature::Ed25519KeyPair::from_seed_unchecked(&seed).unwrap()
    }

    fn sign(key: &ring::signature::Ed25519KeyPair, capability: &Capability) -> String {
        let payload = serde_json::to_vec(capability).unwrap();
        format!(
            "v1.{}.{}",
            hex::encode(&payload),
            hex::encode(key.sign(&payload).as_ref())
        )
    }

    fn capability(site: &str) -> Capability {
        Capability {
            dealer: "acme-av".into(),
            technician: "jo@acme-av.example".into(),
            site: site.into(),
            permissions: vec!["inventory".into(), "proxy".into(), "terminal".into()],
            exp: super::super::now() + 3600,
        }
    }

    #[test]
    fn a_dealer_needs_the_cloud_and_the_household_to_agree() {
        let store = Store::memory().unwrap();
        let identity = Identity::load_or_create(&store).unwrap();
        let cloud = cloud_key();
        pin_cloud_key(&store, &hex::encode(cloud.public_key().as_ref())).unwrap();

        let token = sign(&cloud, &capability(&identity.site_id));

        // Signed, in date, addressed here — and refused, because nobody in this house said yes.
        let refused = admit(&store, &identity, &token).unwrap_err().to_string();
        assert!(refused.contains("agreed"), "got: {refused}");

        let owner = store.add_person("Sam", "sam@example.com", "owner").unwrap();
        store
            .record_consent("acme-av", "inventory proxy", Some(owner), 0)
            .unwrap();

        let (issued, read_back) = admit(&store, &identity, &token).unwrap();
        assert_eq!(read_back.technician, "jo@acme-av.example");
        let claims = ticket::check(identity.public_key(), &identity.site_id, &issued).unwrap();
        assert_eq!(claims.sub, "dealer:acme-av");
        assert!(claims.has("proxy"));
        // Consent narrows. The cloud granted `terminal`; this household did not.
        assert!(!claims.has("terminal"), "consent may narrow, never widen");
    }

    #[test]
    fn revoking_consent_shuts_the_door_with_the_cloud_untouched() {
        let store = Store::memory().unwrap();
        let identity = Identity::load_or_create(&store).unwrap();
        let cloud = cloud_key();
        pin_cloud_key(&store, &hex::encode(cloud.public_key().as_ref())).unwrap();
        let token = sign(&cloud, &capability(&identity.site_id));
        let id = store.record_consent("acme-av", "", None, 0).unwrap();
        admit(&store, &identity, &token).expect("consented");

        assert!(store.revoke_consent(id).unwrap());
        admit(&store, &identity, &token)
            .expect_err("the capability is still valid; the house is not");
    }

    #[test]
    fn a_capability_for_another_house_does_not_open_this_one() {
        let store = Store::memory().unwrap();
        let identity = Identity::load_or_create(&store).unwrap();
        let cloud = cloud_key();
        pin_cloud_key(&store, &hex::encode(cloud.public_key().as_ref())).unwrap();
        store.record_consent("acme-av", "", None, 0).unwrap();

        let elsewhere = sign(&cloud, &capability("some-other-site"));
        let refused = admit(&store, &identity, &elsewhere)
            .unwrap_err()
            .to_string();
        assert!(refused.contains("site"), "got: {refused}");

        // And a capability the cloud did not sign at all.
        let impostor = cloud_key();
        let forged = sign(&impostor, &capability(&identity.site_id));
        admit(&store, &identity, &forged).expect_err("only the pinned key may vouch for a dealer");
    }

    #[test]
    fn the_pinned_cloud_key_does_not_move_by_accident() {
        let store = Store::memory().unwrap();
        let first = hex::encode(cloud_key().public_key().as_ref());
        pin_cloud_key(&store, &first).unwrap();
        pin_cloud_key(&store, &first).expect("re-pinning the same key is idempotent");
        pin_cloud_key(&store, &hex::encode(cloud_key().public_key().as_ref()))
            .expect_err("swapping the key is how somebody signs their own capabilities");
        clear_cloud_key(&store).unwrap();
        pin_cloud_key(&store, &hex::encode(cloud_key().public_key().as_ref()))
            .expect("rotation works, deliberately");
    }
}
