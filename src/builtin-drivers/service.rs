//! Media services — a built-in driver.
//!
//! Spotify Connect and AirPlay, as things a house *has*. Adding one is the same three screens as
//! adding anything else: pick what it is, name it, done — and afterwards it is an ordinary device
//! with a settings page and a project that remembers it.
//!
//! # There is nothing behind it, and that is the design
//!
//! A service holds no connection, decodes nothing, and has no account here. What it *is*, in
//! technical terms, is one word: the protocol an output has to speak. The daemon that answers
//! Spotify Connect — `librespot` — runs on the box the speakers are wired to, because that is
//! where the audio has to arrive and there is no sense carrying it twice. So this driver's whole
//! job is to say that this house has Spotify, and core does the rest: every `media_output` that
//! declares it can host `spotify` is told to run it.
//!
//! That is why there is no per-room switch. A house that has added Spotify wants Spotify wherever
//! it can play, and a tick per room would be a screen of switches that are all on. Turning it off
//! somewhere is a thing to build when somebody asks for it, not before.
//!
//! # Built in, for the reason [`super::shelf`] is
//!
//! There is no hardware and no protocol of anybody else's to get wrong on this side — the protocol
//! lives on the endpoint, which is Juno's own software — so there is nothing to certify, and a
//! fresh house should not download a driver to tick the word Spotify. The bar for this directory
//! is narrow and this clears it for the same reason a shelf does: it is configuration wearing a
//! device's clothes.
//!
//! # Nobody asks Juno to play anything
//!
//! Both of the first two are *pushed*: somebody picks a room in the Spotify app or the AirPlay
//! menu on their phone, and audio arrives. The house finds out what is playing by the output
//! telling it, after the fact. A service Juno could drive — one with an API behind it — would set
//! `is_pushed = false` and grow commands, and the distinction is on the contract so that whoever
//! writes the second kind finds it rather than discovers it.

use crate::driver::{Args, DriverModule, HostCall, Instance};
use driver_sdk::{Candidate, Field, LocalId, SetupStep, Value, json};
use std::collections::BTreeMap;

pub const DRIVER_ID: &str = "juno.media.service";

/// What can be added, and the word an output is given for each.
///
/// A table rather than a manifest per service: the two differ in a name, a protocol word and a
/// sentence, and three manifests to say that would be three things to keep in step. `protocol` is
/// matched against a `media_output`'s own `services` capability, so adding a third here does
/// nothing until some endpoint says it can host it — which is the right way round.
const KINDS: &[(&str, &str, &str)] = &[
    (
        "spotify",
        "Spotify Connect",
        "Rooms appear in the Spotify app's device list. Anyone with Premium on your network can \
         play to them; nothing is signed in here.",
    ),
    (
        "airplay",
        "AirPlay",
        "Rooms appear in the AirPlay menu on iPhones, iPads and Macs. Audio only — this is not a \
         screen you can mirror to.",
    ),
];

pub const MANIFEST: &str = r#"
[driver]
id = "juno.media.service"
name = "Media Service"
manufacturer = "Juno"
version = "1.0.0"
runtime = "builtin"
# Core's own driver, and one whose ordinary operation is what somebody debugging it wants to
# see. Declared so it can be turned up from the Logs page — see `crate::log`.
log_level = "info"

[[proxy]]
id = 1
type = "media_service"
primary = true
name = "Service"

[[property]]
name = "Protocol"
type = "string"
tooltip = "Which service this is: spotify, airplay. Chosen when it was added; changing it here changes what every output runs."

# What somebody sees in the Spotify or AirPlay menu on their phone.
#
# Blank on purpose, and blank is the answer that is right nearly always: an output with no name
# given uses the name of the room it is in, which is what somebody picking a speaker from a sofa
# is looking for. Filling this in gives every room in the house the same name, so it is for the
# one-room installation and nothing else.
[[property]]
name = "Name"
type = "string"
default = ""
tooltip = "What every output advertises this as. Leave blank to use each room's own name, which is almost always what you want."
"#;

pub struct Service;

pub fn load(rt: &mut crate::runtime::Runtime) -> Result<(), String> {
    let manifest = crate::driver::manifest::Manifest::parse(MANIFEST)
        .map_err(|e| format!("{DRIVER_ID}: {e}"))?;
    rt.load_driver_from(manifest, std::sync::Arc::new(Service), "built-in", None)
        .map_err(|errs| format!("{DRIVER_ID}: {}", errs.join(", ")))?;
    Ok(())
}

/// The protocol word for a service device, normalised.
///
/// One place, because it is compared against what an output says it can host and a stray capital
/// would make a house with Spotify in it quietly have no Spotify anywhere.
pub fn protocol_of(properties: &BTreeMap<String, Value>) -> String {
    properties
        .get("Protocol")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_lowercase()
}

impl DriverModule for Service {
    fn discover(&self, _driver_id: &str, state: &Value, input: &Args) -> (SetupStep, Value) {
        match state.get("phase").and_then(Value::as_str).unwrap_or("start") {
            "name" => name_it(state, input),
            _ => (
                SetupStep::Choose {
                    title: "Which service?".into(),
                    body: "Rooms that can play it will offer it. Nothing is signed in here — \
                           these are things your phone plays *to*."
                        .into(),
                    options: KINDS
                        .iter()
                        .map(|(protocol, label, note)| Candidate {
                            label: (*label).to_string(),
                            kind: (*protocol).to_string(),
                            driver_id: DRIVER_ID.into(),
                            verified: (*note).to_string(),
                            ..Default::default()
                        })
                        .collect(),
                    multiple: false,
                },
                json!({ "phase": "name" }),
            ),
        }
    }

