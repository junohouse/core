//! Juno navigators — a built-in driver.
//!
//! A screen somebody controls the house from: the OSD on a television, a wall panel. It announces
//! itself as `_junoui._tcp` and this adopts it, so that it can be **put in a room**.
//!
//! That is the whole job, and it is worth being clear about why it needs a driver at all. The
//! screen already finds core on its own and already draws the house; nothing about it is broken
//! without this. What it cannot do by itself is know *where it is*. A screen in the kitchen should
//! open on the kitchen, and no amount of network discovery can tell it that — somebody has to say
//! so. Putting a device in a room is how that is said everywhere else in Juno, so a navigator
//! becomes a device and the existing answer applies. Nothing new was invented for it.
//!
//! Built in rather than packaged for the same reason [`super::voice`] is: this is core's own
//! protocol on both ends. Certifying a driver against a service core defines, for a screen that
//! ships in the same house, is a circle — and a navigator that had to be downloaded before it
//! could be placed would leave a fresh house with a screen it cannot assign.
//!
//! # Identity is the MAC
//!
//! Two Pis flashed from one card image are identical: same software, same hostname scheme, same
//! everything. The burned-in address is the only thing that separates them, so it is what the room
//! assignment is keyed on — carried in the advert's TXT record, kept in `serial`, and used by the
//! screen itself to ask which room it belongs to.
//!
//! Reflashing the card keeps the assignment. Moving the card to a different Pi correctly loses it,
//! because it is a different screen in a different room.
//!
//! # No probe
//!
//! [`super::voice`] fetches `/api/status` before adopting, because anything at all can be
//! listening on port 80 and a printer should not become a speaker. That reasoning does not carry
//! here: `_junoui._tcp` is Juno's own service type, published only by this software, and the TXT
//! record already carries everything adoption needs. There is nothing a probe would confirm that
//! the advert has not already said.

use crate::driver::{Args, DriverModule, HostCall, Instance};
use driver_sdk::{Candidate, Field, LocalId, PickRow, SetupStep, Value, json};
use std::collections::BTreeMap;

pub const DRIVER_ID: &str = "juno.ui.navigator";

/// `has_cec` is left to the advert rather than hardcoded true. A Pi wired into a television can
/// drive it over CEC and a tablet in a dock cannot, and both are navigators.
pub const MANIFEST: &str = r#"
[driver]
id = "juno.ui.navigator"
name = "Juno Navigator"
manufacturer = "Juno"
version = "1.0.0"
runtime = "builtin"

[[proxy]]
id = 1
type = "navigator"
primary = true
name = "Screen"
capabilities = { has_cec = true, has_control = true }

# The screen's video output. Wired in the connections graph to a TV's HDMI input; the pathfinder
# then knows which input to switch the set to when this screen is the room's active source.
[[connection]]
id = 1
proxy = 1
dir = "provider"
class = "HDMI"
name = "HDMI Out"

[[transport]]
kind = "network"
port = 8080
discovery = "mdns"
keepalive = false
tls = false

[[property]]
name = "Address"
type = "string"
tooltip = "IP or hostname of the screen, e.g. junoui-b827eba77295.local"

[[property]]
name = "MAC"
type = "string"
tooltip = "Burned-in address. What the room assignment is keyed on, so it survives a reflash."

# CEC is a *second* way to reach the television, separate from the television's own driver, and
# the two are not equally good on every set. A VIZIO with working IP control should be driven by
# its own driver; a set with no network control at all can only be reached this way. Which is why
# this is a switch rather than something inferred from `has_cec`: whether the screen *can* speak
# CEC is a fact about the hardware, and whether it *should* be the control path is a decision
# about this installation. Off means the screen is only ever a screen.
[[property]]
name = "Control the television over CEC"
type = "bool"
default = true
tooltip = "Use this screen's HDMI-CEC link to power the television and switch its input. Turn off where the set has its own driver, or where its CEC misbehaves."

[discovery]
# Juno's own service type, published by the OSD image. Deliberately not `_http._tcp`, which half
# a house answers to.
mdns = ["_junoui._tcp"]
"#;

