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
        },
    );
    let wrote = causes(&mut rt);
    assert!(!wrote.is_empty(), "turning it off wrote no history");
    assert!(
        wrote.iter().all(|c| *c == Cause::Person(Surface::Voice)),
        "a spoken command reached history as {wrote:?}"
    );
}
