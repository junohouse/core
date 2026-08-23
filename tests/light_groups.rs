//! Lights controlled together.
//!
//! The three things a group has to get right, and each of them is a way it could quietly be
//! wrong instead: one command reaches every member, what the group *offers* is only what all of
//! them can do, and a member is still an ordinary device you can name on its own.

use driver_sdk::proxy::ProxyRegistry;
use junod::driver::{
    Args, BorrowedSceneSnapshot, BorrowedSceneStep, DriverModule, GroupDisposition,
    GroupMemberCalls, GroupOperation, GroupRequest, GroupResponse, HostCall, Instance,
    SceneOperation, SceneRecall, SceneRequest, SceneResponse,
};
use junod::house::automation::Automation;
use junod::runtime::Runtime;
use serde_json::json;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// A light that cannot dim. Every virtual light is a dimmer, and a group is only interesting
/// once its members disagree — this is the member that takes the slider away.
const PLAIN_LIGHT: &str = r#"
[driver]
id = "test.plain.light"
name = "Plain Light (test)"
manufacturer = "Test"
version = "1.0.0"
runtime = "builtin"

[[proxy]]
id = 1
type = "light"
primary = true
capabilities = { dimmer = false }
"#;

const GROUP_BRIDGE: &str = r#"
[driver]
id = "test.group.bridge"
name = "Native Group Bridge (test)"
manufacturer = "Test"
version = "1.0.0"
runtime = "builtin"
group_control = true
scene_control = true

[[proxy]]
id = 1
type = "bridge"
primary = true
capabilities = { child_driver = "test.group.light" }
"#;

const GROUP_LIGHT: &str = r#"
[driver]
id = "test.group.light"
name = "Native Group Light (test)"
manufacturer = "Test"
version = "1.0.0"
runtime = "builtin"
parent = "test.group.bridge"

[[proxy]]
id = 1
type = "light"
primary = true
capabilities = { dimmer = true }
"#;

#[derive(Clone)]
struct NativeGroupProvider {
    accept: Arc<AtomicBool>,
    calls: Arc<AtomicUsize>,
}

struct BorrowedSceneProvider;

impl DriverModule for BorrowedSceneProvider {
    fn on_command(
        &self,
        _inst: &mut Instance,
        _proxy: u32,
        _command: &str,
        _args: &Args,
    ) -> Vec<HostCall> {
        Vec::new()
    }

    fn on_bind(&self, _inst: &mut Instance) -> Vec<HostCall> {
        vec![HostCall::BorrowedScenes {
            scenes: vec![BorrowedSceneSnapshot {
                title: "Provider Relax".into(),
                resource: "provider-scene-relax".into(),
                dynamic_palette: true,
                steps: vec![BorrowedSceneStep {
                    properties: [("Remote id".into(), json!("light-one"))]
                        .into_iter()
                        .collect(),
                    proxy: 1,
                    command: "set_level".into(),
                    args: Args::from([("level".into(), json!(37))]),
                }],
            }],
        }]
    }
}

impl DriverModule for NativeGroupProvider {
    fn on_command(
        &self,
        _inst: &mut Instance,
        _proxy: u32,
        _cmd: &str,
        _args: &Args,
    ) -> Vec<HostCall> {
        Vec::new()
    }

    fn on_group(&self, _inst: &mut Instance, request: &GroupRequest) -> GroupResponse {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if !self.accept.load(Ordering::SeqCst) {
            return GroupResponse {
                disposition: GroupDisposition::Refused,
                problem: Some("test fallback".into()),
                ..Default::default()
            };
        }
        let GroupOperation::Command { args, .. } = &request.operation else {
            return GroupResponse {
                disposition: GroupDisposition::Handled,
                ..Default::default()
            };
        };
        let level = args.get("level").cloned().unwrap_or(json!(100));
        let members = request
            .members
            .iter()
            .map(|member| GroupMemberCalls {
                device: member.device,
                calls: vec![HostCall::notify(
                    member.proxy,
                    "level_changed",
                    Args::from([("level".into(), level.clone())]),
                )],
                scratch: None,
            })
            .collect();
        GroupResponse {
            disposition: GroupDisposition::Handled,
            calls: vec![HostCall::Http(driver_sdk::HttpRequest::new(
                "PUT",
                "https://bridge.test/grouped_light/one",
            ))],
            members,
            ..Default::default()
        }
    }

