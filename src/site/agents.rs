//! The services beside the controller, and how it finds them.
//!
//! ```text
//!   _juno-sysmon._tcp    what a box is doing — CPU, memory, disks, temperature
//!   _juno-netmon._tcp    what is on a network, and a way in to each of it
//!   _junoai._tcp         the reasoning layer — a turn of conversation in, a reply out
//! ```
//!
//! All three are optional and none is part of `junod`. A house with one controller and no managed
//! network needs neither; a site with three VLANs may want a `netmon` on each, which a module
//! inside this process could never be. And `netmon` in particular holds an SSH client and a TLS
//! client that deliberately verifies nothing — a long way from what should share an address
//! space with the pairing keys.
//!
//! # Found, or told
//!
//! mDNS first, because a controller that has to be configured to see the box next to it is a
//! controller somebody has to configure. `JUNO_SYSMON`, `JUNO_NETMON` and `JUNO_AI` name one
//! directly, for a different VLAN, a routed subnet, or anywhere multicast does not carry.
//!
//! **What mDNS says is a hint, not authentication** — the same rule as everywhere else in
//! [`super`]. Anything on the LAN can announce these service types. What stops that mattering is
//! that an agent off loopback requires a shared token, so an impostor answering a browse gets a
//! controller that cannot talk to it. An agent on loopback is on this box already, and something
//! that can bind a port here has better things to do than lie about disk space.
//!
//! # Discovery is cached, because browsing is slow and this is asked often
//!
//! A browse takes seconds. A screen polling `/system` every fifteen would spend most of its time
//! in mDNS. So an address is remembered until it stops answering, and re-found after that.

use crate::transport::Http;
use serde_json::{Value, json};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// How long a discovered address is trusted before it is looked for again.
///
/// Long, because the failure mode is mild: an agent that moved answers nothing, which is noticed
/// on the next request and re-discovered then. Short would mean browsing constantly for a
/// service that has not moved since it was installed.
const REMEMBER: Duration = Duration::from_secs(600);

/// How long to listen for an announcement.
///
/// Four seconds, for the same reason the driver setup flow waits five: browsing finds the
/// service and resolving it into an address is a second exchange. Two was enough to *find* an
/// agent and not always enough to hear all of its addresses — a responder answers on every
/// interface it has, and [`crate::discovery::mdns`] can only prefer a routable address over
/// loopback among the ones that actually arrived. Getting that wrong points a controller at
/// `127.0.0.1` for an agent on another box, which fails in a way nobody would guess from the
/// symptom.
///
/// It only runs on a cache miss, so the cost is a few seconds once every [`REMEMBER`].
const BROWSE: Duration = Duration::from_secs(4);

/// Which agent, and everything that differs between them.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Agent {
    System,
    Network,
    /// The AI server in the `ai` repo. Found here rather than by every screen separately so a
    /// phone off the house LAN — or one that cannot browse mDNS at all — reaches the assistant
    /// through the one address it already has. See [`crate::api::assistant`].
    Assistant,
}

impl Agent {
    fn service(self) -> &'static str {
        match self {
            Agent::System => "_juno-sysmon._tcp",
            Agent::Network => "_juno-netmon._tcp",
            // Deliberately not `_juno-ai._tcp`: this is the name the AI server has always
            // advertised and the one the voice firmware was built against. See
            // `crate::discovery::announce_controller` for why the two Juno services are named
            // apart at all.
            Agent::Assistant => "_junoai._tcp",
        }
    }

    /// The environment variable that names one directly, skipping discovery.
    fn configured(self) -> Option<String> {
        let name = match self {
            Agent::System => "JUNO_SYSMON",
            Agent::Network => "JUNO_NETMON",
            Agent::Assistant => "JUNO_AI",
        };
        std::env::var(name).ok().filter(|v| !v.trim().is_empty())
    }

    /// The shared secret, when the agent is not on loopback.
    fn token(self) -> Option<String> {
        let name = match self {
            Agent::System => "JUNO_SYSMON_TOKEN",
            Agent::Network => "JUNO_NETMON_TOKEN",
            // The AI server has no token. It is reached the way every other Juno service on
            // this LAN is reached, which is the note at the top of `super`.
            Agent::Assistant => return None,
        };
        std::env::var(name).ok().filter(|v| !v.is_empty())
    }

    /// The environment variable that names this agent, for an error a person has to act on.
    ///
    /// One accessor rather than the `match` that used to be written out at each error site: a
    /// third agent added there would have failed to compile in two places and named the wrong
    /// variable in any place somebody patched by hand.
    pub fn variable(self) -> &'static str {
        match self {
            Agent::System => "JUNO_SYSMON",
            Agent::Network => "JUNO_NETMON",
            Agent::Assistant => "JUNO_AI",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Agent::System => "system monitor",
            Agent::Network => "network monitor",
            Agent::Assistant => "AI server",
        }
    }
}

/// Where an agent was last seen, and when we last looked.
type Cache = parking_lot::Mutex<Option<(String, Instant)>>;

