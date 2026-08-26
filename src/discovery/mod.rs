//! Running a driver's setup flow.
//!
//! **Core knows nothing about any vendor here.** Discovery, pairing, and configuration are
//! driver-dependent — a Hue bridge wants a link-button press, a Caséta needs an integration
//! id from a report, a Roku just answers — so each driver ships its own wizard as a sequence
//! of [`SetupStep`]s. This module runs them and performs the I/O; the configurator renders
//! whatever comes back without knowing what it is looking at.
//!
//! ```text
//!   start(driver)  ─▶ Fetch ─▶ core does the HTTP ─▶ driver reads it
//!                  ─▶ Instruct / Form / Choose  ─▶ the installer answers
//!                  ─▶ Done { devices }          ─▶ adopt
//! ```
//!
//! Nothing is ever offered that did not answer. A controller listing hardware you do not own
//! is worse than one listing nothing.
//! - [`mdns`] and [`ssdp`] find the hardware; this module runs the driver's own setup
//!   flow against whatever they turn up.

pub mod mdns;
pub mod probe;
pub mod sddp;
pub mod ssdp;
pub mod survey;
pub mod udp;

use crate::driver::host::{Accept, Candidate, Connect, Request, SetupStep};
use crate::driver::{Args, DeviceId};
use crate::house::project::RoomId;
use crate::runtime::Runtime;
use crate::transport::{Http, Line};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::time::Duration;

/// A driver's setup flow, part-way through.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Session {
    pub id: u32,
    pub driver_id: String,
    /// Opaque to core — the driver's own bookkeeping, handed straight back.
    pub state: Value,
    pub step: SetupStep,
}

/// How many steps core will act on before deciding the driver is looping.
///
/// Generous because a `Session` step is a poll: a driver waiting for someone to walk over and
/// press a button on a bridge asks again every second, and thirty seconds of that is a normal
/// pairing, not a loop. Every one of those steps is bounded by its own `read_ms`, so the real
/// ceiling on this loop is time, not count.
const MAX_STEPS: u32 = 64;

impl Runtime {
    /// Turn an mDNS result into the coordinator an adapter needs to start.
    ///
    /// An adapter is deliberately not a normal setup driver: its process does not exist until
    /// a coordinator has been adopted, so asking that process to discover the coordinator is a
    /// circular request. Its manifest already says both what service to look for and which
    /// address property connects to it. Core owns that small, transport-level bridge from the
    /// mDNS seed to an ordinary setup candidate; the adapter still owns everything behind the
    /// coordinator once it starts.
    fn adapter_discovery_step(&self, driver_id: &str, state: &Value) -> Option<SetupStep> {
        let manifest = self.manifest_of_driver(driver_id)?;
        if manifest.driver.runtime != crate::driver::manifest::Runtime::Adapter {
            return None;
        }
        let address_property = manifest
            .property
            .iter()
            .find(|property| property.name.to_lowercase().ends_with("address"))?
            .name
            .clone();
        let kind = manifest
            .proxy
            .iter()
            .find(|proxy| proxy.primary)
            .or_else(|| manifest.proxy.first())
            .map(|proxy| proxy.ty.clone())
            .unwrap_or_default();

        let mut seen = std::collections::BTreeSet::new();
        let devices = state
            .get("mdns_candidates")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|found| {
                let address = found.get("address")?.as_str()?.trim();
                if address.is_empty() {
                    return None;
                }
                let port = found.get("port").and_then(Value::as_u64).unwrap_or(0);
                let endpoint = if port == 0 {
                    address.to_string()
                } else {
                    format!("{address}:{port}")
                };
                seen.insert(endpoint.clone()).then(|| {
                    let service = found
                        .get("service")
                        .and_then(Value::as_str)
                        .unwrap_or("mDNS");
                    let mut properties = BTreeMap::from([(
                        address_property.clone(),
                        Value::String(endpoint.clone()),
                    )]);
                    // A network address is convenient but is not an identity: DHCP can change
                    // it, and deleting/re-adding a coordinator gives Core a new numeric id.
                    // Adapters that declare this optional field receive the immutable identity
                    // advertised by the device itself, so they can retain their own durable
                    // state across either event without teaching Core about a specific protocol.
                    if let (Some(property), Some(access_point_id)) = (
                        manifest
                            .property
                            .iter()
                            .find(|property| property.name.eq_ignore_ascii_case("access point id")),
                        found
                            .get("txt")
                            .and_then(Value::as_object)
                            .and_then(|txt| txt.get("ap"))
                            .and_then(Value::as_str)
                            .filter(|id| !id.trim().is_empty()),
                    ) {
                        properties.insert(
                            property.name.clone(),
                            Value::String(access_point_id.to_string()),
                        );
                    }
                    crate::driver::host::Candidate {
                        label: format!("{} AP", manifest.driver.name),
                        kind: kind.clone(),
                        driver_id: driver_id.to_string(),
                        properties,
                        verified: format!("{service} announced this access point"),
                        room: String::new(),
                        capabilities: Default::default(),
                    }
                })
            })
            .collect::<Vec<_>>();

        (!devices.is_empty()).then_some(SetupStep::Done {
            devices,
            rules: Vec::new(),
            scenes: Vec::new(),
        })
    }

    /// Begin a driver's setup flow. If the driver's manifest declares an mDNS service type,
    /// the LAN is scanned for it first — a bridge that is already announcing itself should
    /// never require someone to go find its IP address and type it in.
    pub fn setup_start(&mut self, driver_id: &str) -> Result<Session, String> {
        let seed = self.discovery_seed(driver_id);
        self.setup_start_with(driver_id, seed)
    }

    /// Look for whatever this driver says it answers to, over every protocol it declares.
    ///
    /// Hue announces itself over mDNS, Roku over SSDP, and a Tapo dimmer over nothing at all
    /// until it is asked — a controller that spoke only one of the three would leave that much
    /// of the house needing an IP address found and typed in by hand.
    ///
    /// Named for mDNS because that was once all it did. It is the wizard's opening scan, and
    /// what it scans is whatever the driver's manifest declares.
    fn discovery_seed(&self, driver_id: &str) -> Value {
        self.discovery_seed_for(driver_id, false)
    }

    /// The opening scan, with child-finding rules enabled when an existing bridge is browsed.
    fn discovery_seed_for(&self, driver_id: &str, browsing: bool) -> Value {
        let manifest = self.manifest_of_driver(driver_id);
        let ssdp_targets = manifest
            .map(|m| m.discovery.ssdp.clone())
            .unwrap_or_default();
        let ssdp = if ssdp_targets.is_empty() {
            Vec::new()
        } else {
            crate::discovery::ssdp::scan(&ssdp_targets, std::time::Duration::from_secs(3))
        };

        // SDDP is unsolicited in ordinary operation, but a setup flow is exactly the moment to
        // send SEARCH and listen. Qolsys and other Control4-facing hardware already told Core
        // their address here; omitting it from the wizard seed made the next screen ask a person
        // to type an IP the controller had just discovered itself.
        let sddp_rules = manifest
            .map(|m| m.discovery.sddp.clone())
            .unwrap_or_default();
        let sddp = if sddp_rules.is_empty() {
            Vec::new()
        } else {
            crate::discovery::sddp::scan(std::time::Duration::from_secs(4))
                .into_iter()
                .filter(|found| sddp_rules.iter().any(|rule| rule.matches(found)))
                .collect::<Vec<_>>()
        };

        // The broadcast, for hardware that answers nothing else — see `discovery::udp`. Only
        // this driver's own queries: the survey sweeps the whole catalog because it is drawing
        // a list of everything, and a wizard already knows which driver it is opening for.
        //
        // And not at all when those rules find this driver's *children* rather than this driver
        // — see `Discovery::adopt_as`. Scanning would be three seconds of waiting to learn
        // something about devices this screen is not setting up, in front of somebody who
        // opened it to type two credentials. The survey finds those children on its own, and
        // browsing the bridge afterwards is what goes looking for them on purpose.
        let finds_children = manifest.is_some_and(|m| m.discovery.adopt_as.is_some()) && !browsing;
        let udp_rules = manifest
            .filter(|_| !finds_children)
            .map(|m| m.discovery.udp.clone())
            .unwrap_or_default();
        let udp_wants: Vec<crate::discovery::udp::Want> = udp_rules
            .iter()
            .filter_map(|rule| {
                Some(crate::discovery::udp::Want {
                    port: rule.port,
                    payload: rule.payload().filter(|_| rule.port != 0)?,
                })
            })
            .collect();
        let udp: Vec<driver_sdk::udp::Found> = if udp_wants.is_empty() {
            Vec::new()
        } else {
            crate::discovery::udp::scan(&udp_wants, std::time::Duration::from_secs(3))
                .into_iter()
                // The same rules the survey matches by. Without this a Tapo wizard opened on a
                // network with Kasa plugs on it would seed itself with the plugs.
                .filter(|found| udp_rules.iter().any(|rule| rule.matches(found)))
                .collect()
        };

        let rules = manifest
            .map(|m| m.discovery.mdns.clone())
            .unwrap_or_default();
        let types = rules
            .iter()
            .map(|rule| rule.service.clone())
            .collect::<Vec<_>>();
        if types.is_empty() {
            return if ssdp.is_empty() && sddp.is_empty() && udp.is_empty() {
                Value::Null
            } else {
                json!({
                    "ssdp_candidates": ssdp,
                    "sddp_candidates": sddp,
                    "udp_candidates": udp,
                })
            };
        }
        // Two seconds is not enough: browsing finds the service, and resolving it into an
        // address is a second exchange. A real Hue bridge routinely takes three. This runs
        // once when someone opens the wizard, so the wait is affordable and a miss is not —
        // it sends them off to find an IP address by hand.
        // Filtered by the same rules, not just the service types they name. A wizard that
        // browsed `_airplay._tcp` and offered everything back would seed an Apple TV setup with
        // whichever television answered first.
        let found = crate::discovery::mdns::scan(&types, std::time::Duration::from_secs(5))
            .into_iter()
            .filter(|f| rules.iter().any(|rule| rule.matches(&f.service, &f.txt)))
            .collect::<Vec<_>>();
        if found.is_empty() && ssdp.is_empty() && sddp.is_empty() && udp.is_empty() {
            return Value::Null;
        }
        json!({
            "mdns_candidates": found,
            "ssdp_candidates": ssdp,
            "sddp_candidates": sddp,
            "udp_candidates": udp,
        })
    }

    /// Begin a flow already knowing something — used to browse a bridge that is set up
    /// already, so adding a second light does not mean pairing a second time.
    pub fn setup_start_with(&mut self, driver_id: &str, state: Value) -> Result<Session, String> {
        if !self.driver_loaded(driver_id) {
            return Err(format!("no driver `{driver_id}` is installed"));
        }
        self.next_session += 1;
        let session = Session {
            id: self.next_session,
            driver_id: driver_id.to_string(),
            state,
            step: SetupStep::Wait {
                title: "Starting".into(),
                body: String::new(),
                retry_ms: 0,
            },
        };
        self.run_flow(session, &Args::new(), true)
    }

    /// Browse what is behind a bridge that already exists.
    ///
    /// The driver is handed the bridge's own settings, so it can skip pairing and go straight
    /// to listing — a second bulb should not mean pressing the link button again.
    pub fn setup_browse(&mut self, bridge: DeviceId) -> Result<Session, String> {
        let device = self
            .project
            .device(bridge)
            .ok_or_else(|| format!("no device {bridge}"))?;
        let driver_id = device.driver_id.clone();

        let mut state = serde_json::Map::new();
        state.insert("browse".into(), json!(true));
        state.insert("parent".into(), json!(bridge));
        for (k, v) in self.project.resolved_properties(bridge) {
            state.insert(k, v);
        }
        self.setup_start_with(&driver_id, Value::Object(state))
    }

    /// Hand the installer's answers back to the driver and get the next screen.
    pub fn setup_advance(&mut self, mut session: Session, input: &Args) -> Result<Session, String> {
        // Look again before answering, while the flow is still on a screen a person is reading.
        //
        // Discovery is a moment in time, and the moment `setup_start` picked is usually the
        // wrong one: the whole purpose of "press the button" / "put it into pairing mode" is
        // that the device was *not* announcing itself when the wizard opened. Without this, a
        // driver that says "do the thing, then continue" is lying — continuing hands it the
        // same empty scan it already had, and the only way through is to cancel and start
        // over. Re-scanning here also picks up a port that changed in the meantime, which on
        // HomeKit it does every single pairing window.
        if matches!(
            session.step,
            SetupStep::Instruct { .. } | SetupStep::Form { .. } | SetupStep::Wait { .. }
        ) {
            refresh_candidates(&mut session.state, self.discovery_seed(&session.driver_id));
        }
        self.run_flow(session, input, false)
    }

    /// Drive the flow until it needs a person, holding the runtime throughout.
    ///
    /// For a caller that already owns a `&mut Runtime` and is not serving a request — the
    /// tests, and anything running the flow to completion in one go. The API uses
    /// [`drive_shared`] instead, which takes the house only for the driver's own turns.
    fn run_flow(&mut self, session: Session, input: &Args, first: bool) -> Result<Session, String> {
        let driver_id = session.driver_id.clone();
        drive(
            session,
            input,
            first,
            &mut |request| self.ask_driver(&driver_id, request),
            &|_| {},
            &|| false,
        )
    }
}

