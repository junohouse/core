//! Music in one room, and in four of them together.
//!
//! What is pinned here is the coordination rather than the audio: which rooms are in a session,
//! what each output was told, and that the same instant reached all of them — because two rooms
//! given the same URL a second apart is the failure that makes an open-plan floor sound broken,
//! and it is invisible from anywhere else.

use driver_sdk::proxy::ProxyRegistry;
use junod::driver::manifest::{LocalId, Manifest};
use junod::driver::{Args, DriverModule, HostCall, Instance};
use junod::house::media::Source;
use junod::runtime::Runtime;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

/// Records what it was told, and answers as an output would.
struct Speaker {
    said: Arc<Mutex<Vec<(String, Args)>>>,
}

impl DriverModule for Speaker {
    fn on_command(
        &self,
        _inst: &mut Instance,
        proxy: LocalId,
        cmd: &str,
        args: &Args,
    ) -> Vec<HostCall> {
        self.said.lock().unwrap().push((cmd.to_string(), args.clone()));
        match cmd {
            "play" => {
                let mut a = Args::new();
                a.insert("url".into(), args.get("url").cloned().unwrap_or(json!("")));
                vec![HostCall::notify(proxy, "now_playing_changed", a)]
            }
            "stop" => {
                let mut a = Args::new();
                a.insert("url".into(), json!(""));
                vec![HostCall::notify(proxy, "now_playing_changed", a)]
            }
            _ => Vec::new(),
        }
    }

    /// Where it can be reached. Core refuses to send to an output that has not said, so nothing
    /// here works without it — which is the point of that rule.
    fn on_bind(&self, _inst: &mut Instance) -> Vec<HostCall> {
        let mut a = Args::new();
        a.insert("endpoint".into(), json!("http://speaker:9020"));
        vec![HostCall::notify(1, "endpoint_changed", a)]
    }
}

const OUTPUT: &str = r#"
[driver]
id = "test.output"
name = "Output"
version = "1.0.0"
runtime = "wasm"

[[proxy]]
id = 1
type = "media_output"
primary = true
capabilities = { has_media = true, has_voice = true, has_pause = true, has_volume = true }
"#;

/// A room with nothing in it that can play. Its own driver so the room is genuinely empty of
/// outputs rather than holding one that is switched off.
const LAMP: &str = r#"
[driver]
id = "test.lamp"
name = "Lamp"
version = "1.0.0"
runtime = "wasm"

[[proxy]]
id = 1
type = "light"
primary = true
capabilities = { dimmer = true }
"#;

struct House {
    rt: Runtime,
    kitchen: u32,
    living: u32,
    study: u32,
    said: Arc<Mutex<Vec<(String, Args)>>>,
}

fn house() -> House {
    let said = Arc::new(Mutex::new(Vec::new()));
    let mut rt = Runtime::new(ProxyRegistry::bundled().unwrap());
    rt.load_driver(
        Manifest::parse(OUTPUT).unwrap(),
        Arc::new(Speaker { said: said.clone() }),
    )
    .unwrap();
    rt.load_driver(
        Manifest::parse(LAMP).unwrap(),
        Arc::new(Speaker { said: said.clone() }),
    )
    .unwrap();

    let mut with_output = |title: &str, key: &str| {
        let room = rt.project.add_room(key, title);
        let device = rt.add_device("test.output", title).unwrap();
        let binding = rt.project.binding_of(device, 1).unwrap();
        rt.project.assign(room, binding);
        // What a driver reports on bind. Done by hand because nothing here stands a transport up.
        let mut a = Args::new();
        a.insert("endpoint".into(), json!("http://speaker:9020"));
        rt.report_from_device(binding, "endpoint_changed", &a).unwrap();
        room
    };
    let kitchen = with_output("Kitchen", "kitchen");
    let living = with_output("Living Room", "living");

    // Somewhere with nothing to play on.
    let study = rt.project.add_room("study", "Study");
    let lamp = rt.add_device("test.lamp", "Desk Lamp").unwrap();
    let lamp_binding = rt.project.binding_of(lamp, 1).unwrap();
    rt.project.assign(study, lamp_binding);

    said.lock().unwrap().clear();
    House {
        rt,
        kitchen,
        living,
        study,
        said,
    }
}

fn source() -> Source {
    Source {
        url: "http://music/ok-computer.flac".into(),
        title: "Airbag".into(),
        artist: "Radiohead".into(),
        ..Default::default()
    }
}

fn plays(said: &Arc<Mutex<Vec<(String, Args)>>>) -> Vec<Args> {
    said.lock()
        .unwrap()
        .iter()
        .filter(|(cmd, _)| cmd == "play")
        .map(|(_, args)| args.clone())
        .collect()
}

#[test]
fn two_rooms_are_told_the_same_thing_and_the_same_moment() {
    // The whole reason `at` is on the contract. Two rooms handed the same URL a second apart is
    // an echo in an open-plan floor, and nothing downstream of here could detect it.
    let mut h = house();
    let started = h
        .rt
        .media_play(&[h.kitchen, h.living], source())
        .expect("both rooms can play");
    assert_eq!(started.rooms, vec![h.kitchen, h.living]);
    assert!(started.problems.is_empty(), "{:?}", started.problems);

    let told = plays(&h.said);
    assert_eq!(told.len(), 2, "both outputs should have been told");
    assert_eq!(told[0].get("url"), told[1].get("url"));
    assert_eq!(told[0].get("at"), told[1].get("at"));
    // UTC, milliseconds, as `play` defines it. A clock without milliseconds cannot line two rooms
    // up, and one without a zone is one that is wrong twice a year.
    let at = told[0].get("at").and_then(Value::as_str).unwrap();
    assert!(at.ends_with('Z') && at.contains('.'), "{at}");
    assert_eq!(told[0].get("title"), Some(&json!("Airbag")));
}

