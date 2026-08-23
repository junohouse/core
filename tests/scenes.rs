//! Named arrangements of a room.
//!
//! The thing `all_lights_on` cannot say. One level for every light is not what anybody means by
//! an evening — the lamp is warm and low, the downlights are off, and that difference is the
//! whole content of a scene. These check that the difference survives being saved and put back.

mod common;

use driver_sdk::proxy::ProxyRegistry;
use junod::driver::Args;
use junod::runtime::Runtime;
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;

/// A light that dims and tunes, and one that only switches — the asymmetry a capture has to cope
/// with. "Downlights off" is a real part of a scene, and a switch has no level to remember.
const PLAIN: &str = r#"
[driver]
id = "test.plain"
name = "Plain light"
version = "1.0.0"
runtime = "builtin"

[[proxy]]
id = 1
type = "light"
primary = true
capabilities = { dimmer = false }
"#;

fn house() -> (Runtime, u32, u32, u32) {
    let mut rt = Runtime::new(ProxyRegistry::bundled().expect("bundled proxies load"));
    junod::demo::load(&mut rt).expect("virtual drivers load");
    let contract = rt.proxies.get("light").expect("a light contract").clone();
    rt.load_driver(
        junod::driver::manifest::Manifest::parse(PLAIN).expect("parses"),
        std::sync::Arc::new(junod::driver::dummy::Dummy::new(
            "Plain light".into(),
            contract,
            1,
        )),
    )
    .expect("the plain light loads");

    let lounge = rt.project.add_room("lounge", "Lounge");
    let mut add = |driver: &str, name: &str| {
        let device = rt.add_device(driver, name).expect("adds");
        let binding = rt
            .project
            .bindings_of(device)
            .map(|b| b.id)
            .next()
            .expect("one binding");
        rt.project.assign(lounge, binding);
        binding
    };
    let lamp = add("juno.virtual.light", "Lamp");
    let downlight = add("test.plain", "Downlight");
    (rt, lounge, lamp, downlight)
}

fn level(rt: &Runtime, binding: u32) -> u64 {
    rt.state_of(binding)
        .and_then(|s| s.get("level").cloned())
        .and_then(|v| v.as_u64())
        .unwrap_or(0)
}

fn set(rt: &mut Runtime, binding: u32, command: &str, args: Args) {
    rt.command(binding, command, &args)
        .expect("the light obeys");
}

/// The point of the whole thing: two lights at different levels, kept and put back.
///
/// A room command could not express this and never will — `all_lights_on` takes one level, and
/// one level is what a scene exists to escape.
#[test]
fn a_scene_remembers_each_light_separately() {
    let (mut rt, lounge, lamp, downlight) = house();
    set(
        &mut rt,
        lamp,
        "set_level",
        Args::from([("level".into(), json!(40))]),
    );
    set(&mut rt, downlight, "on", Args::new());

    let scene = rt.capture_scene(&[lounge], "Relax").expect("captures");

    // Somebody wrecks it.
    set(
        &mut rt,
        lamp,
        "set_level",
        Args::from([("level".into(), json!(100))]),
    );
    set(&mut rt, downlight, "off", Args::new());
    assert_eq!(level(&rt, lamp), 100);

    let outcome = rt.activate_scene(scene);
    assert!(outcome.problems.is_empty(), "{:?}", outcome.problems);
    assert_eq!(level(&rt, lamp), 40, "the lamp came back to where it was");
    assert!(level(&rt, downlight) > 0, "and the downlight came back on");
}