    fn on_scene(&self, _inst: &mut Instance, request: &SceneRequest) -> SceneResponse {
        self.calls.fetch_add(1, Ordering::SeqCst);
        assert!(matches!(
            request.operation,
            SceneOperation::Recall {
                mode: SceneRecall::Dynamic
            }
        ));
        SceneResponse {
            disposition: GroupDisposition::Handled,
            calls: vec![HostCall::Http(driver_sdk::HttpRequest::new(
                "PUT",
                "https://bridge.test/scene/one",
            ))],
            ..Default::default()
        }
    }
}

fn rt() -> Runtime {
    let mut rt = Runtime::new(ProxyRegistry::bundled().expect("bundled proxies parse"));
    junod::demo::load(&mut rt).expect("the virtual drivers load");
    junod::group::load(&mut rt).expect("the group driver loads");

    let manifest = junod::driver::manifest::Manifest::parse(PLAIN_LIGHT).expect("parses");
    let contract = rt.proxies.get("light").expect("a light contract").clone();
    rt.load_driver(
        manifest,
        std::sync::Arc::new(junod::driver::dummy::Dummy::new(
            "Plain Light".into(),
            contract,
            1,
        )),
    )
    .expect("the plain light loads");
    rt
}

fn native_rt(accept: Arc<AtomicBool>, calls: Arc<AtomicUsize>) -> Runtime {
    let mut rt = rt();
    let bridge = junod::driver::manifest::Manifest::parse(GROUP_BRIDGE).expect("bridge parses");
    rt.load_driver(bridge, Arc::new(NativeGroupProvider { accept, calls }))
        .expect("bridge loads");
    let light = junod::driver::manifest::Manifest::parse(GROUP_LIGHT).expect("light parses");
    let contract = rt.proxies.get("light").expect("a light contract").clone();
    rt.load_driver(
        light,
        Arc::new(junod::driver::dummy::Dummy::new(
            "Native Group Light".into(),
            contract,
            1,
        )),
    )
    .expect("child light loads");
    rt
}

#[test]
fn an_adopted_controller_imports_runtime_scenes_as_read_only_borrowed_handles() {
    let mut rt = rt();
    let bridge_manifest =
        junod::driver::manifest::Manifest::parse(GROUP_BRIDGE).expect("bridge parses");
    rt.load_driver(bridge_manifest, Arc::new(BorrowedSceneProvider))
        .expect("bridge loads");
    let light_manifest =
        junod::driver::manifest::Manifest::parse(GROUP_LIGHT).expect("light parses");
    let contract = rt.proxies.get("light").expect("a light contract").clone();
    rt.load_driver(
        light_manifest,
        Arc::new(junod::driver::dummy::Dummy::new(
            "Native Group Light".into(),
            contract,
            1,
        )),
    )
    .expect("child light loads");

    let room = rt.project.add_room("lounge", "Lounge");
    let bridge = rt
        .add_device("test.group.bridge", "Bridge")
        .expect("bridge adds");
    let light = add(&mut rt, room, "test.group.light", "Lamp");
    rt.set_parent(light, bridge).expect("light joins bridge");
    rt.set_property(light, "Remote id", json!("light-one"));

    rt.bind_device(bridge)
        .expect("bridge rebind imports inventory");
    rt.bind_device(bridge)
        .expect("a repeated snapshot is idempotent");

    assert_eq!(rt.project.scenes.len(), 1);
    let scene = &rt.project.scenes[0];
    assert_eq!(
        scene.authority,
        junod::house::scene::SceneAuthority::Borrowed
    );
    assert_eq!(scene.title, "Provider Relax");
    assert_eq!(scene.rooms, vec![room]);
    assert_eq!(scene.steps[0].binding, light_binding(&rt, light));
    assert_eq!(scene.steps[0].args.get("level"), Some(&json!(37)));
    assert_eq!(
        scene.borrowed.as_ref(),
        Some(&junod::house::scene::BorrowedScene {
            controller: bridge,
            resource: "provider-scene-relax".into(),
            dynamic_palette: true,
        })
    );
}

