//! What a device leaves behind when it goes.
//!
//! Removing one fixture used to delete every rule that mentioned it. "When the front door opens
//! turn on the hall light and the porch light" is one rule about two lights, and replacing the
//! porch light is not a reason to stop lighting the hall — but that is what happened, silently,
//! and the person who unpaired one bulb found out weeks later.
//!
//! So the rule is edited instead: the part that named the device goes, the rest stays, and only
//! a rule that can no longer fire or would do nothing if it did is deleted outright. Scenes work
//! the same way. These tests pin both halves — what survives *and* what does not, because "keep
//! everything" would leave rules pointing at bindings that no longer resolve.

use driver_sdk::proxy::ProxyRegistry;
use junod::house::automation::{Action, Automation, Condition, Trigger};
use junod::house::scene::SceneStep;
use junod::runtime::Runtime;

fn rt() -> Runtime {
    let mut rt = Runtime::new(ProxyRegistry::bundled().expect("bundled proxies parse"));
    junod::demo::load(&mut rt).expect("the virtual drivers load");
    rt
}

/// A light in a room. Returns its first binding, which is what rules and scenes name.
fn add(rt: &mut Runtime, room: u32, name: &str) -> u32 {
    let device = rt.add_device("juno.virtual.light", name).expect("adds");
    let bindings: Vec<u32> = rt.project.bindings_of(device).map(|b| b.id).collect();
    for b in &bindings {
        rt.project.assign(room, *b);
    }
    bindings[0]
}

fn set_parent(rt: &mut Runtime, child: u32, parent: u32) {
    rt.project
        .devices
        .iter_mut()
        .find(|d| d.id == child)
        .expect("just added")
        .parent = Some(parent);
}

fn on(binding: u32) -> Action {
    Action::Device { binding, command: "on".into(), args: Default::default() }
}

fn rule(name: &str, triggers: Vec<Trigger>, conditions: Vec<Condition>, actions: Vec<Action>)
    -> Automation
{
    Automation {
        id: 0,
        name: name.into(),
        enabled: true,
        triggers,
        conditions,
        actions,
        created_by: "test".into(),
        runs: 0,
        last_run: None,
    }
}

fn changed(binding: u32) -> Trigger {
    Trigger::State { binding, key: "on".into(), to: None, op: Default::default() }
}

fn device_of(rt: &Runtime, binding: u32) -> u32 {
    rt.project.binding(binding).expect("a binding").device
}

/// The whole point: a rule about two lights keeps working on the one that is still there.
#[test]
fn a_rule_loses_the_action_that_named_the_device_and_keeps_the_rest() {
    let mut rt = rt();
    let room = rt.project.add_room("hall", "Hall");
    let hall = add(&mut rt, room, "Hall Light");
    let porch = add(&mut rt, room, "Porch Light");
    let sensor = add(&mut rt, room, "Doorway");

    let id = rt
        .add_automation(rule("Arrive", vec![changed(sensor)], vec![], vec![on(hall), on(porch)]))
        .expect("the rule is valid");

    rt.forget_device(device_of(&rt, porch));

    let kept = rt
        .automations()
        .iter()
        .find(|a| a.id == id)
        .expect("the rule survived its porch light");
    assert_eq!(kept.actions.len(), 1, "only the porch action goes");
    assert!(
        matches!(kept.actions[0], Action::Device { binding, .. } if binding == hall),
        "and what is left is the hall light",
    );
}

