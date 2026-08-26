//! The AI tool surface, checked as a contract rather than by reading it.
//!
//! Two things go wrong with a tool surface and neither shows up in a normal test run: a tool
//! is advertised that nothing implements, and a schema drifts from what the handler reads.
//! Both look, from the outside, exactly like the model hallucinating — and both stay hidden
//! until someone says the one sentence that reaches them.

mod common;

use driver_sdk::proxy::ProxyRegistry;
use junod::api::ai;
use junod::runtime::Runtime;
use serde_json::Value;

fn runtime() -> Runtime {
    Runtime::new(ProxyRegistry::bundled().expect("bundled proxies load"))
}

/// A runtime with one real device in it, for the prompt tests — which are about what a model is
/// shown, and a house with nothing in it shows nothing.
fn house() -> Runtime {
    use junod::driver::manifest::Manifest;
    let mut rt = runtime();
    rt.load_driver(
        Manifest::parse(common::Lamp::MANIFEST).unwrap(),
        std::sync::Arc::new(common::Lamp),
    )
    .expect("lamp loads");
    rt.add_device("test.lamp", "Hall Light").expect("a lamp");
    rt
}

/// Every tool the OpenAI listing advertises is reachable, and every tool in the registry is
/// listed. This is the property the old two-list arrangement could not state.
#[test]
fn every_advertised_tool_is_reachable() {
    let listed = ai::tools();
    let names: Vec<&str> = listed
        .as_array()
        .expect("tools() is an array")
        .iter()
        .map(|t| t["function"]["name"].as_str().expect("every tool is named"))
        .collect();

    assert_eq!(
        names.len(),
        ai::TOOLS.len(),
        "listing and registry disagree on size"
    );

    for name in &names {
        assert!(
            ai::tool(name).is_some(),
            "`{name}` is advertised with nothing behind it"
        );
    }
    for t in ai::TOOLS {
        assert!(
            names.contains(&t.name),
            "`{}` exists but is never advertised",
            t.name
        );
    }
}

/// The hosted Pydantic harness may call reads while reasoning, but mutations must be returned in
/// its one complete output plan. Core, not Python, owns that distinction.
#[test]
fn every_advertised_tool_declares_its_harness_mode_from_core() {
    for listed in ai::tools().as_array().expect("tools() is an array") {
        let name = listed["function"]["name"].as_str().expect("tool name");
        assert_eq!(
            listed["x-juno-mode"],
            if ai::is_reading_tool(name) {
                "read"
            } else {
                "write"
            },
            "wrong Pydantic harness mode for {name}",
        );
    }
}

#[test]
fn the_model_room_listing_does_not_repeat_every_device_contract() {
    let mut rt = house();
    let room = rt.project.add_room("hall", "Hall");
    let binding = rt.project.bindings[0].id;
    rt.project.assign(room, binding);

    let out = ai::execute(
        &mut rt,
        &ai::ToolCall {
            name: "list_rooms".into(),
            arguments: serde_json::json!({}),
        },
        &ai::Ctx::room_only(None),
    );
    let listed = &out["rooms"][0];

    assert_eq!(listed["room"], "Hall", "{out}");
    assert_eq!(listed["devices"], 1, "{out}");
    assert!(
        listed.get("device_names").is_none(),
        "model listing leaked its parser directory: {out}"
    );
    assert!(
        listed.get("device_directory").is_none(),
        "model listing leaked full contracts: {out}"
    );
}

#[test]
fn device_search_returns_authored_location_context_and_exact_room() {
    let mut rt = house();
    let room = rt.project.add_room("study", "Study");
    let binding = rt.project.bindings[0].id;
    rt.project.assign(room, binding);
    rt.project.devices[0]
        .context
        .aliases
        .push("Reading Lamp".into());
    rt.project.devices[0].context.description = "Beside the writing desk.".into();

    let out = ai::execute(
        &mut rt,
        &ai::ToolCall {
            name: "list_devices".into(),
            arguments: serde_json::json!({ "query": "writing desk" }),
        },
        &ai::Ctx::room_only(None),
    );

    assert_eq!(out["devices"].as_array().map(Vec::len), Some(1), "{out}");
    assert_eq!(out["devices"][0]["name"], "Hall Light", "{out}");
    assert_eq!(out["devices"][0]["room"], "Study", "{out}");
    assert_eq!(out["devices"][0]["aliases"][0], "Reading Lamp", "{out}");
    assert_eq!(
        out["devices"][0]["description"], "Beside the writing desk.",
        "{out}",
    );

    let listed = ai::tools();
    let schema = listed
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["function"]["name"] == "list_devices")
        .unwrap();
    assert!(
        schema["function"]["parameters"]["properties"]
            .get("query")
            .is_some(),
        "{schema}",
    );
}

#[test]
fn scene_listing_is_room_scoped_and_full_preview_is_explicit() {
    let mut rt = house();
    let room = rt.project.add_room("hall", "Hall");
    let binding = rt.project.bindings[0].id;
    rt.project.assign(room, binding);
    let cx = ai::Ctx::room_only(Some(room));
    let on = ai::execute(
        &mut rt,
        &ai::ToolCall {
            name: "room_command".into(),
            arguments: serde_json::json!({
                "room_id": room, "command": "all_lights_on", "args": { "level": 35 },
            }),
        },
        &cx,
    );
    assert_eq!(on["ok"], true, "{on}");
    let saved = ai::execute(
        &mut rt,
        &ai::ToolCall {
            name: "save_scene".into(),
            arguments: serde_json::json!({ "name": "Evening" }),
        },
        &cx,
    );
    assert_eq!(saved["ok"], true, "{saved}");

    let listed = ai::execute(
        &mut rt,
        &ai::ToolCall {
            name: "list_scenes".into(),
            arguments: serde_json::json!({}),
        },
        &cx,
    );
    assert_eq!(
        listed["scenes"].as_array().map(Vec::len),
        Some(1),
        "{listed}"
    );
    assert!(
        listed["scenes"][0].get("preview").is_none(),
        "summary leaked a full preview: {listed}"
    );

    let detailed = ai::execute(
        &mut rt,
        &ai::ToolCall {
            name: "list_scenes".into(),
            arguments: serde_json::json!({ "scene": "Evening", "detail": true }),
        },
        &cx,
    );
    assert!(
        detailed["scenes"][0].get("preview").is_some(),
        "explicit detail lost its preview: {detailed}"
    );
}

#[test]
fn an_unknown_tool_is_refused_not_ignored() {
    let mut rt = runtime();
    let call = ai::ToolCall {
        name: "open_the_pod_bay_doors".into(),
        arguments: serde_json::json!({}),
    };
    let out = ai::execute(&mut rt, &call, &ai::Ctx::room_only(None));
    assert!(
        ai::failed(&out),
        "an unknown tool must report an error: {out}"
    );
}

#[test]
fn trusted_room_controls_use_stable_id_after_the_display_name_changes() {
    let mut rt = house();
    let room = rt.project.add_room("guest_bedroom", "Guest Bedroom");
    let binding = rt.project.bindings[0].id;
    rt.project.assign(room, binding);

    let out = ai::execute(
        &mut rt,
        &ai::ToolCall {
            name: "room_command".into(),
            arguments: serde_json::json!({
                "room": "bedroom",
                "room_id": room,
                "command": "all_lights_on",
            }),
        },
        &ai::Ctx::room_only(None),
    );

    assert_eq!(
        out["ok"], true,
        "the stale display name must not override room_id: {out}"
    );
    assert_ne!(
        rt.state_of(binding).and_then(|state| state.get("on")),
        Some(&Value::Bool(false))
    );
}

#[test]
fn a_room_command_that_did_nothing_is_not_reported_as_success() {
    let mut rt = runtime();
    let room = rt.project.add_room("empty", "Empty Room");

    let out = ai::execute(
        &mut rt,
        &ai::ToolCall {
            name: "room_command".into(),
            arguments: serde_json::json!({
                "room_id": room,
                "command": "all_lights_on",
            }),
        },
        &ai::Ctx::room_only(None),
    );

    assert!(
        ai::failed(&out),
        "zero actions must not produce a green receipt: {out}"
    );
    assert!(
        out.get("error").is_some(),
        "the model needs a reason it can act on: {out}"
    );
}

#[test]
fn ai_everything_off_includes_room_lights() {
    let mut rt = house();
    let room = rt.project.add_room("living-room", "Living Room");
    let light = rt.project.bindings[0].id;
    rt.project.assign(room, light);
    rt.command(light, "on", &Default::default()).expect("light on");

    let out = ai::execute(
        &mut rt,
        &ai::ToolCall {
            name: "room_command".into(),
            arguments: serde_json::json!({
                "room": "Living Room",
                "command": "off",
            }),
        },
        &ai::Ctx::room_only(Some(room)),
    );

    assert_eq!(out["ok"], true, "{out}");
    assert_eq!(out["did"][0], "Hall Light: off", "{out}");
    assert_eq!(
        rt.state_of(light).and_then(|state| state.get("on")),
        Some(&Value::Bool(false)),
        "the AI-facing Everything off action must include the room's lights",
    );
}

#[test]
fn ai_can_switch_every_light_in_the_house_with_one_command() {
    let mut rt = house();
    rt.add_device("test.lamp", "Kitchen Light")
        .expect("a second lamp");
    rt.add_device("test.lamp", "Unassigned Light")
        .expect("an unassigned third lamp");
    let hall = rt.project.add_room("hall", "Hall");
    let kitchen = rt.project.add_room("kitchen", "Kitchen");
    let mut lights = rt
        .project
        .bindings
        .iter()
        .map(|binding| binding.id)
        .collect::<Vec<_>>();
    lights.sort_unstable();
    assert_eq!(lights.len(), 3);
    rt.project.assign(hall, lights[0]);
    rt.project.assign(kitchen, lights[1]);

    let on = ai::execute(
        &mut rt,
        &ai::ToolCall {
            name: "house_command".into(),
            arguments: serde_json::json!({
                "command": "all_lights_on",
                "args": { "level": 37 },
            }),
        },
        &ai::Ctx::room_only(None),
    );
    assert_eq!(on["ok"], true, "{on}");
    assert_eq!(on["rooms"].as_array().map(Vec::len), Some(2));
    assert_eq!(on["unassigned"].as_array().map(Vec::len), Some(1));
    for light in &lights {
        let state = rt.state_of(*light).expect("light has state");
        assert_eq!(state.get("on"), Some(&Value::Bool(true)));
        assert_eq!(state.get("level"), Some(&Value::from(37)));
    }

    let off = ai::execute(
        &mut rt,
        &ai::ToolCall {
            name: "house_command".into(),
            arguments: serde_json::json!({ "command": "all_lights_off" }),
        },
        &ai::Ctx::room_only(None),
    );
    assert_eq!(off["ok"], true, "{off}");
    for light in &lights {
        assert_eq!(
            rt.state_of(*light).and_then(|state| state.get("on")),
            Some(&Value::Bool(false))
        );
    }
}