    /// Publish what this is, so anything reading state rather than properties agrees with it.
    ///
    /// `/device/property` re-binds after an edit, which is what makes changing the protocol here
    /// take effect — the same path [`super::shelf`] relies on, and the reason neither needs a
    /// poll or a save hook.
    fn on_bind(&self, inst: &mut Instance) -> Vec<HostCall> {
        let mut args = Args::new();
        args.insert("protocol".into(), json!(protocol_of(&inst.properties)));
        args.insert(
            "name".into(),
            json!(inst.property("Name").as_str().unwrap_or_default()),
        );
        vec![HostCall::notify(1, "service_changed", args)]
    }

    fn on_command(
        &self,
        _inst: &mut Instance,
        _proxy: LocalId,
        cmd: &str,
        _args: &Args,
    ) -> Vec<HostCall> {
        // Nothing to send anywhere. A pushed service is driven from a phone, and what the house
        // does with it is decided in core — see `Runtime::publish_services`.
        vec![HostCall::Log {
            level: "warn".into(),
            msg: format!("a media service takes no commands, and was sent `{cmd}`"),
        }]
    }
}

/// The chosen service, with a name offered and almost always left blank.
fn name_it(state: &Value, input: &Args) -> (SetupStep, Value) {
    // Which one was picked. The chooser answers with the candidate's `kind`, and a second pass
    // through here carries the typed name — so `protocol` in state is what tells the two apart.
    let chosen = state
        .get("protocol")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| {
            input
                .get("kind")
                .or_else(|| input.get("chosen"))
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_default();

    let Some((protocol, label, note)) = KINDS.iter().find(|(p, _, _)| *p == chosen) else {
        return (
            SetupStep::Failed {
                reason: format!("`{chosen}` is not a service this controller knows about"),
            },
            Value::Null,
        );
    };

    if state.get("protocol").is_none() {
        return (
            SetupStep::Form {
                title: format!("Add {label}"),
                body: format!(
                    "{note}\n\nLeave the name blank and each room advertises itself under its own \
                     name, which is what you want unless this house is one room."
                ),
                fields: vec![Field {
                    name: "name".into(),
                    label: "Name".into(),
                    kind: "string".into(),
                    help: "Blank means each room uses its own name".into(),
                    default: None,
                    options: Vec::new(),
                    required: false,
                }],
            },
            json!({ "phase": "name", "protocol": protocol }),
        );
    }

    let name = input
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string();

    let mut properties: BTreeMap<String, Value> = BTreeMap::new();
    properties.insert("Protocol".into(), json!(protocol));
    properties.insert("Name".into(), json!(name));

    (
        SetupStep::Done {
            devices: vec![Candidate {
                label: (*label).to_string(),
                kind: "service".into(),
                driver_id: DRIVER_ID.into(),
                properties,
                capabilities: BTreeMap::from([
                    ("protocol".into(), json!(protocol)),
                    // Both of the first two are driven from a phone, and neither can put one
                    // session in several rooms — each box is its own device in the picker.
                    ("is_pushed".into(), json!(true)),
                    ("has_multiroom".into(), json!(false)),
                ]),
                verified: format!(
                    "every output that can host `{protocol}` will offer it{}",
                    if name.is_empty() {
                        ", under its room's name".to_string()
                    } else {
                        format!(", as “{name}”")
                    }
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
        let reg = driver_sdk::proxy::ProxyRegistry::bundled().unwrap();
        let manifest = crate::driver::manifest::Manifest::parse(MANIFEST).unwrap();
        assert_eq!(manifest.validate(&reg), Vec::<String>::new());
    }

    #[test]
    fn choosing_a_service_then_naming_it_adopts_one() {
        let module = Service;
        let (step, state) = module.discover(DRIVER_ID, &json!({}), &Args::new());
        assert!(matches!(step, SetupStep::Choose { .. }));

        // The chooser answers with the candidate's kind.
        let mut picked = Args::new();
        picked.insert("kind".into(), json!("spotify"));
        let (step, state) = module.discover(DRIVER_ID, &state, &picked);
        assert!(matches!(step, SetupStep::Form { .. }), "{step:?}");
        assert_eq!(state.get("protocol"), Some(&json!("spotify")));

        let (step, _) = module.discover(DRIVER_ID, &state, &Args::new());
        let SetupStep::Done { devices, .. } = step else {
            panic!("expected Done, got {step:?}");
        };
        assert_eq!(devices[0].label, "Spotify Connect");
        assert_eq!(devices[0].properties["Protocol"], json!("spotify"));
        // The capability is what core intersects against an output's `services`, so a candidate
        // that did not set it would be a service no output ever offers.
        assert_eq!(devices[0].capabilities["protocol"], json!("spotify"));
    }

    #[test]
    fn a_service_this_controller_does_not_know_is_refused_rather_than_adopted() {
        // Otherwise it becomes a device in the project that every output ignores, which looks
        // exactly like a service that is on and broken.
        let module = Service;
        let mut picked = Args::new();
        picked.insert("kind".into(), json!("bluetooth"));
        let (step, _) = module.discover(DRIVER_ID, &json!({ "phase": "name" }), &picked);
        assert!(matches!(step, SetupStep::Failed { .. }), "{step:?}");
    }

    #[test]
    fn the_protocol_is_read_the_same_way_however_it_was_typed() {
        // It is compared against what an output says it can host, so a stray capital would make a
        // house with Spotify in it quietly have Spotify nowhere.
        let props = BTreeMap::from([("Protocol".to_string(), json!(" Spotify "))]);
        assert_eq!(protocol_of(&props), "spotify");
        assert_eq!(protocol_of(&BTreeMap::new()), "");
    }
}