/// A device of `driver`, in `room`, called `name`. Returns its device id.
fn add(rt: &mut Runtime, room: u32, driver: &str, name: &str) -> u32 {
    let device = rt.add_device(driver, name).expect("adds");
    let bindings: Vec<u32> = rt.project.bindings_of(device).map(|b| b.id).collect();
    for b in bindings {
        rt.project.assign(room, b);
    }
    device
}

fn light_binding(rt: &Runtime, device: u32) -> u32 {
    rt.project
        .bindings_of(device)
        .find(|b| b.proxy_type == "light")
        .expect("has a light binding")
        .id
}

fn level(rt: &Runtime, device: u32) -> serde_json::Value {
    rt.state_of(light_binding(rt, device))
        .and_then(|s| s.get("level").cloned())
        .unwrap_or(json!(null))
}

fn is_on(rt: &Runtime, device: u32) -> bool {
    rt.state_of(light_binding(rt, device))
        .and_then(|s| s.get("on"))
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
}

/// A group needs an internal driver to supply its ordinary light contract, but it is created by
/// core's group workflow rather than installed as hardware. The implementation must therefore be
/// loaded without appearing in the driver catalog or discovery picker.
#[test]
fn the_internal_group_driver_is_not_advertised_as_hardware() {
    let rt = rt();
    assert!(
        rt.driver_loaded(junod::group::DRIVER_ID),
        "saved group devices still need their runtime implementation"
    );
    assert!(
        rt.available_drivers()
            .iter()
            .all(|driver| driver.driver_id != junod::group::DRIVER_ID),
        "groups belong in the group workflow, not the driver catalog"
    );
    assert!(
        rt.discoverable()
            .iter()
            .all(|(driver, _)| driver != junod::group::DRIVER_ID),
        "the Add devices picker is fed by this list"
    );
}

/// The point of the whole thing: one command, every member moves.
#[test]
fn a_command_on_the_group_reaches_every_member() {
    let mut rt = rt();
    let kitchen = rt.project.add_room("kitchen", "Kitchen");
    let one = add(&mut rt, kitchen, "juno.virtual.light", "Can 1");
    let two = add(&mut rt, kitchen, "juno.virtual.light", "Can 2");
    let three = add(&mut rt, kitchen, "juno.virtual.light", "Can 3");

    let group = add(&mut rt, kitchen, junod::group::DRIVER_ID, "Island Cans");
    for m in [one, two, three] {
        rt.set_group(m, Some(group)).expect("joins the group");
    }
    rt.recompute_group_contract(group);

    let mut args = Args::new();
    args.insert("level".into(), json!(40));
    rt.command(light_binding(&rt, group), "set_level", &args)
        .expect("the group takes a level");

    for m in [one, two, three] {
        assert_eq!(level(&rt, m), json!(40), "member {m} did not move");
    }
}

