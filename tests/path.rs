//! AV pathfinding, over a rack an installer would recognize.
//!
//! ```text
//!   Roku ──HDMI──▶ Receiver ──HDMI──▶ TV
//!   Apple TV ──HDMI──┘        └──SPEAKER──▶ (room audio)
//! ```

use driver_sdk::proxy::ProxyRegistry;
use junod::driver::manifest::LocalId;
use junod::driver::manifest::Manifest;
use junod::driver::{Args, DriverModule, HostCall, Instance};
use junod::house::path::{self, Signal};
use junod::runtime::Runtime;
use serde_json::json;
use std::sync::Arc;

/// A driver that accepts everything and reports it. Enough to exercise routing without
/// dragging a vendor protocol in.
struct Obedient;

impl DriverModule for Obedient {
    fn on_command(
        &self,
        _inst: &mut Instance,
        proxy: LocalId,
        cmd: &str,
        args: &Args,
    ) -> Vec<HostCall> {
        match cmd {
            "on" | "off" => {
                let mut a = Args::new();
                a.insert("on".into(), json!(cmd == "on"));
                vec![HostCall::notify(proxy, "power_changed", a)]
            }
            "set_input" => {
                let mut a = Args::new();
                if let Some(v) = args.get("connection") {
                    a.insert("connection".into(), v.clone());
                    return vec![HostCall::notify(proxy, "input_changed", a)];
                }
                a.insert(
                    "input".into(),
                    args.get("input").cloned().unwrap_or(json!(0)),
                );
                vec![HostCall::notify(proxy, "input_changed", a)]
            }
            _ => Vec::new(),
        }
    }
}

const SOURCE: &str = r#"
[driver]
id = "test.source"
name = "Streamer"
version = "1.0.0"
runtime = "wasm"

[[proxy]]
id = 1
type = "media_player"
capabilities = { is_video_source = true, is_audio_source = true, has_dpad = true }

[[connection]]
id = 1
proxy = 1
dir = "provider"
class = "HDMI"
name = "HDMI Out"
"#;

const RECEIVER: &str = r#"
[driver]
id = "test.receiver"
name = "Receiver"
version = "1.0.0"
runtime = "wasm"

[[proxy]]
id = 1
type = "receiver"
capabilities = { has_discrete_power = true, has_discrete_input = true, has_discrete_volume = true, video_consumer_count = 2, video_provider_count = 1, audio_provider_count = 1, warmup_ms = 1500 }

[[connection]]
id = 1
proxy = 1
dir = "consumer"
class = "HDMI"
name = "HDMI 1"

[[connection]]
id = 2
proxy = 1
dir = "consumer"
class = "HDMI"
name = "HDMI 2"

[[connection]]
id = 10
proxy = 1
dir = "provider"
class = "HDMI"
name = "HDMI Out"

[[connection]]
id = 11
proxy = 1
dir = "provider"
class = "SPEAKER"
name = "Speakers"
"#;

const TV: &str = r#"
[driver]
id = "test.tv"
name = "TV"
version = "1.0.0"
runtime = "wasm"

[[proxy]]
id = 1
type = "tv"
capabilities = { has_discrete_power = true, has_discrete_input = true, has_volume = true, warmup_ms = 4000 }

[[connection]]
id = 1
proxy = 1
dir = "consumer"
class = "HDMI"
name = "HDMI 1"

[[connection]]
id = 2
proxy = 1
dir = "consumer"
class = "HDMI"
name = "HDMI 2"
"#;

struct Rack {
    rt: Runtime,
    roku: u32,
    appletv: u32,
    receiver: u32,
    tv: u32,
    room: u32,
}

fn rack() -> Rack {
    let mut rt = Runtime::new(ProxyRegistry::bundled().unwrap());
    for src in [SOURCE, RECEIVER, TV] {
        rt.load_driver(Manifest::parse(src).unwrap(), Arc::new(Obedient))
            .unwrap();
    }

    let roku = rt.add_device("test.source", "Roku").unwrap();
    let appletv = rt.add_device("test.source", "Apple TV").unwrap();
    let receiver = rt.add_device("test.receiver", "Denon").unwrap();
    let tv = rt.add_device("test.tv", "Living Room TV").unwrap();

    // The cables an installer actually ran.
    rt.project.link_signal(junod::house::project::SignalLink {
        from_device: roku,
        from_connection: 1,
        to_device: receiver,
        to_connection: 1,
    });
    rt.project.link_signal(junod::house::project::SignalLink {
        from_device: appletv,
        from_connection: 1,
        to_device: receiver,
        to_connection: 2,
    });
    rt.project.link_signal(junod::house::project::SignalLink {
        from_device: receiver,
        from_connection: 10,
        to_device: tv,
        to_connection: 1,
    });

    let room = rt.project.add_room("living_room", "Living Room");
    let tv_binding = rt.project.binding_of(tv, 1).unwrap();
    let receiver_binding = rt.project.binding_of(receiver, 1).unwrap();
    for b in [tv_binding, receiver_binding] {
        rt.project.assign(room, b);
    }
    if let Some(r) = rt.project.rooms.iter_mut().find(|r| r.id == room) {
        r.video_sink = Some(tv_binding);
        r.audio_sink = Some(receiver_binding);
    }

    Rack {
        rt,
        roku,
        appletv,
        receiver,
        tv,
        room,
    }
}

