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
use driver_sdk::{Candidate, Field, HttpRequest, LocalId, PickRow, SetupStep, Value, json};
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

# The Pi's HDMI audio, which is a different thing from the screen it draws on and belongs to a
# different contract: what a room wants to know about a navigator is where it is, and what it
# wants to know about this is whether a reply can be played here without stopping the music.
#
# `has_mixing` is true because the sound card is arranged as two streams — see `pi-osd-os`'s
# `asound.conf`, where a `dmix` gives the music client and the voice player one HDMI output each.
# `has_pause` is false and honest: a stream can be ducked to silence but nothing here can resume
# a music client where it left off, because there is no music client yet. It becomes true with
# the media server, and until then a `pause` tick resolves to ducking rather than to a lie.
[[proxy]]
id = 2
type = "media_output"
name = "Audio"
capabilities = { has_media = true, has_voice = true, has_mixing = true, has_pause = false, has_volume = true }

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

# Where the audio player answers, as opposed to where the screen does. A property rather than a
# constant because a Pi serving two displays, or one with the port moved out of the way of
# something else, is a thing somebody can fix here instead of by rebuilding an image. Empty
# switches the audio half off entirely — which is right for a tablet in a dock.
[[property]]
name = "Audio port"
type = "string"
default = "9020"
tooltip = "Port the screen's audio player listens on. Blank if it has none."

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

# The other direction on the same wire, and a separate decision. The set's own remote reaches this
# screen as ordinary key presses over CEC, which is what lets somebody navigate Juno with the
# remote already on the coffee table. Turn it off where those keys should stay with the
# television — a set whose own menu is being driven at the same time, or a screen driven only by a
# Juno remote, where a stray CEC press moving the cursor is a fault nobody can see the cause of.
[[property]]
name = "Accept the television's remote"
type = "bool"
default = true
tooltip = "Let the set's own remote navigate this screen over HDMI-CEC. Off means only Juno remotes drive it."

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

    /// Say where the audio half of this screen can be reached, and that it is there at all.
    ///
    /// Reported rather than left for core to build out of two properties, because the contract
    /// says the driver answers this — a Sonos or a media-server player reached some other way
    /// has to be able to answer it too, and core assembling an HTTP URL from an address and a
    /// port would only ever be right for this one device.
    ///
    /// A blank port is a screen with no audio player: a tablet in a dock draws the house and
    /// plays nothing. It reports an empty endpoint rather than staying quiet, so a room looking
    /// for somewhere to answer from skips it instead of sending a reply into the dark.
    fn on_bind(&self, inst: &mut Instance) -> Vec<HostCall> {
        let address = inst.property("Address").as_str().unwrap_or_default().trim().to_string();
        let port = inst.property("Audio port").as_str().unwrap_or_default().trim().to_string();
        let endpoint = if address.is_empty() || port.is_empty() {
            String::new()
        } else {
            format!("http://{address}:{port}")
        };
        let mut args = Args::new();
        args.insert("endpoint".into(), json!(endpoint));
        vec![HostCall::Notify {
            proxy: 2,
            name: "endpoint_changed".into(),
            args,
        }]
    }

    /// Onto the screen's own control channel, and nowhere else.
    ///
    /// A navigator is still not a device that holds state — pressing Down does not make anything
    /// true about the house — so none of this is a notification and none of it is journalled.
    /// It is an instruction with a half-second's relevance to whoever is looking at that screen,
    /// which is exactly what [`HostCall::Control`] is for. The page picks it up on `/control`
    /// and moves its own focus; core neither knows nor cares where the cursor ends up.
    fn on_command(&self, inst: &mut Instance, proxy: LocalId, cmd: &str, args: &Args) -> Vec<HostCall> {
        // The audio half is a `media_output` and takes its own commands, which have nothing to do
        // with driving the screen. Answered first so the two never have to know about each other.
        if proxy == 2 {
            return audio_command(inst, cmd, args);
        }
        match cmd {
            // The d-pad carries which key in an argument; the transport keys are their own
            // commands. Flattened to one `key` on the wire so the screen has one thing to read.
            "dpad" => {
                let key = args.get("key").and_then(|k| k.as_str()).unwrap_or_default();
                if key.is_empty() {
                    return vec![HostCall::Log {
                        level: "warn".into(),
                        msg: "a navigator was sent `dpad` with no key".into(),
                    }];
                }
                vec![HostCall::Control {
                    channel: "ui".into(),
                    payload: serde_json::json!({ "key": key }),
                }]
            }
            "play" | "pause" | "stop" => vec![HostCall::Control {
                channel: "ui".into(),
                payload: serde_json::json!({ "key": cmd }),
            }],
            // The television on the other end of the HDMI lead, and a different process on the
            // Pi entirely: `juno-cec` owns the CEC adapter and speaks HTTP. So these do not go
            // near the page's control channel — the browser could not act on a CEC message, and
            // the agent that can is not a browser. Two directions on one wire, two listeners,
            // two transports.
            "tv_power" => match cec(inst, "/power", serde_json::json!({
                "on": args.get("on").and_then(Value::as_bool).unwrap_or(true),
            })) {
                Some(call) => vec![call],
                None => vec![HostCall::Log {
                    level: "warn".into(),
                    msg: "this screen has no address, so its CEC agent cannot be reached".into(),
                }],
            },
            // "Make this Pi the thing on screen" — which is how a set is switched to the input a
            // device is plugged into without anybody knowing which input that is.
            "tv_select" => match cec(inst, "/source", serde_json::json!({})) {
                Some(call) => vec![call],
                None => vec![HostCall::Log {
                    level: "warn".into(),
                    msg: "this screen has no address, so its CEC agent cannot be reached".into(),
                }],
            },
            // Still worth saying out loud rather than swallowing: the contract gates commands by
            // capability, so anything arriving here that is not above is a real mismatch.
            other => vec![HostCall::Log {
                level: "warn".into(),
                msg: format!("a navigator cannot do `{other}`"),
            }],
        }
    }
}