/// Run a driver's setup flow without holding the house while it talks to a device.
///
/// A pairing is a conversation — "press the link button", then poll until it has been pressed —
/// and the polling is what used to stop every room. The state machine below is unchanged; what
/// differs is only when the lock is taken: for the driver's own turn, which is a JSON call and
/// microseconds, and never for the network in between.
///
/// This is the shape Control4 and Crestron both settled on. A Crestron module raises Busy and
/// then Success on a signal; a Control4 driver's authorise action returns at once and the
/// driver polls the bridge. Neither makes the program wait for somebody to walk across a room.
pub fn drive_shared(
    rt: &std::sync::Arc<parking_lot::Mutex<Runtime>>,
    session: Session,
    input: &Args,
    first: bool,
    say: &dyn Fn(&str),
    stop: &dyn Fn() -> bool,
) -> Result<Session, String> {
    let driver_id = session.driver_id.clone();
    drive(
        session,
        input,
        first,
        &mut |request| rt.lock().ask_driver(&driver_id, request),
        say,
        stop,
    )
}

/// The flow itself, with no opinion about locking.
///
/// `ask` is the driver's turn and is the only thing that needs the house; everything this does
/// between calls to it — a request, an exchange on a held connection — needs nothing at all.
/// Separating them is what lets the same state machine run under a held lock in a test and
/// under a per-turn one in production, rather than there being two of it to disagree.
fn drive(
    mut session: Session,
    input: &Args,
    first: bool,
    ask: &mut dyn FnMut(Request) -> Result<crate::driver::host::Response, String>,
    say: &dyn Fn(&str),
    stop: &dyn Fn() -> bool,
) -> Result<Session, String> {
    let mut input = input.clone();
    let mut discovering = first;
    // The address this flow was started from, when it was started from a row in Discovery —
    // see `SurveyCache::seed_for`. Taken rather than read, so it answers the one Pick that
    // asks which device this is and not a later one asking which of its bulbs to adopt.
    let mut chosen = session
        .state
        .get("chosen_address")
        .and_then(Value::as_str)
        .map(str::to_string);
    // Connections a driver asked to keep. Local to this loop on purpose: when the flow
    // next needs a person, or ends, this drops and every socket closes. Nothing to leak
    // and nothing to reap.
    let mut lines: BTreeMap<u32, Line> = BTreeMap::new();

    for _ in 0..MAX_STEPS {
        let request = if discovering {
            Request::Discover {
                driver_id: session.driver_id.clone(),
                state: session.state.clone(),
                input: input.clone(),
            }
        } else {
            Request::Setup {
                driver_id: session.driver_id.clone(),
                state: session.state.clone(),
                input: input.clone(),
            }
        };
        discovering = false;

        if stop() {
            return Err("cancelled".into());
        }
        let response = ask(request)?;
        // Which way in was chosen survives every turn of the conversation.
        //
        // Core put it in the seed and a driver returns whatever state it likes, so without
        // this it is gone after the first step — and a flow that branched on it at the start
        // would take the other branch on the second screen. It is core's field, so core keeps
        // it rather than asking every driver to carry it through.
        let chose = session.state.get("connection").cloned();
        session.state = response.state.unwrap_or(Value::Null);
        if let (Some(c), Some(obj)) = (chose, session.state.as_object_mut()) {
            obj.entry("connection").or_insert(c);
        }
        let step = response
            .step
            .ok_or_else(|| format!("`{}` has no setup flow", session.driver_id))?;

        match step {
            // The one step core acts on itself. Everything else goes to the installer.
            SetupStep::Fetch { request, note } => {
                if !note.is_empty() {
                    say(&note);
                }
                let mut next = Args::new();
                match Http::request(&request) {
                    Ok(r) => {
                        next.insert("status".into(), json!(r.status));
                        next.insert("response".into(), parse(&r.body));
                        // The same two a running driver gets from `http_response`, so a setup
                        // flow and the driver it sets up can speak the same protocol — see
                        // `HttpRequest::binary`. Bytes only when there are some: a flow that
                        // asked for text should not have to tell an empty array from an absent
                        // one.
                        if !r.bytes.is_empty() {
                            next.insert("response_bytes".into(), json!(r.bytes));
                        }
                        next.insert("response_headers".into(), json!(r.headers));
                    }
                    Err(e) => {
                        // A failed request is data, not a crash: a driver waiting for a
                        // link button expects to be refused for a while.
                        next.insert("status".into(), json!(0));
                        next.insert("error".into(), json!(e));
                    }
                }
                if !note.is_empty() {
                    next.insert("note".into(), json!(note));
                }
                input = next;
                continue;
            }
            // The other step core acts on itself. Held open across iterations of this
            // loop, which is what lets a driver read before it writes.
            SetupStep::Session {
                session: id,
                open,
                accept,
                send,
                send_bytes,
                read_ms,
                close,
                note,
            } => {
                if !note.is_empty() {
                    say(&note);
                }
                let mut next = Args::new();
                match exchange(
                    &mut lines,
                    id,
                    open,
                    accept,
                    &send,
                    &send_bytes,
                    read_ms,
                    close,
                ) {
                    Ok((id, heard, peer)) => {
                        next.insert("session".into(), json!(id));
                        // One key or the other, never both: which one is there tells the driver
                        // which shape it is being answered in, and an empty `received_bytes` is
                        // "nothing arrived yet" rather than "not a binary session".
                        match heard {
                            Heard::Text(text) => next.insert("received".into(), json!(text)),
                            Heard::Bytes(bytes) => {
                                next.insert("received_bytes".into(), json!(bytes))
                            }
                        };
                        // Who dialled in. Only an accepted session has one, and without it a
                        // driver that was found by being connected to would have to ask an
                        // installer to type an address core already knows.
                        if let Some(peer) = peer {
                            next.insert("peer".into(), json!(peer));
                        }
                    }
                    // A refused connection is data, not a crash — the same reasoning as
                    // Fetch. A driver waiting on a button press expects to be rebuffed.
                    Err(e) => {
                        next.insert("error".into(), json!(e));
                    }
                }
                if !note.is_empty() {
                    next.insert("note".into(), json!(note));
                }
                input = next;
                continue;
            }
            // The third step core acts on itself, and the cheapest of the three: no socket,
            // no deadline, just work the driver would otherwise have linked a crypto stack to
            // do. See `SetupStep::MakeIdentity`.
            SetupStep::MakeIdentity { common_name, note } => {
                if !note.is_empty() {
                    say(&note);
                }
                let mut next = Args::new();
                match make_identity(&common_name) {
                    Ok((key_pem, csr_pem)) => {
                        next.insert("key_pem".into(), json!(key_pem));
                        next.insert("csr_pem".into(), json!(csr_pem));
                    }
                    // Unlike a refused connection this is not something a driver waits out —
                    // if key generation fails the flow cannot continue — but it is still
                    // reported as data so the driver writes the message a person reads.
                    Err(e) => {
                        next.insert("error".into(), json!(e));
                    }
                }
                if !note.is_empty() {
                    next.insert("note".into(), json!(note));
                }
                input = next;
                continue;
            }
            // A choice already made. Reaching a flow by pressing Add on a row in Discovery
            // means the device was on screen and it is the one being pointed at — so a table
            // headed "Found 1 Hue bridge. Pick the one to set up." is asking somebody to
            // confirm the thing they just clicked.
            //
            // Matched on the address rather than on the row count, so a driver that ignores
            // the seed and searches for itself still skips the right row instead of the only
            // row. A single unmatched row is taken as well: a flow that found exactly one
            // thing after being told which one to find has not found something else.
            SetupStep::Pick {
                ref rows,
                ref field,
                ..
            } if chosen.is_some() => {
                let address = chosen.take().unwrap_or_default();
                let picked = rows
                    .iter()
                    .find(|row| row.value.contains(&address))
                    .or(rows.first())
                    .map(|row| row.value.clone());
                let Some(value) = picked else {
                    session.step = step;
                    return Ok(session);
                };
                say(&format!("using {address}"));
                let mut next = Args::new();
                next.insert(field.clone(), json!(value));
                input = next;
                continue;
            }
            other => {
                session.step = other;
                return Ok(session);
            }
        }
    }

    Err(format!(
        "`{}` kept asking for requests without finishing",
        session.driver_id
    ))
}