#[test]
fn a_source_finds_its_way_to_the_display() {
    let r = rack();
    let plan = path::route(&r.rt, r.roku, r.room, Signal::Video).expect("a route exists");

    let names: Vec<&str> = plan.hops.iter().map(|h| h.name.as_str()).collect();
    assert_eq!(names, ["Roku", "Denon", "Living Room TV"]);

    // The receiver takes it in on HDMI 1 and puts it out on its HDMI output.
    let denon = &plan.hops[1];
    assert_eq!(denon.input, Some(1));
    assert_eq!(denon.output, Some(10));
    // The TV takes it on the input the cable actually lands on.
    assert_eq!(plan.hops[2].input, Some(1));
}

#[test]
fn a_second_source_takes_the_input_it_is_actually_plugged_into() {
    // This is the whole trick: nobody told Juno which input the Apple TV is on. The cable did.
    let r = rack();
    let plan = path::route(&r.rt, r.appletv, r.room, Signal::Video).unwrap();
    assert_eq!(plan.hops[1].input, Some(2), "Apple TV is on HDMI 2");

    let switch = plan
        .steps
        .iter()
        .find(|s| s.command == "set_input" && s.args.get("input") == Some(&json!(2)));
    assert!(switch.is_some(), "{:#?}", plan.steps);
}

#[test]
fn the_plan_powers_things_on_before_switching_them() {
    let r = rack();
    let plan = path::route(&r.rt, r.roku, r.room, Signal::Video).unwrap();

    let first_switch = plan.steps.iter().position(|s| s.command == "set_input");
    let last_power = plan.steps.iter().rposition(|s| s.command == "on");
    assert!(
        last_power < first_switch,
        "a cold device ignores an input change: {:#?}",
        plan.steps
    );
}

#[test]
fn warmup_becomes_a_delay_rather_than_a_race() {
    let r = rack();
    let plan = path::route(&r.rt, r.roku, r.room, Signal::Video).unwrap();

    let tv_power = plan
        .steps
        .iter()
        .find(|s| s.command == "on" && s.delay_ms == 4000);
    assert!(
        tv_power.is_some(),
        "the TV declares 4s warmup: {:#?}",
        plan.steps
    );
}

#[test]
fn a_device_already_on_is_not_powered_again() {
    let mut r = rack();
    let tv_binding = r.rt.project.binding_of(r.tv, 1).unwrap();
    r.rt.command(tv_binding, "on", &Args::new()).unwrap();

    let plan = path::route(&r.rt, r.roku, r.room, Signal::Video).unwrap();
    assert!(
        !plan
            .steps
            .iter()
            .any(|s| s.binding == tv_binding && s.command == "on"),
        "the TV is already on: {:#?}",
        plan.steps
    );
}

#[test]
fn audio_and_video_solve_separately_and_may_end_in_different_places() {
    let r = rack();
    let both = path::route_both(&r.rt, r.roku, r.room);

    let video = both["video"].as_ref().expect("video route");
    let audio = both["audio"].as_ref().expect("audio route");

    assert_eq!(video.hops.last().unwrap().device, r.tv);
    // Sound stops at the receiver, which is where the speakers are.
    assert_eq!(audio.hops.last().unwrap().device, r.receiver);
}

#[test]
fn the_rooms_volume_lands_on_the_device_that_can_actually_set_it() {
    let r = rack();
    let plan = path::route(&r.rt, r.roku, r.room, Signal::Audio).unwrap();
    let receiver_binding = r.rt.project.binding_of(r.receiver, 1).unwrap();
    assert_eq!(plan.volume, Some(receiver_binding));
}

#[test]
fn a_missing_sink_is_an_error_not_a_wrong_guess() {
    let mut r = rack();
    if let Some(room) = r.rt.project.rooms.iter_mut().find(|x| x.id == r.room) {
        room.video_sink = None;
    }
    assert!(matches!(
        path::route(&r.rt, r.roku, r.room, Signal::Video),
        Err(path::RouteError::NoSink { .. })
    ));
}

#[test]
fn an_unplugged_source_is_unreachable_rather_than_silently_wrong() {
    let mut r = rack();
    let orphan = r.rt.add_device("test.source", "Unplugged Player").unwrap();
    assert!(matches!(
        path::route(&r.rt, orphan, r.room, Signal::Video),
        Err(path::RouteError::Unreachable { .. })
    ));
}

#[test]
fn signal_classes_know_what_they_carry() {
    assert!(path::carries("HDMI").video && path::carries("HDMI").audio);
    assert!(path::carries("SPEAKER").audio && !path::carries("SPEAKER").video);
    assert!(path::carries("COMPONENT").video && !path::carries("COMPONENT").audio);
    // An unknown class routes rather than silently vanishing.
    assert!(path::carries("SOMETHING_NEW").video);
}

#[test]
fn adding_a_receiver_re_solves_every_existing_route() {
    // The payoff. Nothing is reprogrammed; the graph just answers differently.
    let mut r = rack();
    let before = path::route(&r.rt, r.roku, r.room, Signal::Video).unwrap();
    assert_eq!(before.hops.len(), 3);

    // Rip the receiver out: plug the Roku straight into the TV.
    r.rt.project.signal_links.clear();
    r.rt.project.link_signal(junod::house::project::SignalLink {
        from_device: r.roku,
        from_connection: 1,
        to_device: r.tv,
        to_connection: 2,
    });

    let after = path::route(&r.rt, r.roku, r.room, Signal::Video).unwrap();
    let names: Vec<&str> = after.hops.iter().map(|h| h.name.as_str()).collect();
    assert_eq!(names, ["Roku", "Living Room TV"]);
    assert_eq!(after.hops[1].input, Some(2), "now on the TV's HDMI 2");
}

