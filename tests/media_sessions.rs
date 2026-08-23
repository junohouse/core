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
        self.said
            .lock()
            .unwrap()
            .push((cmd.to_string(), args.clone()));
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
capabilities = { has_media = true, has_voice = true, has_pause = true, has_volume = true, services = "url,music_assistant" }
"#;

const MUSIC_ASSISTANT_ONLY_OUTPUT: &str = r#"
[driver]
id = "test.ma_output"
name = "Music Assistant Output"
version = "1.0.0"
runtime = "wasm"

[[proxy]]
id = 1
type = "media_output"
primary = true
capabilities = { has_media = true, services = "music_assistant" }
"#;

const MUSIC_ASSISTANT: &str = r#"
[driver]
id = "music_assistant.server"
name = "Music Assistant"
version = "0.2.0"
runtime = "wasm"

[[proxy]]
id = 1
type = "media_service"
primary = true
capabilities = { protocol = "music_assistant", is_pushed = false, has_multiroom = true }

[[property]]
name = "Address"
type = "string"

[[property]]
name = "Sendspin Port"
type = "number"
default = 8927
"#;

struct MusicService {
    said: Arc<Mutex<Vec<(String, Args)>>>,
}

impl DriverModule for MusicService {
    fn on_bind(&self, _inst: &mut Instance) -> Vec<HostCall> {
        let mut args = Args::new();
        args.insert("online".into(), json!(true));
        vec![HostCall::notify(1, "online_changed", args)]
    }

    fn on_command(
        &self,
        _inst: &mut Instance,
        _proxy: LocalId,
        cmd: &str,
        args: &Args,
    ) -> Vec<HostCall> {
        self.said
            .lock()
            .unwrap()
            .push((cmd.to_string(), args.clone()));
        Vec::new()
    }
}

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
        Manifest::parse(MUSIC_ASSISTANT).unwrap(),
        Arc::new(MusicService { said: said.clone() }),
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
        rt.report_from_device(binding, "endpoint_changed", &a)
            .unwrap();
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

fn add_music_assistant(rt: &mut Runtime) -> u32 {
    let device = rt
        .add_device("music_assistant.server", "Music Assistant")
        .unwrap();
    rt.set_property(device, "Address", json!("mass.local"));
    rt.set_property(device, "Sendspin Port", json!(8927));
    let binding = rt.project.binding_of(device, 1).unwrap();
    let mut online = Args::new();
    online.insert("online".into(), json!(true));
    rt.report_from_device(binding, "online_changed", &online)
        .unwrap();
    device
}

/// The most recent time this command was sent, if it was.
fn last(said: &Arc<Mutex<Vec<(String, Args)>>>, cmd: &str) -> Option<Args> {
    said.lock()
        .unwrap()
        .iter()
        .rev()
        .find(|(name, _)| name == cmd)
        .map(|(_, args)| args.clone())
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
    let started =
        h.rt.media_play(&[h.kitchen, h.living], source())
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
    let started =
        h.rt.media_play(&[h.kitchen, h.study], source())
            .expect("the kitchen can still play");
    assert_eq!(started.rooms, vec![h.kitchen]);
    assert_eq!(started.problems.len(), 1);
    assert!(
        started.problems[0].contains("Study"),
        "{:?}",
        started.problems
    );
}

#[test]
fn asking_for_a_room_with_no_output_at_all_is_an_error_not_a_silent_success() {
    let mut h = house();
    assert!(h.rt.media_play(&[h.study], source()).is_err());
}

#[test]
fn a_music_assistant_only_output_never_falls_back_to_direct_url_playback() {
    let said = Arc::new(Mutex::new(Vec::new()));
    let mut rt = Runtime::new(ProxyRegistry::bundled().unwrap());
    rt.load_driver(
        Manifest::parse(MUSIC_ASSISTANT_ONLY_OUTPUT).unwrap(),
        Arc::new(Speaker { said: said.clone() }),
    )
    .unwrap();
    let room = rt.project.add_room("living", "Living Room");
    let device = rt
        .add_device("test.ma_output", "Navigator Media Output")
        .unwrap();
    let binding = rt.project.binding_of(device, 1).unwrap();
    rt.project.assign(room, binding);
    let mut endpoint = Args::new();
    endpoint.insert("endpoint".into(), json!("http://navigator:9020"));
    rt.report_from_device(binding, "endpoint_changed", &endpoint)
        .unwrap();

    let error = rt.media_play(&[room], source()).unwrap_err();
    assert!(error.contains("nowhere to play media"), "{error}");
    assert!(plays(&said).is_empty());
}