pub struct Navigator;

pub fn load(rt: &mut crate::runtime::Runtime) -> Result<(), String> {
    let manifest = crate::driver::manifest::Manifest::parse(MANIFEST)
        .map_err(|e| format!("{DRIVER_ID}: {e}"))?;
    rt.load_driver_from(manifest, std::sync::Arc::new(Navigator), "built-in", None)
        .map_err(|errs| format!("{DRIVER_ID}: {}", errs.join(", ")))?;
    Ok(())
}

impl DriverModule for Navigator {
    fn discover(&self, _driver_id: &str, state: &Value, input: &Args) -> (SetupStep, Value) {
        match state.get("phase").and_then(Value::as_str).unwrap_or("start") {
            "adopt" => adopt(state, input),
            _ => offer_screens(state),
        }
    }

    /// Nothing to send.
    ///
    /// The contract has no commands — see `navigator.toml`, and `keypad` for the same shape. A
    /// screen is placed, not driven. This exists because the trait requires it, and says so rather
    /// than silently swallowing a command somebody added later.
    fn on_command(
        &self,
        _inst: &mut Instance,
        _proxy: LocalId,
        cmd: &str,
        _args: &Args,
    ) -> Vec<HostCall> {
        vec![HostCall::Log {
            level: "warn".into(),
            msg: format!("a navigator takes no commands, and was sent `{cmd}`"),
        }]
    }
}

/// Whatever announced itself, with an address as the fallback.
///
/// Same shape as the speaker picker, and for the same reason: multicast is blocked on plenty of
/// networks, and a screen behind a television is exactly the kind of device that ends up on the
/// wrong VLAN.
fn offer_screens(state: &Value) -> (SetupStep, Value) {
    let found: Vec<&Value> = state
        .get("mdns_candidates")
        .and_then(Value::as_array)
        .map(|v| v.iter().collect())
        .unwrap_or_default();

    let typed = Field {
        name: "address".into(),
        label: "Screen address".into(),
        kind: "string".into(),
        help: "for example junoui-b827eba77295.local".into(),
        default: None,
        options: Vec::new(),
        required: true,
    };

    if found.is_empty() {
        return (
            SetupStep::Form {
                title: "Find your screen".into(),
                body: "Nothing announced itself. A Juno screen shows the house — or says it is \
                       searching for Juno Core — as soon as it is on the network; if this one is \
                       dark, check the television's input before its address."
                    .into(),
                fields: vec![typed],
            },
            json!({ "phase": "adopt" }),
        );
    }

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
            let mac = get("mac");
            let model = get("model");
            let name = {
                let n = get("name");
                if n.is_empty() {
                    let advertised = f.get("name").and_then(Value::as_str).unwrap_or("navigator");
                    advertised.split('.').next().unwrap_or(advertised).to_string()
                } else {
                    n
                }
            };
            Some(PickRow {
                value: address.clone(),
                cells: vec![
                    name,
                    address.clone(),
                    if model.is_empty() { "—".into() } else { model },
                    if mac.is_empty() { "—".into() } else { mac.clone() },
                ],
                // A screen with no MAC in its advert can still be adopted, but the assignment then
                // has nothing durable to hang on — worth seeing before choosing it rather than
                // discovering it after the next reflash.
                note: if mac.is_empty() {
                    "no MAC advertised — assignment will not survive a reflash".into()
                } else {
                    String::new()
                },
            })
        })
        .collect();

    (
        SetupStep::Pick {
            title: "Choose a screen".into(),
            body: "These answered on the network. Put it in the room it is in — that is how it \
                   knows which room to open on."
                .into(),
            columns: vec![
                "Screen".into(),
                "Address".into(),
                "Model".into(),
                "MAC".into(),
            ],
            rows,
            field: "address".into(),
            manual: Some(typed),
        },
        json!({ "phase": "adopt", "candidates": state.get("mdns_candidates").cloned().unwrap_or(Value::Null) }),
    )
}

