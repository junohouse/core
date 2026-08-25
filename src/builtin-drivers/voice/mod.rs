//! Juno voice endpoints — a built-in driver.
//!
//! Any device that speaks the Juno voice protocol: it announces itself as `_junovoice._tcp`,
//! answers HTTP for configuration, and opens a voice path when it hears its wake word. The Seeed
//! ReSpeaker XVF3800 is the first, and nothing here is specific to it — the TXT record says what
//! the hardware is, and a second kind of endpoint needs no new driver as long as it speaks the
//! same protocol.
//!
//! Generalised deliberately. A driver per speaker model would mean a new package, a new
//! certification and a new version skew for every board revision, when the thing core actually
//! talks to is the protocol.
//!
//! Built in rather than packaged, for the same reason [`crate::group`] is: a house cannot be set
//! up by voice if the driver that adopts the microphone has to be downloaded first, and the voice
//! path is core's own — core is what tells an endpoint where to send audio. Shipping it as a
//! `.junodrv` would also mean certifying a driver against a protocol core defines.
//!
//! An endpoint is not a bridge. There is nothing behind it, and it needs no pairing dance: the
//! firmware answers HTTP on port 80 the moment it is on the network. So setup is short — confirm
//! which one, confirm it is really there, adopt it.
//!
//! What earns its keep here is the TXT record. The firmware puts its device name, firmware build,
//! XVF3800 version and loaded wake word in it, which means core can tell an installer which
//! speaker is which, and whether one is running stale audio firmware, *before* touching it.
//! Adopting a device only to discover it is misconfigured is how a setup flow ends up with six
//! screens.
//!
//! Core owns every socket. This driver only ever says what it wants fetched and reads what came
//! back — see [`SetupStep::Fetch`].

use crate::driver::{Args, DriverModule, HostCall, Instance};
use driver_sdk::{Candidate, Field, HttpRequest, LocalId, PickRow, SetupStep, Value, json};
use std::collections::BTreeMap;

pub const DRIVER_ID: &str = "juno.voice.endpoint";

/// Only what the firmware actually exposes over HTTP today. The XVF3800 computes direction of
/// arrival and its ring is addressable, but neither is reachable through `/api` — so claiming
/// `has_direction` or `has_indicator` here would be a manifest that lies about the device.
///
/// `has_monitor` is the exception to that rule and belongs here anyway: whether a copy of the audio
/// can be listened to is a fact about the switch holding the socket, not about the speaker.
pub const MANIFEST: &str = include_str!("manifest.toml");

/// The wake word the firmware arms when nothing else is asked for. Deliberately whatever is
/// already flashed: a driver that silently changes what a speaker listens for is a driver that
/// breaks a working house on adoption.
const DEFAULT_WAKE_WORD: &str = "";

pub struct VoiceEndpoint;

pub fn load(rt: &mut crate::runtime::Runtime) -> Result<(), String> {
    let manifest = crate::driver::manifest::Manifest::parse(MANIFEST)
        .map_err(|e| format!("{DRIVER_ID}: {e}"))?;
    rt.load_driver_from(
        manifest,
        std::sync::Arc::new(VoiceEndpoint),
        "built-in",
        None,
    )
    .map_err(|errs| format!("{DRIVER_ID}: {}", errs.join(", ")))?;
    Ok(())
}

impl DriverModule for VoiceEndpoint {
    fn discover(&self, _driver_id: &str, state: &Value, input: &Args) -> (SetupStep, Value) {
        match state
            .get("phase")
            .and_then(Value::as_str)
            .unwrap_or("start")
        {
            "start" => offer_speakers(state),
            // An address is in hand, from the list or typed. Ask the speaker to describe itself
            // rather than trusting the advert: mDNS caches, and a record can outlive the device
            // that published it by minutes.
            "probe" => {
                let address = input
                    .get("address")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                if address.is_empty() {
                    return offer_speakers(state);
                }
                (
                    SetupStep::Fetch {
                        request: HttpRequest::new("GET", format!("http://{address}/api/status")),
                        note: "Asking the speaker what it is".into(),
                    },
                    json!({ "phase": "adopt", "address": address }),
                )
            }
            "adopt" => adopt(state, input),
            _ => offer_speakers(state),
        }
    }

