//! The site surface: who this controller is, who may reach it, and what is on its network.
//!
//! ```text
//!   GET  /.well-known/juno      site id, key fingerprint, services — before any auth
//!   GET  /site                  the same, plus whether the link is configured
//!   POST /site/register         {cloud_pubkey} — pin the cloud's signing key, once
//!
//!   POST /pair/begin            {person, label} -> {pin, expires}
//!   POST /pair/complete         {pubkey, pin, label} -> {controller_pubkey, site_id, …}
//!   POST /session/begin         {fingerprint} -> {challenge, expires}
//!   POST /session/complete      {challenge, signature, scope} -> {ticket, exp}
//!   GET  /peers                 paired devices; POST /peers/forget unpairs one
//!
//!   GET  /people                the household; POST /people, /people/update, /people/remove
//!   POST /people/remote         {id, allowed} — grant or revoke remote access
//!   GET  /consents              dealer access this household agreed to
//!   POST /consent/grant         {dealer, scope, granted_by, until}; /consent/revoke {id}
//!
//!   GET  /inventory             everything found on the network
//!   POST /inventory/scan        sweep now — a job, because it takes tens of seconds
//!   POST /inventory/note        {ip, label, note}; /inventory/forget {ip}
//!
//!   GET  /system                this box: CPU, memory, disks, network, temperature
//! ```
//!
//! Split out of [`super`]'s match rather than added to it: that function is four thousand
//! lines of house, and none of this is the house. It is who is *allowed* at the house.
//!
//! # These routes are not authenticated here
//!
//! Same as every other route in this process — see the note at the top of [`super`]. On the LAN
//! this is a service on a trusted network behind the configurator. What is authenticated is
//! everything arriving from **outside**, which comes down [`crate::site::link`] and is checked
//! there against the ticket scopes before it is forwarded here. That is deliberate and it is
//! the whole reason the link forwards to this API by HTTP rather than reaching into the
//! runtime: there is one set of routes and one place that decides they are allowed.
//!
//! ponytail: the day this port faces anything but the LAN, the check moves in front of this
//! function rather than into it — `ticket::check` on an `Authorization` header, scoped by
//! `link::scope_for`, which already exists and already knows which paths are management.

use crate::house::store::Store;
use crate::site::{self, Identity, capability, network, pair, people, ticket};
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::sync::Arc;

