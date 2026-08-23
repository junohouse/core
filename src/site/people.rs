//! Who lives here.
//!
//! Thin over [`crate::house::store`], and here rather than in a route handler for the two rules
//! that will otherwise be forgotten: a household cannot be left without an owner, and a role has
//! to be one of the three the rest of the system checks against.
//!
//! # Why the controller keeps this at all, when the cloud has accounts
//!
//! Two different questions. The cloud answers "is this person who they say they are" — an email
//! address, a password, a second factor. The controller answers "may they come into *this*
//! house, and as whom" — and that has to be answerable with the uplink down, and has to be
//! revocable by the household without asking anybody's permission.
//!
//! It is also the identity the history is attributed to. `events.actor` and `intents` record
//! which person did a thing, so the assistant can say "you usually turn this off around now" to
//! the person who usually does, rather than to whoever happens to be holding the tablet. That
//! only works if a person is a row that outlives the phone, the account and the app reinstall.

use crate::house::store::{Person, Store};
use anyhow::{Result, bail};

/// The three roles the rest of the system checks against.
///
/// - `owner` — may pair devices, manage people, and let dealers in.
/// - `resident` — may drive the house.
/// - `guest` — may drive whatever an owner scoped for them.
pub const ROLES: [&str; 3] = ["owner", "resident", "guest"];

fn check_role(role: &str) -> Result<()> {
    if !ROLES.contains(&role) {
        bail!("role must be one of {}", ROLES.join(", "));
    }
    Ok(())
}

/// Reject an address that is obviously not one before it reaches a unique index.
///
/// Deliberately not a full RFC 5322 parser: the only thing that proves an address works is
/// sending to it, so anything stricter than this buys nothing and rejects real addresses. Blank
/// is allowed and means "this person never leaves the LAN".
fn check_email(email: &str) -> Result<()> {
    let email = email.trim();
    if email.is_empty() {
        return Ok(());
    }
    match email.split_once('@') {
        Some((local, domain))
            if !local.is_empty() && domain.contains('.') && !domain.starts_with('.') =>
        {
            Ok(())
        }
        _ => bail!("that does not look like an email address"),
    }
}

pub fn add(store: &Store, name: &str, email: &str, role: &str) -> Result<Person> {
    let name = name.trim();
    if name.is_empty() {
        bail!("a person needs a name");
    }
    check_role(role)?;
    check_email(email)?;
    if !email.trim().is_empty() && store.person_by_email(email)?.is_some() {
        bail!("somebody here already uses that address");
    }
    let id = store.add_person(name, email, role)?;
    store
        .person(id)?
        .ok_or_else(|| anyhow::anyhow!("the person was not saved"))
}

pub fn update(store: &Store, id: i64, name: &str, email: &str, role: &str) -> Result<Person> {
    let Some(existing) = store.person(id)? else {
        bail!("no such person");
    };
    check_role(role)?;
    check_email(email)?;
    // Demoting the last owner locks the household out of its own controller: nobody can pair a
    // new phone, nobody can promote anybody back, and the only way in is a factory reset that
    // takes every pairing with it.
    if existing.role == "owner" && role != "owner" && owners(store)? <= 1 {
        bail!("this is the only owner; make somebody else an owner first");
    }
    if let Some(other) = store.person_by_email(email)?
        && other.id != id
    {
        bail!("somebody here already uses that address");
    }
    store.update_person(id, name.trim(), email, role)?;
    store
        .person(id)?
        .ok_or_else(|| anyhow::anyhow!("the person disappeared while being saved"))
}

pub fn remove(store: &Store, id: i64) -> Result<()> {
    let Some(existing) = store.person(id)? else {
        bail!("no such person");
    };
    if existing.role == "owner" && owners(store)? <= 1 {
        bail!("this is the only owner; make somebody else an owner first");
    }
    store.remove_person(id)?;
    Ok(())
}

/// Give somebody remote access, or take it away.
///
/// The controller is the authority here, not the cloud. An account can exist up there and still
/// not reach this house; that is the point, and it is what makes revocation work when the line
/// is down — the next request in is refused by a row that was written locally.
///
/// Granting needs an address, because remote access is a sign-in and there is nothing to sign in
/// as without one.
pub fn set_remote(store: &Store, id: i64, allowed: bool) -> Result<Person> {
    let Some(person) = store.person(id)? else {
        bail!("no such person");
    };
    if allowed && person.email.trim().is_empty() {
        bail!(
            "{} needs an email address before they can sign in remotely",
            person.name
        );
    }
    store.set_person_remote(id, if allowed { "active" } else { "revoked" })?;
    store
        .person(id)?
        .ok_or_else(|| anyhow::anyhow!("the person disappeared while being saved"))
}

/// Whether an address may be used to reach this house right now.
///
/// What the remote link consults on every inbound request. A person whose grant was revoked is
/// refused here even though the cloud still knows perfectly well who they are.
pub fn remote_allowed(store: &Store, email: &str) -> Result<Option<Person>> {
    Ok(store
        .person_by_email(email)?
        .filter(|p| p.remote == "active"))
}

fn owners(store: &Store) -> Result<usize> {
    Ok(store.people()?.iter().filter(|p| p.role == "owner").count())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_household_cannot_be_left_without_an_owner() {
        let store = Store::memory().unwrap();
        let sam = add(&store, "Sam", "sam@example.com", "owner").unwrap();
        add(&store, "Alex", "alex@example.com", "resident").unwrap();

        remove(&store, sam.id).expect_err("the last owner may not be removed");
        update(&store, sam.id, "Sam", "sam@example.com", "resident")
            .expect_err("nor demoted, which is the same lockout by another route");

        let jo = add(&store, "Jo", "jo@example.com", "owner").unwrap();
        remove(&store, sam.id).expect("with a second owner, the first may go");
        assert_eq!(store.people().unwrap().len(), 2);
        assert!(store.person(jo.id).unwrap().is_some());
    }

    #[test]
    fn remote_access_is_the_controllers_decision_and_needs_an_address() {
        let store = Store::memory().unwrap();
        let panel = add(&store, "Kitchen", "", "resident").unwrap();
        set_remote(&store, panel.id, true).expect_err("nothing to sign in as");

        let sam = add(&store, "Sam", "Sam@Example.com", "owner").unwrap();
        // Stored folded, so the address somebody types in a different case still finds them.
        assert_eq!(sam.email, "sam@example.com");
        assert!(remote_allowed(&store, "sam@example.com").unwrap().is_none());

        set_remote(&store, sam.id, true).unwrap();
        assert!(remote_allowed(&store, "SAM@EXAMPLE.COM").unwrap().is_some());

        set_remote(&store, sam.id, false).unwrap();
        assert!(
            remote_allowed(&store, "sam@example.com").unwrap().is_none(),
            "revocation is a local write and takes effect at once"
        );
    }

    #[test]
    fn two_people_cannot_share_a_sign_in() {
        let store = Store::memory().unwrap();
        add(&store, "Sam", "sam@example.com", "owner").unwrap();
        add(&store, "Impostor", "SAM@example.com", "guest")
            .expect_err("case must not be a way around a unique address");
        add(&store, "Panel", "", "resident").unwrap();
        add(&store, "Other panel", "", "resident").expect("several people may have no address");
        add(&store, "Nope", "not-an-address", "guest").expect_err("obvious rubbish is refused");
    }
}