/// A television that reports fewer inputs than its manifest declared must lose the phantom one
/// — including from the cached topology, which is keyed on a fingerprint that has to notice.
///
/// The failure this prevents is a room routed through an HDMI port that does not exist: the
/// manifest is written for a product line and describes no particular set, so the pathfinder
/// would happily solve a path onto a jack nobody can plug into.
#[test]
fn a_reported_input_list_replaces_the_manifests_guess_and_reroutes() {
    let mut r = rack();

    // As declared: the cable from the receiver lands on the TV's HDMI 1, and HDMI 2 exists.
    let plan = path::route(&r.rt, r.roku, r.room, Signal::Video).expect("a route exists");
    assert_eq!(plan.hops[2].input, Some(1));

    // Move the one cable onto HDMI 2, which the manifest declares. Still routes, because as
    // far as anything knows this set has that jack.
    for link in &mut r.rt.project.signal_links {
        if link.to_device == r.tv {
            link.to_connection = 2;
        }
    }
    let plan = path::route(&r.rt, r.roku, r.room, Signal::Video)
        .expect("HDMI 2 is in the manifest, so this routes before the TV says otherwise");
    assert_eq!(plan.hops[2].input, Some(2));

    let only_hdmi_1 = vec![junod::driver::manifest::ConnectionDecl {
        id: 1,
        proxy: Some(1),
        dir: junod::driver::manifest::Direction::Consumer,
        class: "HDMI".into(),
        name: "HDMI 1".into(),
    }];
    r.rt.project
        .devices
        .iter_mut()
        .find(|d| d.id == r.tv)
        .expect("the TV is in the project")
        .dynamic_connections = Some(only_hdmi_1);

    assert!(
        path::route(&r.rt, r.roku, r.room, Signal::Video).is_err(),
        "the cable now lands on a jack this set does not have, and the cached topology must \
         not still be answering from the manifest"
    );
}

// --- a remote, routed through its room --------------------------------------------------------
//
// The rack above is the case that makes role-based routing worth having: three boxes, and a
// press belongs to a different one depending on which key it was. Nothing below binds the
// remote to anything — it is added to the room and that is the whole of the configuration.

const REMOTE: &str = r#"
[driver]
id = "test.remote"
name = "Handset"
version = "1.0.0"
runtime = "wasm"

[[proxy]]
id = 1
type = "remote"
capabilities = { has_dpad = true, has_volume = true, has_power = true, has_transport = true }
"#;

/// Add a remote to the rack's room and hand back its binding.
fn with_remote(r: &mut Rack) -> u32 {
    r.rt.load_driver(Manifest::parse(REMOTE).unwrap(), Arc::new(Obedient))
        .unwrap();
    let remote = r.rt.add_device("test.remote", "Handset").unwrap();
    let binding = r.rt.project.binding_of(remote, 1).unwrap();
    r.rt.project.assign(r.room, binding);
    binding
}

fn press(rt: &mut Runtime, remote: u32, command: &str) -> junod::house::room::Outcome {
    let mut args = Args::new();
    args.insert("command".into(), json!(command));
    args.insert("action".into(), json!("click"));
    rt.route_remote(remote, "command", &args)
        .expect("this key routes")
}

#[test]
fn the_d_pad_steers_the_source_not_the_television() {
    let mut r = rack();
    let remote = with_remote(&mut r);
    // Watching the Roku: the d-pad belongs to the Roku, which is the thing being steered.
    r.rt.room_command(r.room, "watch", &{
        let mut a = Args::new();
        a.insert(
            "source".into(),
            json!(r.rt.project.binding_of(r.roku, 1).unwrap()),
        );
        a
    })
    .expect("the room can watch the Roku");

    let out = press(&mut r.rt, remote, "select");
    assert_eq!(out.steps, ["dpad"], "select is a dpad on the source");
    assert!(out.problems.is_empty(), "{:?}", out.problems);
}

#[test]
fn volume_lands_on_the_receiver_and_not_the_set() {
    let mut r = rack();
    let remote = with_remote(&mut r);
    r.rt.room_command(r.room, "watch", &{
        let mut a = Args::new();
        a.insert(
            "source".into(),
            json!(r.rt.project.binding_of(r.roku, 1).unwrap()),
        );
        a
    })
    .unwrap();

    // The receiver is the last thing on the audio path that can set a volume, so it owns it —
    // the television in the same chain must not be the one that moves.
    let receiver_binding = r.rt.project.binding_of(r.receiver, 1).unwrap();
    assert_eq!(
        r.rt.room_state(r.room)
            .get("volume_owner")
            .and_then(|v| v.as_u64()),
        Some(receiver_binding as u64),
        "the receiver owns the room's volume"
    );
    let out = press(&mut r.rt, remote, "volume_up");
    assert!(out.problems.is_empty(), "{:?}", out.problems);
}