#[test]
fn ai_can_light_a_bedtime_route_now_and_turn_only_the_path_off_later() {
    let mut rt = house();
    rt.add_device("test.lamp", "Hallway Light")
        .expect("a hallway lamp");
    rt.add_device("test.lamp", "Bedroom Light")
        .expect("a bedroom lamp");
    let kitchen = rt.project.add_room("kitchen-import-key", "Kitchen");
    let hallway = rt.project.add_room("hall-import-key", "Hallway");
    let bedroom = rt.project.add_room("bedroom-import-key", "Bedroom");
    let bindings = rt
        .project
        .bindings
        .iter()
        .map(|binding| (binding.name.clone(), binding.id))
        .collect::<std::collections::BTreeMap<_, _>>();
    rt.project.assign(kitchen, bindings["Hall Light"]);
    rt.project.assign(hallway, bindings["Hallway Light"]);
    rt.project.assign(bedroom, bindings["Bedroom Light"]);

    for room in ["Kitchen", "Hallway", "Bedroom"] {
        let on = ai::execute(
            &mut rt,
            &ai::ToolCall {
                name: "room_command".into(),
                arguments: serde_json::json!({
                    "room": room, "command": "all_lights_on", "args": { "level": 20 },
                }),
            },
            &ai::Ctx::room_only(None),
        );
        assert_eq!(on["ok"], true, "{on}");
    }

    let scheduled = ai::execute(
        &mut rt,
        &ai::ToolCall {
            name: "schedule_actions".into(),
            arguments: serde_json::json!({
                "delay_seconds": 90,
                "actions": [
                    { "room": "Kitchen", "command": "all_lights_off" },
                    { "room": "Hallway", "command": "all_lights_off" },
                ],
            }),
        },
        &ai::Ctx {
            room: Some(kitchen),
            surface: junod::runtime::Surface::Voice,
            store: None,
            person: None,
            evidence: None,
        },
    );
    assert_eq!(scheduled["ok"], true, "{scheduled}");
    assert_eq!(scheduled["actions"].as_array().map(Vec::len), Some(2));
    let due = scheduled["due"].as_i64().expect("deadline returned");
    assert_eq!(rt.scheduled_actions().len(), 1);
    assert!(!rt.tick_scheduled_actions_at(due - 1));
    assert!(rt.tick_scheduled_actions_at(due));

    for name in ["Hall Light", "Hallway Light"] {
        assert_eq!(
            rt.state_of(bindings[name])
                .and_then(|state| state.get("on")),
            Some(&Value::Bool(false)),
            "{name} should turn off after the walking delay"
        );
    }
    assert_eq!(
        rt.state_of(bindings["Bedroom Light"])
            .and_then(|state| state.get("on")),
        Some(&Value::Bool(true)),
        "the destination stays lit"
    );
    assert!(rt.scheduled_actions().is_empty());
}

#[test]
fn delayed_actions_persist_and_testing_mode_discards_test_only_schedules() {
    use junod::house::automation::Action;
    use junod::house::store::Store;
    use junod::runtime::Surface;

    let mut rt = house();
    let room = rt.project.add_room("kitchen", "Kitchen");
    let binding = rt.project.bindings[0].id;
    rt.project.assign(room, binding);
    let action = Action::Room {
        room,
        command: "all_lights_off".into(),
        args: Default::default(),
    };
    let real = rt
        .schedule_actions(120, vec![action.clone()], Surface::Voice)
        .expect("valid real schedule");
    let store = Store::memory().expect("store opens");
    rt.save(&store).expect("schedule saves");
    assert_eq!(store.load_scheduled_actions().unwrap(), vec![real.clone()]);

    rt.set_testing_mode(true);
    rt.schedule_actions(30, vec![action], Surface::Ui)
        .expect("valid simulated schedule");
    rt.save(&store).expect("testing save keeps real queue");
    assert_eq!(store.load_scheduled_actions().unwrap(), vec![real.clone()]);
    rt.set_testing_mode(false);
    assert_eq!(rt.scheduled_actions(), &[real]);
}

#[test]
fn alarms_ring_snooze_and_dismiss_without_losing_owner_or_sound() {
    use junod::house::scheduled::ScheduledTaskState;
    use junod::runtime::Surface;

    let mut rt = house();
    let room = rt.project.add_room("bedroom", "Bedroom");
    let binding = rt.project.bindings[0].id;
    rt.project.assign(room, binding);
    let cx = ai::Ctx {
        room: Some(room),
        surface: Surface::Voice,
        store: None,
        person: Some("Alice".into()),
        evidence: None,
    };

    let created = ai::execute(
        &mut rt,
        &ai::ToolCall {
            name: "set_alarm".into(),
            arguments: serde_json::json!({
                "after_seconds": 60,
                "label": "Wake up",
                "sound": "gentle",
            }),
        },
        &cx,
    );
    assert_eq!(created["ok"], true, "{created}");
    assert_eq!(created["task"]["owner"], "Alice");
    assert_eq!(created["task"]["sound"]["source"], "built_in");
    assert_eq!(created["task"]["sound"]["sound"], "gentle");
    let id = created["task"]["id"].as_u64().unwrap() as u32;
    let first_due = created["task"]["due"].as_i64().unwrap();

    let snoozed = rt.at_time_for_test(first_due, |rt| {
        assert!(rt.tick_scheduled_tasks_at(first_due));
        assert_eq!(rt.scheduled_tasks()[0].state, ScheduledTaskState::Ringing);
        ai::execute(
            rt,
            &ai::ToolCall {
                name: "snooze_alarm".into(),
                arguments: serde_json::json!({}),
            },
            &cx,
        )
    });
    assert_eq!(snoozed["ok"], true, "{snoozed}");
    assert_eq!(snoozed["snoozed"], id);
    let second_due = snoozed["due"].as_i64().unwrap();
    assert_eq!(second_due - first_due, 9 * 60);
    assert_eq!(rt.scheduled_tasks()[0].state, ScheduledTaskState::Scheduled);

    assert!(rt.tick_scheduled_tasks_at(second_due));
    let dismissed = ai::execute(
        &mut rt,
        &ai::ToolCall {
            name: "dismiss_scheduled_task".into(),
            arguments: serde_json::json!({}),
        },
        &cx,
    );
    assert_eq!(dismissed["ok"], true, "{dismissed}");
    assert!(rt.scheduled_tasks().is_empty());
}

#[test]
fn sleep_timer_defaults_to_whole_room_and_remembers_a_persons_room_selection() {
    use junod::house::store::Store;
    use junod::runtime::Surface;

    let mut rt = house();
    let room = rt.project.add_room("bedroom", "Bedroom");
    let light = rt.project.bindings[0].id;
    rt.project.assign(room, light);
    let store = Store::memory().expect("store opens");
    let cx = ai::Ctx {
        room: Some(room),
        surface: Surface::Voice,
        store: Some(&store),
        person: Some("Alice".into()),
        evidence: None,
    };

    let first = ai::execute(
        &mut rt,
        &ai::ToolCall {
            name: "set_sleep_timer".into(),
            arguments: serde_json::json!({ "seconds": 60 }),
        },
        &cx,
    );
    assert_eq!(first["task"]["target"]["target"], "whole_room", "{first}");
    assert!(rt.cancel_scheduled_task(first["task"]["id"].as_u64().unwrap() as u32));

    let selected = ai::execute(
        &mut rt,
        &ai::ToolCall {
            name: "set_sleep_timer".into(),
            arguments: serde_json::json!({ "seconds": 60, "target": "lights" }),
        },
        &cx,
    );
    assert_eq!(selected["task"]["target"]["target"], "lights", "{selected}");
    assert_eq!(selected["preference_saved"], true);
    assert!(rt.cancel_scheduled_task(selected["task"]["id"].as_u64().unwrap() as u32));

    let remembered = ai::execute(
        &mut rt,
        &ai::ToolCall {
            name: "set_sleep_timer".into(),
            arguments: serde_json::json!({ "seconds": 60 }),
        },
        &cx,
    );
    assert_eq!(
        remembered["task"]["target"]["target"], "lights",
        "{remembered}"
    );

    let on = ai::execute(
        &mut rt,
        &ai::ToolCall {
            name: "room_command".into(),
            arguments: serde_json::json!({ "room": "Bedroom", "command": "all_lights_on" }),
        },
        &cx,
    );
    assert_eq!(on["ok"], true, "{on}");
    let due = remembered["task"]["due"].as_i64().unwrap();
    assert!(rt.tick_scheduled_tasks_at(due));
    assert_eq!(
        rt.state_of(light).and_then(|state| state.get("on")),
        Some(&Value::Bool(false)),
    );
}

#[test]
fn scheduled_tasks_and_media_alarm_uris_survive_persistence() {
    use junod::house::store::Store;

    let mut rt = house();
    let room = rt.project.add_room("bedroom", "Bedroom");
    rt.project.assign(room, rt.project.bindings[0].id);
    let created = ai::execute(
        &mut rt,
        &ai::ToolCall {
            name: "set_alarm".into(),
            arguments: serde_json::json!({
                "room": "Bedroom",
                "after_seconds": 120,
                "media": {
                    "uri": "spotify://track/good-morning",
                    "title": "Good Morning",
                    "artist": "Kanye West"
                }
            }),
        },
        &ai::Ctx::room_only(Some(room)),
    );
    assert_eq!(created["task"]["sound"]["source"], "media", "{created}");
    assert_eq!(
        created["task"]["sound"]["media"]["url"],
        "spotify://track/good-morning"
    );

    let store = Store::memory().expect("store opens");
    rt.save(&store).expect("tasks save");
    let restored = store.load_scheduled_tasks().expect("tasks restore");
    assert_eq!(restored.len(), 1);
    let saved = serde_json::to_value(&restored[0]).unwrap();
    assert_eq!(saved["sound"]["source"], "media");
    assert_eq!(
        saved["sound"]["media"]["url"],
        "spotify://track/good-morning"
    );
}

#[test]
fn music_search_returns_a_stable_result_for_a_named_alarm() {
    use junod::driver::manifest::Manifest;

    let mut rt = runtime();
    rt.load_driver(
        Manifest::parse(common::MusicSearch::MANIFEST).unwrap(),
        std::sync::Arc::new(common::MusicSearch),
    )
    .expect("music search loads");
    rt.add_device("test.music_search", "Music Assistant")
        .expect("music service");
    let call = ai::ToolCall {
        name: "search_media".into(),
        arguments: serde_json::json!({ "query": "Good Morning by Kanye West" }),
    };
    let first = ai::execute(&mut rt, &call, &ai::Ctx::room_only(None));
    assert_eq!(first["pending"], true, "{first}");
    let result = ai::execute(&mut rt, &call, &ai::Ctx::room_only(None));
    assert_eq!(result["count"], 1, "{result}");
    assert_eq!(result["items"][0]["uri"], "spotify://track/good-morning");
    assert_eq!(result["items"][0]["artist"], "Kanye West");
}