/// A fresh RSA private key and a certificate signing request for it, both PEM.
///
/// Here rather than in the driver that wanted it because a driver is a separately linked
/// library: `rcgen` and `ring` compiled into one are shared with nothing, while this copy is
/// already in the binary for the controller's own TLS. See `SetupStep::MakeIdentity`.
fn make_identity(common_name: &str) -> Result<(String, String), String> {
    // Empty would produce a certificate with no subject at all, which some bridges sign and
    // others reject — a default is friendlier than a failure and there is no wrong answer.
    let name = if common_name.trim().is_empty() {
        "juno"
    } else {
        common_name.trim()
    };
    // Embedded mutual-TLS servers are much less liberal than browsers. In particular, an IQ
    // Panel signs an ECDSA request successfully and then its MQTT broker rejects that very
    // certificate during the first handshake. Its own IQ Remote client and the established
    // integrations use RSA-2048, so make pairing identities compatible with that class of
    // device instead of relying on rcgen's ECDSA default.
    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_RSA_SHA256)
        .map_err(|e| format!("generating a key: {e}"))?;
    let mut params = rcgen::CertificateParams::default();
    params.distinguished_name = rcgen::DistinguishedName::new();
    params
        .distinguished_name
        .push(rcgen::DnType::CommonName, name);
    let csr = params
        .serialize_request(&key)
        .map_err(|e| format!("building a signing request: {e}"))?;
    Ok((
        key.serialize_pem(),
        csr.pem()
            .map_err(|e| format!("encoding the request: {e}"))?,
    ))
}

/// One turn on a held connection: open if asked, write if there is anything to write,
/// then listen for as long as the driver said.
///
/// Everything protocol-shaped is missing from this on purpose. Core does not know where a
/// message ends, which replies are acknowledgements, or what counts as an answer — that is
/// the knowledge that makes a driver a driver, and it stays there.
/// What a session step heard back, in whichever shape it asked for.
///
/// An enum rather than two fields because exactly one of them is ever meaningful, and a pair
/// where one half is always empty is the kind of thing a caller eventually reads the wrong half
/// of. A pairing handshake that silently used the lossy half would fail as a crypto error a long
/// way from here.
enum Heard {
    Text(String),
    Bytes(Vec<u8>),
}

fn exchange(
    lines: &mut BTreeMap<u32, Line>,
    id: Option<u32>,
    open: Option<Connect>,
    accept: Option<Accept>,
    send: &str,
    send_bytes: &[u8],
    read_ms: u32,
    close: bool,
) -> Result<(u32, Heard, Option<String>), String> {
    let mut peer = None;
    let id = match id {
        Some(id) => {
            if !lines.contains_key(&id) {
                return Err(format!("session {id} is closed"));
            }
            id
        }
        None => {
            let line = match (open, accept) {
                (Some(c), _) => match (c.tls, c.client_cert.as_deref(), c.client_key.as_deref()) {
                    (true, Some(cert), Some(key)) => Line::connect_tls(&c.host, c.port, cert, key)?,
                    (true, _, _) => Line::connect_secure(&c.host, c.port)?,
                    (false, _, _) => Line::connect(&c.host, c.port)?,
                },
                (None, Some(a)) => {
                    let (line, from) = wait_for(&a, read_ms)?;
                    peer = Some(from);
                    line
                }
                (None, None) => {
                    return Err("a new session needs somewhere to connect, or something to \
                                wait for"
                        .into());
                }
            };
            let id = lines.keys().last().copied().unwrap_or(0) + 1;
            lines.insert(id, line);
            id
        }
    };

    let line = lines.get_mut(&id).expect("just inserted or checked");
    let wait = Duration::from_millis(read_ms as u64);

    // Asking with bytes answers with bytes, for the whole step. A handshake is bytes in both
    // directions or it is neither — reading a ChaCha20 reply through the text path would replace
    // most of it, and a driver cannot tell that happened.
    let heard = if !send_bytes.is_empty() {
        line.send(send_bytes)?;
        Heard::Bytes(line.read_bytes_available(wait))
    } else {
        if !send.is_empty() {
            line.send(send.as_bytes())?;
        }
        Heard::Text(line.read_available(wait))
    };

    if close {
        lines.remove(&id);
    }
    Ok((id, heard, peer))
}

/// Listen for the device to dial us, saying so over mDNS while we wait.
///
/// The inverse of dialling out, and it exists because some pairing flows only happen inbound —
/// see `Accept`. Core owns all three moving parts and drops all three when this returns: the
/// listener, the advertisement, and the TLS identity.
///
/// One connection. A pairing flow expects exactly one device to answer, and accepting a second
/// would mean deciding which of two panels is the one somebody is standing in front of.
fn wait_for(accept: &Accept, read_ms: u32) -> Result<(Line, String), String> {
    let listener = std::net::TcpListener::bind(("0.0.0.0", accept.port))
        .map_err(|e| format!("cannot listen on port {}: {e}", accept.port))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("cannot read the port back: {e}"))?
        .port();

    // Advertised only while we are waiting. A service record that outlives the flow is one a
    // panel can dial into a listener that is not there any more, which fails in a way nobody
    // can see from either end.
    let _advert = accept
        .mdns_type
        .is_empty()
        .then_some(Ok(None))
        .unwrap_or_else(|| advertise(&accept.mdns_type, &accept.mdns_name, port).map(Some))?;

    // Blocking, with the driver's own deadline — a pairing step is somebody walking to a panel
    // and pressing Pair, so the driver decides how long that is worth waiting for.
    listener
        .set_nonblocking(false)
        .map_err(|e| format!("cannot configure the listener: {e}"))?;
    let deadline = std::time::Instant::now() + Duration::from_millis(read_ms.max(1) as u64);
    let (socket, from) = loop {
        // `accept` has no timeout of its own, so the deadline is enforced by polling. A
        // pairing flow is a person walking across a room; 200 ms of latency does not matter and
        // a thread parked for ever does.
        listener
            .set_nonblocking(true)
            .map_err(|e| format!("cannot configure the listener: {e}"))?;
        match listener.accept() {
            Ok((socket, from)) => {
                socket.set_nonblocking(false).ok();
                break (socket, from.ip().to_string());
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                if std::time::Instant::now() >= deadline {
                    return Err("nothing connected — start pairing on the device".into());
                }
                std::thread::sleep(Duration::from_millis(200));
            }
            Err(e) => return Err(format!("listening failed: {e}")),
        }
    };

    if !accept.tls {
        return Ok((Line::from_stream(socket), from));
    }
    // The far side does not verify what we present — in these flows it is about to issue us a
    // certificate of our own — so an ephemeral self-signed one is the honest default and saves
    // every driver from carrying a crypto stack to make one.
    let (cert, key) = match (accept.cert.as_deref(), accept.key.as_deref()) {
        (Some(cert), Some(key)) => (cert.to_string(), key.to_string()),
        _ => self_signed(&accept.mdns_name)?,
    };
    Ok((Line::accept_tls(socket, &cert, &key)?, from))
}

/// Announce this controller so voice endpoints can find it without being told an address.
///
/// A speaker on a counter has no screen and no keyboard. Somebody flashing one should not have
/// to discover the controller's IP and type it in, and they certainly should not have to redo
/// that when the controller moves — so core says where it is, and endpoints look.
///
/// Deliberately a different service name from the AI server's `_junoai._tcp`. Both used to be
/// `_juno._tcp`, and a device that found one had no way to tell which it had reached: it would
/// happily open a voice path to a service that does not configure anything.
///
/// The TXT carries the API port and the voice route so an endpoint knows where to send audio
/// without a second round trip. Empty `route` is honest rather than absent: it means core is
/// here but has nowhere to send voice yet, which is a different state from unreachable.
///
/// `name` is what a person sees in a picker — see [`default_controller_name`], and
/// [`reannounce`] for changing it without a restart.
///
/// False when mDNS will not start: a blocked multicast network is not a reason to refuse to run,
/// and an address can still be set by hand.
pub fn announce_controller(name: &str, port: u16, route: &str) -> bool {
    *announcement().lock() = Some(Announcement {
        advert: None,
        port,
        route: route.to_string(),
    });
    reannounce(name)
}