#[test]
fn power_on_runs_the_whole_chain_and_switches_the_inputs() {
    let mut r = rack();
    let remote = with_remote(&mut r);
    r.rt.room_command(r.room, "watch", &{
        let mut a = Args::new();
        a.insert(
            "source".into(),
            json!(r.rt.project.binding_of(r.roku, 1).unwrap()),
        );
        a
    })
    .unwrap();
    r.rt.room_command(r.room, "off", &Args::new()).unwrap();

    // Power is not one box: it re-runs the route, so every hop powers on and every input along
    // the way is set — nobody ever said "HDMI 1" anywhere.
    let out = press(&mut r.rt, remote, "power_on");
    assert!(out.problems.is_empty(), "{:?}", out.problems);
    assert_eq!(
        r.rt.room_state(r.room).get("on").and_then(|v| v.as_bool()),
        Some(true),
        "the room came back on"
    );
}

// --- CEC as a second, switchable way to reach the television ----------------------------------

const SCREEN: &str = r#"
[driver]
id = "test.screen"
name = "Screen"
version = "1.0.0"
runtime = "wasm"

[[proxy]]
id = 1
type = "navigator"
capabilities = { has_cec = true, has_control = true }

[[property]]
name = "Control the television over CEC"
type = "bool"
default = true
"#;

fn with_screen(r: &mut Rack) -> u32 {
    r.rt.load_driver(Manifest::parse(SCREEN).unwrap(), Arc::new(Obedient))
        .unwrap();
    let screen = r.rt.add_device("test.screen", "OSD").unwrap();
    let binding = r.rt.project.binding_of(screen, 1).unwrap();
    r.rt.project.assign(r.room, binding);
    binding
}

#[test]
fn a_room_whose_television_has_a_driver_does_not_reach_for_cec() {
    let mut r = rack();
    let screen = with_screen(&mut r);

    // CEC is the second-best way to reach a set and this room has the best one: a television
    // with a driver that can be *asked*. Shouting down a wire when there is something that
    // answers is how a set ends up being told two contradictory things, so the room declines it
    // on its own rather than making somebody find the switch.
    assert_eq!(
        r.rt.cec_controller(r.room),
        None,
        "a driveable set is a better path than CEC, and the room should prefer it unasked"
    );

    // And the screen is still a screen — it just is not the control path.
    assert!(
        r.rt.contract_of(screen)
            .is_some_and(|c| c.proxy_type == "navigator"),
        "the navigator is still there, doing its own job"
    );
}

#[test]
fn a_room_works_out_where_its_picture_and_sound_end_up() {
    let mut rt = Runtime::new(ProxyRegistry::bundled().unwrap());
    for src in [SOURCE, RECEIVER, TV] {
        rt.load_driver(Manifest::parse(src).unwrap(), Arc::new(Obedient))
            .unwrap();
    }
    let receiver = rt.add_device("test.receiver", "Denon").unwrap();
    let tv = rt.add_device("test.tv", "Living Room TV").unwrap();
    let room = rt.project.add_room("living_room", "Living Room");
    let tv_binding = rt.project.binding_of(tv, 1).unwrap();
    let receiver_binding = rt.project.binding_of(receiver, 1).unwrap();
    for b in [tv_binding, receiver_binding] {
        rt.project.assign(room, b);
    }

    // Nothing has been said about this room, and it still has to be routable.
    rt.infer_room_endpoints(room);
    let here = rt.project.room(room).unwrap();
    assert_eq!(
        here.video_sink,
        Some(tv_binding),
        "the picture ends at the set"
    );
    assert_eq!(
        here.audio_sink,
        Some(receiver_binding),
        "the sound ends at the receiver — which is also the ARC answer, and for the same reason: \
         it is the last box the audio reaches"
    );
}

#[test]
fn a_chosen_endpoint_is_not_re_derived_over() {
    let mut r = rack();
    // The rack names its own sinks. Inference must leave a stated choice alone, or adding one
    // more device to the room would quietly move the room's television.
    let chosen = r.rt.project.room(r.room).unwrap().video_sink;
    r.rt.infer_room_endpoints(r.room);
    assert_eq!(r.rt.project.room(r.room).unwrap().video_sink, chosen);
}

#[test]
fn power_on_picks_a_source_when_the_room_has_never_watched_anything() {
    let mut r = rack();
    let remote = with_remote(&mut r);

    // Deliberately no `watch` first. This is a freshly commissioned room: the installer wired it
    // up, put a remote in it, and the first thing anybody does is press power. There is nothing
    // to resume, and answering "watch/listen needs a source" to the first press is how a working
    // install reads as broken — the press arrived, decoded and routed, and the room sat there.
    assert!(
        r.rt.room_state(r.room).get("video_source").is_none(),
        "nothing watched yet, which is the whole point of this test"
    );

    let out = press(&mut r.rt, remote, "power_on");
    assert!(out.problems.is_empty(), "{:?}", out.problems);
    assert_eq!(
        r.rt.room_state(r.room).get("on").and_then(|v| v.as_bool()),
        Some(true),
        "power on a room that has never been used still turns it on"
    );
    assert!(
        r.rt.room_state(r.room).get("video_source").is_some(),
        "and it settled on something to show"
    );
}

const NAVIGATOR: &str = r#"
[driver]
id = "test.navigator"
name = "Navigator"
version = "1.0.0"
runtime = "wasm"

[[proxy]]
id = 1
type = "navigator"
primary = true
capabilities = { has_control = true, is_video_source = true, is_audio_source = true }

[[proxy]]
id = 2
type = "media_output"
name = "Media Output"
capabilities = { has_media = true, has_voice = false, has_volume = false, has_mute = false, services = "music_assistant" }

# A navigator is a box on the end of a cable like any other source. Without the port the
# pathfinder cannot route to it, and nothing that checks reachability will ever select it.
[[connection]]
id = 1
proxy = 1
dir = "provider"
class = "HDMI"
name = "HDMI Out"
"#;