    fn on_command(
        &self,
        inst: &mut Instance,
        _proxy: LocalId,
        cmd: &str,
        args: &Args,
    ) -> Vec<HostCall> {
        // `property` reads what setup stored on this device.
        let address = inst
            .property("Address")
            .as_str()
            .unwrap_or_default()
            .to_string();
        if address.is_empty() {
            return vec![HostCall::Log {
                level: "warn".into(),
                msg: "no address for this speaker; was it adopted without one?".into(),
            }];
        }

        match cmd {
            // Core owns which wake word a speaker listens for, so that a house with four of them
            // does not need four visits to a web page to change it.
            "set_wake_word" => {
                let model = args
                    .get("model")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let body = json!({ "model": model }).to_string();
                vec![HostCall::Http(
                    HttpRequest::new("POST", format!("http://{address}/api/config")).json(body),
                )]
            }
            // Where its voice goes. Blank unroutes it: the firmware falls back to finding core
            // over mDNS, which is what an un-configured speaker should do.
            //
            // Split, because the device keeps the host and the port in separate fields and treats
            // `server` as a bare host. Posting "10.0.0.2:9010" into it stores exactly that and the
            // device then tries to resolve a hostname with a colon in it — which fails at the next
            // reconnect rather than now, so it looks like a network fault an hour later.
            "set_route" => {
                let route = args
                    .get("route")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let (host, port) = match route.rsplit_once(':') {
                    Some((h, p)) => (h, p.parse::<u16>().ok()),
                    None => (route, None),
                };
                let body = match port {
                    Some(port) => json!({ "server": host, "port": port }),
                    // No port in the route, so leave whatever the device already has: a route of
                    // "juno-switch.local" is a change of host, not a request to reset the port.
                    None => json!({ "server": host }),
                }
                .to_string();
                vec![HostCall::Http(
                    HttpRequest::new("POST", format!("http://{address}/api/config")).json(body),
                )]
            }
            // The wake word is read at boot, so setting it is only half the job. Named to match
            // the contract rather than the firmware's own endpoint.
            "restart" => vec![HostCall::Http(HttpRequest::new(
                "POST",
                format!("http://{address}/api/reboot"),
            ))],
            // Listening in. Core opens the session and nothing more: the audio is fetched from the
            // switch by whoever wants to hear it, because a live microphone stream has no business
            // passing through the process the rest of the house depends on.
            //
            // Addressed to the switch rather than to the speaker — the speaker does not hold its own
            // audio, the thing at the other end of its socket does.
            "listen" | "stop_listening" | "alarm" | "dismiss_alarm" => {
                let Some(api) = switch_api(inst) else {
                    return vec![HostCall::Log {
                        level: "warn".into(),
                        msg: "set this speaker's `Listen API` property to the voice switch's \
                              control address before using switched audio"
                            .into(),
                    }];
                };
                let device = inst
                    .property("Device")
                    .as_str()
                    .unwrap_or_default()
                    .to_string();
                let (path, body) = match cmd {
                    "listen" | "stop_listening" => {
                        let minutes = if cmd == "listen" {
                            args.get("minutes").and_then(Value::as_u64).unwrap_or(5)
                        } else {
                            // Zero closes it. One command shape for both directions, so the switch
                            // has one route to serve and one thing to get right.
                            0
                        };
                        ("session", json!({ "device": device, "minutes": minutes }))
                    }
                    "alarm" => (
                        "alarm",
                        json!({
                            "device": device,
                            "task": args.get("task").cloned().unwrap_or(json!(0)),
                            "sound": args.get("sound").cloned().unwrap_or(json!("classic")),
                            "volume": args.get("volume").cloned().unwrap_or(json!(70)),
                            "durationSeconds": args.get("duration_seconds").cloned().unwrap_or(json!(600)),
                        }),
                    ),
                    "dismiss_alarm" => (
                        "alarm/dismiss",
                        json!({
                            "device": device,
                            "task": args.get("task").cloned().unwrap_or(json!(0)),
                        }),
                    ),
                    _ => unreachable!(),
                };
                vec![HostCall::Http(
                    HttpRequest::new("POST", format!("{api}/{path}")).json(body.to_string()),
                )]
            }
            _ => vec![HostCall::Log {
                level: "warn".into(),
                msg: format!("unknown command {cmd}"),
            }],
        }
    }
}