/// Adopt the chosen screen, keeping the MAC the advert carried.
fn adopt(state: &Value, input: &Args) -> (SetupStep, Value) {
    let address = input
        .get("address")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| {
            state
                .get("address")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_default();

    if address.is_empty() {
        return (
            SetupStep::Failed {
                reason: "no address for the screen".into(),
            },
            Value::Null,
        );
    }

    // The advert already said what this is, so it is read back out of the candidate list rather
    // than asked for again. A typed-in address has no candidate and simply carries no MAC — which
    // the picker warned about.
    let candidate = state
        .get("candidates")
        .and_then(Value::as_array)
        .and_then(|list| {
            list.iter().find(|c| {
                c.get("address").and_then(Value::as_str) == Some(address.as_str())
            })
        })
        .cloned()
        .unwrap_or(Value::Null);

    let txt = |k: &str| -> String {
        candidate
            .get("txt")
            .and_then(|t| t.get(k))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    };
    let mac = txt("mac");
    let model = txt("model");
    let name = txt("name");

    let mut properties: BTreeMap<String, Value> = BTreeMap::new();
    properties.insert("Address".into(), json!(address));
    properties.insert("MAC".into(), json!(mac));

    // The mDNS instance address (junoui-…) is a machine id, not a name anyone wants on a device
    // card — it stays a property. A friendly TXT name is worth showing; the address is not.
    let label = match (name.as_str(), model.as_str()) {
        ("", "") => "Navigator".to_string(),
        ("", m) => m.to_string(),
        (n, _) => format!("Navigator ({n})"),
    };

    (
        SetupStep::Done {
            devices: vec![Candidate {
                label,
                kind: "navigator".into(),
                driver_id: DRIVER_ID.into(),
                properties,
                verified: if mac.is_empty() {
                    format!("announced itself at {address}")
                } else {
                    format!("announced itself at {address}, MAC {mac}")
                },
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
    fn the_mac_from_the_advert_is_what_gets_stored() {
        // The assignment is keyed on this, so a screen adopted without it survives nothing.
        let state = json!({
            "phase": "adopt",
            "candidates": [{
                "address": "junoui-b827eba77295.local",
                "txt": { "mac": "b8:27:eb:a7:72:95", "model": "Raspberry Pi 3 Model B", "name": "junoui-b827eba77295" }
            }]
        });
        let mut input = Args::new();
        input.insert("address".into(), json!("junoui-b827eba77295.local"));

        let (step, _) = adopt(&state, &input);
        let SetupStep::Done { devices, .. } = step else {
            panic!("expected Done, got {step:?}");
        };
        assert_eq!(devices[0].properties["MAC"], json!("b8:27:eb:a7:72:95"));
        assert_eq!(
            devices[0].properties["Address"],
            json!("junoui-b827eba77295.local")
        );
        assert_eq!(devices[0].label, "Navigator (junoui-b827eba77295)");
    }

    #[test]
    fn a_typed_address_is_adopted_without_a_mac_rather_than_refused() {
        // Multicast is blocked on plenty of networks. A screen typed in by hand still works; it
        // just has nothing durable to key on, which the picker says out loud.
        let state = json!({ "phase": "adopt" });
        let mut input = Args::new();
        input.insert("address".into(), json!("10.0.0.44"));

        let (step, _) = adopt(&state, &input);
        let SetupStep::Done { devices, .. } = step else {
            panic!("expected Done, got {step:?}");
        };
        assert_eq!(devices[0].properties["MAC"], json!(""));
        assert_eq!(devices[0].verified, "announced itself at 10.0.0.44");
    }

    #[test]
    fn a_screen_with_no_mac_is_flagged_in_the_picker() {
        let state = json!({
            "mdns_candidates": [
                { "address": "a.local", "txt": { "mac": "aa:bb", "name": "one" } },
                { "address": "b.local", "txt": { "name": "two" } }
            ]
        });
        let (step, _) = offer_screens(&state);
        let SetupStep::Pick { rows, .. } = step else {
            panic!("expected Pick, got {step:?}");
        };
        assert_eq!(rows[0].note, "");
        assert!(rows[1].note.contains("will not survive a reflash"));
    }
}
