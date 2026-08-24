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
# Core's own driver, and one whose ordinary operation is what somebody debugging it wants to
# see. Declared so it can be turned up from the Logs page — see `crate::log`.
log_level = "info"

[[proxy]]
id = 1
type = "navigator"
primary = true
# Named for what it is rather than for the box it is part of. A binding drawn under its device
# does not need to say that device's name again — see `Runtime::adopt_under`, which used to
# prefix it and gave `Navigator 45AA Screen`.
name = "Navigator"
capabilities = { has_cec = true, has_control = true, is_video_source = true, is_audio_source = true, has_voice = true, has_mixing = true, has_pause = true }

# The Pi's HDMI media player, which is a different thing from the screen it draws on and belongs
# to a different contract. Voice remains on the navigator above: a distributed-audio room can
# exclude this media output while leaving replies on the television enabled.
#
# `has_mixing` is true because the sound card is arranged as two streams — see `pi-osd-os`'s
# `asound.conf`, where a `dmix` gives the music player and the voice player one HDMI output each.
# `has_pause` is true because the endpoint can suspend the Sendspin renderer around a short voice
# reply without touching the independent voice PCM stream.
#
# Music Assistant owns providers, library and queues. This endpoint only runs Sendspin and accepts
# the private player id Core derived from this existing media_output binding.
[[proxy]]
id = 2
type = "media_output"
name = "Media Output"
capabilities = { has_media = true, has_voice = false, has_mixing = true, has_pause = true, has_volume = false, has_mute = false, services = "music_assistant" }

# The line to the television this screen is plugged into. A third part of the same device, beside
# the picture and the sound, because it is the same box and the same cable: what differs is what
# travels on it. It was a child device of its own for a day, which made a wire look like a machine
# and made deleting the screen ask about it first.
[[proxy]]
id = 3
type = "cec_link"
name = "CEC Controller"

# The screen's HDMI lead. Wired in the connections graph to a TV's input; the pathfinder then
# knows which input to switch the set to when this screen is the room's active source.
#
# The device's, not one proxy's, and that is the point of leaving `proxy` off: one cable carries
# three things at once. The navigator draws the picture on it, the media output plays sound down
# it, and the CEC link hanging under this device sends control back up it. Naming any one of them
# as the owner said the other two were somewhere else.
[[connection]]
id = 1
dir = "provider"
class = "HDMI"
name = "HDMI Out"

[[transport]]
kind = "network"
port = 8080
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

# Kept apart from voice on purpose. In a distributed-audio room the media server feeds ceiling
# speakers and this Pi must not join network media sessions, while Juno's short replies should
# still come out of the television. Turning this off reports no media endpoint but leaves the
# navigator's voice endpoint alone.
[[property]]
name = "Media output enabled"
type = "bool"
default = true
tooltip = "Let this navigator play media. Turn off when the room uses a separate distributed-audio output; voice remains available."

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