/// Answer, if this is one of ours. `None` means "not a site route", and [`super::route`]
/// carries on to the house.
pub fn route(
    rt: &Arc<Mutex<crate::runtime::Runtime>>,
    store: Option<&Arc<Mutex<Store>>>,
    jobs: &Arc<super::job::Jobs>,
    method: &str,
    path: &str,
    param: &dyn Fn(&str) -> Option<String>,
    body: &[u8],
) -> Option<Value> {
    // `/system` is the one route here that needs no store: it reads the machine, not the house.
    // Answering it before the store check means a controller running the in-memory demo still
    // reports its own hardware, which is exactly when somebody is watching it.
    if (method, path) == ("GET", "/system") {
        return Some(match site::stats() {
            Some(stats) => json!({ "stats": stats }),
            None => json!({ "error": "no sample yet" }),
        });
    }

    let ours = path.starts_with("/pair")
        || path.starts_with("/session/")
        || path.starts_with("/peers")
        || path.starts_with("/people")
        || path.starts_with("/consent")
        || path.starts_with("/inventory")
        || path.starts_with("/site")
        || path == "/.well-known/juno";
    if !ours {
        return None;
    }

    // Every one of these reads or writes something that has to survive a restart: a pinned key,
    // a person, a consent. A controller running without a store is the demo house, and pairing
    // a phone to something that forgets it at teatime is worse than refusing.
    let Some(held) = store else {
        return Some(json!({
            "error": "this controller is running without a store, so it has no identity to pair with"
        }));
    };
    let store = held.lock();
    let identity = match Identity::load_or_create(&store) {
        Ok(identity) => identity,
        Err(e) => return Some(json!({ "error": e.to_string() })),
    };

    let read = |value: &mut Value| -> Result<(), String> {
        *value = if body.is_empty() {
            json!({})
        } else {
            serde_json::from_slice(body).map_err(|e| format!("could not read that request: {e}"))?
        };
        Ok(())
    };
    let mut input = Value::Null;
    if method != "GET"
        && let Err(e) = read(&mut input)
    {
        return Some(json!({ "error": e }));
    }
    let field = |name: &str| -> String {
        input
            .get(name)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    let number = |name: &str| -> Option<i64> { input.get(name).and_then(Value::as_i64) };

    let answer = match (method, path) {
        // -- identity ----------------------------------------------------------------------
        ("GET", "/.well-known/juno") => site::well_known(
            &identity,
            vec![json!({ "name": "core", "port": 7420, "protocol": "http" })],
        ),

        ("GET", "/site") => json!({
            "site_id": identity.site_id,
            "fingerprint": identity.fingerprint(),
            "pubkey": identity.public_hex(),
            "registered": store
                .meta(site::CLOUD_KEY)
                .ok()
                .flatten()
                .is_some_and(|k| !k.is_empty()),
            "link": std::env::var("JUNO_LINK").unwrap_or_default(),
        }),

        ("POST", "/site/register") => {
            match capability::pin_cloud_key(&store, &field("cloud_pubkey")) {
                Ok(()) => json!({ "ok": true, "site_id": identity.site_id }),
                Err(e) => json!({ "error": e.to_string() }),
            }
        }

        // Attach this controller to a household in the cloud.
        //
        // The code is generated in the portal by somebody signed in there and typed in here by
        // somebody standing at the controller. Two things have to be true at once — an account
        // up there, physical access down here — and neither party can supply the other's half.
        // It is the pairing PIN argument (see `site::pair`) applied to the other direction.
        //
        // Sent as an ordinary HTTPS request rather than up the link: it is one call at setup
        // time, and doing it this way means the API needs no share of the link's socket.
        ("POST", "/site/bind") => match bind(&identity, field("code").trim()) {
            Ok(answer) => answer,
            Err(e) => json!({ "error": e }),
        },

        // -- pairing -----------------------------------------------------------------------
        ("POST", "/pair/begin") => match pair::begin(&store, number("person"), &field("label")) {
            Ok(begun) => json!(begun),
            Err(e) => json!({ "error": e.to_string() }),
        },

        ("POST", "/pair/complete") => match serde_json::from_slice(body)
            .map_err(|e| e.to_string())
            .and_then(|request: pair::Complete| {
                pair::complete(&store, &identity, &request).map_err(|e| e.to_string())
            }) {
            Ok(paired) => json!(paired),
            Err(e) => json!({ "error": e }),
        },

        ("POST", "/session/begin") => match pair::challenge(&store, &identity, &field("fingerprint"))
        {
            Ok(challenge) => json!(challenge),
            Err(e) => json!({ "error": e.to_string() }),
        },

        ("POST", "/session/complete") => match serde_json::from_slice(body)
            .map_err(|e| e.to_string())
            .and_then(|answer: pair::Answer| {
                pair::session(&store, &identity, &answer).map_err(|e| e.to_string())
            }) {
            Ok((token, exp)) => json!({ "ticket": token, "exp": exp }),
            Err(e) => json!({ "error": e }),
        },

        ("GET", "/peers") => match store.peers() {
            Ok(peers) => json!({ "peers": peers }),
            Err(e) => json!({ "error": e.to_string() }),
        },

        ("POST", "/peers/forget") => match store.forget_peer(&field("fingerprint")) {
            Ok(true) => json!({ "ok": true }),
            Ok(false) => json!({ "error": "no device is paired with that fingerprint" }),
            Err(e) => json!({ "error": e.to_string() }),
        },

        // -- who lives here ----------------------------------------------------------------
        ("GET", "/people") => match store.people() {
            Ok(people) => json!({ "people": people, "roles": people::ROLES }),
            Err(e) => json!({ "error": e.to_string() }),
        },

        ("POST", "/people") => match people::add(
            &store,
            &field("name"),
            &field("email"),
            &if field("role").is_empty() { "resident".into() } else { field("role") },
        ) {
            Ok(person) => json!({ "ok": true, "person": person }),
            Err(e) => json!({ "error": e.to_string() }),
        },

        ("POST", "/people/update") => match number("id") {
            Some(id) => match people::update(&store, id, &field("name"), &field("email"), &field("role")) {
                Ok(person) => json!({ "ok": true, "person": person }),
                Err(e) => json!({ "error": e.to_string() }),
            },
            None => json!({ "error": "id is required" }),
        },

        ("POST", "/people/remove") => match number("id") {
            Some(id) => match people::remove(&store, id) {
                Ok(()) => json!({ "ok": true }),
                Err(e) => json!({ "error": e.to_string() }),
            },
            None => json!({ "error": "id is required" }),
        },

        ("POST", "/people/remote") => match number("id") {
            Some(id) => {
                let allowed = input
                    .get("allowed")
                    .and_then(Value::as_bool)
                    // Absent reads as revoke. The safe direction for a field somebody forgot:
                    // a request that meant to grant and did not say so grants nothing, and the
                    // person tries again.
                    .unwrap_or(false);
                match people::set_remote(&store, id, allowed) {
                    Ok(person) => json!({ "ok": true, "person": person }),
                    Err(e) => json!({ "error": e.to_string() }),
                }
            }
            None => json!({ "error": "id is required" }),
        },

        // -- letting a dealer in -----------------------------------------------------------
        ("GET", "/consents") => match store.consents() {
            Ok(consents) => json!({ "consents": consents }),
            Err(e) => json!({ "error": e.to_string() }),
        },

        ("POST", "/consent/grant") => {
            let dealer = field("dealer");
            if dealer.trim().is_empty() {
                json!({ "error": "which dealer?" })
            } else {
                match store.record_consent(
                    dealer.trim(),
                    &field("scope"),
                    number("granted_by"),
                    number("until").unwrap_or(0),
                ) {
                    Ok(id) => json!({ "ok": true, "id": id }),
                    Err(e) => json!({ "error": e.to_string() }),
                }
            }
        }

        ("POST", "/consent/revoke") => match number("id") {
            Some(id) => match store.revoke_consent(id) {
                Ok(true) => json!({ "ok": true }),
                Ok(false) => json!({ "error": "no live consent with that id" }),
                Err(e) => json!({ "error": e.to_string() }),
            },
            None => json!({ "error": "id is required" }),
        },

        // -- what is on the network --------------------------------------------------------
        ("GET", "/inventory") => match store.inventory() {
            Ok(found) => json!({ "inventory": found, "ports": network::PORTS }),
            Err(e) => json!({ "error": e.to_string() }),
        },

        // A job, not an answer. Sweeping 254 addresses on four ports takes tens of seconds even
        // in parallel, and a request that waited for it is a spinner somebody force-quits. Same
        // shape as the driver setup flow: start it, watch `/events`, read the job.
        ("POST", "/inventory/scan") => {
            // Released before the job starts: the sweep is half a minute of network waiting,
            // and `config.db` is also the house's configuration — holding it that long would
            // stall every light switch in the building.
            drop(store);
            let writer = Arc::clone(held);
            let started = jobs.start(rt, "inventory", "network sweep", move |progress| {
                progress.note("sweeping the network");
                // ponytail: no hostnames yet. The map is where a name from mDNS would go; until
                // something fills it, a device is its address, its vendor and whatever a person
                // typed in as its label — which is what a dealer reads anyway. Reverse DNS is
                // the wrong source (most houses have no reverse zone and it is 254 more
                // timeouts); reading the `<title>` off port 80 is the one worth doing.
                let found = network::sweep(&Default::default());
                progress.note(&format!("found {}, writing them down", found.len()));
                let store = writer.lock();
                for device in &found {
                    // One failed row must not lose the other fifty — and must not lose the
                    // allowlist, which is what this table is for.
                    if let Err(e) = store.record_sighting(device) {
                        eprintln!("inventory: could not record {}: {e:#}", device.ip);
                    }
                }
                Ok(json!({ "found": found.len(), "devices": found }))
            });
            json!({ "ok": true, "job": started })
        }

        ("POST", "/inventory/note") => {
            let ip = field("ip");
            match store.annotate_sighting(&ip, &field("label"), &field("note")) {
                Ok(true) => json!({ "ok": true }),
                Ok(false) => json!({ "error": format!("{ip} is not in the inventory") }),
                Err(e) => json!({ "error": e.to_string() }),
            }
        }

        ("POST", "/inventory/forget") => match store.forget_sighting(&field("ip")) {
            Ok(true) => json!({ "ok": true }),
            Ok(false) => json!({ "error": "that address is not in the inventory" }),
            Err(e) => json!({ "error": e.to_string() }),
        },

        // A path in one of our prefixes that is not a route. Answered here rather than falling
        // through to the house, so `/people/typo` reads as a typo instead of as an unknown
        // house command.
        _ => {
            let _ = param;
            let _ = ticket::DEFAULT_TTL;
            json!({ "error": format!("no {method} {path}") })
        }
    };
    Some(answer)
}

/// Claim a bind code, proving with a signature that this is the controller it says it is.
///
/// The cloud is derived from `JUNO_LINK` rather than configured twice. Two addresses for one
/// service is two addresses to get out of step, and the failure — a controller that links to
/// one cloud and binds itself to another — is not one anybody would guess from the symptom.
fn bind(identity: &Identity, code: &str) -> Result<Value, String> {
    if code.is_empty() {
        return Err("a bind code is required — generate one in the portal".into());
    }
    let link = std::env::var("JUNO_LINK").unwrap_or_default();
    let link = link.trim();
    // The scheme follows the link's own. `wss://` means the cloud is behind TLS and so is this
    // call; `ws://` is a local one without it. Hard-coding `https` here worked in production and
    // made the whole flow untestable against a service on loopback, which is where it is
    // developed.
    let (scheme, rest) = match link {
        _ if link.starts_with("wss://") => ("https", &link[6..]),
        _ if link.starts_with("ws://") => ("http", &link[5..]),
        _ => return Err("this controller has no cloud configured — set JUNO_LINK".into()),
    };
    let host = rest.split('/').next().unwrap_or_default().to_string();
    if host.is_empty() {
        return Err("this controller has no cloud configured — set JUNO_LINK".into());
    }

    let signed = format!("juno-bind.{code}.{}", identity.site_id);
    let body = json!({
        "code": code,
        "site": identity.site_id,
        "pubkey": identity.public_hex(),
        "signature": hex::encode(identity.sign(signed.as_bytes())),
    })
    .to_string();

    let response = crate::transport::Http::request(
        &crate::driver::host::HttpRequest::new("POST", format!("{scheme}://{host}/site/bind"))
            .json(body),
    )?;
    if response.status != 200 {
        return Err(format!(
            "the cloud refused that code (HTTP {}): {}",
            response.status, response.body
        ));
    }
    serde_json::from_str(&response.body).map_err(|e| format!("the cloud answered oddly: {e}"))
}