#[test]
fn a_video_source_cannot_become_the_rooms_video_sink() {
    let mut rt = Runtime::new(ProxyRegistry::bundled().unwrap());
    rt.load_driver(Manifest::parse(NAVIGATOR).unwrap(), Arc::new(Obedient))
        .unwrap();
    let device = rt.add_device("test.navigator", "Loose Navigator").unwrap();
    let binding = rt.project.binding_of(device, 1).unwrap();
    let room = rt.project.add_room("den", "Den");
    rt.project.assign(room, binding);
    rt.project
        .rooms
        .iter_mut()
        .find(|candidate| candidate.id == room)
        .unwrap()
        .video_sink = Some(binding);

    rt.infer_room_endpoints(room);
    assert_eq!(rt.project.room(room).unwrap().video_sink, None);
    assert!(rt.room_inputs(room).is_empty());
}

/// A navigator that is actually plugged in, unlike [`with_screen`], which is deliberately bare
/// because the CEC tests care about the proxy and not the wiring.
fn with_wired_navigator(r: &mut Rack) -> u32 {
    r.rt.load_driver(Manifest::parse(NAVIGATOR).unwrap(), Arc::new(Obedient))
        .unwrap();
    let nav = r.rt.add_device("test.navigator", "Navigator").unwrap();
    // Onto the receiver, on the input the Apple TV had -- this test does not use it, and one
    // input takes one cable. A navigator hung straight off the set has no way back to the
    // amplifier in this rack, and `watch` wants a path for the sound as well as the picture.
    r.rt.project
        .signal_links
        .retain(|l| l.to_device != r.receiver || l.to_connection != 2);
    r.rt.project.link_signal(junod::house::project::SignalLink {
        from_device: nav,
        from_connection: 1,
        to_device: r.receiver,
        to_connection: 2,
    });
    let binding = r.rt.project.binding_of(nav, 1).unwrap();
    r.rt.project.assign(r.room, binding);
    binding
}

#[test]
fn navigator_media_uses_hdmi_while_the_tv_owns_room_volume() {
    let mut r = rack();
    r.rt.load_driver(Manifest::parse(NAVIGATOR).unwrap(), Arc::new(Obedient))
        .unwrap();
    let navigator = r.rt.add_device("test.navigator", "Navigator").unwrap();
    let navigator_binding = r.rt.project.binding_of(navigator, 1).unwrap();
    let media_output = r.rt.project.binding_of(navigator, 2).unwrap();
    let tv_binding = r.rt.project.binding_of(r.tv, 1).unwrap();

    // This room is the Pi plugged straight into the set. Sendspin renders on the companion
    // media_output, but both navigator bindings share this physical HDMI provider.
    r.rt.project
        .signal_links
        .retain(|link| link.to_device != r.tv);
    r.rt.project.link_signal(junod::house::project::SignalLink {
        from_device: navigator,
        from_connection: 1,
        to_device: r.tv,
        to_connection: 2,
    });
    for binding in [navigator_binding, media_output] {
        r.rt.project.assign(r.room, binding);
    }
    if let Some(room) = r.rt.project.rooms.iter_mut().find(|room| room.id == r.room) {
        room.video_sink = Some(tv_binding);
        room.audio_sink = Some(tv_binding);
    }

    let media_contract = r.rt.contract_of(media_output).unwrap();
    assert_eq!(
        media_contract.cap("services").as_str(),
        Some("music_assistant")
    );
    assert_eq!(media_contract.cap("has_volume").as_bool(), Some(false));

    let plan = path::route(&r.rt, navigator, r.room, Signal::Audio).unwrap();
    assert_eq!(
        plan.hops
            .iter()
            .map(|hop| hop.name.as_str())
            .collect::<Vec<_>>(),
        ["Navigator", "Living Room TV"]
    );
    assert_eq!(
        plan.volume,
        Some(tv_binding),
        "the final TV owns volume; the Sendspin media proxy never does"
    );
}

#[test]
fn power_on_goes_back_to_the_navigator_even_with_the_set_already_awake() {
    let mut r = rack();
    let remote = with_remote(&mut r);
    let navigator = with_wired_navigator(&mut r);

    // Somebody is already watching something else, on a television that is already on. This is
    // the ordinary case rather than an edge one: a room gets left on the cable box.
    let other = r.rt.project.binding_of(r.roku, 1).unwrap();
    let mut a = Args::new();
    a.insert("source".into(), json!(other));
    r.rt.room_command(r.room, "watch", &a).unwrap();
    assert_eq!(
        r.rt.room_state(r.room)
            .get("video_source")
            .and_then(|v| v.as_u64()),
        Some(other as u64),
        "the other box is what is on before the press"
    );

    let out = press(&mut r.rt, remote, "power_on");
    assert!(out.problems.is_empty(), "{:?}", out.problems);

    // Power on a Juno remote is the way home. Deferring to what the room was last left on makes
    // the button look broken on an already-lit set: the one thing it could visibly have done is
    // change the input, and that is exactly what it declined to do.
    assert_eq!(
        r.rt.room_state(r.room)
            .get("video_source")
            .and_then(|v| v.as_u64()),
        Some(navigator as u64),
        "power on goes back to the navigator, awake set or not"
    );
}