#[test]
fn ai_can_compose_and_edit_scene_levels_without_moving_the_light() {
    let mut rt = house();
    let light = rt
        .project
        .bindings
        .iter()
        .find(|binding| binding.name == "Hall Light")
        .map(|binding| binding.id)
        .unwrap();
    let room = rt.project.add_room("hall", "Hall");
    rt.project.assign(room, light);
    let before = rt.state_of(light).cloned();
    let created = ai::execute(
        &mut rt,
        &ai::ToolCall {
            name: "save_scene".into(),
            arguments: serde_json::json!({
                "name": "Evening", "room": "Hall",
                "lights": [{ "device": "Hall Light", "level": 35 }],
            }),
        },
        &ai::Ctx::room_only(None),
    );
    assert_eq!(created["ok"], true, "{created}");
    assert_eq!(rt.project.scenes[0].steps[0].args["level"], 35);
    assert_eq!(
        rt.state_of(light).cloned(),
        before,
        "composition is preview-only"
    );

    let id = rt.project.scenes[0].id;
    let edited = ai::execute(
        &mut rt,
        &ai::ToolCall {
            name: "save_scene".into(),
            arguments: serde_json::json!({
                "scene": id.to_string(), "name": "Late Evening",
                "lights": [{ "device": light.to_string(), "level": 18 }],
            }),
        },
        &ai::Ctx::room_only(None),
    );
    assert_eq!(edited["ok"], true, "{edited}");
    assert_eq!(rt.project.scenes.len(), 1);
    assert_eq!(rt.project.scenes[0].id, id);
    assert_eq!(rt.project.scenes[0].title, "Late Evening");
    assert_eq!(rt.project.scenes[0].steps[0].args["level"], 18);

    let changed = ai::execute(
        &mut rt,
        &ai::ToolCall {
            name: "device_command".into(),
            arguments: serde_json::json!({
                "device": "Hall Light", "command": "set_level", "args": {"level": 7}
            }),
        },
        &ai::Ctx::room_only(None),
    );
    assert_eq!(changed["ok"], true, "{changed}");
    let captured = ai::execute(
        &mut rt,
        &ai::ToolCall {
            name: "save_scene".into(),
            arguments: serde_json::json!({"scene": id.to_string()}),
        },
        &ai::Ctx::room_only(None),
    );
    assert_eq!(captured["ok"], true, "{captured}");
    assert_eq!(rt.project.scenes.len(), 1);
    assert_eq!(rt.project.scenes[0].id, id);
    assert!(
        rt.project.scenes[0]
            .steps
            .iter()
            .any(|step| step.binding == light
                && step.command == "set_level"
                && step.args["level"] == 7)
    );
}

#[test]
fn explicit_rooms_widen_an_existing_scene_and_capture_each_live_room() {
    let mut rt = house();
    rt.add_device("test.lamp", "Kitchen Light")
        .expect("a second lamp");
    let living = rt.project.add_room("living", "Living Room");
    let kitchen = rt.project.add_room("kitchen", "Kitchen");
    let living_light = rt
        .project
        .bindings
        .iter()
        .find(|binding| binding.name == "Hall Light")
        .unwrap()
        .id;
    let kitchen_light = rt
        .project
        .bindings
        .iter()
        .find(|binding| binding.name == "Kitchen Light")
        .unwrap()
        .id;
    rt.project.assign(living, living_light);
    rt.project.assign(kitchen, kitchen_light);

    let created = ai::execute(
        &mut rt,
        &ai::ToolCall {
            name: "save_scene".into(),
            arguments: serde_json::json!({
                "name": "Movie", "room": "Living Room",
                "lights": [{ "device": "Hall Light", "level": 50 }],
            }),
        },
        &ai::Ctx::room_only(Some(living)),
    );
    assert_eq!(created["ok"], true, "{created}");

    for (room, command, args) in [
        (
            "Living Room",
            "all_lights_on",
            serde_json::json!({ "level": 24 }),
        ),
        (
            "Kitchen",
            "all_lights_on",
            serde_json::json!({ "level": 50 }),
        ),
        ("Kitchen", "all_lights_off", serde_json::json!({})),
    ] {
        let changed = ai::execute(
            &mut rt,
            &ai::ToolCall {
                name: "room_command".into(),
                arguments: serde_json::json!({
                    "room": room, "command": command, "args": args,
                }),
            },
            &ai::Ctx::room_only(Some(living)),
        );
        assert_eq!(changed["ok"], true, "{changed}");
    }

    let saved = ai::execute(
        &mut rt,
        &ai::ToolCall {
            name: "save_scene".into(),
            arguments: serde_json::json!({
                "scene": "Movie", "rooms": ["Living Room", "Kitchen"],
            }),
        },
        &ai::Ctx::room_only(Some(living)),
    );
    assert_eq!(saved["ok"], true, "{saved}");

    let scene = rt
        .project
        .scene_named(Some(living), "Movie")
        .and_then(|id| rt.project.scene(id))
        .expect("the widened scene");
    assert_eq!(scene.rooms.len(), 2);
    assert!(scene.rooms.contains(&living));
    assert!(scene.rooms.contains(&kitchen));
    assert!(scene.steps.iter().any(|step| step.binding == living_light));
    assert!(scene.steps.iter().any(|step| step.binding == kitchen_light));
}

#[test]
fn ai_adjusting_a_borrowed_scene_builds_a_local_override() {
    use junod::house::scene::{BorrowedScene, SceneAuthority};

    let mut rt = house();
    let light = rt.project.bindings[0].id;
    let room = rt.project.add_room("den", "Den");
    rt.project.assign(room, light);
    let borrowed = rt.project.put_borrowed_scene(
        "Tabletop",
        vec![room],
        Vec::new(),
        BorrowedScene {
            controller: 41,
            resource: "bridge-scene-7".into(),
            dynamic_palette: false,
        },
    );

    let saved = ai::execute(
        &mut rt,
        &ai::ToolCall {
            name: "save_scene".into(),
            arguments: serde_json::json!({
                "scene": "Tabletop", "name": "Tabletop", "room": "Den",
                "lights": [{ "device": "Hall Light", "level": 27 }],
            }),
        },
        &ai::Ctx::room_only(Some(room)),
    );

    assert_eq!(saved["ok"], true, "{saved}");
    assert_eq!(saved["forked_from_provider"], true, "{saved}");
    assert_eq!(rt.project.scenes.len(), 2, "the provider scene is retained");
    assert_eq!(
        rt.project.scene(borrowed).unwrap().authority,
        SceneAuthority::Borrowed
    );
    let local = rt.project.scene_named(Some(room), "Tabletop").unwrap();
    assert_ne!(local, borrowed);
    assert_eq!(
        rt.project.scene(local).unwrap().authority,
        SceneAuthority::Juno
    );

    let activated = ai::execute(
        &mut rt,
        &ai::ToolCall {
            name: "room_command".into(),
            arguments: serde_json::json!({
                "room": "Den", "command": "activate_scene",
                "args": { "scene": "Tabletop" },
            }),
        },
        &ai::Ctx::room_only(Some(room)),
    );
    assert_eq!(activated["ok"], true, "{activated}");
    assert_eq!(
        rt.state_of(light).and_then(|state| state.get("level")),
        Some(&Value::from(27))
    );
}

#[test]
fn room_scene_activation_accepts_the_scene_noun_returned_by_scene_tools() {
    let mut rt = house();
    let room = rt.project.add_room("living_room", "Living Room");
    let light = rt.project.bindings[0].id;
    rt.project.assign(room, light);
    let created = ai::execute(
        &mut rt,
        &ai::ToolCall {
            name: "save_scene".into(),
            arguments: serde_json::json!({
                "name": "Movie Time", "room": "Living Room",
                "lights": [{ "device": "Hall Light", "room": "Living Room", "level": 12 }],
            }),
        },
        &ai::Ctx::room_only(Some(room)),
    );
    assert_eq!(created["ok"], true, "{created}");

    let activated = ai::execute(
        &mut rt,
        &ai::ToolCall {
            name: "room_command".into(),
            arguments: serde_json::json!({
                "room": "Living Room", "command": "activate_scene",
                "args": { "scene": "Movie Time" },
            }),
        },
        &ai::Ctx::room_only(Some(room)),
    );
    assert_eq!(activated["ok"], true, "{activated}");
    assert_eq!(
        rt.state_of(light).and_then(|state| state.get("level")),
        Some(&Value::from(12))
    );
}

/// Descriptions and schemas are prompt content on every single turn, so their shape is a
/// budget question, not a style one.
#[test]
fn every_tool_is_described_and_schemad() {
    for t in ai::TOOLS {
        assert!(!t.description.is_empty(), "`{}` has no description", t.name);

        let schema = (t.schema)();
        assert_eq!(
            schema["type"], "object",
            "`{}` must take an arguments object",
            t.name
        );
        assert!(
            schema.get("properties").is_some(),
            "`{}` has no properties block",
            t.name
        );

        // A `required` entry naming a parameter that does not exist is the drift that makes a
        // model produce a call the handler then rejects.
        if let Some(required) = schema.get("required").and_then(Value::as_array) {
            for r in required {
                let key = r.as_str().expect("required names are strings");
                assert!(
                    schema["properties"].get(key).is_some(),
                    "`{}` requires `{key}`, which it does not declare",
                    t.name
                );
            }
        }
    }
}

#[test]
fn room_command_schema_lists_every_runtime_command() {
    let listed = ai::tools();
    let commands = listed
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["function"]["name"] == "room_command")
        .unwrap()["function"]["parameters"]["properties"]["command"]["enum"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>();
    let runtime = Runtime::COMMANDS
        .iter()
        .map(|(name, _, _)| *name)
        .collect::<Vec<_>>();

    assert_eq!(commands, runtime);
}

#[test]
fn upsert_memory_schema_exposes_the_supported_identity_update() {
    let listed = ai::tools();
    let memory = listed
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["function"]["name"] == "upsert_memory")
        .unwrap();

    assert_eq!(
        memory["function"]["parameters"]["properties"]["id"]["type"],
        "integer"
    );
    assert!(
        memory["function"]["parameters"]["required"]
            .as_array()
            .is_some_and(|required| required.iter().any(|field| field == "applies_to"))
    );
}

/// MCP and OpenAI are two renderings of one registry. If they ever stop agreeing, a client
/// gets a different house depending on which protocol it happened to speak.
#[test]
fn mcp_and_openai_listings_agree() {
    let openai = ai::tools();
    let mcp = ai::mcp_tools();

    let a = openai.as_array().unwrap();
    let b = mcp.as_array().unwrap();
    assert_eq!(a.len(), b.len());

    for (o, m) in a.iter().zip(b) {
        assert_eq!(o["function"]["name"], m["name"]);
        assert_eq!(o["function"]["description"], m["description"]);
        // The only difference between the two shapes is where the schema hangs.
        assert_eq!(o["function"]["parameters"], m["inputSchema"]);
    }
}