# How often to ask the audio player where it is. Declaring this at all is what opts a device into
# polling — see `Runtime::poll_due` — and this is the one thing on a screen that changes without
# anybody asking: a track ends, a stream drops, a station names a new song. Ten seconds is a
# progress bar that is never more than ten seconds stale, which is fine because whoever draws one
# has a clock and can move it between reports.
[[property]]
name = "Poll interval"
type = "ranged_int"
min = 0
max = 300
default = 10
unit = "s"
tooltip = "Seconds between asking the audio player what it is playing. 0 turns polling off."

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
        match state
            .get("phase")
            .and_then(Value::as_str)
            .unwrap_or("start")
        {
            "adopt" => probe(state, input),
            "probed" => adopt(state, input),
            _ => offer_screens(state),
        }
    }

    /// Say where the independently selectable voice and media halves can be reached.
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
        let address = inst
            .property("Address")
            .as_str()
            .unwrap_or_default()
            .trim()
            .to_string();
        let port = inst
            .property("Audio port")
            .as_str()
            .unwrap_or_default()
            .trim()
            .to_string();
        let voice_endpoint = if address.is_empty() || port.is_empty() {
            String::new()
        } else {
            format!("http://{address}:{port}")
        };
        let media_enabled = inst
            .property("Media output enabled")
            .as_bool()
            .unwrap_or(true);
        let media_endpoint = if media_enabled {
            voice_endpoint.clone()
        } else {
            String::new()
        };
        let mut voice_args = Args::new();
        voice_args.insert("endpoint".into(), json!(voice_endpoint.clone()));
        let mut media_args = Args::new();
        media_args.insert("endpoint".into(), json!(media_endpoint.clone()));
        let mut calls = vec![
            HostCall::Notify {
                proxy: 1,
                name: "voice_endpoint_changed".into(),
                args: voice_args,
            },
            HostCall::Notify {
                proxy: 2,
                name: "endpoint_changed".into(),
                args: media_args,
            },
        ];
        // And ask what it is playing. `on_bind` is also what a poll calls — see
        // `Runtime::poll_due` — so this one request is both "where do you stand" at startup and
        // the ten-second heartbeat that notices a track ending. A stream ending is the one thing
        // about a screen that changes with nobody having asked, and nothing else would see it.
        if !media_endpoint.is_empty() {
            calls.push(HostCall::Http(
                HttpRequest::new("GET", format!("{media_endpoint}/status"))
                    // The audio player is a second daemon on the same box, and the screen is a
                    // page that finds the controller by itself and is never asked anything. So a
                    // silent player is a silent player: with this poll counted as the device's
                    // health, stopping `juno-audio` reported a working screen as one core could
                    // not connect to.
                    .beside_the_device(),
            ));
        }
        calls
    }

    /// The audio player's answer to `/status`, as notifications.
    ///
    /// Reported rather than assumed from what was asked for, which is the whole reason this round
    /// trip exists: a URL redirects, a station renames the track every four minutes, and a
    /// duration is only known once the headers have arrived. A driver that echoed its own `play`
    /// back would put the wrong title on every screen in the house.
    fn on_event(
        &self,
        _inst: &mut Instance,
        _control: LocalId,
        note: &str,
        args: &Args,
    ) -> Vec<HostCall> {
        if note != "http_response" {
            return Vec::new();
        }
        // Only `/status` answers with anything worth reading. Every other request here is a
        // command whose reply is an acknowledgement, and treating one as a status would report
        // an empty url and stop the music on every screen in the house.
        if !args
            .get("url")
            .and_then(Value::as_str)
            .is_some_and(|u| u.ends_with("/status"))
        {
            return Vec::new();
        }
        let Some(body) = args.get("body") else {
            return Vec::new();
        };
        let text = |key: &str| body.get(key).and_then(Value::as_str).unwrap_or_default();
        let flag = |key: &str| body.get(key).and_then(Value::as_bool).unwrap_or(false);
        let count = |key: &str| body.get(key).and_then(Value::as_u64).unwrap_or(0);

        let mut playing = Args::new();
        playing.insert("media".into(), json!(flag("media")));
        playing.insert("voice".into(), json!(flag("voice")));

        let mut now = Args::new();
        now.insert("url".into(), json!(text("url")));
        // Which of the things this box hosts is making the sound. A screen needs it to know
        // whether it may offer a pause button at all: on a pushed service somebody else's phone
        // is the remote, and the answer is no.
        now.insert("source".into(), json!(text("source")));
        for (key, value) in [
            ("title", text("title")),
            ("artist", text("artist")),
            ("artwork", text("artwork")),
        ] {
            if !value.is_empty() {
                now.insert(key.into(), json!(value));
            }
        }
        // Absent rather than zero for a live stream, which genuinely has no length. Zero would
        // draw a progress bar that is permanently full.
        if count("duration") > 0 {
            now.insert("duration".into(), json!(count("duration")));
        }

        let mut position = Args::new();
        position.insert("seconds".into(), json!(count("position")));

        vec![
            HostCall::notify(2, "playing_changed", playing),
            HostCall::notify(2, "now_playing_changed", now),
            HostCall::notify(2, "position_changed", position),
        ]
    }

    /// Onto the screen's own control channel, and nowhere else.
    ///
    /// A navigator is still not a device that holds state — pressing Down does not make anything
    /// true about the house — so none of this is a notification and none of it is journalled.
    /// It is an instruction with a half-second's relevance to whoever is looking at that screen,
    /// which is exactly what [`HostCall::Control`] is for. The page picks it up on `/control`
    /// and moves its own focus; core neither knows nor cares where the cursor ends up.
    fn on_command(
        &self,
        inst: &mut Instance,
        proxy: LocalId,
        cmd: &str,
        args: &Args,
    ) -> Vec<HostCall> {
        // The audio half is a `media_output` and takes its own commands, which have nothing to do
        // with driving the screen. Answered first so the two never have to know about each other.
        if proxy == 2 {
            return audio_command(inst, cmd, args);
        }
        // The CEC line. `juno-cec` owns `/dev/cec0` and speaks HTTP, because the browser drawing
        // the OSD has no business owning a hardware bus — so these do not go near the page's
        // control channel. Two directions on one wire, two listeners, two transports.
        if proxy == 3 {
            let sent = match cmd {
                "tv_power" => cec(
                    inst,
                    "/power",
                    serde_json::json!({
                        "on": args.get("on").and_then(Value::as_bool).unwrap_or(true),
                    }),
                ),
                // "Make this Pi the thing on screen" — how a set is switched to the input a
                // device is plugged into without anybody knowing which input that is.
                "tv_select" => cec(inst, "/source", serde_json::json!({})),
                other => {
                    return vec![HostCall::Log {
                        level: "warn".into(),
                        msg: format!("a CEC line cannot do `{other}`"),
                    }];
                }
            };
            return match sent {
                Some(call) => vec![call],
                None => vec![HostCall::Log {
                    level: "warn".into(),
                    msg: "this screen has no address, so its CEC agent cannot be reached".into(),
                }],
            };
        }
        match cmd {
            // The d-pad carries which key in an argument; the transport keys are their own
            // commands. Flattened to one `key` on the wire so the screen has one thing to read.
            // The transport row, straight through under its own name. A set-top box running our
            // UI is the thing playing, so these are its keys as much as the d-pad is.
            "play" | "pause" | "play_pause" | "stop" | "skip_forward" | "skip_back" => {
                vec![HostCall::Control {
                    channel: "ui".into(),
                    payload: serde_json::json!({ "key": cmd }),
                }]
            }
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
/// `/dev/cec0`, because the browser showing the OSD has no business owning a hardware bus.
fn cec(inst: &Instance, path: &str, body: Value) -> Option<HostCall> {
    let address = inst.property("Address").as_str()?.to_string();
    if address.is_empty() {
        return None;
    }
    // Port-less: the property is a host, and the agent's port is its own business rather than
    // something an installer should have to type.
    let host = address.split(':').next().unwrap_or(&address);
    let mut request =
        driver_sdk::HttpRequest::new("POST", format!("http://{host}:{CEC_PORT}{path}"));
    request
        .headers
        .push(("content-type".into(), "application/json".into()));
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
                    advertised
                        .split('.')
                        .next()
                        .unwrap_or(advertised)
                        .to_string()
                } else {
                    n
                }
            };
            Some(PickRow {
                value: address.clone(),
                cells: vec![
                    name,
                    address.clone(),
                    if model.is_empty() {
                        "—".into()
                    } else {
                        model
                    },
                    if mac.is_empty() {
                        "—".into()
                    } else {
                        mac.clone()
                    },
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

/// Configure the Sendspin renderer behind the screen.
///
/// Music Assistant owns play, grouping and transport. The companion proxy only receives the
/// project-derived service route; voice is addressed through the navigator proxy above.
fn audio_command(inst: &mut Instance, cmd: &str, args: &Args) -> Vec<HostCall> {
    let address = inst
        .property("Address")
        .as_str()
        .unwrap_or_default()
        .trim()
        .to_string();
    let port = inst
        .property("Audio port")
        .as_str()
        .unwrap_or_default()
        .trim()
        .to_string();
    let media_enabled = inst
        .property("Media output enabled")
        .as_bool()
        .unwrap_or(true);
    if !media_enabled && cmd != "set_services" {
        return vec![HostCall::Log {
            level: "warn".into(),
            msg: "this navigator's media output is disabled; voice remains available".into(),
        }];
    }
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
        // The whole desired route every time. A disabled media half sends an empty set, which
        // stops Sendspin without touching the navigator voice endpoint.
        "set_services" => post(
            "/services",
            json!({
                "services": if media_enabled { args.get("services").and_then(Value::as_str).unwrap_or_default() } else { "" },
                "name": args.get("name").and_then(Value::as_str).unwrap_or_default(),
                "configuration": if media_enabled { args.get("configuration").and_then(Value::as_str).unwrap_or_default() } else { "" },
            }),
        ),
        _ => vec![HostCall::Log {
            level: "warn".into(),
            msg: format!(
                "Music Assistant owns this media output's playback and volume; direct `{cmd}` ignored"
            ),
        }],
    }
}

/// Adopt the chosen screen, keeping the MAC the advert carried.
/// The last four hex digits of a MAC, however it was punctuated. `None` for anything that is not
/// a MAC — an address somebody typed by hand has no advert behind it and no id to take.
///
/// Public because [`crate::house::project::Project`] renames the screens adopted before this
/// existed, and doing that from the same function is what stops the two spellings drifting.
pub fn short_id(mac: &str) -> Option<String> {
    let hex: String = mac.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    (hex.len() >= 4).then(|| hex[hex.len() - 4..].to_uppercase())
}

/// Ask the screen whether it is there, before offering to add it.
///
/// This flow had no probe, on the reasoning that `_junoui._tcp` is Juno's own service type and
/// the advert had already said everything adoption needed. Which was true of the *advert* and not
/// of the screen: mDNS caches, a record outlives the Pi that published it by minutes, and an
/// address typed by hand has no advert behind it at all. So a screen that was off, or never
/// there, was added anyway — a device in the tree that has never worked and says nothing about
/// why.
///
/// Its own web server, because that is the half a screen cannot do without: `juno-osd` serves the
/// bundle on this port, and a Pi answering here is a Pi with a screen on it. The CEC agent and
/// the audio player are separate daemons that can each be stopped without the screen being gone,
/// which is the whole reason this is not either of them.
fn probe(state: &Value, input: &Args) -> (SetupStep, Value) {
    let address = chosen_address(state, input);
    if address.is_empty() {
        return (
            SetupStep::Failed {
                reason: "no address for the screen".into(),
            },
            Value::Null,
        );
    }
    let host = address.split(':').next().unwrap_or(&address).to_string();
    let mut next = state.clone();
    if let Some(map) = next.as_object_mut() {
        map.insert("phase".into(), json!("probed"));
        // Carried, because the answer comes back as a fetch result and the address is not in it.
        map.insert("address".into(), json!(address));
    }
    (
        SetupStep::Fetch {
            request: driver_sdk::HttpRequest::new("GET", format!("http://{host}:{SCREEN_PORT}/")),
            note: format!("asking {host} whether it is a screen"),
        },
        next,
    )
}

/// Where `juno-osd` serves the bundle. The screen's own web server, on the port its manifest
/// already declares as the transport.
const SCREEN_PORT: u16 = 8080;

/// The address chosen at the picker, or typed into it.
fn chosen_address(state: &Value, input: &Args) -> String {
    input
        .get("address")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| {
            state
                .get("address")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_default()
}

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

    // What the probe found. Nothing on the port is the answer that matters — a screen that is off
    // or was never there — and it is refused rather than added, because a device in the tree that
    // has never worked and says nothing about why is worse than not having added it.
    //
    // Any answer at all counts. A 404 is a web server saying it has no `/`, which is a Pi with
    // `juno-osd` running on it; what a screen that is not there gives is a refused connection.
    let status = input.get("status").and_then(Value::as_u64).unwrap_or(0);
    if status == 0 {
        let why = input
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("nothing answered");
        return (
            SetupStep::Failed {
                reason: format!(
                    "{address} did not answer on port {SCREEN_PORT}: {why}. That is where a Juno \
                     screen serves its own page, so either it is switched off, `juno-osd` is not \
                     running on it, or this is not a screen."
                ),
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
            list.iter()
                .find(|c| c.get("address").and_then(Value::as_str) == Some(address.as_str()))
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
    let _model = txt("model");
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

    // What this screen is called on a device card.
    //
    // Not the mDNS instance name and not the model. The advert's `name` is `junoui-<mac>` — the
    // hostname, which is a machine id — and putting it on the card gave every screen in the house
    // a thirteen-character hex string for a name, truncated in every list it appeared in. The
    // model is no better: two Pis flashed from one card image are the same model, so a house with
    // three of them had three devices called `Raspberry Pi 3 Model B`.
    //
    // The last four of the MAC is short, it is unique among the screens a house actually has, and
    // it is printed on the thing — so somebody standing in front of two of them can tell which is
    // which. The whole address stays in the `MAC` property, which is where the room assignment is
    // keyed anyway.
    let label = match short_id(&mac) {
        Some(id) => format!("Navigator {id}"),
        None => "Navigator".to_string(),
    };
    let _ = name;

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
    fn voice_stays_reachable_when_the_companion_media_output_is_disabled() {
        let mut inst = Instance::new(1);
        inst.properties
            .insert("Address".into(), json!("navigator.local"));
        inst.properties.insert("Audio port".into(), json!("9020"));
        inst.properties
            .insert("Media output enabled".into(), json!(false));

        let calls = Navigator.on_bind(&mut inst);
        let endpoint = |proxy, notification| {
            calls.iter().find_map(|call| match call {
                HostCall::Notify {
                    proxy: local,
                    name,
                    args,
                } if *local == proxy && name == notification => {
                    args.get("endpoint").and_then(Value::as_str)
                }
                _ => None,
            })
        };
        assert_eq!(
            endpoint(1, "voice_endpoint_changed"),
            Some("http://navigator.local:9020")
        );
        assert_eq!(endpoint(2, "endpoint_changed"), Some(""));
        assert!(
            !calls.iter().any(|call| matches!(call, HostCall::Http(_))),
            "a disabled media endpoint must not be polled or offered to media sessions"
        );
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

        // The screen is asked whether it is there before it is offered.
        let (step, state) = probe(&state, &input);
        assert!(
            matches!(&step, SetupStep::Fetch { request, .. } if request.url.ends_with(":8080/")),
            "expected a probe of the screen's own web server, got {step:?}"
        );

        let (step, _) = adopt(&state, &answered(200));
        let SetupStep::Done { devices, .. } = step else {
            panic!("expected Done, got {step:?}");
        };
        assert_eq!(devices[0].properties["MAC"], json!("b8:27:eb:a7:72:95"));
        assert_eq!(
            devices[0].properties["Address"],
            json!("junoui-b827eba77295.local")
        );
        assert_eq!(
            devices[0].label, "Navigator 7295",
            "the last four of the MAC, not the hostname and not the model"
        );
    }

    #[test]
    fn a_typed_address_is_adopted_without_a_mac_rather_than_refused() {
        // Multicast is blocked on plenty of networks. A screen typed in by hand still works; it
        // just has nothing durable to key on, which the picker says out loud.
        let state = json!({ "phase": "adopt" });
        let mut input = Args::new();
        input.insert("address".into(), json!("10.0.0.44"));

        let (_, state) = probe(&state, &input);
        // A 404 is a web server saying it has no `/`, which is a Pi with `juno-osd` on it.
        let (step, _) = adopt(&state, &answered(404));
        let SetupStep::Done { devices, .. } = step else {
            panic!("expected Done, got {step:?}");
        };
        assert_eq!(devices[0].properties["MAC"], json!(""));
        assert_eq!(devices[0].verified, "announced itself at 10.0.0.44");
    }

    /// A screen that does not answer is refused rather than added.
    ///
    /// mDNS caches: a record outlives the Pi that published it by minutes, and an address typed
    /// by hand has no advert behind it at all. Adding one anyway put a device in the tree that
    /// had never worked and said nothing about why.
    #[test]
    fn a_screen_that_does_not_answer_is_not_adopted() {
        let state = json!({ "phase": "adopt" });
        let mut input = Args::new();
        input.insert("address".into(), json!("10.0.0.44"));
        let (_, state) = probe(&state, &input);

        let mut refused = Args::new();
        refused.insert("status".into(), json!(0));
        refused.insert("error".into(), json!("io: Connection refused"));
        let (step, _) = adopt(&state, &refused);

        let SetupStep::Failed { reason } = step else {
            panic!("expected Failed, got {step:?}");
        };
        assert!(reason.contains("10.0.0.44"), "the reason names the address: {reason}");
        assert!(
            reason.contains("Connection refused"),
            "and says what happened rather than only that something did: {reason}"
        );
    }

    /// What core hands back after a `Fetch`.
    fn answered(status: u64) -> Args {
        let mut input = Args::new();
        input.insert("status".into(), json!(status));
        input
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