/// The other half. A rule whose only action was that device would now do nothing when it fired,
/// and a rule that does nothing is worse than one that is gone: it reads, in the list, as
/// protection that is still there.
#[test]
fn a_rule_with_nothing_left_to_do_goes_with_the_device() {
    let mut rt = rt();
    let room = rt.project.add_room("hall", "Hall");
    let porch = add(&mut rt, room, "Porch Light");
    let sensor = add(&mut rt, room, "Doorway");

    let id = rt
        .add_automation(rule("Arrive", vec![changed(sensor)], vec![], vec![on(porch)]))
        .expect("valid");
    rt.forget_device(device_of(&rt, porch));
    assert!(rt.automations().iter().all(|a| a.id != id), "no actions left, so no rule");

    // And the same from the other end: a rule whose only trigger was the device can never fire.
    let hall = add(&mut rt, room, "Hall Light");
    let id = rt
        .add_automation(rule("Motion", vec![changed(sensor)], vec![], vec![on(hall)]))
        .expect("valid");
    rt.forget_device(device_of(&rt, sensor));
    assert!(rt.automations().iter().all(|a| a.id != id), "nothing can fire it now");
}

/// A condition naming the device can never be evaluated again. It goes, and a logic group that
/// loses every member goes with them — an `all` of nothing passes always, which is not what the
/// person who wrote the guard meant.
#[test]
fn conditions_are_pruned_and_empty_groups_with_them() {
    let mut rt = rt();
    let room = rt.project.add_room("hall", "Hall");
    let hall = add(&mut rt, room, "Hall Light");
    let lamp = add(&mut rt, room, "Lamp");
    let sensor = add(&mut rt, room, "Doorway");

    let is_off = |binding| Condition::State {
        binding,
        key: "on".into(),
        value: serde_json::json!(false),
        op: Default::default(),
    };
    let id = rt
        .add_automation(rule(
            "Guarded",
            vec![changed(sensor)],
            vec![Condition::All { of: vec![is_off(lamp)] }, is_off(hall)],
            vec![on(hall)],
        ))
        .expect("valid");

    rt.forget_device(device_of(&rt, lamp));

    let kept = rt.automations().iter().find(|a| a.id == id).expect("the rule survived");
    assert_eq!(kept.conditions.len(), 1, "the emptied group went, the hall condition stayed");
    assert!(matches!(kept.conditions[0], Condition::State { binding, .. } if binding == hall));
}

/// Scenes follow the same rule as automations, and for the same reason.
#[test]
fn a_scene_keeps_the_fixtures_that_are_still_there() {
    let mut rt = rt();
    let room = rt.project.add_room("hall", "Hall");
    let hall = add(&mut rt, room, "Hall Light");
    let porch = add(&mut rt, room, "Porch Light");

    let step = |binding| SceneStep { binding, command: "on".into(), args: Default::default() };
    let evening = rt.project.put_scene("Evening", vec![room], vec![step(hall), step(porch)]);
    // One that is only about the departing light. Emptied, it would activate to no effect.
    let porch_only = rt.project.put_scene("Porch", vec![room], vec![step(porch)]);
    // And one nobody has filled in yet, which is not this code's to delete.
    let draft = rt.project.put_scene("Draft", vec![room], vec![]);

    rt.forget_device(device_of(&rt, porch));

    let kept = rt.project.scene(evening).expect("Evening survived");
    assert_eq!(kept.steps.len(), 1, "only the porch step goes");
    assert_eq!(kept.steps[0].binding, hall);
    assert!(rt.project.scene(porch_only).is_none(), "a scene emptied by this goes");
    assert!(rt.project.scene(draft).is_some(), "one that was always empty is left alone");
}

/// A bridge is refused on its own — its children would be stranded — but asked for outright it
/// takes the subtree, and deeper than one level: an adapter holds radios which hold nodes.
#[test]
fn removing_a_subtree_takes_every_level_of_it() {
    let mut rt = rt();
    let room = rt.project.add_room("hall", "Hall");
    let (one, two, three) = (
        add(&mut rt, room, "One"),
        add(&mut rt, room, "Two"),
        add(&mut rt, room, "Three"),
    );
    let (parent, child, grandchild) =
        (device_of(&rt, one), device_of(&rt, two), device_of(&rt, three));
    set_parent(&mut rt, child, parent);
    set_parent(&mut rt, grandchild, child);

    rt.forget_subtree(parent);

    for gone in [parent, child, grandchild] {
        assert!(rt.project.device(gone).is_none(), "device {gone} is gone");
    }
}