/// Capture reads the contract, not a table of device classes.
///
/// A dimmer contributes `set_level`; a switch has no level and contributes `on`/`off` — which
/// falls out of the capability gate without anything here knowing what a downlight is.
#[test]
fn capture_asks_each_light_only_for_what_it_can_do() {
    let (mut rt, lounge, lamp, _downlight) = house();
    set(
        &mut rt,
        lamp,
        "set_level",
        Args::from([("level".into(), json!(55))]),
    );

    let scene = rt.capture_scene(&[lounge], "Evening").expect("captures");
    let steps = &rt.project.scene(scene).expect("saved").steps;

    let for_lamp: Vec<&str> = steps
        .iter()
        .filter(|s| s.binding == lamp)
        .map(|s| s.command.as_str())
        .collect();
    assert!(
        for_lamp.contains(&"set_level"),
        "a dimmer's level is the thing worth keeping, got {for_lamp:?}"
    );
    // `on`, `off` and `toggle` need no arguments, so "every argument satisfied" is trivially
    // true of all three at once. A scene that said turn on, turn off and toggle would be a
    // scene that did whatever the contract's ordering happened to decide.
    for bare in ["on", "off", "toggle"] {
        assert!(
            !for_lamp.contains(&bare),
            "`{bare}` takes no value and has no place in a scene: {for_lamp:?}"
        );
    }
}

/// `on` is `truthy_of = "level"` — core works it out. Capturing it would put a second opinion
/// about the same light into the scene, and the two would race on the way back out.
#[test]
fn capture_skips_state_core_derives_for_itself() {
    let (mut rt, lounge, lamp, _) = house();
    set(
        &mut rt,
        lamp,
        "set_level",
        Args::from([("level".into(), json!(30))]),
    );
    assert_eq!(
        rt.state_of(lamp).and_then(|s| s.get("on")).cloned(),
        Some(json!(true)),
        "the fixture has to actually have a derived key or this proves nothing",
    );

    let scene = rt.capture_scene(&[lounge], "Low").expect("captures");
    let steps = &rt.project.scene(scene).expect("saved").steps;
    assert!(
        steps.iter().all(|s| !s.args.contains_key("on")),
        "a derived key must not be captured: {steps:?}"
    );
}

/// A room command, which is how a keypad reaches one.
#[test]
fn a_room_activates_a_scene_by_name() {
    let (mut rt, lounge, lamp, _) = house();
    set(
        &mut rt,
        lamp,
        "set_level",
        Args::from([("level".into(), json!(25))]),
    );
    rt.capture_scene(&[lounge], "Relax").expect("captures");
    set(
        &mut rt,
        lamp,
        "set_level",
        Args::from([("level".into(), json!(90))]),
    );

    let args = Args::from([("name".to_string(), json!("relax"))]);
    let outcome = rt
        .room_command(lounge, "activate_scene", &args)
        .expect("the room knows it");
    assert!(outcome.problems.is_empty(), "{:?}", outcome.problems);
    assert_eq!(level(&rt, lamp), 25, "matched case-insensitively");
}

/// And one it does not have says what it does have, rather than failing blankly.
#[test]
fn a_room_asked_for_a_scene_it_does_not_have_says_which_it_has() {
    let (mut rt, lounge, lamp, _) = house();
    set(
        &mut rt,
        lamp,
        "set_level",
        Args::from([("level".into(), json!(25))]),
    );
    rt.capture_scene(&[lounge], "Relax").expect("captures");

    let args = Args::from([("name".to_string(), json!("Bedtime"))]);
    let e = rt
        .room_command(lounge, "activate_scene", &args)
        .expect_err("there is no Bedtime");
    assert!(e.contains("Relax"), "it should offer what there is: {e}");
}

/// Saving twice under one name is somebody adjusting the room, not asking for two scenes.
#[test]
fn saving_the_same_name_twice_replaces_it() {
    let (mut rt, lounge, lamp, _) = house();
    set(
        &mut rt,
        lamp,
        "set_level",
        Args::from([("level".into(), json!(20))]),
    );
    let first = rt.capture_scene(&[lounge], "Relax").expect("captures");
    set(
        &mut rt,
        lamp,
        "set_level",
        Args::from([("level".into(), json!(60))]),
    );
    let second = rt
        .capture_scene(&[lounge], "Relax")
        .expect("captures again");

    assert_eq!(first, second, "the same scene, brought up to date");
    assert_eq!(rt.project.scenes.len(), 1);

    set(
        &mut rt,
        lamp,
        "set_level",
        Args::from([("level".into(), json!(5))]),
    );
    rt.activate_scene(second);
    assert_eq!(level(&rt, lamp), 60, "and it is the newer arrangement");
}