#[test]
fn an_opted_in_common_bridge_replaces_fanout_and_refusal_restores_it() {
    let accept = Arc::new(AtomicBool::new(true));
    let calls = Arc::new(AtomicUsize::new(0));
    let mut rt = native_rt(accept.clone(), calls.clone());
    let kitchen = rt.project.add_room("kitchen", "Kitchen");
    let bridge = rt
        .add_device("test.group.bridge", "Bridge")
        .expect("bridge device");
    let one = add(&mut rt, kitchen, "test.group.light", "Can 1");
    let two = add(&mut rt, kitchen, "test.group.light", "Can 2");
    for member in [one, two] {
        rt.set_parent(member, bridge).expect("member uses bridge");
    }
    let group = add(&mut rt, kitchen, junod::group::DRIVER_ID, "Island Cans");
    for member in [one, two] {
        rt.set_group(member, Some(group)).expect("joins group");
    }
    rt.recompute_group_contract(group);

    let native = rt
        .command(
            light_binding(&rt, group),
            "set_level",
            &Args::from([("level".into(), json!(37))]),
        )
        .expect("native group command");
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        native
            .iter()
            .filter(|event| matches!(event, junod::runtime::Event::Http { .. }))
            .count(),
        1,
        "one bridge request must replace both child commands"
    );
    assert_eq!(level(&rt, one), json!(37));
    assert_eq!(level(&rt, two), json!(37));

    accept.store(false, Ordering::SeqCst);
    let fallback = rt
        .command(
            light_binding(&rt, group),
            "set_level",
            &Args::from([("level".into(), json!(61))]),
        )
        .expect("fanout fallback");
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert!(
        fallback
            .iter()
            .all(|event| !matches!(event, junod::runtime::Event::Http { .. })),
        "a refused native request must not leak its I/O"
    );
    assert_eq!(level(&rt, one), json!(61));
    assert_eq!(level(&rt, two), json!(61));
}

#[test]
fn a_dynamic_scene_is_one_controller_request_not_a_core_update_loop() {
    let accept = Arc::new(AtomicBool::new(true));
    let calls = Arc::new(AtomicUsize::new(0));
    let mut rt = native_rt(accept, calls.clone());
    let kitchen = rt.project.add_room("kitchen", "Kitchen");
    let bridge = rt
        .add_device("test.group.bridge", "Bridge")
        .expect("bridge device");
    let one = add(&mut rt, kitchen, "test.group.light", "Can 1");
    let two = add(&mut rt, kitchen, "test.group.light", "Can 2");
    for member in [one, two] {
        rt.set_parent(member, bridge).expect("member uses bridge");
    }
    let steps = [one, two]
        .into_iter()
        .map(|device| junod::house::scene::SceneStep {
            binding: light_binding(&rt, device),
            command: "set_level".into(),
            args: Args::from([("level".into(), json!(35))]),
        })
        .collect();
    let scene = rt.project.put_scene("Aurora", vec![kitchen], steps);
    rt.project
        .scenes
        .iter_mut()
        .find(|candidate| candidate.id == scene)
        .unwrap()
        .animation
        .enabled = true;

    let outcome = rt.activate_scene_with_mode(scene, SceneRecall::Dynamic);
    assert!(outcome.problems.is_empty(), "{:?}", outcome.problems);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        outcome
            .events
            .iter()
            .filter(|event| matches!(event, junod::runtime::Event::Http { .. }))
            .count(),
        1,
        "Core must emit one native recall and never animate with repeated REST updates"
    );
}