/// What this controller is currently publishing, so a rename can replace it.
///
/// A global rather than a handle threaded from `main` into the API: the advert is one fact about
/// one process, `mdns::shared_daemon` beside it is already the same shape, and the alternative was
/// carrying an `Arc<Mutex<Option<Advert>>>` through the router's state to be touched by exactly
/// one route.
struct Announcement {
    /// Dropping this withdraws the advert, which is how a rename retires the old name — there is
    /// no way to edit an instance name in place, and leaving the old one up would put two of this
    /// controller in every picker on the network.
    advert: Option<Advert>,
    port: u16,
    route: String,
}

fn announcement() -> &'static parking_lot::Mutex<Option<Announcement>> {
    static ANNOUNCED: std::sync::OnceLock<parking_lot::Mutex<Option<Announcement>>> =
        std::sync::OnceLock::new();
    ANNOUNCED.get_or_init(|| parking_lot::Mutex::new(None))
}

/// Publish this controller under a new name, retiring whatever it was called before.
///
/// False when there is nothing to re-announce — a controller started before this was called, or
/// one on a network where mDNS would not start at all.
pub fn reannounce(name: &str) -> bool {
    let mut held = announcement().lock();
    let Some(current) = held.as_mut() else {
        return false;
    };
    let txt = [
        ("proto", "1".to_string()),
        ("api", current.port.to_string()),
        ("route", current.route.clone()),
    ];
    // Dropped *before* the new one is registered. Two adverts for one controller, even for a
    // moment, is two rows in a picker that a person then has to choose between.
    current.advert = None;
    match advertise_with_txt("_junocore._tcp", name, current.port, &txt) {
        Ok(a) => {
            current.advert = Some(a);
            true
        }
        Err(e) => {
            tracing::warn!("not announcing over mDNS: {e}");
            false
        }
    }
}

/// What to call this controller when nobody has said.
///
/// The machine's own name, because that is the one thing about a controller a person already
/// recognises — "Joeys-MacBook-Pro" beside "juno-core (3)" is the difference between picking your
/// house out of a list and guessing. Every controller used to announce itself as `juno-core`, so
/// the responder numbered them and the numbering was in arrival order, which changes.
///
/// The instance label is a DNS-SD name rather than a hostname: spaces and apostrophes are fine in
/// it, so the machine's name goes in as it is written. `host_record` beside this is the one that
/// has to be sanitised.
pub fn default_controller_name() -> String {
    hostname()
        .map(|h| h.trim_end_matches(".local").to_string())
        .filter(|h| !h.is_empty())
        .unwrap_or_else(|| "juno-core".into())
}

/// Say a service is here, for as long as the returned handle lives.
fn advertise(ty: &str, name: &str, port: u16) -> Result<Advert, String> {
    advertise_with_txt(ty, name, port, &[])
}

fn advertise_with_txt(
    ty: &str,
    name: &str,
    port: u16,
    txt: &[(&str, String)],
) -> Result<Advert, String> {
    let daemon = mdns::shared_daemon()?;
    // Trailing dot or not is the sort of thing that silently advertises nothing.
    let ty = if ty.ends_with(".local.") {
        ty.to_string()
    } else {
        format!("{}.local.", ty.trim_end_matches('.'))
    };
    let props: std::collections::HashMap<String, String> = txt
        .iter()
        .map(|(k, v)| ((*k).to_string(), v.clone()))
        .collect();
    let service = mdns_sd::ServiceInfo::new(&ty, name, &host_record(port), (), port, props)
        .map_err(|e| format!("mDNS: {e}"))?
        // Fills in this host's addresses, which is the whole point — a driver cannot know
        // which interface a controller will be reached on.
        .enable_addr_auto();
    let full = service.get_fullname().to_string();
    daemon.register(service).map_err(|e| format!("mDNS: {e}"))?;
    Ok(Advert { daemon, full })
}

/// The host record this machine publishes its addresses under.
///
/// # Why this is not `juno-core.local.`
///
/// It was, and it is the sort of bug that only appears once there are two of something. The
/// *service instance* name is conflict-resolved by the responder — a second controller announces
/// itself as `juno-core (2)` — but the **host record is not**. Both machines claimed
/// `juno-core.local.`, both filled it with their own addresses, and a resolver merged them: the
/// second controller's SRV record pointed at the first controller's IP.
///
/// The failure that produces is worse than being invisible. A phone browsing the network sees two
/// controllers, picks the second, and is handed an address where either nothing answers — or, if
/// something is listening on that port, *a different house*. Nothing anywhere says a name was
/// taken. It was found by an app refusing to list a controller that would not answer `/health` on
/// the address it had just been given.
///
/// So the record is derived from the machine, and from the port as well: two controllers on one
/// box — a live one and a bench one, which is exactly how this was reproduced — are two hosts as
/// far as a resolver is concerned, and giving them one name recreates the same collision locally.
///
/// Nothing types this. Every client here finds a controller by browsing `_junocore._tcp` and reads
/// the address off the answer, so the host record is plumbing rather than a name anybody has to
/// know — which is what makes it free to change.
pub fn host_record(port: u16) -> String {
    let machine = hostname().unwrap_or_default();
    // mDNS labels are letters, digits and hyphens. Anything else — a dot from a fully-qualified
    // name, an apostrophe from "Joey's MacBook" — becomes a hyphen rather than being dropped, so
    // two machines whose names differ only in punctuation stay different here too.
    let mut clean: String = machine
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    clean.truncate(40);
    let clean = clean.trim_matches('-');
    if clean.is_empty() {
        // A box whose name we could not read still needs a record of its own. The port alone is
        // enough on one machine, and a machine with no name is not one that is about to collide
        // with another by name.
        format!("juno-{port}.local.")
    } else {
        format!("juno-{clean}-{port}.local.")
    }
}

/// This machine's name, as the OS knows it.
fn hostname() -> Option<String> {
    // 256 is the POSIX maximum plus room for the terminator; `gethostname` truncates rather than
    // failing on a longer one, which is fine — it is truncated again below.
    let mut buffer = [0u8; 256];
    // SAFETY: the buffer outlives the call and its length is passed honestly.
    if unsafe { libc::gethostname(buffer.as_mut_ptr().cast::<libc::c_char>(), buffer.len()) } != 0 {
        return None;
    }
    let bytes: Vec<u8> = buffer.iter().take_while(|c| **c != 0).copied().collect();
    String::from_utf8(bytes).ok().filter(|h| !h.is_empty())
}

/// An advertisement that is withdrawn when it goes out of scope.
pub struct Advert {
    daemon: mdns_sd::ServiceDaemon,
    full: String,
}

impl Drop for Advert {
    fn drop(&mut self) {
        let _ = self.daemon.unregister(&self.full);
    }
}

/// A throwaway certificate to present on an inbound pairing connection.
fn self_signed(name: &str) -> Result<(String, String), String> {
    let name = if name.trim().is_empty() {
        "juno"
    } else {
        name.trim()
    };
    let key = rcgen::KeyPair::generate().map_err(|e| format!("generating a key: {e}"))?;
    let mut params = rcgen::CertificateParams::new(vec![name.to_string()])
        .map_err(|e| format!("building a certificate: {e}"))?;
    params.distinguished_name = rcgen::DistinguishedName::new();
    params
        .distinguished_name
        .push(rcgen::DnType::CommonName, name);
    let cert = params
        .self_signed(&key)
        .map_err(|e| format!("signing it: {e}"))?;
    Ok((cert.pem(), key.serialize_pem()))
}