/// The switch's control address, without a trailing slash and with a scheme.
///
/// Typed in rather than discovered: a switch is not a device and does not advertise itself, and which
/// one holds a given speaker is a fact about how the house is wired. Tolerant of a bare `host:port`
/// because that is what somebody reading the switch's own startup banner will paste.
fn switch_api(inst: &mut Instance) -> Option<String> {
    let raw = inst
        .property("Listen API")
        .as_str()
        .unwrap_or_default()
        .trim()
        .to_string();
    if raw.is_empty() {
        return None;
    }
    let with_scheme = if raw.contains("://") {
        raw
    } else {
        format!("http://{raw}")
    };
    Some(with_scheme.trim_end_matches('/').to_string())
}

/// Offer whatever announced itself, and let an address be typed anyway.
///
/// Core scans for the `_junovoice._tcp` service the manifest declares and hands the results in.
/// Multicast is blocked on plenty of networks and speakers are exactly the kind of device that
/// ends up on a guest VLAN, so typing an address has to keep working.
fn offer_speakers(state: &Value) -> (SetupStep, Value) {
    let found: Vec<&Value> = state
        .get("mdns_candidates")
        .and_then(Value::as_array)
        .map(|v| v.iter().collect())
        .unwrap_or_default();

    let typed = Field {
        name: "address".into(),
        label: "Speaker address".into(),
        kind: "string".into(),
        help: "for example juno-3558.local, or 192.168.1.157".into(),
        default: None,
        options: Vec::new(),
        required: true,
    };

    if found.is_empty() {
        return (
            SetupStep::Form {
                title: "Find your speaker".into(),
                body: "Nothing announced itself. If the speaker is showing a red or amber ring it \
                       has no network yet — join its Juno-XXXX Wi-Fi and set that up first. \
                       Otherwise enter its address."
                    .into(),
                fields: vec![typed],
            },
            json!({ "phase": "probe" }),
        );
    }

    // A table, not a dropdown: two speakers in one house are told apart by room and address, and
    // the XVF3800 version is worth seeing before adoption because a speaker running the wrong
    // audio firmware cannot hear a wake word properly.
    let rows: Vec<PickRow> = found
        .iter()
        .filter_map(|f| {
            let address = f.get("address")?.as_str()?.to_string();
            let txt = f.get("txt");
            let get = |k: &str| {
                txt.and_then(|t| t.get(k))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string()
            };
            let dev = {
                let d = get("dev");
                if d.is_empty() {
                    let name = f.get("name").and_then(Value::as_str).unwrap_or("endpoint");
                    name.split('.').next().unwrap_or(name).to_string()
                } else {
                    d
                }
            };
            let xvf = get("xvf");
            let ww = get("ww");
            Some(PickRow {
                value: address.clone(),
                cells: vec![
                    dev,
                    address.clone(),
                    if xvf.is_empty() { "—".into() } else { xvf },
                    if ww.is_empty() {
                        "none".into()
                    } else {
                        ww.clone()
                    },
                ],
                // Said before adoption, not after: an unreachable address and a speaker with no
                // wake word loaded are both things worth knowing up front.
                note: if address.starts_with("127.") {
                    "on this machine only".into()
                } else if ww.is_empty() {
                    "no wake word loaded".into()
                } else {
                    String::new()
                },
            })
        })
        .collect();

    (
        SetupStep::Pick {
            title: "Choose a speaker".into(),
            body: "These answered on the network.".into(),
            columns: vec![
                "Speaker".into(),
                "Address".into(),
                "Audio firmware".into(),
                "Wake word".into(),
            ],
            rows,
            field: "address".into(),
            manual: Some(typed),
        },
        json!({ "phase": "probe" }),
    )
}