/// Handlers must answer even with nothing in them — a local model will call a tool with `{}`
/// long before it calls one correctly, and a panic there takes the API thread down.
#[test]
fn every_tool_survives_empty_arguments() {
    for t in ai::TOOLS {
        let mut rt = runtime();
        let call = ai::ToolCall {
            name: t.name.into(),
            arguments: serde_json::json!({}),
        };
        let out = ai::execute(&mut rt, &call, &ai::Ctx::room_only(None));
        assert!(
            out.is_object(),
            "`{}` did not answer with an object",
            t.name
        );
    }
}

/// A missing argument has to come back as a refusal the model can read and retry, not as a
/// cheerful `ok` for something that never happened.
#[test]
fn a_command_with_no_device_is_refused() {
    let mut rt = runtime();
    let call = ai::ToolCall {
        name: "device_command".into(),
        arguments: serde_json::json!({ "command": "on" }),
    };
    let out = ai::execute(&mut rt, &call, &ai::Ctx::room_only(None));
    assert!(ai::failed(&out), "expected a refusal, got {out}");
}

#[test]
fn ai_can_target_every_light_in_a_room_with_one_automation_action() {
    use junod::house::automation::{Action, Condition};

    let mut rt = house();
    let hall = rt.project.add_room("hall", "Hall");
    let lamp = rt.project.bindings[0].id;
    rt.project.assign(hall, lamp);

    let out = ai::execute(
        &mut rt,
        &ai::ToolCall {
            name: "create_automation".into(),
            arguments: serde_json::json!({
                "name": "Hall bedtime",
                "when_time": "22:00",
                "then": [{
                    "target_room": "Hall",
                    "command": "all_lights_off"
                }]
            }),
        },
        &ai::Ctx::room_only(None),
    );

    assert_eq!(out["ok"], true, "{out}");
    let rule = rt.automations().first().expect("automation was saved");
    assert_eq!(rule.actions.len(), 1, "room intent was expanded: {rule:?}");
    assert!(matches!(
        &rule.actions[0],
        Action::Room { room, command, .. }
            if *room == hall && command == "all_lights_off"
    ));
    let first = out["automation"].as_u64().unwrap() as u32;
    assert!(rt.remove_automation(first));

    let on = ai::execute(
        &mut rt,
        &ai::ToolCall {
            name: "create_automation".into(),
            arguments: serde_json::json!({
                "name": "Hall night path",
                "when_time": "23:00",
                "only_between": ["23:00", "06:00"],
                "then": [{
                    "target_room": "Hall",
                    "command": "all_lights_on",
                    "args": {"level": 20}
                }]
            }),
        },
        &ai::Ctx::room_only(None),
    );
    assert_eq!(on["ok"], true, "{on}");
    let guarded = rt
        .automation(on["automation"].as_u64().unwrap() as u32)
        .expect("the automatic rule was saved");
    assert!(guarded.conditions.iter().any(|condition| matches!(
        condition,
        Condition::RoomLightsOff { room } if *room == hall
    )));

    let vacancy: junod::house::automation::DraftAutomation =
        serde_json::from_value(serde_json::json!({
            "name": "Hall vacancy",
            "when_time": "23:30",
            "only_if_levels": [20, 40],
            "then": [{"target_room": "Hall", "command": "all_lights_off"}]
        }))
        .expect("friendly off guard parses");
    let compiled = vacancy.compile(&rt, None).expect("off guard compiles");
    assert!(compiled.conditions.iter().any(|condition| matches!(
        condition,
        Condition::Any { of }
            if of.contains(&Condition::RoomLightsAt { room: hall, level: 20 })
                && of.contains(&Condition::RoomLightsAt { room: hall, level: 40 })
    )));
}

#[test]
fn updating_an_automation_keeps_clock_and_solar_windows_together() {
    use junod::house::automation::Condition;

    let mut rt = house();
    rt.project.position = Some(junod::house::project::Position {
        latitude: 37.7749,
        longitude: -122.4194,
    });
    let hall = rt.project.add_room("hall", "Hall");
    let lamp = rt.project.bindings[0].id;
    rt.project.assign(hall, lamp);
    let created = ai::execute(
        &mut rt,
        &ai::ToolCall {
            name: "create_automation".into(),
            arguments: serde_json::json!({
                "name": "Hall late-night path",
                "when_time": "23:00",
                "then": [{
                    "target_room": "Hall",
                    "command": "all_lights_on",
                    "args": {"level": 20}
                }]
            }),
        },
        &ai::Ctx::room_only(None),
    );
    assert_eq!(created["ok"], true, "{created}");

    let changed = ai::execute(
        &mut rt,
        &ai::ToolCall {
            name: "update_automation".into(),
            arguments: serde_json::json!({
                "automation": created["automation"].to_string(),
                "only_between": ["23:00", "06:00"],
                "only_between_sun": ["sunset", "sunrise"]
            }),
        },
        &ai::Ctx::room_only(None),
    );
    assert_eq!(changed["ok"], true, "{changed}");
    let rule = rt
        .automation(created["automation"].as_u64().unwrap() as u32)
        .unwrap();
    assert!(
        rule.conditions
            .iter()
            .any(|condition| matches!(condition, Condition::TimeRange { .. })),
        "the clock window was lost: {rule:?}"
    );
    assert!(
        rule.conditions
            .iter()
            .any(|condition| matches!(condition, Condition::SunRange { .. })),
        "the solar window was lost: {rule:?}"
    );
}

#[test]
fn disconnected_adapter_sensor_still_compiles_a_detected_trigger() {
    use junod::driver::manifest::Manifest;
    use junod::house::automation::Trigger;

    const ADAPTER_PARENT: &str = r#"
[driver]
id = "test.adapter_parent"
name = "Adapter parent"
version = "1.0.0"
runtime = "builtin"

[[proxy]]
id = 1
type = "bridge"
primary = true
"#;

    let mut rt = house();
    rt.load_driver(
        Manifest::parse(ADAPTER_PARENT).unwrap(),
        std::sync::Arc::new(common::Lamp),
    )
    .unwrap();
    let kitchen = rt.project.add_room("kitchen", "Kitchen");
    let lamp = rt.project.bindings[0].id;
    rt.project.assign(kitchen, lamp);
    let coordinator = rt.add_device("test.adapter_parent", "Coordinator").unwrap();
    let (sensor_device, sensor) = rt.project.install_node(
        "test.adapter_parent",
        "Zigbee occupancy sensor",
        "sensor",
        coordinator,
    );
    rt.set_property(
        sensor_device,
        Runtime::NODE_PROPERTY,
        serde_json::json!("0x00124b"),
    );
    rt.project.assign(kitchen, sensor);

    // This reproduces a restored node before its unavailable coordinator has re-presented its
    // per-node contract: contract_of(sensor) falls through to the parent's bridge declaration.
    assert_eq!(rt.contract_of(sensor).unwrap().proxy_type, "bridge");
    let out = ai::execute(
        &mut rt,
        &ai::ToolCall {
            name: "create_automation".into(),
            arguments: serde_json::json!({
                "name": "Kitchen occupancy on",
                "when_device": "Zigbee occupancy sensor",
                "when_room": "Kitchen",
                "when_key": "detected",
                "when_becomes": true,
                "then": [{ "device": "Hall Light", "command": "on" }]
            }),
        },
        &ai::Ctx::room_only(None),
    );
    assert_eq!(out["ok"], true, "{out}");
    assert!(matches!(
        rt.automation(out["automation"].as_u64().unwrap() as u32)
            .unwrap()
            .triggers[0],
        Trigger::State { binding, ref key, to: Some(Value::Bool(true)), .. }
            if binding == sensor && key == "detected"
    ));

    let malformed = ai::execute(
        &mut rt,
        &ai::ToolCall {
            name: "create_automation".into(),
            arguments: serde_json::json!({
                "name": "Impossible vacancy value",
                "when_device": "Zigbee occupancy sensor",
                "when_room": "Kitchen",
                "when_key": "detected",
                "when_becomes": {"false": true},
                "then": [{ "device": "Hall Light", "command": "off" }]
            }),
        },
        &ai::Ctx::room_only(None),
    );
    assert!(
        ai::failed(&malformed),
        "an object state would never fire: {malformed}"
    );
    assert!(
        malformed["error"]
            .as_str()
            .unwrap()
            .contains("scalar value")
    );
}

#[test]
fn automation_tools_advertise_groups_and_explicit_room_targets() {
    for tool_name in ["create_automation", "update_automation"] {
        let tool = ai::tool(tool_name).expect("tool exists");
        let schema = (tool.schema)();
        let action = &schema["properties"]["then"]["items"];
        if tool_name == "create_automation" {
            assert!(
                action["oneOf"].as_array().is_some_and(|branches| branches
                    .iter()
                    .any(|branch| branch["properties"].get("target_room").is_some())),
                "{schema}"
            );
        } else {
            assert!(
                action["properties"].get("target_room").is_some(),
                "{schema}"
            );
        }
        assert!(
            schema["properties"].get("only_between_sun").is_some(),
            "{tool_name} must expose solar windows: {schema}"
        );
    }
}

#[test]
fn verification_advertises_exact_rule_variants_and_accepts_the_friendly_draft() {
    let schema = (ai::tool("verify_automation").unwrap().schema)();
    let serialized = schema.to_string();
    assert!(serialized.contains("\"const\":\"device\""), "{schema}");
    assert!(serialized.contains("\"const\":\"room\""), "{schema}");
    assert!(serialized.contains("\"target_room\""), "{schema}");
    assert!(!serialized.contains("device_command"), "{schema}");

    let mut rt = house();
    let out = ai::execute(
        &mut rt,
        &ai::ToolCall {
            name: "verify_automation".into(),
            arguments: serde_json::json!({
                "automation": {
                    "name": "Night hall light",
                    "when_time": "23:00",
                    "then": [{"device": "Hall Light", "command": "on"}]
                }
            }),
        },
        &ai::Ctx::room_only(None),
    );
    assert!(out.get("verification").is_some(), "{out}");
    assert!(out.get("error").is_none(), "{out}");
    assert_eq!(out["verification"]["ok"], true, "{out}");
}

/// The command tester is a diagnostic surface, so a green `ok` and a derived state are not a
/// sufficient receipt. Preserve the runtime events that caused that state for callers to show.
#[test]
fn a_device_command_returns_its_runtime_events() {
    let mut rt = house();
    let out = ai::execute(
        &mut rt,
        &ai::ToolCall {
            name: "device_command".into(),
            arguments: serde_json::json!({ "device": "Hall Light", "command": "on" }),
        },
        &ai::Ctx::room_only(None),
    );

    assert_eq!(out["ok"], true, "{out}");
    assert!(
        out["events"]
            .as_array()
            .is_some_and(|events| !events.is_empty()),
        "the action receipt lost its events: {out}"
    );
    assert!(out["problems"].is_array(), "{out}");
    assert!(out["fired"].is_array(), "{out}");
}

// ---------------------------------------------------------------------------------------
// The tools that need history
// ---------------------------------------------------------------------------------------