impl Runtime {
    /// Reconcile two setup routes that describe the same physical controller.
    ///
    /// A panel may deliberately ship a small, documented integration and a richer privileged
    /// one. Adding both must not make two panels and two copies of every zone. Drivers opt into
    /// this generic convention through candidate metadata: `Hardware family`, `Hardware
    /// identity`, and `Integration priority`. The higher-priority route replaces the lower one
    /// in place, preserving device/binding ids and every dynamic child beneath it.
    fn reconcile_physical_candidate(
        &mut self,
        candidate: &Candidate,
        driver_id: &str,
        parent: Option<DeviceId>,
    ) -> Result<Option<Adopted>, String> {
        if parent.is_some() {
            return Ok(None);
        }
        const FAMILY: &str = "Hardware family";
        const IDENTITY: &str = "Hardware identity";
        const PRIORITY: &str = "Integration priority";
        let family = candidate
            .properties
            .get(FAMILY)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty());
        let identity = candidate
            .properties
            .get(IDENTITY)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty());
        let (Some(family), Some(identity)) = (family, identity) else {
            return Ok(None);
        };
        let incoming_priority = candidate
            .properties
            .get(PRIORITY)
            .and_then(Value::as_i64)
            .unwrap_or(0);
        let matches: Vec<DeviceId> = self
            .project
            .devices
            .iter()
            .filter(|device| device.parent.is_none())
            .filter(|device| {
                device.properties.get(FAMILY).and_then(Value::as_str) == Some(family)
                    && device.properties.get(IDENTITY).and_then(Value::as_str) == Some(identity)
            })
            .map(|device| device.id)
            .collect();
        let device = match matches.as_slice() {
            [] => return Ok(None),
            [device] => *device,
            _ => {
                return Err(format!(
                    "more than one configured `{family}` device claims hardware identity `{identity}`"
                ));
            }
        };

        let existing_priority = self
            .project
            .device(device)
            .and_then(|device| device.properties.get(PRIORITY))
            .and_then(Value::as_i64)
            .unwrap_or(0);
        let existing_driver = self
            .project
            .device(device)
            .map(|device| device.driver_id.clone())
            .unwrap_or_default();
        if existing_priority > incoming_priority {
            return Ok(Some(self.adopted_existing(device, &candidate.verified)));
        }

        // The replacement has to leave every reference valid. Capability differences are fine;
        // a different proxy slot or kind is a migration that needs an installer, not a silent
        // deduplication.
        let target = self
            .manifest_of_driver(driver_id)
            .ok_or_else(|| format!("no driver `{driver_id}` is installed"))?;
        let mut existing_shape: Vec<_> = self
            .project
            .bindings_of(device)
            .map(|binding| (binding.local, binding.proxy_type.clone()))
            .collect();
        let mut target_shape: Vec<_> = target
            .proxy
            .iter()
            .map(|proxy| (proxy.id, proxy.ty.clone()))
            .collect();
        existing_shape.sort();
        target_shape.sort();
        if existing_shape != target_shape {
            return Err(format!(
                "`{driver_id}` cannot replace `{existing_driver}` for this panel because its proxy shape differs"
            ));
        }

        let mut properties: BTreeMap<String, Value> = target
            .property
            .iter()
            .filter_map(|property| {
                property
                    .default
                    .clone()
                    .map(|value| (property.name.clone(), value))
            })
            .collect();
        properties.extend(candidate.properties.clone());
        if let Some(configured) = self.project.device_mut(device) {
            configured.driver_id = driver_id.to_string();
            // Replacement rather than merge: a credential from the lower-priority protocol can
            // select its runtime mode. Keeping it would make the richer driver speak the old wire.
            configured.properties = properties;
        }
        self.refresh_properties(device);
        let _ = self.bind_device(device);
        self.project_dirty = true;
        self.touched();
        Ok(Some(self.adopted_existing(device, &candidate.verified)))
    }

    fn adopted_existing(&self, device: DeviceId, verified: &str) -> Adopted {
        let binding_ids: Vec<_> = self
            .project
            .bindings_of(device)
            .map(|binding| binding.id)
            .collect();
        Adopted {
            device,
            name: self
                .project
                .device(device)
                .map(|device| device.name.clone())
                .unwrap_or_else(|| format!("device {device}")),
            bindings: self
                .project
                .bindings_of(device)
                .map(|binding| binding.name.clone())
                .collect(),
            verified: verified.to_string(),
            room: self.project.rooms.iter().find_map(|room| {
                binding_ids
                    .iter()
                    .any(|binding| room.bindings.contains(binding))
                    .then(|| room.title.clone())
            }),
        }
    }

    /// Adopt one candidate a driver confirmed. Its properties came off the wire.
    pub fn adopt(
        &mut self,
        candidate: &Candidate,
        fallback_driver: &str,
        room: RoomId,
        call_it: Option<&str>,
    ) -> Result<Adopted, String> {
        self.adopt_under(candidate, fallback_driver, Some(room), call_it, None)
    }

    /// Adopt, attaching to a named bridge.
    ///
    /// `parent` matters as soon as there is more than one bridge: guessing "the most recent
    /// one" quietly puts a bulb behind the wrong hub, and it still half-works, which is the
    /// worst kind of wrong.
    /// `room` is optional because pairing a bridge and saying where its lights live are two
    /// different decisions, often made by two different people on two different days. The
    /// installer in the loft pairs the bridge; whoever knows which bulb is the landing one
    /// files them afterwards. A device adopted with `None` is unplaced, not broken — the
    /// configurator lists it, and `POST /device/room` finishes the job whenever someone gets
    /// to it.
    pub fn adopt_under(
        &mut self,
        candidate: &Candidate,
        fallback_driver: &str,
        room: Option<RoomId>,
        call_it: Option<&str>,
        parent: Option<DeviceId>,
    ) -> Result<Adopted, String> {
        let driver_id = if candidate.driver_id.is_empty() {
            fallback_driver
        } else {
            &candidate.driver_id
        };
        if !self.driver_loaded(driver_id) {
            return Err(format!("no driver `{driver_id}` is installed"));
        }

        if let Some(adopted) = self.reconcile_physical_candidate(candidate, driver_id, parent)? {
            return Ok(adopted);
        }

        // Browsing an already-configured bridge is also the capability refresh path.  A bridge's
        // stable child id (Hue's `Light id`, for example) identifies the physical resource; its
        // display name, room and reported feature set may all legitimately change.  Re-adding a
        // resource here used to make a duplicate device, which left the original binding ids — and
        // therefore its room, placement, context, rules and scenes — stranded on the stale driver.
        //
        // Reconcile before allocating anything.  This is deliberately limited to an explicitly
        // selected parent and to properties declared by the child manifest, so an address or key
        // copied from the bridge can never make every child look like the same device.
        if let Some(adopted) = self.reconcile_child_candidate(candidate, driver_id, parent)? {
            return Ok(adopted);
        }

        let name = call_it.unwrap_or(&candidate.label).to_string();

        // A radio adopted for an adapter hangs under the adapter's own device rather than
        // standing at the top of the tree. Two access points are then visibly two radios of one
        // system, which is what they are — and the adapter keeps the one place its configuration
        // and its process health belong. See `Runtime::adapter_device`.
        //
        // Resolved *before* the radio is added, and that ordering is the whole of it. The
        // adapter's device is "the one with no parent", so asking for it after adding a
        // parentless radio answers with the radio — `under == device`, no parenting, and that
        // radio is the adapter's device for ever. It is then never opened, because a
        // coordinator is something that hangs *under* the adapter. The first access point in
        // the house silently did nothing.
        let under = self
            .drivers
            .get(driver_id)
            .is_some_and(|l| l.manifest.driver.runtime == crate::driver::manifest::Runtime::Adapter)
            .then(|| self.ensure_adapter_device(driver_id).ok())
            .flatten();

        let device = self.add_device(driver_id, &name)?;

        if let Some(under) = under
            && under != device
            && let Some(record) = self.project.device_mut(device)
        {
            record.parent = Some(under);
        }

        // A device that lives behind a bridge is attached before its properties are set, so
        // the inherited ones are in place by the time its driver is asked anything.
        if let Some(parent_driver) = self
            .manifest_of(device)
            .and_then(|m| m.needs_parent().map(str::to_string))
        {
            let candidates: Vec<DeviceId> = self
                .project
                .devices
                .iter()
                .filter(|d| d.driver_id == parent_driver)
                .map(|d| d.id)
                .collect();

            let chosen = match parent {
                // An explicit choice has to be the right kind of thing.
                Some(p) if candidates.contains(&p) => Some(p),
                Some(p) => {
                    self.project.devices.retain(|d| d.id != device);
                    self.project.bindings.retain(|b| b.device != device);
                    return Err(format!("device {p} is not a `{parent_driver}`"));
                }
                // With exactly one there is nothing to guess. With several, refuse rather
                // than pick.
                None if candidates.len() == 1 => Some(candidates[0]),
                None if candidates.len() > 1 => {
                    self.project.devices.retain(|d| d.id != device);
                    self.project.bindings.retain(|b| b.device != device);
                    return Err(format!(
                        "there are {} `{parent_driver}` devices — say which one {name} is on",
                        candidates.len()
                    ));
                }
                None => None,
            };

            match chosen {
                Some(p) => self.set_parent(device, p)?,
                None => {
                    // Undo: a child with no bridge would be a device that can never work.
                    self.project.devices.retain(|d| d.id != device);
                    self.project.bindings.retain(|b| b.device != device);
                    return Err(format!(
                        "{name} lives behind a `{parent_driver}`, and none is set up yet"
                    ));
                }
            }
        }

        for (key, value) in &candidate.properties {
            self.set_property(device, key, value.clone());
        }

        // A bridge is infrastructure: it lives in a cupboard and serves the whole house, so
        // filing it under whichever room happened to be selected says something untrue about
        // where its devices are. Its children still go in the room that was chosen.
        //
        // A candidate that named its own room goes there instead, matched or created — see
        // `Candidate::room`. That is what turns adopting a bridge with forty bulbs on it from an
        // afternoon of filing into one press, because the hub already knows where they all are.
        // The bridge itself is excluded from this too, and has to be: it would otherwise import
        // whatever room somebody filed the *bridge* under in the Hue app and put a cupboard in
        // the house.
        let bindings: Vec<u32> = self.project.bindings_of(device).map(|b| b.id).collect();
        let mut placed = None;
        if !self.is_infrastructure(device)
            && let Some(room) = self.room_named(&candidate.room, room)
        {
            for id in &bindings {
                self.project.assign(room, *id);
            }
            placed = self.project.room(room).map(|r| r.title.clone());
            // A room that has just gained a television has somewhere for its picture to end up,
            // and a room that has just gained a receiver has somewhere better for its sound.
            // Working it out here is what makes a set usable the moment it is added: until this
            // ran, `room_video_sink` was `None`, so nothing was routable, every video source
            // read "not connected" in the configurator with its own controls working perfectly,
            // and the room offered no channels at all.
            //
            // An assumption, and a replaceable one — the same one `infer_room_endpoints` makes
            // everywhere else it is called, and only ever filling in a choice nobody has made.
            // A room whose endpoints somebody set by hand keeps them; see the `/room` route,
            // which is where that edit lives.
            //
            // It ran for a presented node and for a simulated device and not for the ordinary
            // path a television takes, which is the one that matters most.
            self.infer_room_endpoints(room);
        }

        // A device with several proxies needs distinguishable controls: two things both called
        // "Bedroom Sensor" is a list nobody can act on.
        //
        // A name the *manifest* gave is used as it stands. A driver author who called a proxy
        // "Media Output" meant that, and prefixing the device onto it gave "Navigator 45AA Media
        // Output" — the device's name said twice in a row that is drawn underneath that device,
        // which is the one place it cannot help. An unnamed proxy still takes the device's name,
        // because then there is nothing else to call it.
        if bindings.len() > 1 {
            let names: Vec<Option<String>> = self
                .manifest_of(device)
                .map(|m| m.proxy.iter().map(|p| p.name.clone()).collect())
                .unwrap_or_default();
            for (i, id) in bindings.iter().enumerate() {
                if let Some(Some(proxy)) = names.get(i)
                    && let Some(b) = self.project.bindings.iter_mut().find(|b| b.id == *id)
                {
                    b.name = proxy.clone();
                }
            }
        }

        // What this one turned out to be, before anything is asked of it: a control surface
        // built from the manifest's general claim and then corrected would flash `set_cct` at
        // somebody with a plain white bulb.
        self.apply_candidate_capabilities(device, candidate);

        // Ask the device where it stands. This is what fills in a Hue bulb's current level
        // and reads a Roku's channel list — without it a freshly added device looks dead
        // until someone commands it.
        let _ = self.bind_device(device);

        // "Found a Hue bridge" has done its job the moment the bridge is in the project.
        // Withdrawn against every address this device turned out to reach, because that is
        // what the prompt named — and leaving it to be cleared by hand is how a bell stops
        // being read.
        for address in self
            .project
            .resolved_properties(device)
            .into_iter()
            .filter(|(key, _)| key.to_lowercase().contains("address"))
            .filter_map(|(_, value)| value.as_str().map(str::to_string))
            .collect::<Vec<_>>()
        {
            // A property may carry a port the survey never had — see `Sighting::address`.
            let host = address.split(':').next().unwrap_or(&address).to_string();
            self.dismiss_about(&host);
        }

        Ok(Adopted {
            device,
            name,
            bindings: self
                .project
                .bindings_of(device)
                .map(|b| b.name.clone())
                .collect(),
            verified: candidate.verified.clone(),
            room: placed,
        })
    }

    /// Resolve a device's contract against what the driver said *this one* can do.
    ///
    /// The manifest declares what is true of every unit — a Hue light is dimmable, ramps, and
    /// has a minimum on level — and the candidate narrows it to the fitting actually in the
    /// hall, which may have no color and no white balance. Without this, either every Hue
    /// light advertises color, or Philips needs one driver per shape in the catalog.
    ///
    /// The primary proxy only. Capabilities resolve against one contract, and a map that
    /// satisfies a `light` says nothing coherent to a `sensor` sharing the device. A driver
    /// with per-proxy capability differences presents nodes, which are per-proxy already.
    fn apply_candidate_capabilities(&mut self, device: DeviceId, candidate: &Candidate) {
        if candidate.capabilities.is_empty() {
            return;
        }
        let Some(manifest) = self.manifest_of(device) else {
            return;
        };
        let Some(local) = manifest.primary_proxy() else {
            return;
        };
        let Some(declared) = manifest.proxy.iter().find(|proxy| proxy.id == local) else {
            return;
        };
        // The manifest's own declaration underneath: it is where the constants live — the
        // things true of every unit of this product — and the candidate answers only for what
        // varies between them.
        let mut capabilities = declared.capabilities.clone();
        capabilities.extend(candidate.capabilities.clone().into_iter());
        let Some(proxy) = self.proxies.get(&declared.ty) else {
            return;
        };
        let Ok(resolved) = proxy.resolve(&capabilities) else {
            self.record_log(
                Some(device),
                "warn",
                format!(
                    "a `{}` candidate claimed capabilities its `{}` contract does not have; \
                     using what the manifest declares",
                    candidate.label, declared.ty
                ),
            );
            return;
        };
        if let Some(record) = self.project.device_mut(device) {
            record.dynamic_contracts.insert(local, resolved);
        }
    }

    /// Reclassify a resource already living behind `parent`, without replacing its project
    /// identity.  Returns `None` when this is genuinely a new child.
    fn reconcile_child_candidate(
        &mut self,
        candidate: &Candidate,
        driver_id: &str,
        parent: Option<DeviceId>,
    ) -> Result<Option<Adopted>, String> {
        let Some(parent) = parent else {
            return Ok(None);
        };
        let Some(target) = self.manifest_of_driver(driver_id) else {
            return Ok(None);
        };
        let Some(expected_parent_driver) = target.needs_parent() else {
            return Ok(None);
        };
        let actual_parent_driver = self
            .project
            .device(parent)
            .map(|device| device.driver_id.as_str())
            .ok_or_else(|| format!("no device {parent}"))?;
        if actual_parent_driver != expected_parent_driver {
            return Err(format!(
                "device {parent} is not a `{expected_parent_driver}`"
            ));
        }

        // Only properties owned by the child manifest are identity evidence.  Hue setup carries
        // the bridge address and key while browsing, but neither appears in a bulb manifest;
        // `Light id` does.  Requiring at least one such value prevents a property-less child from
        // ever being guessed by position or label.
        let identity: Vec<(String, Value)> = target
            .property
            .iter()
            .filter_map(|property| {
                candidate
                    .properties
                    .get(&property.name)
                    .filter(|value| !value.is_null())
                    .map(|value| (property.name.clone(), value.clone()))
            })
            .collect();
        if identity.is_empty() {
            return Ok(None);
        }

        let matches: Vec<DeviceId> = self
            .project
            .children_of(parent)
            .filter(|device| {
                identity
                    .iter()
                    .all(|(key, value)| device.properties.get(key) == Some(value))
            })
            .map(|device| device.id)
            .collect();
        let device = match matches.as_slice() {
            [] => return Ok(None),
            [device] => *device,
            _ => {
                let keys = identity
                    .iter()
                    .map(|(key, _)| key.as_str())
                    .collect::<Vec<_>>()
                    .join(", ");
                return Err(format!(
                    "more than one configured child of device {parent} has the same {keys}"
                ));
            }
        };

        // Keeping binding ids is what preserves every reference outside the device.  It is safe
        // only when the replacement manifest describes the same proxy slots.  Capability flags
        // may narrow or widen; a proxy appearing, disappearing or changing kind requires an
        // installer-visible migration rather than a silent guess.
        let mut existing_shape: Vec<_> = self
            .project
            .bindings_of(device)
            .map(|binding| (binding.local, binding.proxy_type.clone()))
            .collect();
        let mut target_shape: Vec<_> = target
            .proxy
            .iter()
            .map(|proxy| (proxy.id, proxy.ty.clone()))
            .collect();
        existing_shape.sort();
        target_shape.sort();
        if existing_shape != target_shape {
            return Err(format!(
                "`{driver_id}` cannot safely replace the configured driver for {}: its proxy shape changed",
                self.project
                    .device(device)
                    .map(|device| device.name.as_str())
                    .unwrap_or("this device")
            ));
        }

        let changed = self
            .project
            .device(device)
            .is_some_and(|configured| configured.driver_id != driver_id);
        if changed
            && let Some(configured) = self
                .project
                .devices
                .iter_mut()
                .find(|configured| configured.id == device)
        {
            configured.driver_id = driver_id.to_string();
        }
        for (key, value) in identity {
            if let Some(configured) = self
                .project
                .devices
                .iter_mut()
                .find(|configured| configured.id == device)
            {
                configured.properties.insert(key, value);
            }
        }
        self.refresh_properties(device);

        let binding_ids: Vec<_> = self.project.bindings_of(device).map(|b| b.id).collect();
        let room = self.project.rooms.iter().find_map(|room| {
            binding_ids
                .iter()
                .any(|binding| room.bindings.contains(binding))
                .then(|| room.title.clone())
        });
        let group = self.project.device(device).and_then(|device| device.group);
        let name = self
            .project
            .device(device)
            .map(|device| device.name.clone())
            .unwrap_or_else(|| candidate.label.clone());
        let bindings = self
            .project
            .bindings_of(device)
            .map(|binding| binding.name.clone())
            .collect();

        // A browse is also how a light that gained a firmware feature — or was swapped for a
        // color one in the same fitting — stops being described by what it was last year.
        self.apply_candidate_capabilities(device, candidate);

        // Refreshing is useful even when the classification did not change: a browse/reconcile
        // pass is also an explicit request to ask the bridge for the resource's present state.
        let _ = self.bind_device(device);
        if let Some(group) = group {
            self.recompute_group_contract(group);
        }
        if changed {
            self.touched();
        }

        Ok(Some(Adopted {
            device,
            name,
            bindings,
            verified: candidate.verified.clone(),
            room,
        }))
    }

    /// Turn the rules a driver found on the far side into rules this house has, disabled.
    ///
    /// Run after a whole batch is adopted, and it has to be: a rule names bindings, and a binding
    /// does not exist until its device does. So the driver pointed at its own offered devices by
    /// position, and `adopted` is what each of those positions became — `None` where a candidate
    /// was not adopted, either because it failed or because nobody picked it.
    ///
    /// Everything goes through `add_automation`, so an imported rule crosses exactly the gate a
    /// hand-written one crosses: the trigger's event must be one the contract declares, the room
    /// command must exist, device arguments are range-checked. A vendor's automation that does not
    /// survive that is reported and dropped, not bent until it fits.
    ///
    /// Disabled, and tagged. The driver read somebody else's automation and interpreted it, and
    /// the two systems never mean quite the same thing — so these land on the automations page as
    /// proposals with their origin written on them. Nothing starts running in a house because a
    /// bridge was adopted.
    pub fn import_rules(
        &mut self,
        rules: &[crate::driver::host::ImportedRule],
        adopted: &[Option<crate::driver::DeviceId>],
        origin: &str,
    ) -> (Vec<String>, Vec<String>) {
        use crate::driver::host::ImportedAction;
        use crate::house::automation::{Action, Automation, Trigger};

        let mut made = Vec::new();
        let mut problems = Vec::new();

        for rule in rules {
            let named = |what: &str| format!("{}: {what}", rule.label);

            let Some(Some(device)) = adopted.get(rule.when_device).copied() else {
                // Ordinary rather than exceptional: somebody unticked the dimmer this rule is
                // about. Not a problem worth reporting to them.
                continue;
            };
            let Some(binding) = self.project.binding_of(device, rule.when_proxy) else {
                problems.push(named("its trigger is not on this device"));
                continue;
            };

            let triggers: Vec<Trigger> = if !rule.when_events.is_empty() {
                rule.when_events
                    .iter()
                    .map(|name| Trigger::Event {
                        binding,
                        name: name.clone(),
                        // Which key of the keypad, when it has several. The proxy id says which
                        // remote and can no longer say which button, so this is what separates
                        // Up from Off.
                        params: rule.when_params.clone().into_iter().collect(),
                    })
                    .collect()
            } else if !rule.when_key.is_empty() {
                vec![Trigger::State {
                    binding,
                    key: rule.when_key.clone(),
                    to: Some(rule.when_becomes.clone().unwrap_or(json!(true))),
                    op: Default::default(),
                }]
            } else {
                problems.push(named("it says nothing about what starts it"));
                continue;
            };

            let mut actions = Vec::new();
            let mut lost = None;
            for action in &rule.then {
                match action {
                    ImportedAction::Room {
                        room,
                        command,
                        args,
                    } => match crate::api::ai::resolve_room_exactly(&self.project, room) {
                        Ok(id) => actions.push(Action::Room {
                            room: id,
                            command: command.clone(),
                            args: args.clone(),
                        }),
                        // The room is not created here. A rule is not a reason for a room to
                        // exist — if nothing in it was adopted, the rule has nothing to act on
                        // and an empty room named after it would be worse than saying so.
                        Err(_) => lost = Some(format!("there is no room called `{room}`")),
                    },
                    ImportedAction::Device {
                        device,
                        proxy,
                        command,
                        args,
                    } => match adopted.get(*device).copied().flatten() {
                        Some(target) => match self.project.binding_of(target, *proxy) {
                            Some(b) => actions.push(Action::Device {
                                binding: b,
                                command: command.clone(),
                                args: args.clone(),
                            }),
                            None => lost = Some("one of its targets has no such control".into()),
                        },
                        None => lost = Some("one of the things it acts on was not added".into()),
                    },
                }
            }
            if let Some(why) = lost {
                problems.push(named(&why));
                continue;
            }
            if actions.is_empty() {
                problems.push(named("it does nothing"));
                continue;
            }

            let automation = Automation {
                id: 0,
                name: rule.label.clone(),
                enabled: false,
                triggers,
                conditions: Vec::new(),
                actions,
                created_by: origin.to_string(),
                runs: 0,
                last_run: None,
            };
            match self.add_automation(automation) {
                Ok(_) => made.push(rule.label.clone()),
                Err(e) => problems.push(named(&e.join("; "))),
            }
        }
        (made, problems)
    }

    /// Turn the named arrangements a driver found on the far side into scenes this house has.
    ///
    /// Run after the batch is adopted, for the reason a rule is: a scene names bindings, and none
    /// exist until their devices do.
    ///
    /// Live rather than held back, unlike an imported rule. A rule left switched on would start
    /// changing a house at midnight; a scene sits there until somebody asks for it by name, so
    /// there is nothing to protect anybody from.
    ///
    /// A scene whose lights were mostly not adopted still comes over with the ones that were. A
    /// half-imported "Relax" is a reasonable thing — the room has fewer lights in Juno than it
    /// does in Hue, and the arrangement of the ones it has is still the arrangement.
    pub fn import_scenes(
        &mut self,
        scenes: &[crate::driver::host::ImportedScene],
        adopted: &[Option<crate::driver::DeviceId>],
    ) -> (Vec<String>, Vec<String>) {
        use crate::driver::host::ImportedAction;
        use crate::house::scene::SceneStep;

        let mut made = Vec::new();
        let mut problems = Vec::new();

        for scene in scenes {
            // A scene can cover several rooms — an open plan, or a grouping the far side has that
            // does not follow walls. Any it names that do not exist here are dropped rather than
            // created: nothing of that room was adopted, so the scene has nothing to do in it.
            let rooms: Vec<crate::house::project::RoomId> = scene
                .rooms
                .iter()
                .filter_map(|named| crate::api::ai::resolve_room_exactly(&self.project, named).ok())
                .collect();

            let mut steps = Vec::new();
            for step in &scene.steps {
                let ImportedAction::Device {
                    device,
                    proxy,
                    command,
                    args,
                } = step
                else {
                    // A scene is device states. A room command inside one is how a scene comes to
                    // contain itself, and `SceneStep` exists so it cannot.
                    problems.push(format!("{}: a scene cannot act on a room", scene.title));
                    continue;
                };
                let Some(Some(target)) = adopted.get(*device).copied() else {
                    continue; // that light was not picked
                };
                let Some(binding) = self.project.binding_of(target, *proxy) else {
                    continue;
                };
                steps.push(SceneStep {
                    binding,
                    command: command.clone(),
                    args: args.clone(),
                });
            }

            if steps.is_empty() {
                continue;
            }
            if let Some(native) = &scene.native {
                let mut controllers: Vec<crate::driver::DeviceId> = steps
                    .iter()
                    .filter_map(|step| self.project.binding(step.binding))
                    .map(|binding| self.project.scene_controller(binding.device))
                    .collect();
                controllers.sort_unstable();
                controllers.dedup();
                let [controller] = controllers.as_slice() else {
                    problems.push(format!(
                        "{}: imported native scene does not resolve to one controller",
                        scene.title
                    ));
                    continue;
                };
                self.project.put_borrowed_scene(
                    &scene.title,
                    rooms,
                    steps,
                    crate::house::scene::BorrowedScene {
                        controller: *controller,
                        resource: native.resource.clone(),
                        dynamic_palette: native.dynamic_palette,
                    },
                );
            } else {
                self.project.put_scene(&scene.title, rooms, steps);
            }
            made.push(scene.title.clone());
        }
        (made, problems)
    }

    /// Whether a device belongs outside the room tree — a bridge, a processor, a hub.
    pub fn is_infrastructure(&self, device: crate::driver::DeviceId) -> bool {
        self.project
            .bindings_of(device)
            .any(|b| b.proxy_type == "bridge")
    }

    /// Drivers that can look for their own hardware, for the configurator to offer.
    pub fn discoverable(&self) -> Vec<(String, String)> {
        self.available_drivers()
            .into_iter()
            .map(|d| (d.driver_id, d.name))
            .collect()
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Adopted {
    pub device: DeviceId,
    pub name: String,
    pub bindings: Vec<String>,
    /// What the driver confirmed when it checked. Proof the device is really there.
    pub verified: String,
    /// Where it ended up, when it ended up anywhere. Reported back so the screen can say
    /// "Kitchen" beside a bulb the installer never filed, rather than leaving them to wonder
    /// whether the room they picked was used.
    pub room: Option<String>,
}

fn parse(body: &str) -> Value {
    let trimmed = body.trim();
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        serde_json::from_str(trimmed).unwrap_or_else(|_| json!(trimmed))
    } else {
        json!(trimmed)
    }
}