#[test]
fn a_room_with_nothing_to_play_on_is_named_rather_than_silently_dropped() {
    let mut h = house();
    let started = h
        .rt
        .media_play(&[h.kitchen, h.study], source())
        .expect("the kitchen can still play");
    assert_eq!(started.rooms, vec![h.kitchen]);
    assert_eq!(started.problems.len(), 1);
    assert!(started.problems[0].contains("Study"), "{:?}", started.problems);
}

#[test]
fn asking_for_a_room_with_no_output_at_all_is_an_error_not_a_silent_success() {
    let mut h = house();
    assert!(h.rt.media_play(&[h.study], source()).is_err());
}

#[test]
fn a_room_can_only_be_listening_to_one_thing() {
    // Starting something in a room already playing takes it out of the old session rather than
    // stacking two. Which one the volume control means is a question worth never having.
    let mut h = house();
    let first = h.rt.media_play(&[h.kitchen, h.living], source()).unwrap();
    h.said.lock().unwrap().clear();

    let second = h
        .rt
        .media_play(
            &[h.kitchen],
            Source {
                url: "http://radio/6music".into(),
                ..Default::default()
            },
        )
        .unwrap();
    assert_ne!(first.session, second.session);

    // The kitchen was stopped before being started on the new thing.
    let order: Vec<String> = h
        .said
        .lock()
        .unwrap()
        .iter()
        .map(|(cmd, _)| cmd.clone())
        .collect();
    assert_eq!(order, vec!["stop", "play"], "{order:?}");

    // And the living room kept the first one, on its own.
    let still = h.rt.media_session_of(h.living).expect("living room plays on");
    assert_eq!(still.id, first.session);
    assert_eq!(still.rooms, vec![h.living]);
}

#[test]
fn the_last_room_out_ends_the_session() {
    // A session with no rooms is not paused music waiting to be resumed — there is nowhere for it
    // to be playing, and keeping it would give the house a list of things it is not doing.
    let mut h = house();
    h.rt.media_play(&[h.kitchen, h.living], source()).unwrap();
    h.rt.media_leave(h.kitchen);
    assert_eq!(h.rt.media_sessions().len(), 1);
    h.rt.media_leave(h.living);
    assert!(h.rt.media_sessions().is_empty());
}

#[test]
fn joining_puts_a_room_on_what_the_others_are_already_playing() {
    let mut h = house();
    let started = h.rt.media_play(&[h.kitchen], source()).unwrap();
    h.said.lock().unwrap().clear();

    h.rt.media_join(started.session, h.living).unwrap();
    let told = plays(&h.said);
    assert_eq!(told.len(), 1);
    assert_eq!(told[0].get("url"), Some(&json!("http://music/ok-computer.flac")));
    assert_eq!(
        h.rt.media_session_of(h.living).map(|s| s.id),
        Some(started.session)
    );
}

#[test]
fn joining_something_paused_does_not_start_it_playing_alone() {
    let mut h = house();
    let started = h.rt.media_play(&[h.kitchen], source()).unwrap();
    h.rt.media_transport(started.session, "pause").unwrap();
    h.said.lock().unwrap().clear();

    h.rt.media_join(started.session, h.living).unwrap();
    let order: Vec<String> = h
        .said
        .lock()
        .unwrap()
        .iter()
        .map(|(cmd, _)| cmd.clone())
        .collect();
    assert!(order.ends_with(&["pause".to_string()]), "{order:?}");
}

#[test]
fn transport_reaches_every_room_in_the_session() {
    // Per session, not per room: pausing for the doorbell should not leave the kitchen playing to
    // nobody.
    let mut h = house();
    let started = h.rt.media_play(&[h.kitchen, h.living], source()).unwrap();
    h.said.lock().unwrap().clear();

    h.rt.media_transport(started.session, "pause").unwrap();
    assert_eq!(
        h.said.lock().unwrap().iter().filter(|(c, _)| c == "pause").count(),
        2
    );
    assert!(h.rt.media_sessions()[0].paused);

    h.rt.media_transport(started.session, "resume").unwrap();
    assert!(!h.rt.media_sessions()[0].paused);

    h.rt.media_transport(started.session, "stop").unwrap();
    assert!(h.rt.media_sessions().is_empty());
}

#[test]
fn an_output_that_has_not_said_where_it_is_is_not_playable() {
    // The same rule voice follows. A blank address is a failed request in the middle of a room
    // full of people expecting music, and it is knowable here rather than there.
    let mut h = house();
    let mut a = Args::new();
    a.insert("endpoint".into(), json!(""));
    let binding = h.rt.media_outputs_in(h.kitchen)[0];
    h.rt.report_from_device(binding, "endpoint_changed", &a).unwrap();

    assert!(h.rt.media_outputs_in(h.kitchen).is_empty());
    assert!(h.rt.media_play(&[h.kitchen], source()).is_err());
}

#[test]
fn nothing_to_play_is_refused_rather_than_sent() {
    let mut h = house();
    assert!(h.rt.media_play(&[h.kitchen], Source::default()).is_err());
    assert!(plays(&h.said).is_empty());
}