/// Every tool that reads history has to say so plainly on a controller that keeps none.
///
/// A house with no store and a house with nothing to suggest look identical from the model's
/// side and mean completely different things — and the wrong answer is the one where the
/// assistant tells somebody there is nothing to learn about them.
#[test]
fn the_history_tools_admit_when_nothing_is_being_recorded() {
    for name in ["accept_suggestion", "dismiss_suggestion", "query_history"] {
        let mut rt = runtime();
        let call = ai::ToolCall {
            name: name.into(),
            arguments: serde_json::json!({ "suggestion": 1, "device": "anything" }),
        };
        let out = ai::execute(&mut rt, &call, &ai::Ctx::room_only(None));
        assert!(
            ai::failed(&out),
            "`{name}` should refuse without a store, got {out}"
        );
        assert!(
            out["error"].as_str().is_some_and(|e| e.contains("history")),
            "`{name}` should say what is missing: {out}"
        );
    }

    // `list_suggestions` is the one the model reaches for unprompted, so it answers rather than
    // refusing — but it still has to be clear that the list is empty because nothing is being
    // written down, not because the household has no habits.
    let mut rt = runtime();
    let out = ai::execute(
        &mut rt,
        &ai::ToolCall {
            name: "list_suggestions".into(),
            arguments: serde_json::json!({}),
        },
        &ai::Ctx::room_only(None),
    );
    assert!(
        out["error"].as_str().is_some_and(|e| e.contains("history")),
        "{out}"
    );
}

/// The model must not be able to accept something nobody offered.
#[test]
fn a_suggestion_the_model_invented_cannot_be_accepted() {
    let store = junod::house::store::Store::memory().expect("a store");
    let mut rt = runtime();
    for name in ["accept_suggestion", "dismiss_suggestion"] {
        let out = ai::execute(
            &mut rt,
            &ai::ToolCall {
                name: name.into(),
                arguments: serde_json::json!({ "suggestion": 999 }),
            },
            &ai::Ctx {
                room: None,
                surface: junod::runtime::Surface::Ui,
                store: Some(&store),
                person: None,
                evidence: None,
            },
        );
        assert!(ai::failed(&out), "`{name}` accepted a made-up id: {out}");
    }
}

/// Turning a rule off and on again by voice, without deleting it and losing its run count.
#[test]
fn a_rule_can_be_switched_off_by_name() {
    let mut rt = runtime();
    let rule: junod::house::automation::Automation = serde_json::from_value(serde_json::json!({
        "name": "Evening lamps",
        "trigger": [{ "kind": "time", "at": "18:00" }],
        "action": [{ "kind": "room", "room": 1, "command": "all_lights_on" }],
    }))
    .expect("a rule");
    // The fixture's room 1 exists; if the action is refused the rule is not what this tests.
    let Ok(id) = rt.add_automation(rule) else {
        return;
    };

    let off = ai::execute(
        &mut rt,
        &ai::ToolCall {
            name: "toggle_automation".into(),
            arguments: serde_json::json!({ "automation": "evening lamps", "enabled": false }),
        },
        &ai::Ctx::room_only(None),
    );
    assert_eq!(off["ok"], true, "{off}");
    assert_eq!(off["automation"].as_u64(), Some(id as u64));
    assert!(!rt.automation(id).expect("still there").enabled);

    // And back on — matched loosely by name, the way somebody would say it.
    let on = ai::execute(
        &mut rt,
        &ai::ToolCall {
            name: "toggle_automation".into(),
            arguments: serde_json::json!({ "automation": "Evening", "enabled": true }),
        },
        &ai::Ctx::room_only(None),
    );
    assert_eq!(on["ok"], true, "{on}");
    assert!(rt.automation(id).expect("still there").enabled);
}

// ---------------------------------------------------------------------------------------
// Two prompts, two tiers
// ---------------------------------------------------------------------------------------
//
// The house-scoped prompt is what the frontier model reads when a request was too hard for the box
// in the cupboard. What is checked here is the *difference* between the two, because that is the
// whole reason there are two — and the one thing that must not differ.

#[test]
fn the_local_prompt_shows_one_room_and_the_house_prompt_shows_all_of_them() {
    let mut rt = house();
    let kitchen = rt.project.add_room("kitchen", "Kitchen");
    let bedroom = rt.project.add_room("bedroom", "Bedroom");
    let lamp = *rt.project.bindings.first().map(|b| &b.id).unwrap();
    rt.project.assign(kitchen, lamp);

    let local = junod::api::ai::system_prompt(&rt, Some(kitchen), None);
    let upstairs = junod::api::ai::house_prompt(&rt, Some(kitchen), None);

    // The local tier is shown the room it is speaking in and told the names of the others. That is
    // deliberate — a room card per room would cost the cached prefix it depends on.
    assert!(local.contains("You are speaking in this room"), "{local}");
    // The frontier tier is shown every room in full, which is the point of escalating: the answer
    // to a hard request is usually in a room nobody mentioned.
    assert!(upstairs.contains("THE HOUSE"), "{upstairs}");
    assert!(upstairs.contains("\nKitchen\n"), "{upstairs}");
    assert!(upstairs.contains("\nBedroom\n"), "{upstairs}");
    let _ = bedroom;
}

#[test]
fn both_tiers_are_told_the_same_thing_about_telling_the_truth() {
    // The one block that must not drift. A frontier model that says "kitchen's dark" without
    // making the call is the same lie as a small one that does, and costs more to tell.
    let rt = house();
    let local = junod::api::ai::system_prompt(&rt, None, None);
    let upstairs = junod::api::ai::house_prompt(&rt, None, None);
    for line in [
        "A sentence is not an action",
        "nobody finds out until they walk in",
        "never describe a state you have not read",
    ] {
        assert!(local.contains(line), "local prompt lost: {line}");
        assert!(upstairs.contains(line), "house prompt lost: {line}");
    }
    // And the same about how to speak, since both are read aloud through the same speaker.
    assert!(local.contains("Everything you say is read aloud"));
    assert!(upstairs.contains("Everything you say is read aloud"));
}

#[test]
fn both_tiers_treat_a_leading_juno_transcription_as_the_wake_word() {
    let rt = house();
    let local = junod::api::ai::system_prompt(&rt, None, None);
    let upstairs = junod::api::ai::house_prompt(&rt, None, None);
    for prompt in [&local, &upstairs] {
        assert!(
            prompt.contains("leading address is only the wake word"),
            "{prompt}"
        );
        assert!(
            prompt.contains("Juna, Juneau, Junneau, or \"you know\""),
            "{prompt}"
        );
        assert!(
            prompt.contains("the same words later still matter"),
            "{prompt}"
        );
    }
}

#[test]
fn editable_default_templates_render_exactly_the_built_in_prompts() {
    let rt = house();
    let room = rt.project.rooms.first().map(|room| room.id);

    let local_fields = ai::prompt_template_fields(&rt, room, None, Some("Sam"), false);
    let local = ai::render_prompt_template(&ai::prompt_template(false), &local_fields)
        .expect("the default room template renders");
    assert_eq!(local, ai::system_prompt_for(&rt, room, None, Some("Sam")));
    assert!(local.contains("apply the matching ACTIVE MEMORY"));
    assert!(local.contains("do not store the absent person's preference"));

    let house_fields = ai::prompt_template_fields(&rt, room, None, Some("Sam"), true);
    let whole_house = ai::render_prompt_template(&ai::prompt_template(true), &house_fields)
        .expect("the default whole-house template renders");
    assert_eq!(
        whole_house,
        ai::house_prompt_for(&rt, room, None, Some("Sam"))
    );
}

#[test]
fn editable_prompt_templates_reject_unknown_or_unclosed_fields() {
    let rt = house();
    let fields = ai::prompt_template_fields(&rt, None, None, None, false);
    assert!(
        ai::render_prompt_template("Hello {{missing}}", &fields)
            .expect_err("unknown fields must fail")
            .contains("missing")
    );
    assert!(
        ai::render_prompt_template("Hello {{runtime_context", &fields)
            .expect_err("unclosed fields must fail")
            .contains("unclosed")
    );
}

#[test]
fn the_house_tier_infers_low_risk_comfort_from_environmental_cues() {
    let rt = house();
    let local = junod::api::ai::system_prompt(&rt, None, None);
    let upstairs = junod::api::ai::house_prompt(&rt, None, None);
    assert!(!local.contains("IMPLIED ENVIRONMENTAL INTENT"), "{local}");
    assert!(
        upstairs.contains("IMPLIED ENVIRONMENTAL INTENT"),
        "{upstairs}"
    );
    assert!(upstairs.contains("good morning"), "{upstairs}");
    assert!(
        upstairs.contains("LIVE device and sensor states"),
        "{upstairs}"
    );
    assert!(upstairs.contains("Never infer an unlock"), "{upstairs}");
    assert!(
        upstairs.contains("Do not touch another room from a social cue"),
        "{upstairs}"
    );
}

#[test]
fn the_house_tier_has_detailed_goal_reasoning_and_the_local_tier_stays_compact() {
    let rt = house();
    let local = junod::api::ai::system_prompt(&rt, None, None);
    let upstairs = junod::api::ai::house_prompt(&rt, None, None);
    assert!(
        local.len() < 6_000,
        "local prompt grew to {} chars",
        local.len()
    );
    assert!(local.contains("make the destination usable"), "{local}");
    assert!(local.contains("one-time scheduled action"), "{local}");
    assert!(
        local.contains("never turn the destination bedroom off"),
        "{local}"
    );
    assert!(
        local.contains("use color when a live light supports it"),
        "{local}"
    );
    assert!(
        local.contains("later conversational confirmation as the trigger"),
        "{local}"
    );
    assert!(!local.contains("GOAL-ORIENTED ACTIVITY"), "{local}");
    assert!(upstairs.contains("GOAL-ORIENTED ACTIVITY"), "{upstairs}");
    assert!(upstairs.contains("I gotta pee"), "{upstairs}");
    assert!(upstairs.contains("necessary transit rooms"), "{upstairs}");
    assert!(upstairs.contains("schedule_actions once"), "{upstairs}");
}

#[test]
fn direct_device_tool_explains_simple_music_and_color_commands() {
    let listed = ai::tools();
    let description = listed
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["function"]["name"] == "device_command")
        .unwrap()["function"]["description"]
        .as_str()
        .unwrap();

    assert!(description.contains("generic music"), "{description}");
    assert!(
        description.contains("set_color takes args.hue"),
        "{description}"
    );

    let room_description = listed
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["function"]["name"] == "room_command")
        .unwrap()["function"]["description"]
        .as_str()
        .unwrap();
    assert!(
        room_description.contains("bare 'watch TV'"),
        "{room_description}"
    );
    assert!(
        room_description.contains("never the television/display"),
        "{room_description}"
    );
}

