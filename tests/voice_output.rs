//! Where a spoken reply comes out, room by room.
//!
//! The decision has three inputs that all move — what somebody ticked, whether the room is on,
//! and whether the endpoint has a speaker of its own — and the failures are quiet ones: a
//! bedroom television coming on at one in the morning, or a house that heard the question and
//! answered into a device with no amplifier in it. So each combination is pinned here.

use driver_sdk::proxy::ProxyRegistry;
use junod::driver::manifest::Manifest;
use junod::driver::{Args, DriverModule};
use junod::house::project::OverMedia;
use junod::house::room::VoiceTarget;
use junod::runtime::Runtime;
use serde_json::json;
use std::sync::Arc;

/// Takes commands, says nothing. Nothing here dispatches; the answer is read out of the project
/// and the live state.
struct Quiet;
impl DriverModule for Quiet {
    fn on_command(
        &self,
        _inst: &mut junod::driver::Instance,
        _proxy: junod::driver::manifest::LocalId,
        _cmd: &str,
        _args: &Args,
    ) -> Vec<junod::driver::HostCall> {
        Vec::new()
    }
}

/// A microphone array. `has_speaker` is set per device at adoption, so it is left off the
/// manifest and applied to the binding's contract in [`house`].
const ENDPOINT: &str = r#"
[driver]
id = "test.endpoint"
name = "Voice endpoint"
version = "1.0.0"
runtime = "wasm"

[[proxy]]
id = 1
type = "voice_speaker"
primary = true
capabilities = { has_route = true }

[[property]]
name = "Device"
type = "string"
"#;

/// A screen with an audio player behind it — the Pi, in miniature.
const SCREEN: &str = r#"
[driver]
id = "test.screen"
name = "Screen"
version = "1.0.0"
runtime = "wasm"

[[proxy]]
id = 1
type = "navigator"
primary = true
capabilities = { has_cec = true }

[[proxy]]
id = 2
type = "media_output"
capabilities = { has_media = true, has_voice = true, has_mixing = true, has_pause = false }
"#;

struct House {
    rt: Runtime,
    room: u32,
    endpoint: u32,
    output: u32,
}

fn house(endpoint_has_speaker: bool) -> House {
    let mut rt = Runtime::new(ProxyRegistry::bundled().unwrap());
    for src in [ENDPOINT, SCREEN] {
        rt.load_driver(Manifest::parse(src).unwrap(), Arc::new(Quiet))
            .unwrap();
    }
    let mic = rt.add_device("test.endpoint", "Bedroom Speaker").unwrap();
    let screen = rt.add_device("test.screen", "Bedroom Screen").unwrap();
    rt.set_property(mic, "Device", json!("juno-3558"));

    let endpoint = rt.project.binding_of(mic, 1).unwrap();
    let output = rt.project.binding_of(screen, 2).unwrap();
    let screen_binding = rt.project.binding_of(screen, 1).unwrap();

    // What adoption does with a capability read off the wire — see the voice driver's `adopt`.
    let contract = rt
        .proxies
        .get("voice_speaker")
        .unwrap()
        .resolve(&std::collections::BTreeMap::from([
            ("has_route".to_string(), json!(true)),
            ("has_speaker".to_string(), json!(endpoint_has_speaker)),
        ]))
        .unwrap();
    rt.project
        .devices
        .iter_mut()
        .find(|d| d.id == mic)
        .unwrap()
        .dynamic_contracts
        .insert(1, contract);

    let room = rt.project.add_room("bedroom", "Bedroom");
    for b in [endpoint, output, screen_binding] {
        rt.project.assign(room, b);
    }
    House {
        rt,
        room,
        endpoint,
        output,
    }
}

fn tick(rt: &mut Runtime, binding: u32, mode: OverMedia) {
    rt.project
        .bindings
        .iter_mut()
        .find(|b| b.id == binding)
        .unwrap()
        .voice_out = Some(mode);
}

/// The screen says where it can be reached, the way its driver does on bind.
fn reachable(rt: &mut Runtime, binding: u32, at: &str) {
    let mut args = Args::new();
    args.insert("endpoint".into(), json!(at));
    rt.report_from_device(binding, "endpoint_changed", &args)
        .unwrap();
}

#[test]
fn nothing_ticked_answers_out_of_the_speaker_that_heard_it() {
    let h = house(true);
    assert_eq!(h.rt.voice_output(h.endpoint), VoiceTarget::Endpoint);
}