#[test]
fn the_transport_keys_go_to_the_screen_that_is_playing() {
    let mut r = rack();
    let remote = with_remote(&mut r);
    let screen = with_wired_navigator(&mut r);

    // A navigator is a set-top box running Juno's own UI — it *is* the source, not a menu over
    // somebody else's picture. So the whole handset drives it: the d-pad steers it and the
    // transport row is its own, exactly as they would be on any other box in the room.
    r.rt.room_command(r.room, "watch", &{
        let mut a = Args::new();
        a.insert("source".into(), json!(screen));
        a
    })
    .ok();

    for key in ["up", "select", "play_pause", "stop", "skip_forward"] {
        let out = press(&mut r.rt, remote, key);
        assert!(
            out.problems.is_empty() && !out.steps.is_empty(),
            "`{key}` did not reach the screen: steps={:?} problems={:?}",
            out.steps,
            out.problems
        );
    }
}

#[test]
fn a_spare_key_puts_on_what_the_room_has_shelved() {
    let mut r = rack();
    let remote = with_remote(&mut r);
    if let Some(room) = r.rt.project.rooms.iter_mut().find(|x| x.id == r.room) {
        room.shelf = Some(vec!["Netflix".into(), "Hulu".into(), "Max".into()]);
    }

    // Position, not a name typed into the handset: `1` is whatever is first here, which is what
    // makes one remote right in every room and right again after somebody reorders the shelf.
    let mut a = Args::new();
    a.insert("value".into(), json!(2));
    // It reaches the shelf and is acted on. Whether this particular rack can *play* Hulu is the
    // room's business — what matters here is that the key resolved to a service and something
    // answered for it, rather than the press evaporating.
    let out =
        r.rt.route_remote(remote, "digit", &a)
            .expect("a digit reaches the shelf");
    assert!(
        !out.steps.is_empty() || !out.problems.is_empty(),
        "pressing 2 did something: steps={:?} problems={:?}",
        out.steps,
        out.problems
    );

    // The coloured row, in the order it is printed.
    let mut red = Args::new();
    red.insert("label".into(), json!("red"));
    assert!(
        r.rt.route_remote(remote, "custom", &red).is_some(),
        "red is the first shelved service"
    );

    // Past the end is nothing, not the last one.
    let mut nine = Args::new();
    nine.insert("value".into(), json!(9));
    assert!(
        r.rt.route_remote(remote, "digit", &nine).is_none(),
        "a key past the end of the shelf does nothing at all"
    );
}

// --- which screen draws a room -----------------------------------------------------------------

/// A navigator with two HDMI outs, so one screen can feed two rooms — the rack case.
const NAV: &str = r#"
[driver]
id = "test.nav"
name = "Screen"
version = "1.0.0"
runtime = "wasm"

[[proxy]]
id = 1
type = "navigator"
capabilities = { is_video_source = true, has_control = true }

[[connection]]
id = 1
proxy = 1
dir = "provider"
class = "HDMI"
name = "HDMI Out"

[[connection]]
id = 2
proxy = 1
dir = "provider"
class = "HDMI"
name = "HDMI Out 2"
"#;

#[test]
fn a_room_draws_on_the_nearest_screen_rather_than_one_in_a_rack() {
    let mut rt = Runtime::new(ProxyRegistry::bundled().unwrap());
    for src in [NAV, RECEIVER, TV] {
        rt.load_driver(Manifest::parse(src).unwrap(), Arc::new(Obedient))
            .unwrap();
    }
    let receiver = rt.add_device("test.receiver", "Denon").unwrap();
    let tv = rt.add_device("test.tv", "Living Room TV").unwrap();
    let near = rt.add_device("test.nav", "Screen behind the set").unwrap();
    let far = rt.add_device("test.nav", "Rack screen").unwrap();

    // The rack screen goes the long way round, through the receiver. The other is plugged
    // straight into the set.
    for link in [
        junod::house::project::SignalLink {
            from_device: far,
            from_connection: 1,
            to_device: receiver,
            to_connection: 1,
        },
        junod::house::project::SignalLink {
            from_device: receiver,
            from_connection: 10,
            to_device: tv,
            to_connection: 1,
        },
        junod::house::project::SignalLink {
            from_device: near,
            from_connection: 1,
            to_device: tv,
            to_connection: 2,
        },
    ] {
        rt.project.link_signal(link);
    }

    let room = rt.project.add_room("living_room", "Living Room");
    let tv_binding = rt.project.binding_of(tv, 1).unwrap();
    rt.project.assign(room, tv_binding);
    if let Some(r) = rt.project.rooms.iter_mut().find(|r| r.id == room) {
        r.video_sink = Some(tv_binding);
    }

    // Neither screen is *in* the room — a navigator is wired to the set, not filed under it —
    // so this is decided by the cable and nothing else.
    assert_eq!(
        rt.navigator_of(room),
        rt.project.binding_of(near, 1),
        "the screen on the set beats the one two hops away in a rack"
    );
}