// ---------------------------------------------------------------------------------------
// Setup, without holding the house
// ---------------------------------------------------------------------------------------
//
// The three entry points the API uses. Each takes the runtime only for the driver's own turns
// — see [`drive_shared`] — so pairing a device no longer stops every room while somebody walks
// over to press a button.

/// Fold a fresh scan's candidates into a flow that is mid-conversation.
///
/// All three protocols, not just mDNS. This carried only `mdns_candidates` for as long as mDNS
/// was the only thing scanned here, which quietly meant a Roku's SSDP answer and a Tapo's
/// broadcast reply were found by the rescan and then dropped on the floor — so a driver whose
/// hardware answers either one got the empty seed it already had, which is the exact failure
/// the rescan exists to prevent.
///
/// Absent keys are left alone rather than overwritten with nothing: a scan that found nothing
/// this time is not evidence that what the last one found has gone away, and the flow may be
/// sitting on a screen precisely because the device is mid-reboot.
fn refresh_candidates(state: &mut Value, found: Value) {
    let Some(found) = found.as_object() else {
        return;
    };
    let mut object = state.as_object().cloned().unwrap_or_default();
    for key in [
        "mdns_candidates",
        "ssdp_candidates",
        "sddp_candidates",
        "udp_candidates",
    ] {
        if let Some(value) = found
            .get(key)
            .filter(|v| !matches!(v, Value::Array(a) if a.is_empty()))
        {
            object.insert(key.into(), value.clone());
        }
    }
    *state = Value::Object(object);
}