#[test]
fn a_dark_room_is_left_alone() {
    // The case the default exists for: somebody in a dark bedroom at one in the morning. There
    // is a screen in the room ticked for voice and the room is off, so the answer comes out of
    // the thing they spoke to rather than turning the television on.
    let mut h = house(true);
    tick(&mut h.rt, h.output, OverMedia::Duck);
    reachable(&mut h.rt, h.output, "http://screen:9020");
    assert_eq!(h.rt.voice_output(h.endpoint), VoiceTarget::Endpoint);
}

#[test]
fn a_room_that_is_on_is_answered_through_its_output() {
    let mut h = house(true);
    tick(&mut h.rt, h.output, OverMedia::Duck);
    reachable(&mut h.rt, h.output, "http://screen:9020");
    h.rt.set_room_state(h.room, "on", json!(true));

    assert_eq!(
        h.rt.voice_output(h.endpoint),
        VoiceTarget::Output {
            binding: h.output,
            endpoint: "http://screen:9020".into(),
            over_media: OverMedia::Duck,
            // Nothing to wake: it is already on, and a CEC power-on into a set that is already
            // showing something is a flicker for no reason.
            wake: false,
        }
    );
}

#[test]
fn wanting_pause_on_an_output_that_cannot_resume_ducks_instead() {
    // The screen declares `has_pause = false` and means it: there is no media client on the Pi
    // to be told to stop, so silencing the stream is all "pause" could do. Narrowing it here is
    // what stops the switch being told to expect something the far end will not deliver.
    let mut h = house(true);
    tick(&mut h.rt, h.output, OverMedia::Pause);
    reachable(&mut h.rt, h.output, "http://screen:9020");
    h.rt.set_room_state(h.room, "on", json!(true));

    match h.rt.voice_output(h.endpoint) {
        VoiceTarget::Output { over_media, .. } => assert_eq!(over_media, OverMedia::Duck),
        other => panic!("expected the screen, got {other:?}"),
    }
}

#[test]
fn an_array_with_no_speaker_wakes_the_room_rather_than_going_quiet() {
    // A microphone-only array has nowhere to answer from, so the room's "leave me alone" setting
    // loses to being able to answer at all. A house that hears a question and says nothing reads
    // as broken in a way a television coming on does not.
    let mut h = house(false);
    tick(&mut h.rt, h.output, OverMedia::Duck);
    reachable(&mut h.rt, h.output, "http://screen:9020");

    assert_eq!(
        h.rt.voice_output(h.endpoint),
        VoiceTarget::Output {
            binding: h.output,
            endpoint: "http://screen:9020".into(),
            over_media: OverMedia::Duck,
            wake: true,
        }
    );
}

#[test]
fn an_array_with_no_speaker_and_nowhere_to_send_it_says_so() {
    // Distinct from `Endpoint` on purpose: "it heard me and said nothing" has to be reportable,
    // or it is indistinguishable from an assistant that failed to answer.
    let h = house(false);
    assert_eq!(h.rt.voice_output(h.endpoint), VoiceTarget::Nowhere);
}

#[test]
fn an_output_that_has_not_said_where_it_is_does_not_get_the_reply() {
    // A screen whose driver has not bound yet, or a demo house with nothing behind the proxy.
    // Skipped rather than handed to the switch with a blank address: the alternative is a failed
    // HTTP request in the middle of a turn, when falling back to the speaker was available.
    let mut h = house(true);
    tick(&mut h.rt, h.output, OverMedia::Duck);
    h.rt.set_room_state(h.room, "on", json!(true));
    assert_eq!(h.rt.voice_output(h.endpoint), VoiceTarget::Endpoint);
}

#[test]
fn waking_is_asked_for_when_the_room_says_so() {
    let mut h = house(true);
    tick(&mut h.rt, h.output, OverMedia::Duck);
    reachable(&mut h.rt, h.output, "http://screen:9020");
    h.rt.project
        .rooms
        .iter_mut()
        .find(|r| r.id == h.room)
        .unwrap()
        .voice_wake = true;

    match h.rt.voice_output(h.endpoint) {
        VoiceTarget::Output { wake, .. } => assert!(wake),
        other => panic!("expected the screen, got {other:?}"),
    }
}