/// A room contains both the logical group binding and the physical member bindings. Bulk
/// lighting must choose one route to each load; commanding both creates duplicate bridge calls
/// whose reports can arrive out of order and leave the UI or a bulb in the wrong state.
#[test]
fn room_on_and_off_address_each_group_once_and_keep_ungrouped_lights() {
    let mut rt = rt();
    let kitchen = rt.project.add_room("kitchen", "Kitchen");
    let one = add(&mut rt, kitchen, "juno.virtual.light", "Can 1");
    let two = add(&mut rt, kitchen, "juno.virtual.light", "Can 2");
    let group = add(&mut rt, kitchen, junod::group::DRIVER_ID, "Island Cans");
    let loose = add(&mut rt, kitchen, "juno.virtual.light", "Sink");
    for member in [one, two] {
        rt.set_group(member, Some(group)).expect("joins the group");
    }
    rt.recompute_group_contract(group);

    let on = rt
        .room_command(kitchen, "all_lights_on", &Args::new())
        .expect("room turns on");
    assert_eq!(on.steps, ["Island Cans: on", "Sink: on"]);
    assert!(
        [one, two, loose]
            .into_iter()
            .all(|device| is_on(&rt, device)),
        "every physical light must be on"
    );

    let off = rt
        .room_command(kitchen, "all_lights_off", &Args::new())
        .expect("room turns off");
    assert_eq!(off.steps, ["Island Cans: off", "Sink: off"]);
    assert!(
        [one, two, loose]
            .into_iter()
            .all(|device| !is_on(&rt, device)),
        "every physical light must be off"
    );
}

/// Automatic ambience/occupancy levels must yield to a level already chosen through a switch,
/// even when the room is represented by one logical bridge group plus an ungrouped light.
#[test]
fn room_lights_off_condition_protects_a_manual_group_level() {
    let mut rt = rt();
    let kitchen = rt.project.add_room("kitchen", "Kitchen");
    let one = add(&mut rt, kitchen, "juno.virtual.light", "Can 1");
    let two = add(&mut rt, kitchen, "juno.virtual.light", "Can 2");
    let group = add(&mut rt, kitchen, junod::group::DRIVER_ID, "Island Cans");
    let loose = add(&mut rt, kitchen, "juno.virtual.light", "Sink");
    for member in [one, two] {
        rt.set_group(member, Some(group)).expect("joins the group");
    }
    rt.recompute_group_contract(group);

    let guarded: Automation = serde_json::from_value(json!({
        "name": "Only claim a dark room",
        "trigger": [{ "kind": "time", "at": "23:00" }],
        "condition": [{ "kind": "room_lights_off", "room": kitchen }],
        "action": [{
            "kind": "room", "room": kitchen, "command": "all_lights_on",
            "args": { "level": 20 }
        }]
    }))
    .expect("the first-class room condition parses");

    assert!(
        !rt.automation_conditions_hold(&guarded),
        "unreported state must fail closed"
    );
    // The dummy starts physically off but has not reported yet. Exercise a real on→off cycle so
    // the fail-closed guard has authoritative state for every member.
    rt.room_command(kitchen, "all_lights_on", &Args::new())
        .expect("the room reports on");
    rt.room_command(kitchen, "all_lights_off", &Args::new())
        .expect("the room starts dark");
    assert!(rt.automation_conditions_hold(&guarded));

    let owned: Automation = serde_json::from_value(json!({
        "name": "Only clear our level",
        "trigger": [{ "kind": "time", "at": "23:30" }],
        "condition": [{ "kind": "room_lights_at", "room": kitchen, "level": 20 }],
        "action": [{ "kind": "room", "room": kitchen, "command": "all_lights_off" }]
    }))
    .expect("the ownership condition parses");
    rt.room_command(
        kitchen,
        "all_lights_on",
        &Args::from([("level".into(), json!(20))]),
    )
    .expect("the automation level is applied");
    assert!(rt.automation_conditions_hold(&owned));

    let mut manual = Args::new();
    manual.insert("level".into(), json!(42));
    rt.command(light_binding(&rt, group), "set_level", &manual)
        .expect("a person chooses a group level");
    assert!(is_on(&rt, one) && is_on(&rt, two) && is_on(&rt, loose));
    assert!(
        !rt.automation_conditions_hold(&guarded),
        "one manually lit group must block the room-wide automatic level"
    );
    assert!(
        !rt.automation_conditions_hold(&owned),
        "a manual level change must revoke the vacancy rule's ownership"
    );
}