/// A scene of no room is reachable from every room, because "bedtime" said in the kitchen means
/// what it means in the hall.
#[test]
fn a_house_wide_scene_is_reachable_from_any_room() {
    let (mut rt, lounge, lamp, _) = house();
    let study = rt.project.add_room("study", "Study");
    set(
        &mut rt,
        lamp,
        "set_level",
        Args::from([("level".into(), json!(15))]),
    );
    rt.capture_scene(&[], "Bedtime")
        .expect("captures the house");
    set(
        &mut rt,
        lamp,
        "set_level",
        Args::from([("level".into(), json!(80))]),
    );

    let args = Args::from([("name".to_string(), json!("Bedtime"))]);
    rt.room_command(study, "activate_scene", &args)
        .expect("a house scene answers from anywhere");
    assert_eq!(level(&rt, lamp), 15);
    let _ = lounge;
}

/// A kitchen open to a dining room is one space, and a scene of it covers both.
///
/// The case the room tree gets wrong. Somebody standing where the two meet and saying "save this"
/// is looking at every light in front of them, and a scene that kept only the ones filed under the
/// room they happened to be standing in would be wrong in a way they would find out about later.
/// The plan already knows which rooms have no wall between them; this is the first thing to ask it.
#[test]
fn capturing_one_room_of_an_open_plan_captures_the_space() {
    use junod::floorplan::{Along, Cut, Opening, OpeningKind, PlanRoom, Shape};

    let (mut rt, lounge, lamp, _) = house();
    let kitchen = rt.project.add_room("kitchen", "Kitchen");
    let device = rt
        .add_device("juno.virtual.light", "Kitchen Lamp")
        .expect("adds");
    let kitchen_lamp = rt.project.bindings_of(device).map(|b| b.id).next().unwrap();
    rt.project.assign(kitchen, kitchen_lamp);

    // Two rooms meeting at x = 4, joined by an archway rather than a door.
    let drawn = |id: &str, x: f64, room_id: u32| PlanRoom {
        id: id.into(),
        name: id.into(),
        shape: Shape::Rect,
        x,
        y: 0.0,
        w: 4.0,
        h: 4.0,
        cut: Cut { w: 0.5, h: 0.5 },
        turn: 0,
        room_id: Some(room_id),
    };
    // On the ground floor, which is the one a fresh plan comes with. A bungalow, and the open
    // space this proves is a space on one floor — an archway between two storeys is not a thing.
    let ground = &mut rt.project.floorplan.storeys[0];
    ground.rooms = vec![drawn("lounge", 0.0, lounge), drawn("kitchen", 4.0, kitchen)];
    ground.openings = vec![Opening {
        id: "arch".into(),
        // Not a door. A door is shut, and a shut door is a wall as far as one space goes.
        kind: OpeningKind::Archway,
        x: 4.0,
        y: 2.0,
        width: 2.4,
        along: Along::V,
        height: 0.0,
    }];
    assert_eq!(
        rt.project.floorplan.open_spaces().len(),
        1,
        "the fixture has to actually draw one space or this proves nothing",
    );

    set(
        &mut rt,
        lamp,
        "set_level",
        Args::from([("level".into(), json!(30))]),
    );
    set(
        &mut rt,
        kitchen_lamp,
        "set_level",
        Args::from([("level".into(), json!(70))]),
    );

    // Saved from the lounge alone.
    let scene = rt.capture_scene(&[lounge], "Evening").expect("captures");
    let saved = rt.project.scene(scene).expect("saved");
    assert_eq!(
        saved.rooms.len(),
        2,
        "it covers the space, not the room: {:?}",
        saved.rooms
    );
    assert!(
        saved.steps.iter().any(|s| s.binding == kitchen_lamp),
        "the kitchen lamp is part of what somebody was looking at"
    );

    // And it is offered from either side of the archway.
    set(
        &mut rt,
        kitchen_lamp,
        "set_level",
        Args::from([("level".into(), json!(5))]),
    );
    let args = Args::from([("name".to_string(), json!("Evening"))]);
    rt.room_command(kitchen, "activate_scene", &args)
        .expect("the kitchen knows a scene of its own space");
    assert_eq!(level(&rt, kitchen_lamp), 70);
}