/// The speaker described itself. Believe it only if the reply is really one of ours.
fn adopt(state: &Value, input: &Args) -> (SetupStep, Value) {
    let address = state
        .get("address")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();

    // `response` is whatever core's fetch returned. A speaker that is not there, or is something
    // else entirely on port 80, both land here — so this is the check that stops a printer being
    // adopted as a speaker.
    let status: Value = input
        .get("response")
        .and_then(Value::as_str)
        .and_then(|s| serde_json::from_str::<Value>(s).ok())
        .or_else(|| input.get("response").cloned())
        .unwrap_or(Value::Null);

    let host = status.get("host").and_then(Value::as_str).unwrap_or("");
    if host.is_empty() {
        return (
            SetupStep::Failed {
                reason: format!(
                    "{address} answered, but not like a Juno speaker. Check the address, and that \
                     the speaker is on your network rather than serving its own setup Wi-Fi."
                ),
            },
            Value::Null,
        );
    }

    let model = status
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let xvf = status.get("xvf_ver").and_then(Value::as_str).unwrap_or("");
    let fw = status.get("fw").and_then(Value::as_str).unwrap_or("");
    let wake = status
        .pointer("/cfg/model")
        .and_then(Value::as_str)
        .unwrap_or(DEFAULT_WAKE_WORD);

    let mut properties: BTreeMap<String, Value> = BTreeMap::new();
    properties.insert("Address".into(), json!(address));
    properties.insert("Wake word".into(), json!(wake));
    // What it calls itself on the switch. Stored now because this is the one moment it is known for
    // certain: the switch identifies endpoints by the name in their hello, which is this, and an
    // address is not a substitute — two speakers behind one NAT share one.
    properties.insert("Device".into(), json!(host));

    // Whether there is an amplifier behind the array, which is what decides whether a room may
    // answer out of the endpoint itself rather than waking the television. Absent means yes: every
    // board that exists today has one, and firmware old enough not to mention it is an XVF3800.
    // A microphone-only board says `"speaker": false` and is believed.
    //
    // ponytail: read from the status rather than from a per-model table here, so a new board needs
    // no driver change — but the field is new, so until firmware ships with it this is the
    // manifest's answer for every unit. `seeed-respeaker`'s `web.c` reports it.
    let has_speaker = status
        .get("speaker")
        .and_then(Value::as_bool)
        .unwrap_or(true);

    (
        SetupStep::Done {
            devices: vec![Candidate {
                // The model comes off the wire, so a house with two kinds of endpoint reads
                // correctly without this driver knowing what either of them is.
                label: match model.as_str() {
                    "" => format!("Voice endpoint ({host})"),
                    m => format!("{m} ({host})"),
                },
                kind: "speaker".into(),
                driver_id: DRIVER_ID.into(),
                properties,
                capabilities: BTreeMap::from([("has_speaker".into(), json!(has_speaker))]),
                // What was actually confirmed, not what was hoped for. An installer reading this
                // should be able to tell it was really reached.
                verified: format!(
                    "answered at {address}; firmware {}, XVF3800 {}",
                    if fw.is_empty() { "?" } else { fw },
                    if xvf.is_empty() { "?" } else { xvf },
                ),
                ..Default::default()
            }],
            rules: Vec::new(),
            scenes: Vec::new(),
        },
        Value::Null,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_manifest_is_a_manifest_core_accepts() {
        // Built-in or not, it is validated against the proxy contracts like any other — and this
        // is the check that catches a `voice_speaker` capability being renamed out from under it.
        let reg = driver_sdk::proxy::ProxyRegistry::bundled().unwrap();
        let manifest = crate::driver::manifest::Manifest::parse(MANIFEST).unwrap();
        assert_eq!(manifest.validate(&reg), Vec::<String>::new());
    }

    #[test]
    fn a_route_is_split_into_the_host_and_port_the_device_keeps() {
        let module = VoiceEndpoint;
        let mut inst = Instance::default();
        inst.properties
            .insert("Address".into(), json!("192.168.1.157"));

        let mut body = |route: &str| -> Value {
            let mut args = Args::new();
            args.insert("route".into(), json!(route));
            let calls = module.on_command(&mut inst, 1, "set_route", &args);
            match calls.into_iter().next() {
                Some(HostCall::Http(r)) => {
                    serde_json::from_str(&r.body.unwrap_or_default()).unwrap()
                }
                other => panic!("expected an HTTP call, got {other:?}"),
            }
        };

        // The device stores `server` as a bare host, so a colon in it is a hostname it can never
        // resolve — and it fails at the next reconnect, not when it is set.
        assert_eq!(
            body("192.168.1.150:9010"),
            json!({ "server": "192.168.1.150", "port": 9010 })
        );
        assert_eq!(
            body("juno-switch.local"),
            json!({ "server": "juno-switch.local" })
        );
        // Unrouting leaves it to find core over mDNS again.
        assert_eq!(body(""), json!({ "server": "" }));
    }

    #[test]
    fn alarm_commands_keep_the_task_identity_and_switch_route() {
        let module = VoiceEndpoint;
        let mut inst = Instance::default();
        inst.properties
            .insert("Address".into(), json!("bedroom-voice.local"));
        inst.properties
            .insert("Listen API".into(), json!("switch.local:9010/"));
        inst.properties
            .insert("Device".into(), json!("bedroom-voice"));

        let calls = module.on_command(
            &mut inst,
            1,
            "alarm",
            &Args::from([
                ("task".into(), json!(42)),
                ("sound".into(), json!("ascending")),
                ("volume".into(), json!(65)),
                ("duration_seconds".into(), json!(300)),
            ]),
        );
        let Some(HostCall::Http(request)) = calls.into_iter().next() else {
            panic!("expected an alarm HTTP call");
        };
        assert_eq!(request.url, "http://switch.local:9010/alarm");
        assert_eq!(
            serde_json::from_str::<Value>(&request.body.unwrap_or_default()).unwrap(),
            json!({
                "device": "bedroom-voice", "task": 42, "sound": "ascending",
                "volume": 65, "durationSeconds": 300,
            })
        );

        let calls = module.on_command(
            &mut inst,
            1,
            "dismiss_alarm",
            &Args::from([("task".into(), json!(42))]),
        );
        let Some(HostCall::Http(request)) = calls.into_iter().next() else {
            panic!("expected a dismiss HTTP call");
        };
        assert_eq!(request.url, "http://switch.local:9010/alarm/dismiss");
        assert_eq!(
            serde_json::from_str::<Value>(&request.body.unwrap_or_default()).unwrap(),
            json!({ "device": "bedroom-voice", "task": 42 })
        );
    }

    #[test]
    fn something_else_on_port_80_is_not_adopted() {
        let state = json!({ "address": "10.0.0.9" });
        let mut input = Args::new();
        input.insert("response".into(), json!(r#"{"printer":"ready"}"#));
        let (step, _) = adopt(&state, &input);
        assert!(matches!(step, SetupStep::Failed { .. }));
    }

    #[test]
    fn a_speaker_that_answers_is_adopted_with_its_address_kept() {
        let state = json!({ "address": "juno-3558.local" });
        let mut input = Args::new();
        input.insert(
            "response".into(),
            json!(
                r#"{"host":"juno-3558","model":"ReSpeaker XVF3800","fw":"a1b2c3d4",
                    "xvf_ver":"1.0.5","cfg":{"model":"wn9_alexa"}}"#
            ),
        );
        let (step, _) = adopt(&state, &input);
        let SetupStep::Done { devices, .. } = step else {
            panic!("expected Done, got {step:?}");
        };
        let d = &devices[0];
        assert_eq!(d.label, "ReSpeaker XVF3800 (juno-3558)");
        // Without this the device is adopted and then unreachable, which looks like a working
        // setup right up until the first command.
        assert_eq!(d.properties["Address"], json!("juno-3558.local"));
        assert_eq!(d.properties["Wake word"], json!("wn9_alexa"));
    }
}