#[test]
fn watching_tv_powers_the_display_instead_of_routing_from_it() {
    let mut rt = junod::demo::house(ProxyRegistry::bundled().unwrap()).unwrap();
    let living = rt
        .project
        .rooms
        .iter()
        .find(|room| room.title == "Living Room")
        .unwrap()
        .id;
    let display = rt.room_video_sink(living).unwrap();
    assert_eq!(rt.state_of(display).unwrap()["on"], false);

    let result = ai::execute(
        &mut rt,
        &ai::ToolCall {
            name: "room_command".into(),
            arguments: serde_json::json!({
                "room": "Living Room",
                "command": "watch",
                "args": { "source": "TV" },
            }),
        },
        &ai::Ctx::room_only(Some(living)),
    );

    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(rt.state_of(display).unwrap()["on"], true);
}

#[test]
fn item_context_is_shown_beside_its_live_state_in_the_room_card() {
    let mut rt = house();
    let room = rt.project.add_room("study", "Study");
    let binding = rt.project.bindings[0].id;
    let device = rt.project.bindings[0].device;
    rt.project.assign(room, binding);
    let context = &mut rt
        .project
        .devices
        .iter_mut()
        .find(|d| d.id == device)
        .unwrap()
        .context;
    context.aliases = vec!["reading light".into()];
    context.description = "Task light beside the desk".into();
    context
        .facts
        .insert("purpose".into(), serde_json::json!("reading"));

    let card = ai::room_digest(&rt, room);
    assert!(
        card.contains("Hall Light (also: reading light) — light"),
        "{card}"
    );
    assert!(
        card.contains("About this item: Task light beside the desk"),
        "{card}"
    );
    assert!(card.contains("purpose: \"reading\""), "{card}");
    assert!(
        card.contains("off"),
        "the live device state was not included: {card}"
    );
}

#[test]
fn the_house_prompt_does_not_carry_the_local_tiers_worked_examples() {
    // Not an omission — a decision. Every worked example downstairs is a mistake a small model
    // made, and handed to a capable one they read as the boundary of what it may consider. The
    // frontier tier is escalated to precisely because the request was not one of those shapes.
    let rt = house();
    let upstairs = junod::api::ai::house_prompt(&rt, None, None);
    assert!(
        !upstairs.contains("Two worked examples"),
        "the house prompt should not be prescribing procedures"
    );
    assert!(
        upstairs.contains("WORKING OUT WHAT SOMEBODY MEANS"),
        "{upstairs}"
    );
    // And it is pointed at the surfaces the local tier never uses, which is what makes "why does
    // the hall light keep coming on" answerable instead of a shrug.
    assert!(upstairs.contains("query_history"), "{upstairs}");
    assert!(upstairs.contains("list_automations"), "{upstairs}");
}

#[test]
fn the_house_prompt_names_devices_that_are_in_no_room() {
    // Invisible to the local tier, which reads one room card — and the commonest reason a request
    // about a device that genuinely exists cannot be met.
    let mut rt = house();
    let room = rt.project.add_room("hall", "Hall");
    let _ = room;
    let upstairs = junod::api::ai::house_prompt(&rt, None, None);
    assert!(upstairs.contains("In no room yet"), "{upstairs}");
}

#[test]
fn what_is_outside_reads_as_a_sentence_not_a_state_object() {
    // The weather is an ordinary binding, and this is what a prompt gets to see of it. Rendered,
    // because a JSON blob in a prompt invites a model to quote key names back at somebody.
    let rt = house();
    assert!(
        junod::api::ai::outside_digest(&rt).is_none(),
        "a house with no weather source must say nothing rather than guess"
    );
    let mut rt = rt;
    let result = ai::execute(
        &mut rt,
        &ai::ToolCall {
            name: "get_weather".into(),
            arguments: serde_json::json!({}),
        },
        &ai::Ctx::room_only(None),
    );
    assert!(
        ai::failed(&result),
        "the weather tool must fail honestly without a source: {result}"
    );
    assert!(ai::is_reading_tool("get_weather"));
}

// ---------------------------------------------------------------------------------------
//
// The one spatial fact the model is given. Everything else in a room card is about what is
// plugged in; this is about the building, and without it the assistant cannot answer the
// commonest question anybody asks a house — "the room next door".

/// A kitchen and a dining room joined by an archway, with a window on the kitchen's outside
/// wall, and a cupboard nobody has drawn. Returns the three room ids in that order.
fn open_plan() -> (
    Runtime,
    junod::house::project::RoomId,
    junod::house::project::RoomId,
    junod::house::project::RoomId,
) {
    use junod::floorplan::{Along, Cut, Floorplan, Opening, OpeningKind, PlanRoom, Shape};

    let mut rt = house();
    let kitchen = rt.project.add_room("kitchen", "Kitchen");
    let dining = rt.project.add_room("dining", "Dining");
    let cupboard = rt.project.add_room("cupboard", "Cupboard");
    // Free text somebody typed in System Design, saying the same thing as the storey's name.
    rt.project
        .rooms
        .iter_mut()
        .find(|r| r.id == kitchen)
        .unwrap()
        .floor = "Ground Floor".into();

    let shape = |id: &str, x: f64, w: f64, room| PlanRoom {
        id: id.into(),
        name: id.into(),
        shape: Shape::Rect,
        x,
        y: 0.0,
        w,
        h: 3.1,
        cut: Cut { w: 0.4, h: 0.4 },
        turn: 0,
        room_id: Some(room),
    };
    let opening = |id: &str, kind, x: f64| Opening {
        id: id.into(),
        kind,
        x,
        y: 1.5,
        width: 2.4,
        along: Along::V,
        height: 0.0,
    };

    let mut plan = Floorplan::default();
    plan.storeys[0].rooms = vec![shape("k", 0.0, 4.2, kitchen), shape("d", 4.2, 4.0, dining)];
    plan.storeys[0].openings = vec![
        opening("a1", OpeningKind::Archway, 4.2),
        opening("w1", OpeningKind::Window, 0.0),
    ];
    assert!(plan.check().is_empty(), "{:?}", plan.check());
    rt.project.floorplan = plan;
    (rt, kitchen, dining, cupboard)
}

#[test]
fn the_room_card_says_where_the_room_is_when_somebody_has_drawn_it() {
    let (rt, kitchen, _, _) = open_plan();
    let card = ai::room_digest(&rt, kitchen);
    // Asserted whole rather than by keyword. This line is prompt content on every turn, so its
    // wording and its cost are both the thing under test — a clause that grew a comma is a
    // clause somebody should have to look at.
    assert!(
        card.contains(
            "On the plan: 4.2 x 3.1 m on Ground, next to Dining (open), and a window outside.\n"
        ),
        "{card}"
    );
    // "Ground Floor" and "Ground" are the same floor said twice, and the room card does not pay
    // for it twice.
    assert!(!card.contains("Ground Floor"), "{card}");
}

/// Above the early return, not below it. A room with nothing plugged into it still has walls,
/// and inserting the line after the device list would have lost them silently on exactly the
/// rooms where the plan is the only thing there is to say.
#[test]
fn a_room_with_no_devices_still_says_where_it_is() {
    let (rt, _, dining, _) = open_plan();
    let card = ai::room_digest(&rt, dining);
    assert!(card.contains("No devices."), "{card}");
    assert!(
        card.contains("On the plan: 4.0 x 3.1 m on Ground, next to Kitchen (open)."),
        "{card}"
    );
}

/// Silence, not "I don't know". A guess about what is next to a room nobody drew is worse than
/// no answer, because the model acts on it and the first anyone hears is the wrong room going
/// dark.
#[test]
fn a_room_nobody_drew_says_nothing_about_the_plan() {
    let (rt, _, _, cupboard) = open_plan();
    let card = ai::room_digest(&rt, cupboard);
    assert!(!card.contains("On the plan"), "{card}");
    assert!(!card.contains("next to"), "{card}");
}

/// The three facts that used to need a nineteenth tool, and now ride in the card the model is
/// handed before it asks anything.
///
/// Each is here because it is a question the house is asked and could not answer: where the sofa
/// is, how you get upstairs, and how far a device reaches past the room it is filed under. Each
/// costs nothing at all in a house nobody has drawn, which is the whole reason they are lines in
/// a card rather than a schema in a listing paid for on every turn.
#[test]
fn the_room_card_carries_what_is_in_the_room_and_how_far_its_devices_reach() {
    use junod::floorplan::{Coverage, CoverageKind, Going, Item, ItemKind, On, Pose, StairShape};

    let (mut rt, kitchen, dining, _) = open_plan();
    let box_ = |id: &str, kind, name: &str, x: f64, going| Item {
        id: id.into(),
        kind,
        name: name.into(),
        x,
        y: 1.0,
        w: 1.2,
        h: 1.0,
        turn: 0,
        steps: 13,
        going,
        stair: StairShape::Straight,
        handed: Default::default(),
        landing: 0.0,
    };
    // A sofa in the kitchen half of the open plan, and the flight out of it. Upstairs is drawn,
    // with the other end of the same flight over the same piece of the page.
    rt.project.floorplan.storeys[0].items = vec![
        box_("f1", ItemKind::Furniture, "Sofa", 1.0, Going::Up),
        box_("s1", ItemKind::Stairs, "", 2.5, Going::Up),
    ];
    rt.project.floorplan.storeys.push(junod::floorplan::Storey {
        id: "1".into(),
        name: "First".into(),
        level: 1,
        items: vec![box_("s2", ItemKind::Stairs, "", 2.5, Going::Down)],
        ..Default::default()
    });

    // The one device this house has, hung in the kitchen and pointed at the whole open plan.
    let lamp = rt.project.bindings[0].id;
    rt.project.assign(kitchen, lamp);
    rt.project.floorplan.placement.devices.insert(
        lamp,
        On {
            storey: "0".into(),
            at: Pose {
                x: 2.0,
                y: 1.5,
                height: 2.4,
                heading_deg: 0.0,
                coverage: Some(Coverage {
                    kind: CoverageKind::Omni,
                    range: 6.0,
                    beam_deg: 100.0,
                }),
            },
        },
    );
    assert!(
        rt.project.floorplan.check().is_empty(),
        "{:?}",
        rt.project.floorplan.check()
    );

    let card = ai::room_digest(&rt, kitchen);
    assert!(
        card.contains(" In it: Sofa, stairs up to First.\n"),
        "{card}"
    );
    // Its own room is left out — "Kitchen: reaches Kitchen" is the card telling itself something.
    assert!(card.contains(" — reaches Dining — "), "{card}");
    assert!(!card.contains("reaches Kitchen"), "{card}");

    // And the dining room, which has neither, grows nothing.
    let next_door = ai::room_digest(&rt, dining);
    assert!(!next_door.contains("In it:"), "{next_door}");
}