/// A scene can be told which rooms outright, for a grouping no wall agrees with.
#[test]
fn a_scene_can_be_given_several_rooms() {
    let (mut rt, lounge, lamp, _) = house();
    let study = rt.project.add_room("study", "Study");
    let device = rt
        .add_device("juno.virtual.light", "Desk Lamp")
        .expect("adds");
    let desk = rt.project.bindings_of(device).map(|b| b.id).next().unwrap();
    rt.project.assign(study, desk);

    set(
        &mut rt,
        lamp,
        "set_level",
        Args::from([("level".into(), json!(20))]),
    );
    set(
        &mut rt,
        desk,
        "set_level",
        Args::from([("level".into(), json!(80))]),
    );

    let scene = rt
        .capture_scene(&[lounge, study], "Working")
        .expect("captures");
    assert_eq!(
        rt.project.scene(scene).expect("saved").rooms,
        vec![lounge, study]
    );

    set(
        &mut rt,
        desk,
        "set_level",
        Args::from([("level".into(), json!(1))]),
    );
    let args = Args::from([("name".to_string(), json!("Working"))]);
    rt.room_command(lounge, "activate_scene", &args)
        .expect("offered here");
    assert_eq!(level(&rt, desk), 80, "and it reaches the other room");
}

/// A scene survives a save and a reload, because it lives in the project.
#[test]
fn a_scene_is_kept_across_a_restart() {
    let (mut rt, lounge, lamp, _) = house();
    set(
        &mut rt,
        lamp,
        "set_level",
        Args::from([("level".into(), json!(35))]),
    );
    rt.capture_scene(&[lounge], "Relax").expect("captures");

    let doc = serde_json::to_string(&rt.project).expect("the project serializes");
    let back: junod::house::project::Project = serde_json::from_str(&doc).expect("and comes back");
    assert_eq!(back.scenes.len(), 1);
    assert_eq!(back.scenes[0].title, "Relax");
    assert!(!back.scenes[0].steps.is_empty());
}

/// A project written before scenes existed loads with none, which is the whole of the migration.
#[test]
fn a_project_from_before_scenes_still_loads() {
    let old = json!({ "devices": [], "bindings": [], "rooms": [] });
    let project: junod::house::project::Project =
        serde_json::from_value(old).expect("an older project still loads");
    assert!(project.scenes.is_empty());
}

/// Capturing a room where nothing has reported anything is refused rather than saved empty.
#[test]
fn capturing_a_silent_room_is_refused() {
    let mut rt = Runtime::new(ProxyRegistry::bundled().expect("bundled proxies load"));
    junod::demo::load(&mut rt).expect("virtual drivers load");
    let empty = rt.project.add_room("spare", "Spare Room");
    assert!(rt.capture_scene(&[empty], "Nothing").is_err());
}

// -- written, not captured ------------------------------------------------------------------
//
// `POST /scene` over a real socket, because the interesting half of it is the refusals and they
// are not in `put_scene`: whether a binding exists and whether its resolved contract takes the
// command are questions only the runtime can answer, and this is an unauthenticated LAN service
// where the body is whatever a browser felt like sending. A scene stored with a step no device
// can take is a keypad button that fails silently for a year.