#[test]
fn a_room_can_only_be_listening_to_one_thing() {
    // Starting something in a room already playing takes it out of the old session rather than
    // stacking two. Which one the volume control means is a question worth never having.
    let mut h = house();
    let first = h.rt.media_play(&[h.kitchen, h.living], source()).unwrap();
    h.said.lock().unwrap().clear();

    let second =
        h.rt.media_play(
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
    let still =
        h.rt.media_session_of(h.living)
            .expect("living room plays on");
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
    assert_eq!(
        told[0].get("url"),
        Some(&json!("http://music/ok-computer.flac"))
    );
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
        h.said
            .lock()
            .unwrap()
            .iter()
            .filter(|(c, _)| c == "pause")
            .count(),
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
    h.rt.report_from_device(binding, "endpoint_changed", &a)
        .unwrap();

    assert!(h.rt.media_outputs_in(h.kitchen).is_empty());
    assert!(h.rt.media_play(&[h.kitchen], source()).is_err());
}

#[test]
fn project_media_outputs_are_the_only_music_assistant_outputs() {
    let mut h = house();
    add_music_assistant(&mut h.rt);
    h.said.lock().unwrap().clear();

    h.rt.publish_services();
    let told: Vec<Args> = h
        .said
        .lock()
        .unwrap()
        .iter()
        .filter(|(cmd, _)| cmd == "set_services")
        .map(|(_, args)| args.clone())
        .collect();
    assert_eq!(told.len(), 2, "both outputs should have been told");
    for args in &told {
        assert_eq!(args.get("services"), Some(&json!("music_assistant")));
        let configuration: Value =
            serde_json::from_str(args.get("configuration").and_then(Value::as_str).unwrap())
                .unwrap();
        assert_eq!(
            configuration["music_assistant"]["server"],
            "mass.local:8927"
        );
    }
    let names: Vec<&str> = told
        .iter()
        .filter_map(|a| a.get("name").and_then(Value::as_str))
        .collect();
    assert_eq!(names, vec!["Kitchen", "Living Room"]);

    let sync = last(&h.said, "sync_outputs").expect("service gets full project state");
    let routes: Value = serde_json::from_str(sync["outputs"].as_str().unwrap()).unwrap();
    assert_eq!(routes.as_array().unwrap().len(), 2);
    assert!(routes.as_array().unwrap().iter().all(|route| {
        route["player_id"]
            .as_str()
            .unwrap()
            .starts_with("juno-output-")
    }));
}

#[test]
fn a_disabled_output_is_removed_from_music_assistant_but_voice_can_remain() {
    let mut h = house();
    add_music_assistant(&mut h.rt);
    h.rt.publish_services();
    h.said.lock().unwrap().clear();

    let binding = h.rt.media_outputs_in(h.kitchen)[0];
    let mut endpoint = Args::new();
    endpoint.insert("endpoint".into(), json!(""));
    h.rt.report_from_device(binding, "endpoint_changed", &endpoint)
        .unwrap();
    h.rt.publish_services();
    let sync = last(&h.said, "sync_outputs").unwrap();
    let routes: Value = serde_json::from_str(sync["outputs"].as_str().unwrap()).unwrap();
    assert_eq!(routes.as_array().unwrap().len(), 1);
    assert_eq!(last(&h.said, "set_services").unwrap()["services"], "");
}

#[test]
fn an_output_is_told_once_and_then_only_when_something_changes() {
    // It runs on every housekeeping tick — twenty times a second — so anything but "only on a
    // change" would be an HTTP request per output per tick, for ever.
    let mut h = house();
    add_music_assistant(&mut h.rt);
    h.rt.publish_services();
    h.said.lock().unwrap().clear();

    h.rt.publish_services();
    h.rt.publish_services();
    assert!(last(&h.said, "set_services").is_none(), "nothing changed");

    h.rt.project
        .rooms
        .iter_mut()
        .find(|room| room.id == h.kitchen)
        .unwrap()
        .title = "Galley".into();
    h.rt.publish_services();
    assert!(
        last(&h.said, "set_services").is_some(),
        "a room rename changes the endpoint and service configuration"
    );
}

#[test]
fn a_house_with_no_services_takes_them_all_away() {
    // Removing the coordinator stops Sendspin without affecting the navigator's voice endpoint.
    let mut h = house();
    let service = add_music_assistant(&mut h.rt);
    h.rt.publish_services();
    h.said.lock().unwrap().clear();

    h.rt.project.devices.retain(|d| d.id != service);
    h.rt.project.bindings.retain(|b| b.device != service);
    h.rt.publish_services();
    assert_eq!(
        last(&h.said, "set_services").and_then(|a| a.get("services").cloned()),
        Some(json!(""))
    );
}

#[test]
fn music_sessions_are_owned_by_music_assistant_not_endpoint_players() {
    let mut h = house();
    add_music_assistant(&mut h.rt);
    h.rt.publish_services();
    h.said.lock().unwrap().clear();

    let started = h.rt.media_play(&[h.kitchen, h.living], source()).unwrap();
    assert!(started.problems.is_empty());
    let plays = plays(&h.said);
    assert_eq!(
        plays.len(),
        1,
        "one service queue command, not one URL per Pi"
    );
    let outputs: Value = serde_json::from_str(plays[0]["outputs"].as_str().unwrap()).unwrap();
    assert_eq!(outputs.as_array().unwrap().len(), 2);

    h.said.lock().unwrap().clear();
    h.rt.media_transport(started.session, "pause").unwrap();
    let pause = last(&h.said, "pause").unwrap();
    assert!(
        pause["leader"]
            .as_str()
            .unwrap()
            .starts_with("juno-output-")
    );

    h.said.lock().unwrap().clear();
    h.rt.media_leave(h.kitchen);
    let leave = last(&h.said, "leave").unwrap();
    let remaining: Value = serde_json::from_str(leave["remaining"].as_str().unwrap()).unwrap();
    assert_eq!(remaining.as_array().unwrap().len(), 1);
}

#[test]
fn a_phone_taking_the_speakers_takes_the_room_out_of_its_session() {
    // A pushed service does not ask. Core would otherwise go on listing a session that is not
    // audible, and pausing it would pause an mpv that stopped playing ten minutes ago.
    let mut h = house();
    h.rt.media_play(&[h.kitchen, h.living], source()).unwrap();
    let binding = h.rt.media_outputs_in(h.kitchen)[0];
    h.said.lock().unwrap().clear();

    let mut a = Args::new();
    a.insert("url".into(), json!("spotify:track:x"));
    a.insert("source".into(), json!("spotify"));
    h.rt.report_from_device(binding, "now_playing_changed", &a)
        .unwrap();
    h.rt.publish_services();

    assert!(
        h.rt.media_session_of(h.kitchen).is_none(),
        "the kitchen was taken"
    );
    assert!(
        h.rt.media_session_of(h.living).is_some(),
        "the living room plays on"
    );
    // Not stopped: what is playing there is somebody's phone, and only the house's claim on the
    // room is given up.
    assert!(last(&h.said, "stop").is_none());
}

#[test]
fn a_pause_does_not_evict_a_room_from_its_own_session() {
    // An output reports an empty source between tracks and while paused. Evicting on that would
    // take a room out of its own session every time somebody pressed pause.
    let mut h = house();
    let started = h.rt.media_play(&[h.kitchen], source()).unwrap();
    let binding = h.rt.media_outputs_in(h.kitchen)[0];

    let mut a = Args::new();
    a.insert("url".into(), json!(""));
    a.insert("source".into(), json!(""));
    h.rt.report_from_device(binding, "now_playing_changed", &a)
        .unwrap();
    h.rt.publish_services();

    assert_eq!(
        h.rt.media_session_of(h.kitchen).map(|s| s.id),
        Some(started.session)
    );
}

#[test]
fn nothing_to_play_is_refused_rather_than_sent() {
    let mut h = house();
    assert!(h.rt.media_play(&[h.kitchen], Source::default()).is_err());
    assert!(plays(&h.said).is_empty());
}