/// What a fresh flow starts from: whatever mDNS is announcing for this driver right now.
///
/// Split out so the scan happens before the job does, with the answer carried in rather than
/// fetched under a lock.
pub fn start_seed(rt: &Runtime, driver_id: &str) -> Value {
    start_seed_with(rt, driver_id, Value::Null)
}

/// Complete a survey-provided child seed with its sole parent's configured properties.
pub fn start_seed_with(rt: &Runtime, driver_id: &str, seed: Value) -> Value {
    let mut seed = if seed.is_null() {
        rt.discovery_seed(driver_id)
    } else {
        seed
    };
    order_candidates_for(rt, driver_id, &mut seed);
    // What this controller calls itself, for hardware that keeps a table of paired clients. A
    // VIZIO issues one auth token per name and evicts the previous one when the same name pairs
    // again, so a constant compiled into a driver means two Juno controllers on one LAN quietly
    // unpair each other. Handed to every flow rather than to the one driver that needs it today
    // — the next protocol with a client registry will want the same string, and a second way of
    // deciding it would be a second thing to keep in step. See `Store::install_id`.
    if !rt.install_id().is_empty()
        && let Some(object) = seed.as_object_mut()
    {
        object
            .entry("install_id")
            .or_insert_with(|| json!(rt.install_id()));
    }
    if seed.get("browse").and_then(Value::as_bool) == Some(true) {
        refresh_candidates(&mut seed, rt.discovery_seed_for(driver_id, true));
    }
    let Some(parent_driver) = rt
        .manifest_of_driver(driver_id)
        .and_then(|manifest| manifest.needs_parent())
    else {
        return seed;
    };
    let parents: Vec<DeviceId> = rt
        .project
        .devices
        .iter()
        .filter(|device| device.driver_id == parent_driver)
        .map(|device| device.id)
        .collect();
    let [parent] = parents.as_slice() else {
        return seed;
    };
    let mut state = seed.as_object().cloned().unwrap_or_default();
    state.entry("parent").or_insert_with(|| json!(parent));
    for (key, value) in rt.project.resolved_properties(*parent) {
        state.entry(key).or_insert(value);
    }
    Value::Object(state)
}