#[test]
fn two_rooms_sharing_a_rack_get_a_screen_each() {
    let mut rt = Runtime::new(ProxyRegistry::bundled().unwrap());
    for src in [NAV, TV] {
        rt.load_driver(Manifest::parse(src).unwrap(), Arc::new(Obedient))
            .unwrap();
    }
    let one = rt.add_device("test.tv", "Bedroom TV").unwrap();
    let two = rt.add_device("test.tv", "Study TV").unwrap();
    let a = rt.add_device("test.nav", "Screen A").unwrap();
    let b = rt.add_device("test.nav", "Screen B").unwrap();

    // Both screens reach both sets, equally far. Nothing in the wiring prefers either.
    for (nav, set, port) in [(a, one, 1), (a, two, 2), (b, one, 1), (b, two, 2)] {
        rt.project.link_signal(junod::house::project::SignalLink {
            from_device: nav,
            from_connection: port,
            to_device: set,
            to_connection: if nav == a { 1 } else { 2 },
        });
    }

    let mut rooms = Vec::new();
    for (key, title, set) in [
        ("bedroom", "Bedroom", one),
        ("study", "Study", two),
    ] {
        let room = rt.project.add_room(key, title);
        let binding = rt.project.binding_of(set, 1).unwrap();
        rt.project.assign(room, binding);
        if let Some(r) = rt.project.rooms.iter_mut().find(|r| r.id == room) {
            r.video_sink = Some(binding);
        }
        rooms.push(room);
    }

    let first = rt.navigator_of(rooms[0]).expect("the bedroom finds a screen");
    let second = rt.navigator_of(rooms[1]).expect("the study finds a screen");
    // The point of the tie-break: two rooms with the same two options in front of them do not
    // both take the first one and leave the second screen dark.
    assert_ne!(
        first, second,
        "a tie goes to a screen nobody else is drawing on"
    );
}

#[test]
fn a_screen_nobody_has_plugged_in_yet_still_draws_its_room() {
    let mut rt = Runtime::new(ProxyRegistry::bundled().unwrap());
    for src in [NAV, TV] {
        rt.load_driver(Manifest::parse(src).unwrap(), Arc::new(Obedient))
            .unwrap();
    }
    let tv = rt.add_device("test.tv", "Living Room TV").unwrap();
    let screen = rt.add_device("test.nav", "OSD").unwrap();

    let room = rt.project.add_room("living_room", "Living Room");
    let tv_binding = rt.project.binding_of(tv, 1).unwrap();
    let screen_binding = rt.project.binding_of(screen, 1).unwrap();
    for b in [tv_binding, screen_binding] {
        rt.project.assign(room, b);
    }
    if let Some(r) = rt.project.rooms.iter_mut().find(|r| r.id == room) {
        r.video_sink = Some(tv_binding);
    }

    // No cable between them — this is a house halfway through being installed, which is every
    // house at some point. The room still has a screen and the configurator still has something
    // to arrange, even though the picture cannot reach the set yet.
    assert_eq!(
        rt.navigator_of(room),
        Some(screen_binding),
        "an unwired screen standing in the room beats reporting no screen at all"
    );
}

// ---------------------------------------------------------------------------------------
// Control resolution: routable is not the same as drivable. See `path::Plan::resolved`.
// ---------------------------------------------------------------------------------------

const IR_RECEIVER: &str = r#"
[driver]
id = "test.ir_receiver"
name = "IR Receiver"
version = "1.0.0"
runtime = "wasm"

[[proxy]]
id = 1
type = "receiver"
capabilities = { has_discrete_power = true, has_discrete_input = true, video_consumer_count = 1, video_provider_count = 1 }

[[connection]]
id = 1
proxy = 1
dir = "consumer"
class = "HDMI"
name = "HDMI 1"

[[connection]]
id = 10
proxy = 1
dir = "provider"
class = "HDMI"
name = "HDMI Out"

[[control]]
id = 1
kind = "ir_out"
name = "IR In"
"#;

const IR_BLASTER: &str = r#"
[driver]
id = "test.blaster"
name = "IR Blaster"
version = "1.0.0"
runtime = "wasm"

[[proxy]]
id = 1
type = "ir_out"
"#;

#[test]
fn a_matrix_behind_ir_routes_before_its_codes_are_taught() {
    let mut rt = Runtime::new(ProxyRegistry::bundled().unwrap());
    for src in [SOURCE, IR_RECEIVER, TV, IR_BLASTER] {
        rt.load_driver(Manifest::parse(src).unwrap(), Arc::new(Obedient))
            .unwrap();
    }
    let roku = rt.add_device("test.source", "Roku").unwrap();
    let receiver = rt.add_device("test.ir_receiver", "Onkyo").unwrap();
    let tv = rt.add_device("test.tv", "Living Room TV").unwrap();
    let blaster = rt.add_device("test.blaster", "iTach").unwrap();

    rt.project.link_signal(junod::house::project::SignalLink {
        from_device: roku,
        from_connection: 1,
        to_device: receiver,
        to_connection: 1,
    });
    rt.project.link_signal(junod::house::project::SignalLink {
        from_device: receiver,
        from_connection: 10,
        to_device: tv,
        to_connection: 1,
    });

    let room = rt.project.add_room("living_room", "Living Room");
    let tv_binding = rt.project.binding_of(tv, 1).unwrap();
    rt.project.assign(room, tv_binding);
    if let Some(r) = rt.project.rooms.iter_mut().find(|r| r.id == room) {
        r.video_sink = Some(tv_binding);
    }
    let roku_binding = rt.project.binding_of(roku, 1).unwrap();

    // The graph is a straight line, Roku to TV, and topologically that is a route. But nobody
    // has told core how to actually turn the receiver's crosspoint — the IR blaster is sitting
    // in the rack, unwired.
    let plan = path::route(&rt, roku, room, Signal::Video).expect("wiring alone is a route");
    assert!(
        !plan.resolved,
        "IR is unmapped, so this cannot really be switched yet"
    );
    assert!(
        !rt.video_source_connected(room, roku_binding),
        "the room should not offer a source it cannot actually reach"
    );

    // Run the setup step an installer would: point the receiver's IR input at the blaster.
    let blaster_binding = rt.project.binding_of(blaster, 1).unwrap();
    rt.wire(receiver, 1, blaster_binding)
        .expect("a real ir_out satisfies the control");

    let plan = path::route(&rt, roku, room, Signal::Video).unwrap();
    assert!(
        plan.resolved,
        "the control is mapped now, so the same route is drivable"
    );
    assert!(rt.video_source_connected(room, roku_binding));
}

