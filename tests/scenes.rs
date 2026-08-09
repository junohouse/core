//! Named arrangements of a room.
//!
//! The thing `all_lights_on` cannot say. One level for every light is not what anybody means by
//! an evening — the lamp is warm and low, the downlights are off, and that difference is the
//! whole content of a scene. These check that the difference survives being saved and put back.

mod common;

use driver_sdk::proxy::ProxyRegistry;
use junod::driver::Args;
use junod::runtime::Runtime;
use serde_json::json;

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
    rt.command(binding, command, &args).expect("the light obeys");
}

/// The point of the whole thing: two lights at different levels, kept and put back.
///
/// A room command could not express this and never will — `all_lights_on` takes one level, and
/// one level is what a scene exists to escape.
#[test]
fn a_scene_remembers_each_light_separately() {
    let (mut rt, lounge, lamp, downlight) = house();
    set(&mut rt, lamp, "set_level", Args::from([("level".into(), json!(40))]));
    set(&mut rt, downlight, "on", Args::new());

    let scene = rt.capture_scene(&[lounge], "Relax").expect("captures");

    // Somebody wrecks it.
    set(&mut rt, lamp, "set_level", Args::from([("level".into(), json!(100))]));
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
    set(&mut rt, lamp, "set_level", Args::from([("level".into(), json!(55))]));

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
    set(&mut rt, lamp, "set_level", Args::from([("level".into(), json!(30))]));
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
    set(&mut rt, lamp, "set_level", Args::from([("level".into(), json!(25))]));
    rt.capture_scene(&[lounge], "Relax").expect("captures");
    set(&mut rt, lamp, "set_level", Args::from([("level".into(), json!(90))]));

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
    set(&mut rt, lamp, "set_level", Args::from([("level".into(), json!(25))]));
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
    set(&mut rt, lamp, "set_level", Args::from([("level".into(), json!(20))]));
    let first = rt.capture_scene(&[lounge], "Relax").expect("captures");
    set(&mut rt, lamp, "set_level", Args::from([("level".into(), json!(60))]));
    let second = rt.capture_scene(&[lounge], "Relax").expect("captures again");

    assert_eq!(first, second, "the same scene, brought up to date");
    assert_eq!(rt.project.scenes.len(), 1);

    set(&mut rt, lamp, "set_level", Args::from([("level".into(), json!(5))]));
    rt.activate_scene(second);
    assert_eq!(level(&rt, lamp), 60, "and it is the newer arrangement");
}

/// A scene of no room is reachable from every room, because "bedtime" said in the kitchen means
/// what it means in the hall.
#[test]
fn a_house_wide_scene_is_reachable_from_any_room() {
    let (mut rt, lounge, lamp, _) = house();
    let study = rt.project.add_room("study", "Study");
    set(&mut rt, lamp, "set_level", Args::from([("level".into(), json!(15))]));
    rt.capture_scene(&[], "Bedtime").expect("captures the house");
    set(&mut rt, lamp, "set_level", Args::from([("level".into(), json!(80))]));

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
    let device = rt.add_device("juno.virtual.light", "Kitchen Lamp").expect("adds");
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

    set(&mut rt, lamp, "set_level", Args::from([("level".into(), json!(30))]));
    set(&mut rt, kitchen_lamp, "set_level", Args::from([("level".into(), json!(70))]));

    // Saved from the lounge alone.
    let scene = rt.capture_scene(&[lounge], "Evening").expect("captures");
    let saved = rt.project.scene(scene).expect("saved");
    assert_eq!(saved.rooms.len(), 2, "it covers the space, not the room: {:?}", saved.rooms);
    assert!(saved.steps.iter().any(|s| s.binding == kitchen_lamp),
            "the kitchen lamp is part of what somebody was looking at");

    // And it is offered from either side of the archway.
    set(&mut rt, kitchen_lamp, "set_level", Args::from([("level".into(), json!(5))]));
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
    let device = rt.add_device("juno.virtual.light", "Desk Lamp").expect("adds");
    let desk = rt.project.bindings_of(device).map(|b| b.id).next().unwrap();
    rt.project.assign(study, desk);

    set(&mut rt, lamp, "set_level", Args::from([("level".into(), json!(20))]));
    set(&mut rt, desk, "set_level", Args::from([("level".into(), json!(80))]));

    let scene = rt.capture_scene(&[lounge, study], "Working").expect("captures");
    assert_eq!(rt.project.scene(scene).expect("saved").rooms, vec![lounge, study]);

    set(&mut rt, desk, "set_level", Args::from([("level".into(), json!(1))]));
    let args = Args::from([("name".to_string(), json!("Working"))]);
    rt.room_command(lounge, "activate_scene", &args).expect("offered here");
    assert_eq!(level(&rt, desk), 80, "and it reaches the other room");
}

/// A scene survives a save and a reload, because it lives in the project.
#[test]
fn a_scene_is_kept_across_a_restart() {
    let (mut rt, lounge, lamp, _) = house();
    set(&mut rt, lamp, "set_level", Args::from([("level".into(), json!(35))]));
    rt.capture_scene(&[lounge], "Relax").expect("captures");

    let doc = serde_json::to_string(&rt.project).expect("the project serialises");
    let back: junod::house::project::Project =
        serde_json::from_str(&doc).expect("and comes back");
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