#[test]
fn ai_device_directory_identifies_a_group_and_its_members() {
    let mut rt = rt();
    let kitchen = rt.project.add_room("kitchen", "Kitchen");
    let one = add(&mut rt, kitchen, "juno.virtual.light", "Can 1");
    let two = add(&mut rt, kitchen, "juno.virtual.light", "Can 2");
    let group = add(&mut rt, kitchen, junod::group::DRIVER_ID, "Island Cans");
    for member in [one, two] {
        rt.set_group(member, Some(group)).expect("joins the group");
    }
    rt.recompute_group_contract(group);

    let out = junod::api::ai::execute(
        &mut rt,
        &junod::api::ai::ToolCall {
            name: "list_devices".into(),
            arguments: json!({ "room": "Kitchen", "kind": "light" }),
        },
        &junod::api::ai::Ctx::room_only(None),
    );
    let listed = out["devices"]
        .as_array()
        .and_then(|devices| {
            devices
                .iter()
                .find(|device| device["name"] == "Island Cans")
        })
        .expect("group is visible to AI");
    assert_eq!(listed["is_group"], true, "{listed}");
    assert_eq!(listed["member_names"], json!(["Can 1", "Can 2"]));
    assert!(
        listed["commands"]
            .as_array()
            .is_some_and(|commands| commands.iter().any(|command| command == "on")),
        "{listed}"
    );
}

/// A group offers the intersection, not the union. One light that cannot dim means the group
/// cannot dim — better no slider than a slider that works on two lights out of three.
#[test]
fn a_group_is_only_as_capable_as_its_least_capable_member() {
    let mut rt = rt();
    let kitchen = rt.project.add_room("kitchen", "Kitchen");
    let dimmer = add(&mut rt, kitchen, "juno.virtual.light", "Can 1");
    let group = add(&mut rt, kitchen, junod::group::DRIVER_ID, "Island Cans");

    rt.set_group(dimmer, Some(group)).expect("joins");
    rt.recompute_group_contract(group);
    let binding = light_binding(&rt, group);
    assert!(
        rt.contract_of(binding)
            .expect("a contract")
            .supports("set_level"),
        "a group of dimmers should dim",
    );

    // This one declares `dimmer = false`, and `set_level` requires the capability it hasn't got.
    let plain = add(&mut rt, kitchen, "test.plain.light", "Undimmable");
    rt.set_group(plain, Some(group)).expect("joins");
    rt.recompute_group_contract(group);

    let contract = rt.contract_of(binding).expect("a contract");
    assert!(
        !contract.supports("set_level"),
        "a group holding a non-dimmer must not offer a level",
    );
    assert!(
        contract.supports("on") && contract.supports("off"),
        "what they agree on survives: both can be switched",
    );
}

/// Grouping three lights does not take them away. The AI is asked for one by name every day —
/// "turn off can 2" has to keep working after somebody tidies the tree.
#[test]
fn a_member_is_still_a_device_in_its_own_right() {
    let mut rt = rt();
    let kitchen = rt.project.add_room("kitchen", "Kitchen");
    let one = add(&mut rt, kitchen, "juno.virtual.light", "Can 1");
    let two = add(&mut rt, kitchen, "juno.virtual.light", "Can 2");
    let group = add(&mut rt, kitchen, junod::group::DRIVER_ID, "Island Cans");
    for m in [one, two] {
        rt.set_group(m, Some(group)).expect("joins");
    }
    rt.recompute_group_contract(group);

    let mut args = Args::new();
    args.insert("level".into(), json!(70));
    rt.command(light_binding(&rt, two), "set_level", &args)
        .expect("a member still takes its own command");

    assert_eq!(level(&rt, two), json!(70), "the one that was asked moved");
    assert_ne!(level(&rt, one), json!(70), "its neighbour did not");
}