#[test]
fn room_source_paths_lists_hops_and_can_be_hidden_without_unwiring() {
    let mut r = rack();

    let sources = r.rt.room_source_paths(r.room);
    let roku = sources
        .iter()
        .find(|s| s.name == "Roku")
        .expect("Roku should be offered");
    assert!(roku.enabled);
    let video = roku.video.as_ref().expect("Roku has a video path");
    assert_eq!(
        video.iter().map(|h| h.device.as_str()).collect::<Vec<_>>(),
        ["Roku", "Denon", "Living Room TV"],
    );
    assert_eq!(video[0].via.as_deref(), Some("HDMI Out"));
    assert_eq!(video[0].class.as_deref(), Some("HDMI"));

    // Hide it: still a working path — nothing about the wiring changed — just not one this
    // room offers to switch to.
    let roku_binding = r.rt.project.binding_of(r.roku, 1).unwrap();
    assert!(r.rt.set_source_hidden(r.room, roku_binding, true));
    assert!(
        !r.rt
            .room_inputs(r.room)
            .iter()
            .any(|i| i.binding == roku_binding),
        "a hidden source drops off the room's own input list"
    );
    let sources = r.rt.room_source_paths(r.room);
    let roku = sources
        .iter()
        .find(|s| s.binding == roku_binding)
        .expect("still on the sheet — that's the only way back to re-enable it");
    assert!(!roku.enabled);

    // And back.
    assert!(r.rt.set_source_hidden(r.room, roku_binding, false));
    assert!(
        r.rt.room_inputs(r.room)
            .iter()
            .any(|i| i.binding == roku_binding)
    );
}

/// A matrix amplifier whose zones are each a `receiver` binding — the shape of a Control4
/// matrix amp, cut down to two zones.
const TWO_ZONE_AMP: &str = r#"
[driver]
id = "test.two_zone_amp"
name = "Two-zone amp"
version = "1.0.0"
runtime = "wasm"

[[proxy]]
id = 1
type = "av_switch"
primary = true
name = "Matrix"
capabilities = { audio_consumer_count = 2, audio_provider_count = 2, is_matrix = true }

[[proxy]]
id = 2
type = "receiver"
name = "Zone 1"
capabilities = { has_discrete_input = true, has_discrete_volume = true }

[[proxy]]
id = 3
type = "receiver"
name = "Zone 2"
capabilities = { has_discrete_input = true, has_discrete_volume = true }

[[connection]]
id = 1
proxy = 1
dir = "consumer"
class = "STEREO"
name = "Input 1"

[[connection]]
id = 2
proxy = 1
dir = "consumer"
class = "STEREO"
name = "Input 2"

[[connection]]
id = 101
proxy = 2
dir = "provider"
class = "SPEAKER"
name = "Zone 1 Speakers"

[[connection]]
id = 102
proxy = 3
dir = "provider"
class = "SPEAKER"
name = "Zone 2 Speakers"
"#;

/// Two rooms on one amplifier, each the sink of its own zone. The input switch and the
/// room's volume land on that room's zone — before, every room got zone 1, because it was the
/// first binding on the device that could take either.
#[test]
fn each_room_on_a_multi_zone_amp_drives_its_own_zone() {
    let mut rt = Runtime::new(ProxyRegistry::bundled().unwrap());
    for src in [SOURCE, TWO_ZONE_AMP] {
        rt.load_driver(Manifest::parse(src).unwrap(), Arc::new(Obedient))
            .unwrap();
    }
    let streamer = rt.add_device("test.source", "Streamer").unwrap();
    let amp = rt.add_device("test.two_zone_amp", "Amp").unwrap();
    rt.project.link_signal(junod::house::project::SignalLink {
        from_device: streamer,
        from_connection: 1,
        to_device: amp,
        to_connection: 2,
    });

    let mut rooms = Vec::new();
    for (key, title, proxy) in [("kitchen", "Kitchen", 2), ("patio", "Patio", 3)] {
        let room = rt.project.add_room(key, title);
        let zone = rt.project.binding_of(amp, proxy).unwrap();
        rt.project.assign(room, zone);
        rt.project
            .rooms
            .iter_mut()
            .find(|r| r.id == room)
            .unwrap()
            .audio_sink = Some(zone);
        rooms.push((room, zone));
    }

    for (room, zone) in rooms {
        let plan = path::route(&rt, streamer, room, Signal::Audio).expect("a route exists");
        let switch: Vec<_> = plan
            .steps
            .iter()
            .filter(|s| s.command == "set_input")
            .collect();
        assert_eq!(switch.len(), 1, "{:#?}", plan.steps);
        assert_eq!(switch[0].binding, zone, "the room's own zone switches");
        assert_eq!(switch[0].args.get("input"), Some(&json!(2)));
        assert_eq!(plan.volume, Some(zone), "and owns the room's volume");
    }
}