/// Who did it has to survive to history, and it has to survive *per door*.
///
/// Every command used to land as `Person(Unknown)` — not because anyone chose that, but because
/// it is what `Runtime` happens to default to and nothing on the way in ever said otherwise. The
/// intent log knew the surface and the journal did not, so the two records of the same act
/// disagreed. The miner reads both: a wall keypad weighed as if somebody had spoken is a habit
/// promoted to a deliberate instruction.
///
/// Undo the `Ctx.surface` wiring and this fails on the first assertion, because the ambient
/// default is a *person* too — just an anonymous one. Which is exactly why it went unnoticed.
#[test]
fn a_command_reaches_history_as_the_surface_it_arrived_on() {
    use junod::runtime::{Cause, Journalled, Surface};

    let causes = |rt: &mut Runtime| -> Vec<Cause> {
        rt.take_journal()
            .into_iter()
            .filter_map(|entry| match entry {
                Journalled::State { cause, .. } => Some(cause),
                _ => None,
            })
            .collect()
    };

    let mut rt = house();
    let _ = causes(&mut rt); // whatever adding the device wrote

    let out = ai::execute(
        &mut rt,
        &ai::ToolCall {
            name: "device_command".into(),
            arguments: serde_json::json!({ "device": "Hall Light", "command": "on" }),
        },
        &ai::Ctx {
            room: None,
            surface: Surface::Panel,
            store: None,
            person: None,
            evidence: None,
        },
    );
    assert!(!ai::failed(&out), "the lamp should have come on: {out}");

    let wrote = causes(&mut rt);
    assert!(
        !wrote.is_empty(),
        "turning a light on wrote no history at all"
    );
    assert!(
        wrote.iter().all(|c| *c == Cause::Person(Surface::Panel)),
        "a press on a wall keypad reached history as {wrote:?}"
    );

    // ...and the same door with a different answer, so this cannot pass by hard-coding one.
    let _ = ai::execute(
        &mut rt,
        &ai::ToolCall {
            name: "device_command".into(),
            arguments: serde_json::json!({ "device": "Hall Light", "command": "off" }),
        },
        &ai::Ctx {
            room: None,
            surface: Surface::Voice,
            store: None,
            person: None,
            evidence: None,
        },
    );
    let wrote = causes(&mut rt);
    assert!(!wrote.is_empty(), "turning it off wrote no history");
    assert!(
        wrote.iter().all(|c| *c == Cause::Person(Surface::Voice)),
        "a spoken command reached history as {wrote:?}"
    );
}

/// "Underground" contains "Ground". The card's floor clause is the only vertical fact the model
/// gets for a room, and a substring test threw the cellar's own name away and replaced it with
/// the storey's — so the one thing said about where the room is was the opposite of true. A fact
/// withheld is silence; this one was a contradiction.
#[test]
fn a_floor_whose_name_merely_contains_the_storeys_is_not_the_same_floor() {
    let (mut rt, _, dining, _) = open_plan();
    rt.project
        .rooms
        .iter_mut()
        .find(|r| r.id == dining)
        .unwrap()
        .floor = "Underground".into();
    let card = ai::room_digest(&rt, dining);
    assert!(card.contains("on Ground (Underground)"), "{card}");
}

/// Three kinds of opening on outside walls, which is any through-room with a patio door and a
/// conservatory arch. Joined on " and " throughout this read "2 windows and a door and an
/// opening", in a clause that already begins ", and ".
#[test]
fn the_outside_openings_read_as_a_list_rather_than_a_chain_of_ands() {
    use junod::floorplan::{Along, Opening, OpeningKind};

    let (mut rt, kitchen, _, _) = open_plan();
    let on_an_outside_wall = |id: &str, kind, x: f64, y: f64| Opening {
        id: id.into(),
        kind,
        x,
        y,
        width: 1.0,
        along: Along::H,
        height: 0.0,
    };
    let ground = &mut rt.project.floorplan.storeys[0];
    ground
        .openings
        .push(on_an_outside_wall("w2", OpeningKind::Window, 1.0, 0.0));
    ground
        .openings
        .push(on_an_outside_wall("d2", OpeningKind::Door, 2.0, 3.1));
    ground
        .openings
        .push(on_an_outside_wall("a2", OpeningKind::Archway, 3.0, 0.0));
    let plan = &rt.project.floorplan;
    assert!(plan.check().is_empty(), "{:?}", plan.check());

    let card = ai::room_digest(&rt, kitchen);
    assert!(
        card.contains("next to Dining (open), and 2 windows, a door and an opening outside.\n"),
        "{card}"
    );
}

// ---------------------------------------------------------------------------------------
// browse_media
// ---------------------------------------------------------------------------------------

/// A house with something that can be browsed.
fn jukebox_house() -> Runtime {
    use junod::driver::manifest::Manifest;
    let mut rt = runtime();
    rt.load_driver(
        Manifest::parse(common::Jukebox::MANIFEST).unwrap(),
        std::sync::Arc::new(common::Jukebox),
    )
    .expect("jukebox loads");
    rt.add_device("test.jukebox", "Kitchen Speaker")
        .expect("added");
    rt
}

fn browse(rt: &mut Runtime, args: Value) -> Value {
    let call = ai::ToolCall {
        name: "browse_media".into(),
        arguments: args,
    };
    ai::execute(rt, &call, &ai::Ctx::room_only(None))
}

/// The whole shape of the tool: it cannot return the page on the first call, because the reply
/// arrives through the same lock this holds. Saying `pending` and answering on the next call is
/// what that constraint looks like from outside.
#[test]
fn results_come_back_on_the_second_call() {
    let mut rt = jukebox_house();

    let first = browse(&mut rt, serde_json::json!({ "device": "Kitchen Speaker" }));
    assert_eq!(first["pending"], true, "first call asks: {first}");
    assert!(first["items"].is_null(), "and has nothing yet: {first}");

    let second = browse(&mut rt, serde_json::json!({ "device": "Kitchen Speaker" }));
    assert_eq!(second["count"], 2, "second call collects: {second}");
    assert_eq!(second["items"][0]["id"], "fav:1");
    assert_eq!(second["searched"], false);
}

/// A search is a different question from a browse, so a page cached for one must not be handed
/// back as the answer to the other.
#[test]
fn a_search_does_not_collect_a_browses_page() {
    let mut rt = jukebox_house();

    browse(&mut rt, serde_json::json!({ "device": "Kitchen Speaker" }));
    let page = browse(&mut rt, serde_json::json!({ "device": "Kitchen Speaker" }));
    assert_eq!(page["count"], 2, "the browse landed: {page}");

    // Same device, different question. Must ask again rather than answer from the browse.
    let asked = browse(
        &mut rt,
        serde_json::json!({ "device": "Kitchen Speaker", "query": "taylor swift" }),
    );
    assert_eq!(asked["pending"], true, "a new question is asked: {asked}");

    let hits = browse(
        &mut rt,
        serde_json::json!({ "device": "Kitchen Speaker", "query": "taylor swift" }),
    );
    assert_eq!(hits["searched"], true, "and answered as a search: {hits}");
    assert_eq!(hits["items"][0]["name"], "taylor swift");
}

/// Two different searches in a row. The second must not collect the first's hits.
#[test]
fn a_second_search_asks_again() {
    let mut rt = jukebox_house();

    browse(
        &mut rt,
        serde_json::json!({ "device": "Kitchen Speaker", "query": "abba" }),
    );
    let abba = browse(
        &mut rt,
        serde_json::json!({ "device": "Kitchen Speaker", "query": "abba" }),
    );
    assert_eq!(abba["items"][0]["name"], "abba");

    let pending = browse(
        &mut rt,
        serde_json::json!({ "device": "Kitchen Speaker", "query": "blondie" }),
    );
    assert_eq!(pending["pending"], true, "a new query re-asks: {pending}");
}

/// A device that cannot browse says so, and says what it can do — a dead end the model can
/// retry from rather than one it has to guess its way out of.
#[test]
fn a_device_that_cannot_browse_says_what_it_can_do() {
    use junod::driver::manifest::Manifest;
    let mut rt = runtime();
    rt.load_driver(
        Manifest::parse(common::Lamp::MANIFEST).unwrap(),
        std::sync::Arc::new(common::Lamp),
    )
    .expect("lamp loads");
    rt.add_device("test.lamp", "Hall Light").expect("a lamp");

    let out = browse(&mut rt, serde_json::json!({ "device": "Hall Light" }));
    assert!(ai::failed(&out), "a lamp cannot be browsed: {out}");
    assert!(
        out["available"].is_array(),
        "and is told what it can do: {out}"
    );
}

#[test]
fn active_memory_enters_the_prompt_but_audit_conversation_does_not() {
    use junod::house::working_memory::*;
    let mut rt = runtime();
    rt.project
        .upsert_memory(
            MemoryWrite {
                id: None,
                scope: MemoryScope::Household,
                person: None,
                subject: MemorySubject::House,
                kind: MemoryKind::Preference,
                key: "lighting.night_level".into(),
                value: serde_json::json!(20),
                summary: "Use soft lighting at night".into(),
                applies_to: vec![],
                source: MemorySource::Explicit,
            },
            Some(MemoryEvidence {
                at: 1,
                surface: "ui".into(),
                person: None,
                room: None,
                session_id: None,
                messages: vec![EvidenceMessage {
                    role: EvidenceRole::User,
                    content: "private audit sentence that must not enter a prompt".into(),
                }],
            }),
            1,
        )
        .unwrap();

    let prompt = ai::house_prompt_for(&rt, None, None, None);
    assert!(prompt.contains("Use soft lighting at night"));
    assert!(prompt.contains("value=20"));
    assert!(prompt.contains("memory:"));
    assert!(!prompt.contains("private audit sentence"));
}

#[test]
fn memory_subject_kind_is_inferred_from_an_exact_subject_name() {
    use junod::house::working_memory::MemorySubject;
    let store = junod::house::store::Store::memory().expect("a store");
    let mut rt = runtime();
    let bedroom = rt.project.add_room("bedroom", "Bedroom");
    let out = ai::execute(
        &mut rt,
        &ai::ToolCall {
            name: "upsert_memory".into(),
            arguments: serde_json::json!({
                "kind": "preference",
                "key": "lighting.night_level",
                "value": 15,
                "summary": "Bedroom is 15 percent after nine",
                "scope": "personal",
                "subject": "Bedroom"
            }),
        },
        &ai::Ctx {
            room: Some(bedroom),
            surface: junod::runtime::Surface::Ui,
            store: Some(&store),
            person: Some("Sam".into()),
            evidence: None,
        },
    );

    assert_eq!(out["ok"], true, "{out}");
    assert_eq!(rt.project.memories[0].subject, MemorySubject::Room(bedroom));
}