/// Leaving a group gives back what joining it took away.
#[test]
fn a_group_recovers_when_the_member_holding_it_back_leaves() {
    let mut rt = rt();
    let kitchen = rt.project.add_room("kitchen", "Kitchen");
    let dimmer = add(&mut rt, kitchen, "juno.virtual.light", "Can 1");
    let plain = add(&mut rt, kitchen, "test.plain.light", "Undimmable");
    let group = add(&mut rt, kitchen, junod::group::DRIVER_ID, "Island Cans");
    for m in [dimmer, plain] {
        rt.set_group(m, Some(group)).expect("joins");
    }
    rt.recompute_group_contract(group);
    let binding = light_binding(&rt, group);
    assert!(
        !rt.contract_of(binding)
            .expect("a contract")
            .supports("set_level")
    );

    rt.set_group(plain, None).expect("leaves");
    assert!(
        rt.contract_of(binding)
            .expect("a contract")
            .supports("set_level"),
        "with the undimmable one gone the group is a dimmer again",
    );
}

/// A group inside a group is refused. Not because the recursion is dangerous — `dispatch`
/// guards its own depth — but because a member is something a person points at.
#[test]
fn a_group_cannot_be_put_inside_another_group() {
    let mut rt = rt();
    let kitchen = rt.project.add_room("kitchen", "Kitchen");
    let inner = add(&mut rt, kitchen, junod::group::DRIVER_ID, "Island Cans");
    let outer = add(&mut rt, kitchen, junod::group::DRIVER_ID, "All Kitchen");

    assert!(
        rt.set_group(inner, Some(outer)).is_err(),
        "nesting is refused"
    );
    assert!(
        rt.set_group(outer, Some(outer)).is_err(),
        "and so is itself"
    );
}

/// Removing a group must not take its members with it, and must not leave them pointing at a
/// device that is gone. They were ordinary lights before the group existed and they are
/// ordinary lights after — anything else and the tree, which draws a member under its group,
/// stops drawing them at all.
#[test]
fn removing_a_group_releases_its_members_rather_than_hiding_them() {
    let mut rt = rt();
    let kitchen = rt.project.add_room("kitchen", "Kitchen");
    let one = add(&mut rt, kitchen, "juno.virtual.light", "Can 1");
    let two = add(&mut rt, kitchen, "juno.virtual.light", "Can 2");
    let group = add(&mut rt, kitchen, junod::group::DRIVER_ID, "Island Cans");
    for m in [one, two] {
        rt.set_group(m, Some(group)).expect("joins");
    }

    rt.forget_device(group);

    for m in [one, two] {
        let device = rt.project.device(m).expect("the light is still here");
        assert_eq!(
            device.group, None,
            "member {m} still points at the group that went"
        );
        assert!(
            rt.project.bindings_of(m).next().is_some(),
            "member {m} kept its bindings",
        );
    }
}

/// The other direction: a member removed on its own leaves the group able to do more, not
/// stuck with the narrower contract the departed one forced.
#[test]
fn removing_the_narrowing_member_widens_the_group_again() {
    let mut rt = rt();
    let kitchen = rt.project.add_room("kitchen", "Kitchen");
    let dimmer = add(&mut rt, kitchen, "juno.virtual.light", "Can 1");
    let plain = add(&mut rt, kitchen, "test.plain.light", "Undimmable");
    let group = add(&mut rt, kitchen, junod::group::DRIVER_ID, "Island Cans");
    for m in [dimmer, plain] {
        rt.set_group(m, Some(group)).expect("joins");
    }
    rt.recompute_group_contract(group);
    let binding = light_binding(&rt, group);
    assert!(
        !rt.contract_of(binding)
            .expect("a contract")
            .supports("set_level")
    );

    rt.forget_device(plain);

    assert!(
        rt.contract_of(binding)
            .expect("a contract")
            .supports("set_level"),
        "with the undimmable one deleted the group dims again",
    );
}