fn start(rt: Runtime) -> u16 {
    let port = TcpListener::bind("127.0.0.1:0")
        .expect("a free port")
        .local_addr()
        .unwrap()
        .port();
    let rt = Arc::new(Mutex::new(rt));
    std::thread::spawn(move || {
        let _ = junod::api::serve_with(rt, &format!("127.0.0.1:{port}"), None);
    });
    for _ in 0..100 {
        if TcpStream::connect(("127.0.0.1", port)).is_ok() {
            return port;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    panic!("core never came up on {port}");
}

fn request(port: u16, method: &str, path: &str, body: Option<&str>) -> Value {
    let mut sock = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    let payload = body.unwrap_or("");
    write!(
        sock,
        "{method} {path} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{payload}",
        payload.len()
    )
    .expect("write");
    let mut raw = String::new();
    sock.read_to_string(&mut raw).expect("read");
    let body = raw.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("");
    serde_json::from_str(body)
        .unwrap_or_else(|e| panic!("{method} {path} sent non-JSON: {e}\n{raw}"))
}

fn post_scene(port: u16, body: Value) -> Value {
    request(port, "POST", "/scene", Some(&body.to_string()))
}

/// Every scene the configurator would draw, read back the way it reads it.
fn saved_scenes(port: u16) -> Vec<Value> {
    request(port, "GET", "/project", None)["scenes"]
        .as_array()
        .expect("/project always carries a scene list")
        .clone()
}

/// The drawing board's half: nothing is switched on, and a scene comes out of it anyway.
///
/// This is the endpoint gap the plan closed — every other way into `put_scene` is a capture of
/// what a room is already doing, and there is no way to arrive at "the downlights are off" by
/// standing in the room unless you first turn the downlights off.
#[test]
fn a_scene_can_be_written_rather_than_captured() {
    let (rt, lounge, lamp, downlight) = house();
    let port = start(rt);

    let answer = post_scene(
        port,
        json!({
            "title": "Reading",
            "rooms": [lounge],
            "steps": [
                { "binding": lamp, "command": "set_level", "args": { "level": 35 } },
                // Off alone, not `set_level: 0` and not beside an `on` — the two composer rules
                // on `SceneStep`. Nothing here enforces them; this is the shape they produce.
                { "binding": downlight, "command": "off" },
            ],
        }),
    );
    assert_eq!(answer["ok"], json!(true), "{answer}");

    let scenes = saved_scenes(port);
    assert_eq!(scenes.len(), 1, "{scenes:?}");
    assert_eq!(scenes[0]["title"], json!("Reading"));
    assert_eq!(scenes[0]["rooms"], json!([lounge]));
    assert_eq!(
        scenes[0]["steps"],
        json!([
            { "binding": lamp, "command": "set_level", "args": { "level": 35 } },
            { "binding": downlight, "command": "off", "args": {} },
        ]),
        "the steps come back as they were written",
    );
}

/// An editor names the exact scene it has open. Renaming must keep its identity so keypad and
/// automation references do not point at a stale copy under the old title.
#[test]
fn a_written_scene_can_be_renamed_and_edited_by_id() {
    let (rt, lounge, lamp, _) = house();
    let port = start(rt);
    let first = post_scene(
        port,
        json!({
            "title": "Reading", "rooms": [lounge],
            "steps": [{ "binding": lamp, "command": "set_level", "args": { "level": 35 } }],
        }),
    );
    let id = first["scene"].as_u64().expect("the saved scene id");
    let edited = post_scene(
        port,
        json!({
            "id": id, "title": "Late Reading", "rooms": [lounge],
            "steps": [{ "binding": lamp, "command": "set_level", "args": { "level": 18 } }],
        }),
    );
    assert_eq!(
        edited["scene"],
        json!(id),
        "the stable id is preserved: {edited}"
    );
    let scenes = saved_scenes(port);
    assert_eq!(
        scenes.len(),
        1,
        "rename did not leave an old copy: {scenes:?}"
    );
    assert_eq!(scenes[0]["title"], "Late Reading");
    assert_eq!(scenes[0]["steps"][0]["args"]["level"], 18);
}

/// A Hue import is a borrowed handle, not a writable copy. Both mutation doors enforce that
/// boundary, even when a caller bypasses the editor and posts directly to Core.
#[test]
fn a_borrowed_scene_cannot_be_edited_or_deleted() {
    let (mut rt, lounge, lamp, _) = house();
    let device = rt.project.binding(lamp).expect("lamp binding").device;
    let id = rt.project.put_borrowed_scene(
        "Hue Relax",
        vec![lounge],
        vec![junod::house::scene::SceneStep {
            binding: lamp,
            command: "set_level".into(),
            args: Args::from([("level".into(), json!(35))]),
        }],
        junod::house::scene::BorrowedScene {
            controller: device,
            resource: "hue-scene-relax".into(),
            dynamic_palette: true,
        },
    );
    let port = start(rt);

    let edited = post_scene(
        port,
        json!({
            "id": id, "title": "Overwrite Hue", "rooms": [lounge],
            "steps": [{ "binding": lamp, "command": "set_level", "args": { "level": 90 } }],
        }),
    );
    assert!(edited["error"].as_str().unwrap().contains("read-only"));

    let removed = request(
        port,
        "POST",
        "/scene/remove",
        Some(&json!({ "scene": id }).to_string()),
    );
    assert!(
        removed["error"]
            .as_str()
            .unwrap()
            .contains("cannot be deleted")
    );

    let scenes = saved_scenes(port);
    assert_eq!(scenes.len(), 1);
    assert_eq!(scenes[0]["authority"], "borrowed");
    assert_eq!(scenes[0]["borrowed"]["resource"], "hue-scene-relax");
}

/// Preview and bridge translation are both read-only views over the Core scene. A direct light
/// remains a command target today; bridge children are grouped under their physical controller
/// for a future native-scene publisher.
#[test]
fn scene_preview_and_deployment_plan_do_not_activate_it() {
    let (rt, lounge, lamp, _) = house();
    let before = level(&rt, lamp);
    let port = start(rt);
    let saved = post_scene(
        port,
        json!({
            "title": "Preview", "rooms": [lounge],
            "steps": [{ "binding": lamp, "command": "set_level", "args": { "level": 27 } }],
        }),
    );
    let id = saved["scene"].as_u64().unwrap();
    let preview = request(
        port,
        "POST",
        "/scene/preview",
        Some(&json!({"scene": id}).to_string()),
    );
    assert_eq!(preview["ok"], true, "{preview}");
    assert_eq!(preview["bridge_writes"], false);
    assert_eq!(preview["deployment"]["write_mode"], "plan_only");
    assert_eq!(
        preview["deployment"]["targets"][0]["strategy"],
        "device_commands"
    );
    assert_eq!(preview["preview"]["ok"], true);
    // The HTTP server owns the runtime now, so its project feed is the observable proof no
    // command was sent: the live binding state remains where it began.
    let project = request(port, "GET", "/project", None);
    let state = project["devices"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|device| device["bindings"].as_array().into_iter().flatten())
        .find(|binding| binding["id"] == lamp)
        .unwrap();
    let current = state["values"]["level"].as_u64().unwrap_or(0);
    assert_eq!(current, before);
}

/// The ordering bug, from the outside. Two rooms clicked in the other order is the same scene.
///
/// `put_scene` matches on exact vector equality, and the drawing board's room list is whatever
/// order somebody clicked in. Unsorted, saving over your own scene by re-clicking the rooms the
/// other way round leaves the house with two "Evening"s and no way to say which a keypad reaches.
#[test]
fn writing_one_scene_with_its_rooms_the_other_way_round_does_not_make_a_second() {
    let (mut rt, lounge, lamp, _) = house();
    let study = rt.project.add_room("study", "Study");
    let device = rt
        .add_device("juno.virtual.light", "Desk Lamp")
        .expect("adds");
    let desk = rt.project.bindings_of(device).map(|b| b.id).next().unwrap();
    rt.project.assign(study, desk);
    let port = start(rt);

    let written = |rooms: Value, level: u64| {
        json!({
            "title": "Evening",
            "rooms": rooms,
            "steps": [{ "binding": lamp, "command": "set_level", "args": { "level": level } }],
        })
    };
    assert_eq!(
        post_scene(port, written(json!([lounge, study]), 30))["ok"],
        json!(true)
    );
    assert_eq!(
        post_scene(port, written(json!([study, lounge]), 60))["ok"],
        json!(true)
    );

    let scenes = saved_scenes(port);
    assert_eq!(scenes.len(), 1, "one scene, brought up to date: {scenes:?}");
    assert_eq!(
        scenes[0]["rooms"],
        json!([lounge, study]),
        "and in a settled order"
    );
    assert_eq!(
        scenes[0]["steps"][0]["args"]["level"],
        json!(60),
        "the newer arrangement"
    );
}

/// A binding id nobody issued is refused, and nothing is stored.
///
/// The id comes off a page that may have been open since before a device was removed. Storing it
/// would be a step that fails every activation from now on, reported nowhere anybody is looking.
#[test]
fn a_scene_naming_a_binding_that_does_not_exist_is_refused() {
    let (rt, lounge, _, _) = house();
    let port = start(rt);

    let answer = post_scene(
        port,
        json!({
            "title": "Ghost",
            "rooms": [lounge],
            "steps": [{ "binding": 9999, "command": "on" }],
        }),
    );
    assert!(answer.get("error").is_some(), "{answer}");
    assert!(saved_scenes(port).is_empty(), "and nothing was written");
}

/// A command the resolved contract does not carry is refused — capability, not device class.
///
/// The plain light declares `dimmer = false`, so `set_level` is not in its contract at all. A
/// composer offering a slider for every fixture in the room is exactly how this arrives.
#[test]
fn a_scene_asking_a_fixture_for_something_it_cannot_do_is_refused() {
    let (rt, lounge, _, downlight) = house();
    let port = start(rt);

    let answer = post_scene(
        port,
        json!({
            "title": "Dimmed",
            "rooms": [lounge],
            "steps": [{ "binding": downlight, "command": "set_level", "args": { "level": 40 } }],
        }),
    );
    assert!(
        answer.get("error").is_some(),
        "a switch has no level: {answer}"
    );
    assert!(saved_scenes(port).is_empty());
}

/// A scene with no steps is a name on a keypad that does nothing when pressed.
#[test]
fn a_scene_with_no_steps_is_refused() {
    let (rt, lounge, _, _) = house();
    let port = start(rt);

    let answer = post_scene(
        port,
        json!({ "title": "Nothing", "rooms": [lounge], "steps": [] }),
    );
    assert!(answer.get("error").is_some(), "{answer}");
    assert!(saved_scenes(port).is_empty());
}

/// Arguments are checked on the way in, not only on the way out.
///
/// `supports` answers "is there such a command" and nothing about what it is being handed, so
/// without the contract's own validator a step out of range — or missing the argument it cannot
/// work without, or carrying one nobody declared — is stored for good and refused by the same
/// contract on every activation from then on. Nothing surfaces that: a keypad, a rule and a voice
/// command all drop the `problems` list.
#[test]
fn a_step_the_contract_would_refuse_on_the_way_out_is_refused_on_the_way_in() {
    let (rt, lounge, lamp, _) = house();
    let port = start(rt);

    let written = |args: Value| {
        json!({
            "title": "Impossible",
            "rooms": [lounge],
            "steps": [{ "binding": lamp, "command": "set_level", "args": args }],
        })
    };
    for args in [
        json!({}),                          // `level` is required
        json!({ "level": 999 }),            // and bounded 0..=100
        json!({ "level": "banana" }),       // and a number
        json!({ "level": 10, "bogus": 1 }), // and the only one there is
    ] {
        let answer = post_scene(port, written(args.clone()));
        assert!(
            answer.get("error").is_some(),
            "{args} was accepted: {answer}"
        );
    }
    assert!(
        saved_scenes(port).is_empty(),
        "and none of them was written"
    );

    // The same command with arguments the contract does take still goes through, so the check is
    // refusing the arguments rather than the route.
    assert_eq!(
        post_scene(port, written(json!({ "level": 40 })))["ok"],
        json!(true)
    );
    assert_eq!(saved_scenes(port).len(), 1);
}

/// The same name saved twice while the composition grew is one scene, not two.
///
/// Nobody types the room list. On the drawing board it is derived from which fixtures were
/// touched, so setting a lamp, saving "Evening", then setting a second lamp in the next room and
/// saving "Evening" again is the ordinary way to arrive at two different sets — and left as two
/// scenes both are offered in the lounge with no way to tell them apart.
#[test]
fn saving_the_same_name_over_a_wider_set_of_rooms_replaces_it() {
    let (mut rt, lounge, lamp, _) = house();
    let study = rt.project.add_room("study", "Study");
    let device = rt
        .add_device("juno.virtual.light", "Desk Lamp")
        .expect("adds");
    let desk = rt.project.bindings_of(device).map(|b| b.id).next().unwrap();
    rt.project.assign(study, desk);
    let port = start(rt);

    let written =
        |rooms: Value, steps: Value| json!({ "title": "Evening", "rooms": rooms, "steps": steps });
    let one = json!([{ "binding": lamp, "command": "set_level", "args": { "level": 30 } }]);
    let two = json!([
        { "binding": lamp, "command": "set_level", "args": { "level": 30 } },
        { "binding": desk, "command": "set_level", "args": { "level": 15 } },
    ]);
    assert_eq!(
        post_scene(port, written(json!([lounge]), one))["ok"],
        json!(true)
    );
    assert_eq!(
        post_scene(port, written(json!([lounge, study]), two))["ok"],
        json!(true)
    );

    let scenes = saved_scenes(port);
    assert_eq!(scenes.len(), 1, "one scene, widened: {scenes:?}");
    assert_eq!(scenes[0]["rooms"], json!([lounge, study]));
    assert_eq!(scenes[0]["steps"].as_array().map(Vec::len), Some(2));
}

/// A scene stored before the room list was sorted is still the same scene.
///
/// `open_space_of` answers in plan order rather than id order, so an open-plan capture written
/// before that sort existed holds its rooms descending. Matched on the exact vector it would never
/// be found again, and the first re-save would mint the second scene the sort exists to prevent.
#[test]
fn re_saving_a_scene_stored_before_the_rooms_were_sorted_replaces_it() {
    let (mut rt, lounge, lamp, _) = house();
    let study = rt.project.add_room("study", "Study");
    rt.project.scenes.push(junod::house::scene::Scene {
        id: 1,
        key: "evening".into(),
        title: "Evening".into(),
        rooms: vec![study, lounge],
        steps: Vec::new(),
        authority: Default::default(),
        borrowed: None,
        animation: Default::default(),
    });
    let port = start(rt);

    let answer = post_scene(
        port,
        json!({
            "title": "Evening",
            "rooms": [lounge, study],
            "steps": [{ "binding": lamp, "command": "set_level", "args": { "level": 30 } }],
        }),
    );
    assert_eq!(answer["ok"], json!(true), "{answer}");
    assert_eq!(
        answer["scene"],
        json!(1),
        "the one already there, not a new one"
    );

    let scenes = saved_scenes(port);
    assert_eq!(scenes.len(), 1, "{scenes:?}");
    assert_eq!(
        scenes[0]["rooms"],
        json!([lounge, study]),
        "and settled on the way through"
    );
}