/// A request to this screen's CEC agent.
///
/// Same box as the screen, its own port: `juno-cec` announces itself separately and holds
/// `/dev/cec0`, because the browser showing the OSD has no business owning a hardware bus. The
/// address is the screen's own, which is the only thing this driver knows about where it lives.
fn cec(inst: &Instance, path: &str, body: Value) -> Option<HostCall> {
    let address = inst.property("Address").as_str()?.to_string();
    if address.is_empty() {
        return None;
    }
    // Port-less: the property is a host, and the agent's port is its own business, not something
    // an installer should have to type.
    let host = address.split(':').next().unwrap_or(&address);
    let mut request = driver_sdk::HttpRequest::new("POST", format!("http://{host}:{CEC_PORT}{path}"));
    request.headers.push(("content-type".into(), "application/json".into()));
    request.body = Some(body.to_string());
    Some(HostCall::Http(request))
}

/// Where `juno-cec` listens. Fixed rather than discovered: it ships in the same image as the
/// screen, so a screen at a known address has its agent at a known port.
const CEC_PORT: u16 = 7460;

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

/// Drive the audio player behind the screen.
///
/// Only what a *house* asks of an output: stop, volume, mute. Playing something is not here and
/// should not be — audio reaches this player from the voice switch or from a media server, and a
/// command that carried a stream through core would put every byte of it through the one process
/// the house cannot afford to have busy.
fn audio_command(inst: &mut Instance, cmd: &str, args: &Args) -> Vec<HostCall> {
    let address = inst.property("Address").as_str().unwrap_or_default().trim().to_string();
    let port = inst.property("Audio port").as_str().unwrap_or_default().trim().to_string();
    if address.is_empty() || port.is_empty() {
        return vec![HostCall::Log {
            level: "warn".into(),
            msg: "this screen has no audio player; set its `Audio port` if it does".into(),
        }];
    }
    let base = format!("http://{address}:{port}");
    let post = |path: &str, body: Value| {
        vec![HostCall::Http(
            HttpRequest::new("POST", format!("{base}{path}")).json(body.to_string()),
        )]
    };
    match cmd {
        "stop" => post("/stop", json!({})),
        "set_volume" => post(
            "/volume",
            json!({ "level": args.get("level").and_then(Value::as_u64).unwrap_or(0) }),
        ),
        "set_mute" => post(
            "/mute",
            json!({ "mute": args.get("mute").and_then(Value::as_bool).unwrap_or(false) }),
        ),
        _ => vec![HostCall::Log {
            level: "warn".into(),
            msg: format!("unknown audio command {cmd}"),
        }],
    }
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
    // Where the audio player answers, when the advert says. A tablet in a dock has none and says
    // so with `audio=0`, which is a different statement from an older image that does not mention
    // audio at all — that one keeps the manifest's default rather than being switched off by a
    // field it was written before. Same for an address somebody typed, which has no advert to read.
    match txt("audio").as_str() {
        "" => {}
        "0" => {
            properties.insert("Audio port".into(), json!(""));
        }
        port => {
            properties.insert("Audio port".into(), json!(port));
        }
    }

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