/// Put the services this driver actually asked for at the front of what it is handed.
///
/// A device answers on several and only one row is kept per address, so which service a
/// sighting leads with is whichever replied in the last window — a sample, not a census. The
/// seed carries all of them (see `Sighting::answers`), but every driver written so far reads
/// `mdns_candidates[0]`, which is the right thing to write and was quietly a coin toss.
///
/// So the manifest's own rules decide the order. A VIZIO claims `_viziocast._tcp` and
/// `_airplay._tcp`; both are its television, only the first knows what port SmartCast is on,
/// and the difference was a set that could not be paired at all — the flow dialled AirPlay's
/// 7000, timed out, and reported the address was wrong.
///
/// A stable sort, so anything the driver did not name keeps the order it arrived in rather than
/// being dropped: a rule that matches nothing this window must not empty the list a driver was
/// about to read. Rules match on the TXT too, so a `{ service, txt = { … } }` claim that this
/// particular device does not satisfy is not treated as this driver's.
fn order_candidates_for(rt: &Runtime, driver_id: &str, seed: &mut Value) {
    let Some(manifest) = rt.manifest_of_driver(driver_id) else {
        return;
    };
    let rules = manifest.discovery.mdns.clone();
    if rules.is_empty() {
        return;
    }
    let Some(list) = seed
        .get_mut("mdns_candidates")
        .and_then(Value::as_array_mut)
        .filter(|list| list.len() > 1)
    else {
        return;
    };
    list.sort_by_key(|candidate| {
        let service = candidate
            .get("service")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let txt: std::collections::BTreeMap<String, String> = candidate
            .get("txt")
            .and_then(Value::as_object)
            .map(|txt| {
                txt.iter()
                    .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string())))
                    .collect()
            })
            .unwrap_or_default();
        u8::from(!rules.iter().any(|rule| rule.matches(service, &txt)))
    });
}

/// What browsing an existing bridge starts from: the bridge's own settings, so the driver can
/// skip pairing and go straight to listing.
pub fn browse_seed(rt: &Runtime, bridge: DeviceId) -> Result<(String, Value), String> {
    let device = rt
        .project
        .device(bridge)
        .ok_or_else(|| format!("no device {bridge}"))?;
    let driver_id = device.driver_id.clone();

    let mut state = serde_json::Map::new();
    state.insert("browse".into(), json!(true));
    state.insert("parent".into(), json!(bridge));
    // Which way in this device was set up on, for a driver that offers more than one — the
    // same answer `/setup/start` carries when it is a person choosing. Browsing is the same
    // conversation as pairing was, so without it a Qolsys panel paired as a touchscreen was
    // asked to browse over the security protocol instead, and the flow went looking for an
    // SDDP announcement to set up a device that was already sitting in front of it.
    if let Some(control) = rt.connection_of(bridge) {
        state.insert("connection".into(), json!(control.id));
    }
    for (k, v) in rt.project.resolved_properties(bridge) {
        state.insert(k, v);
    }
    Ok((driver_id, Value::Object(state)))
}

/// Open a flow and run it until it needs a person.
pub fn begin(
    rt: &std::sync::Arc<parking_lot::Mutex<Runtime>>,
    driver_id: &str,
    state: Value,
    say: &dyn Fn(&str),
    stop: &dyn Fn() -> bool,
) -> Result<Session, String> {
    let (session, adapter_candidate) = {
        let mut held = rt.lock();
        if !held.driver_loaded(driver_id) {
            return Err(format!("no driver `{driver_id}` is installed"));
        }
        held.next_session += 1;
        let adapter_candidate = held.adapter_discovery_step(driver_id, &state);
        let session = Session {
            id: held.next_session,
            driver_id: driver_id.to_string(),
            state,
            step: adapter_candidate.clone().unwrap_or(SetupStep::Wait {
                title: "Starting".into(),
                body: String::new(),
                retry_ms: 0,
            }),
        };
        (session, adapter_candidate.is_some())
    };
    if adapter_candidate {
        return Ok(session);
    }
    drive_shared(rt, session, &Args::new(), true, say, stop)
}

/// Hand the installer's answers back and run the next turn.
pub fn resume(
    rt: &std::sync::Arc<parking_lot::Mutex<Runtime>>,
    mut session: Session,
    input: &Args,
    say: &dyn Fn(&str),
    stop: &dyn Fn() -> bool,
) -> Result<Session, String> {
    // Look again before answering, while the flow is still on a screen a person is reading.
    // Discovery is a moment in time and the moment `begin` picked is usually the wrong one:
    // "press the button" exists precisely because the device was not announcing itself when
    // the wizard opened. See the note on `Runtime::setup_advance`, which does the same.
    if matches!(
        session.step,
        SetupStep::Instruct { .. } | SetupStep::Form { .. } | SetupStep::Wait { .. }
    ) {
        let found = { rt.lock().discovery_seed(&session.driver_id) };
        refresh_candidates(&mut session.state, found);
    }
    drive_shared(rt, session, input, false, say, stop)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::driver::host::{PickRow, Response};

    #[test]
    fn pairing_identities_use_rsa_for_embedded_mutual_tls() {
        let (key, csr) = make_identity("panel").expect("an RSA identity");
        let parsed = rcgen::KeyPair::from_pem(&key).expect("the generated private key is PEM");
        assert_eq!(parsed.algorithm(), &rcgen::PKCS_RSA_SHA256);
        assert!(csr.starts_with("-----BEGIN CERTIFICATE REQUEST-----"));
    }

    /// A flow that asks which device this is, and then which of its lights to adopt.
    fn ask(rows: Vec<&str>) -> impl FnMut(Request) -> Result<Response, String> {
        let rows = rows.into_iter().map(str::to_string).collect::<Vec<_>>();
        let mut turn = 0;
        move |request| {
            let state = match &request {
                Request::Discover { state, .. } | Request::Setup { state, .. } => state.clone(),
                _ => Value::Null,
            };
            turn += 1;
            let step = match turn {
                1 => SetupStep::Pick {
                    title: "Found a bridge".into(),
                    body: "Pick the one to set up.".into(),
                    columns: vec!["Bridge".into()],
                    rows: rows
                        .iter()
                        .map(|value| PickRow {
                            value: value.clone(),
                            cells: vec![value.clone()],
                            note: String::new(),
                        })
                        .collect(),
                    field: "bridge".into(),
                    manual: None,
                },
                // The second choice is a person's to make however the flow was started.
                _ => SetupStep::Pick {
                    title: "Which lights?".into(),
                    body: String::new(),
                    columns: vec!["Light".into()],
                    rows: vec![PickRow {
                        value: "light-1".into(),
                        cells: vec!["Kitchen".into()],
                        note: String::new(),
                    }],
                    field: "light".into(),
                    manual: None,
                },
            };
            Ok(Response {
                step: Some(step),
                state: Some(state),
                ..Default::default()
            })
        }
    }

    fn run(state: Value, rows: Vec<&str>) -> Session {
        let session = Session {
            id: 1,
            driver_id: "test.bridge".into(),
            state,
            step: SetupStep::Wait {
                title: String::new(),
                body: String::new(),
                retry_ms: 0,
            },
        };
        drive(
            session,
            &Args::new(),
            true,
            &mut ask(rows),
            &|_| {},
            &|| false,
        )
        .expect("the flow runs")
    }

    /// Pressing Add on a row is the choice. Being shown a one-row table headed "pick the one to
    /// set up" is being asked to confirm the thing you just clicked.
    #[test]
    fn a_flow_started_from_a_discovered_row_skips_the_question_it_answers() {
        let session = run(
            json!({ "chosen_address": "192.168.1.174" }),
            vec!["192.168.1.174:443"],
        );
        assert!(
            matches!(&session.step, SetupStep::Pick { title, .. } if title == "Which lights?"),
            "it should be past the bridge question and on to the next one, was {:?}",
            session.step,
        );
    }

    /// A driver that ignores the seed and searches for itself still skips the *right* row.
    #[test]
    fn the_row_skipped_is_the_one_that_was_pressed() {
        let session = run(
            json!({ "chosen_address": "192.168.1.174" }),
            vec!["192.168.1.9:443", "192.168.1.174:443", "192.168.1.50:443"],
        );
        assert!(matches!(&session.step, SetupStep::Pick { title, .. } if title == "Which lights?"));
    }

    /// And the skip is spent on that one question. Adopting the bridge's lights is a separate
    /// decision, and nobody pressed anything to make it.
    #[test]
    fn a_later_choice_is_still_a_persons_to_make() {
        let session = run(
            json!({ "chosen_address": "192.168.1.174" }),
            vec!["192.168.1.174:443"],
        );
        assert!(matches!(&session.step, SetupStep::Pick { field, .. } if field == "light"));
    }

    /// Opened from the driver list rather than from a row: nothing has been chosen.
    #[test]
    fn a_flow_opened_without_a_row_still_asks() {
        let session = run(json!({}), vec!["192.168.1.174:443"]);
        assert!(
            matches!(&session.step, SetupStep::Pick { field, .. } if field == "bridge"),
            "was {:?}",
            session.step,
        );
    }
}