fn cache(agent: Agent) -> &'static Cache {
    static SYSTEM: OnceLock<Cache> = OnceLock::new();
    static NETWORK: OnceLock<Cache> = OnceLock::new();
    static ASSISTANT: OnceLock<Cache> = OnceLock::new();
    match agent {
        Agent::System => SYSTEM.get_or_init(|| parking_lot::Mutex::new(None)),
        Agent::Network => NETWORK.get_or_init(|| parking_lot::Mutex::new(None)),
        Agent::Assistant => ASSISTANT.get_or_init(|| parking_lot::Mutex::new(None)),
    }
}

/// `http://host:port` for an agent, if there is one.
pub fn find(agent: Agent) -> Option<String> {
    if let Some(configured) = agent.configured() {
        return Some(normalize(&configured));
    }

    {
        let held = cache(agent).lock();
        if let Some((base, found)) = held.as_ref()
            && found.elapsed() < REMEMBER
        {
            return Some(base.clone());
        }
    }

    // The lock is not held across the browse. Two requests arriving together would otherwise
    // queue behind two seconds of multicast, and the worst that happens without it is that both
    // of them look.
    let found = crate::discovery::mdns::scan(&[agent.service().to_string()], BROWSE)
        .into_iter()
        .next()
        .map(|found| format!("http://{}:{}", found.address, found.port))?;

    *cache(agent).lock() = Some((found.clone(), Instant::now()));
    tracing::info!("found the {} at {found}", agent.label());
    Some(found)
}

/// `host:port` into the base URL everything else here appends to.
///
/// Forgiving on purpose: somebody will write this four ways in a unit file or a compose file, and
/// three of them producing a URL with two slashes in it is a failure nobody would guess from the
/// symptom.
fn normalize(configured: &str) -> String {
    let base = configured.trim().trim_end_matches('/');
    if base.contains("://") {
        base.to_string()
    } else {
        format!("http://{base}")
    }
}

/// Forget a discovered address, so the next call looks again.
///
/// Called when an agent stops answering. Without it, a `netmon` that moved to a new address is
/// unreachable for the whole `REMEMBER` window even though it is announcing itself perfectly.
fn forget(agent: Agent) {
    *cache(agent).lock() = None;
}

/// Ask an agent something. `path` starts with a slash.
///
/// Errors are strings a person will read on a screen, so they say which agent and what was
/// wanted rather than surfacing a transport error on its own.
pub fn ask(agent: Agent, method: &str, path: &str, body: Option<String>) -> Result<Value, String> {
    let Some(base) = find(agent) else {
        return Err(format!(
            "no {} was found on this network — start one, or set {}",
            agent.label(),
            agent.variable()
        ));
    };

    let mut request = crate::driver::host::HttpRequest::new(method, format!("{base}{path}"));
    if let Some(token) = agent.token() {
        request
            .headers
            .push(("authorization".into(), format!("Bearer {token}")));
    }
    if let Some(body) = body {
        request = request.json(body);
    }

    let response = match Http::request(&request) {
        Ok(response) => response,
        Err(e) => {
            // It was there and now it is not. Look again next time rather than holding a dead
            // address for ten minutes.
            forget(agent);
            return Err(format!("the {} did not answer: {e}", agent.label()));
        }
    };
    if response.status == 401 {
        return Err(format!(
            "the {} refused this controller — its token and {}_TOKEN do not match",
            agent.label(),
            agent.variable()
        ));
    }
    serde_json::from_str(&response.body).map_err(|e| {
        format!(
            "the {} answered with something unreadable: {e}",
            agent.label()
        )
    })
}

/// Which agents this controller can currently see. For a screen, and for `/site`.
pub fn present() -> Value {
    json!({
        "system": find(Agent::System),
        "network": find(Agent::Network),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The configured form is the one that has to be forgiving — see [`normalize`].
    ///
    /// Tested as a pure function rather than through `find`: environment variables are
    /// process-global, so two tests that set one race each other under the test harness's
    /// threads, and the failure is intermittent and looks like a caching bug.
    #[test]
    fn a_configured_address_is_read_however_it_was_written() {
        for written in [
            "127.0.0.1:7440",
            " 127.0.0.1:7440 ",
            "http://127.0.0.1:7440",
            "http://127.0.0.1:7440/",
        ] {
            assert_eq!(
                normalize(written),
                "http://127.0.0.1:7440",
                "written as {written:?}"
            );
        }
        // An explicit scheme is kept, because somebody putting one there means it.
        assert_eq!(
            normalize("https://netmon.example:443"),
            "https://netmon.example:443"
        );
    }

    /// A single cache shared between the two would hand a controller the system monitor's
    /// address when it asked for the network monitor's — and the symptom would be a 404 from a
    /// service that is working perfectly.
    #[test]
    fn the_two_agents_are_told_apart_everywhere_it_matters() {
        for (a, b) in [
            (Agent::System, Agent::Network),
            (Agent::System, Agent::Assistant),
            (Agent::Network, Agent::Assistant),
        ] {
            assert_ne!(a.service(), b.service());
            assert_ne!(a.label(), b.label());
            assert_ne!(a.variable(), b.variable());
            assert!(!std::ptr::eq(cache(a), cache(b)));
        }
    }
}