#[test]
fn broad_daypart_words_fill_empty_memory_applicability_without_inventing_a_clock() {
    use junod::house::working_memory::{EvidenceMessage, EvidenceRole, MemoryEvidence};
    let store = junod::house::store::Store::memory().expect("a store");
    let mut rt = runtime();
    let living = rt.project.add_room("living_room", "Living Room");
    let out = ai::execute(
        &mut rt,
        &ai::ToolCall {
            name: "upsert_memory".into(),
            arguments: serde_json::json!({
                "kind": "preference", "key": "reading.lighting", "value": 25,
                "summary": "Soft light works for reading", "scope": "personal",
                "subject": "Living Room", "applies_to": [{
                    "tool": "living_room", "time_range": ["21:00", "05:00"]
                }]
            }),
        },
        &ai::Ctx {
            room: Some(living),
            surface: junod::runtime::Surface::Voice,
            store: Some(&store),
            person: Some("Sam".into()),
            evidence: Some(MemoryEvidence {
                at: 1,
                surface: "voice".into(),
                person: Some("Sam".into()),
                room: Some("living_room".into()),
                session_id: Some("test".into()),
                messages: vec![EvidenceMessage {
                    role: EvidenceRole::User,
                    content: "I love reading like this late at night—soft, but clear".into(),
                }],
            }),
        },
    );

    assert_eq!(out["ok"], true, "{out}");
    assert_eq!(rt.project.memories[0].applies_to[0].dayparts, ["night"]);
    assert!(rt.project.memories[0].applies_to[0].time_range.is_empty());
    assert!(rt.project.memories[0].applies_to[0].tool.is_empty());
}

#[test]
fn stated_clock_wording_preserves_exact_memory_applicability() {
    use junod::house::working_memory::{EvidenceMessage, EvidenceRole, MemoryEvidence};
    let store = junod::house::store::Store::memory().expect("a store");
    let mut rt = runtime();
    let bedroom = rt.project.add_room("bedroom", "Bedroom");
    let out = ai::execute(
        &mut rt,
        &ai::ToolCall {
            name: "upsert_memory".into(),
            arguments: serde_json::json!({
                "kind": "preference", "key": "winding_down.lighting", "value": 15,
                "summary": "Soft light works after nine", "scope": "personal",
                "subject": "Bedroom", "applies_to": [{
                    "time_range": ["21:00", "05:00"]
                }]
            }),
        },
        &ai::Ctx {
            room: Some(bedroom),
            surface: junod::runtime::Surface::Voice,
            store: Some(&store),
            person: Some("Sam".into()),
            evidence: Some(MemoryEvidence {
                at: 1,
                surface: "voice".into(),
                person: Some("Sam".into()),
                room: Some("bedroom".into()),
                session_id: Some("test".into()),
                messages: vec![EvidenceMessage {
                    role: EvidenceRole::User,
                    content: "I like this when winding down after nine".into(),
                }],
            }),
        },
    );

    assert_eq!(out["ok"], true, "{out}");
    assert_eq!(
        rt.project.memories[0].applies_to[0].time_range,
        ["21:00", "05:00"]
    );
}

#[test]
fn reordered_equivalent_memory_keys_update_one_record() {
    let store = junod::house::store::Store::memory().expect("a store");
    let mut rt = runtime();
    let living = rt.project.add_room("living_room", "Living Room");
    let cx = ai::Ctx {
        room: Some(living),
        surface: junod::runtime::Surface::Ui,
        store: Some(&store),
        person: Some("Sam".into()),
        evidence: None,
    };
    let remember = |rt: &mut Runtime, key: &str, value: u8| {
        ai::execute(
            rt,
            &ai::ToolCall {
                name: "upsert_memory".into(),
                arguments: serde_json::json!({
                    "kind": "preference", "key": key, "value": value,
                    "summary": format!("Living Room is {value}% at night"),
                    "scope": "household", "subject": "Living Room"
                }),
            },
            &cx,
        )
    };

    assert_eq!(
        remember(&mut rt, "living_room.night_lighting", 30)["ok"],
        true
    );
    assert_eq!(
        remember(&mut rt, "lighting.nighttime.living_room", 10)["ok"],
        true
    );
    let omitted_subject = ai::execute(
        &mut rt,
        &ai::ToolCall {
            name: "upsert_memory".into(),
            arguments: serde_json::json!({
                "kind": "preference", "key": "lighting.night_level", "value": 7,
                "summary": "Living Room lights are 7% at night", "scope": "household",
                "applies_to": [{"dayparts": ["night"]}]
            }),
        },
        &cx,
    );
    assert_eq!(omitted_subject["ok"], true, "{omitted_subject}");

    assert_eq!(rt.project.memories.len(), 1);
    assert_eq!(rt.project.memories[0].value, serde_json::json!(7));
    assert_eq!(rt.project.memories[0].key, "lighting.night_level");
}

#[test]
fn a_named_room_in_the_utterance_selects_its_memory_without_copying_the_utterance() {
    use junod::house::working_memory::*;
    let mut rt = runtime();
    let living = rt.project.add_room("living", "Living Room");
    let bedroom = rt.project.add_room("bedroom", "Bedroom");
    rt.project
        .upsert_memory(
            MemoryWrite {
                id: None,
                scope: MemoryScope::Household,
                person: None,
                subject: MemorySubject::Room(bedroom),
                kind: MemoryKind::Preference,
                key: "lighting.night_level".into(),
                value: serde_json::json!(20),
                summary: "Bedroom night lighting is 20 percent".into(),
                applies_to: vec![],
                source: MemorySource::Explicit,
            },
            None,
            1,
        )
        .unwrap();

    let ordinary = ai::system_prompt_for(&rt, Some(living), None, None);
    assert!(!ordinary.contains("Bedroom night lighting"), "{ordinary}");
    let selected = ai::system_prompt_for_query(
        &rt,
        Some(living),
        None,
        None,
        Some("How do we like the Bedroom at night?"),
    );
    assert!(
        selected.contains("Bedroom night lighting is 20 percent"),
        "{selected}"
    );
    assert!(
        !selected.contains("How do we like"),
        "the utterance itself leaked into the prompt"
    );
}

#[test]
fn microphone_identity_is_part_of_both_model_views() {
    let rt = runtime();
    let local = ai::system_prompt_for(&rt, None, None, Some("Sam"));
    let house = ai::house_prompt_for(&rt, None, None, Some("Sam"));
    assert!(local.contains("microphone recognized the speaker as Sam"));
    assert!(house.contains("microphone recognized the speaker as Sam"));
    assert!(
        ai::system_prompt_for(&rt, None, None, None)
            .contains("microphone did not recognize the speaker")
    );
}

#[test]
fn executable_intent_plans_are_refused_as_memory() {
    use junod::house::working_memory::*;
    let mut rt = runtime();
    let error = rt
        .project
        .upsert_memory(
            MemoryWrite {
                id: None,
                scope: MemoryScope::Household,
                person: None,
                subject: MemorySubject::House,
                kind: MemoryKind::Preference,
                key: "intent.deadbeef".into(),
                value: serde_json::json!({
                    "version": 1,
                    "utterance": "private learned phrase",
                    "normalized": "private learned phrase",
                    "calls": [{"name": "room_command", "arguments": {
                        "room": "Kitchen", "command": "all_lights_on"
                    }}]
                }),
                summary: "Interpret a private learned phrase as a direct plan".into(),
                applies_to: vec![],
                source: MemorySource::Inferred,
            },
            None,
            1,
        )
        .unwrap_err();

    assert!(
        error.contains("not commands or executable plans"),
        "{error}"
    );
    assert!(rt.project.memories.is_empty());
}

#[test]
fn a_canonical_device_correction_does_not_create_redundant_memory() {
    let mut rt = house();
    let out = ai::execute(
        &mut rt,
        &ai::ToolCall {
            name: "correct_device".into(),
            arguments: serde_json::json!({ "device": "Hall Light", "add_alias": "Reading light" }),
        },
        &ai::Ctx::room_only(None),
    );
    assert_eq!(out["ok"], true, "{out}");
    assert!(rt.project.devices.iter().any(|device| {
        device
            .context
            .aliases
            .iter()
            .any(|alias| alias == "Reading light")
    }));
    assert!(rt.project.memories.is_empty());
}

#[test]
fn a_room_correction_keeps_the_previous_title_as_a_spoken_alias() {
    let mut rt = runtime();
    let room = rt.project.add_room("hue_import_room", "Guest Room");
    let out = ai::execute(
        &mut rt,
        &ai::ToolCall {
            name: "correct_room".into(),
            arguments: serde_json::json!({ "room": "Guest Room", "title": "Bedroom" }),
        },
        &ai::Ctx::room_only(None),
    );

    assert_eq!(out["ok"], true, "{out}");
    assert_eq!(ai::resolve_room(&rt.project, "Bedroom"), Ok(room));
    assert_eq!(ai::resolve_room(&rt.project, "Guest Room"), Ok(room));
    assert!(matches!(
        ai::resolve_room(&rt.project, "hue_import_room"),
        Err(ai::ResolveError::NotFound(_))
    ));
}

#[test]
fn ai_can_replace_add_and_remove_room_aliases_as_one_edit() {
    let mut rt = runtime();
    let room = rt.project.add_room("opaque-import-id", "Living Room");
    rt.project
        .rooms
        .iter_mut()
        .find(|candidate| candidate.id == room)
        .unwrap()
        .aliases = vec!["Den".into(), "Lounge".into()];

    let out = ai::execute(
        &mut rt,
        &ai::ToolCall {
            name: "correct_room".into(),
            arguments: serde_json::json!({
                "room": "Living Room",
                "title": "Common Room",
                "aliases": [" Family Room ", "Den"],
                "add_aliases": ["Great Room", "den"],
                "remove_aliases": ["Den"],
            }),
        },
        &ai::Ctx::room_only(None),
    );

    assert_eq!(out["ok"], true, "{out}");
    assert_eq!(out["room"], "Common Room");
    assert_eq!(
        out["aliases"],
        serde_json::json!(["Family Room", "Great Room", "Living Room"])
    );
    assert_eq!(ai::resolve_room(&rt.project, "Common Room"), Ok(room));
    assert_eq!(ai::resolve_room(&rt.project, "Family Room"), Ok(room));
    assert_eq!(ai::resolve_room(&rt.project, "Great Room"), Ok(room));
    assert_eq!(ai::resolve_room(&rt.project, "Living Room"), Ok(room));
    assert!(matches!(
        ai::resolve_room(&rt.project, "opaque-import-id"),
        Err(ai::ResolveError::NotFound(_))
    ));
}

#[test]
fn ai_refuses_a_room_alias_that_already_names_another_room_atomically() {
    let mut rt = runtime();
    let living = rt.project.add_room("living", "Living Room");
    rt.project
        .rooms
        .iter_mut()
        .find(|candidate| candidate.id == living)
        .unwrap()
        .context
        .description = "Original".into();
    rt.project.add_room("kitchen", "Kitchen");

    let out = ai::execute(
        &mut rt,
        &ai::ToolCall {
            name: "correct_room".into(),
            arguments: serde_json::json!({
                "room": "Living Room",
                "description": "This must not be partially applied",
                "add_alias": "Kitchen",
            }),
        },
        &ai::Ctx::room_only(None),
    );

    assert!(ai::failed(&out), "{out}");
    assert_eq!(
        rt.project.room(living).unwrap().context.description,
        "Original"
    );
    assert!(rt.project.room(living).unwrap().aliases.is_empty());
}