/// A group has no hardware to report, so its state is worked out from its members. Without
/// this the tile reads `—` while the three lights under it are plainly on.
#[test]
fn a_group_reports_the_state_of_what_is_under_it() {
    let mut rt = rt();
    let kitchen = rt.project.add_room("kitchen", "Kitchen");
    let one = add(&mut rt, kitchen, "juno.virtual.light", "Can 1");
    let two = add(&mut rt, kitchen, "juno.virtual.light", "Can 2");
    let group = add(&mut rt, kitchen, junod::group::DRIVER_ID, "Island Cans");
    for m in [one, two] {
        rt.set_group(m, Some(group)).expect("joins");
    }
    rt.recompute_group_contract(group);
    let group_binding = light_binding(&rt, group);

    // One member on: the group is on, and reads that member's level. A group with one light
    // lit is not off, and averaging in the dark one would describe a room nobody is in.
    let mut args = Args::new();
    args.insert("level".into(), json!(50));
    rt.command(light_binding(&rt, one), "set_level", &args)
        .expect("sets one");

    let state = rt.state_of(group_binding).expect("the group has state");
    assert_eq!(
        state.get("on"),
        Some(&json!(true)),
        "any member on means on"
    );
    assert_eq!(state.get("level"), Some(&json!(50)), "the lit one's level");

    // Both on at different levels: the average of the lit ones.
    let mut args = Args::new();
    args.insert("level".into(), json!(70));
    rt.command(light_binding(&rt, two), "set_level", &args)
        .expect("sets the other");

    let state = rt.state_of(group_binding).expect("the group has state");
    assert_eq!(
        state.get("level"),
        Some(&json!(60)),
        "the mean of 50 and 70"
    );

    // All off: off.
    for m in [one, two] {
        rt.command(light_binding(&rt, m), "off", &Args::new())
            .expect("turns off");
    }
    let state = rt.state_of(group_binding).expect("the group has state");
    assert_eq!(state.get("on"), Some(&json!(false)), "nothing on means off");
    // And the level goes with it. A stale 100 left behind here renders as "on 100%" over four
    // dark bulbs, which is how this was found.
    assert_eq!(
        state.get("level"),
        Some(&json!(0)),
        "an off group is not still at 100%"
    );
}

/// A group's state is derived, so it must not be trusted across a restart.
///
/// It is saved with everything else, and what was saved describes the members as they were when
/// they were last heard from. Four ceiling lights switched off while the controller was down
/// came back to a group still claiming `on 100%`, and it stayed wrong until somebody touched
/// one of them — the group only recomputes when a member moves, and none had.
#[test]
fn a_restored_group_is_recomputed_rather_than_believed() {
    let mut rt = rt();
    let kitchen = rt.project.add_room("kitchen", "Kitchen");
    let one = add(&mut rt, kitchen, "juno.virtual.light", "Can 1");
    let two = add(&mut rt, kitchen, "juno.virtual.light", "Can 2");
    let group = add(&mut rt, kitchen, junod::group::DRIVER_ID, "Island Cans");
    for m in [one, two] {
        rt.set_group(m, Some(group)).expect("joins");
    }
    rt.recompute_group_contract(group);
    let group_binding = light_binding(&rt, group);

    // What a restore looks like from here: the members are off, and the group carries the
    // stale value it was saved with.
    let mut restored = rt.all_state().clone();
    let mut stale = Args::new();
    stale.insert("on".into(), json!(true));
    stale.insert("level".into(), json!(100));
    restored.insert(group_binding, stale);
    for m in [one, two] {
        let mut off = Args::new();
        off.insert("on".into(), json!(false));
        off.insert("level".into(), json!(0));
        restored.insert(light_binding(&rt, m), off);
    }
    rt.set_state(restored);

    rt.refresh_all_groups();

    let state = rt.state_of(group_binding).expect("the group has state");
    assert_eq!(
        state.get("on"),
        Some(&json!(false)),
        "a group over two dark lights is not on, whatever it was saved as",
    );
    assert_eq!(
        state.get("level"),
        Some(&json!(0)),
        "and the saved 100% goes with it"
    );
}
