//! The API over a real socket.
//!
//! The tool logic is tested elsewhere; what is tested here is the framing around it, because
//! that is what an outside client actually meets. A batch that answers with an object instead
//! of an array, or a notification that gets a body when the spec says it must not, is a bug no
//! amount of correct tool dispatch saves you from — and neither shows up in a test that calls
//! the functions directly.

mod common;

use driver_sdk::proxy::ProxyRegistry;
use junod::api;
use junod::house::store::Store;
use junod::runtime::Runtime;
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;

/// Start core on a free port and return it.
fn start() -> u16 {
    start_with(None)
}

fn start_with(store: Option<Arc<Mutex<Store>>>) -> u16 {
    // Ask the OS for a free port, then hand that number to the server. There is a gap between
    // the two, which is a race a test can live with and a production service cannot — hence
    // it staying here rather than becoming an API.
    let port = TcpListener::bind("127.0.0.1:0")
        .expect("a free port")
        .local_addr()
        .unwrap()
        .port();

    let rt = Arc::new(Mutex::new(Runtime::new(
        ProxyRegistry::bundled().expect("bundled proxies load"),
    )));
    std::thread::spawn(move || {
        let _ = api::serve_with(rt, &format!("127.0.0.1:{port}"), store);
    });

    // Wait for the listener rather than sleeping a guessed interval.
    for _ in 0..100 {
        if TcpStream::connect(("127.0.0.1", port)).is_ok() {
            return port;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    panic!("core never came up on {port}");
}

/// Same wire-level startup as [`start`], but with named demo bindings.  Voice's deterministic
/// directory needs a realistic room/device association rather than the intentionally empty
/// runtime used by most API framing checks.
fn start_demo() -> u16 {
    let port = TcpListener::bind("127.0.0.1:0")
        .expect("a free port")
        .local_addr()
        .unwrap()
        .port();
    let rt = Arc::new(Mutex::new(
        junod::demo::house(ProxyRegistry::bundled().expect("bundled proxies load"))
            .expect("demo house"),
    ));
    std::thread::spawn(move || {
        let _ = api::serve_with(rt, &format!("127.0.0.1:{port}"), None);
    });
    for _ in 0..100 {
        if TcpStream::connect(("127.0.0.1", port)).is_ok() {
            return port;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    panic!("core never came up on {port}");
}

/// A house with one physical light and one logical group, both deliberately present in the
/// stored world document. The API must expose and retain only the physical placement.
fn start_world_group() -> (u16, u32, u32) {
    let port = TcpListener::bind("127.0.0.1:0")
        .expect("a free port")
        .local_addr()
        .unwrap()
        .port();
    let mut runtime = junod::demo::house(ProxyRegistry::bundled().expect("bundled proxies load"))
        .expect("demo house");
    junod::group::load(&mut runtime).expect("group driver loads");
    let member = runtime
        .project
        .devices
        .iter()
        .find(|device| {
            runtime
                .project
                .bindings_of(device.id)
                .any(|binding| binding.proxy_type == "light")
        })
        .expect("demo has a light")
        .id;
    let physical = runtime
        .project
        .bindings_of(member)
        .find(|binding| binding.proxy_type == "light")
        .unwrap()
        .id;
    let group = runtime
        .add_device(junod::group::DRIVER_ID, "All lights")
        .expect("group device installs");
    runtime
        .set_group(member, Some(group))
        .expect("member joins group");
    runtime.recompute_group_contract(group);
    let logical = runtime.project.binding_of(group, 1).unwrap();
    runtime.project.world = serde_json::from_value(world_with_placements(physical, logical))
        .expect("world fixture parses");

    let rt = Arc::new(Mutex::new(runtime));
    std::thread::spawn(move || {
        let _ = api::serve_with(rt, &format!("127.0.0.1:{port}"), None);
    });
    for _ in 0..100 {
        if TcpStream::connect(("127.0.0.1", port)).is_ok() {
            return (port, physical, logical);
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    panic!("core never came up on {port}");
}

fn world_with_placements(physical: u32, logical: u32) -> Value {
    json!({
        "version": 1,
        "floors": [{
            "id": "1f", "name": "Ground floor", "elevation": 0,
            "width": 10, "depth": 10
        }],
        "placements": {
            (physical.to_string()): { "floor_id": "1f", "x": 2, "y": 2 },
            (logical.to_string()): { "floor_id": "1f", "x": 5, "y": 5 }
        }
    })
}

/// Core with the always-available, screen-controlled motion sensor already placed in a room.
fn start_simulator() -> (u16, u32) {
    let port = TcpListener::bind("127.0.0.1:0")
        .expect("a free port")
        .local_addr()
        .unwrap()
        .port();
    let mut runtime = Runtime::new(ProxyRegistry::bundled().expect("bundled proxies load"));
    assert!(runtime.load_simulators() > 0, "simulator drivers load");
    let device = runtime
        .add_device("dummy.sensor.motion", "Test Motion")
        .expect("motion simulator can be added");
    let binding = runtime
        .project
        .binding_of(device, 1)
        .expect("simulator's primary binding");
    let room = runtime.project.add_room("lab", "Lab");
    runtime.project.assign(room, binding);

    let rt = Arc::new(Mutex::new(runtime));
    std::thread::spawn(move || {
        let _ = api::serve_with(rt, &format!("127.0.0.1:{port}"), None);
    });
    for _ in 0..100 {
        if TcpStream::connect(("127.0.0.1", port)).is_ok() {
            return (port, binding);
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    panic!("core never came up on {port}");
}

/// A request, and the raw response. `(status, body)`.
fn request(port: u16, method: &str, path: &str, body: Option<&str>) -> (u16, String) {
    request_with_headers(port, method, path, body, &[])
}

fn request_with_headers(
    port: u16,
    method: &str,
    path: &str,
    body: Option<&str>,
    headers: &[(&str, &str)],
) -> (u16, String) {
    let mut sock = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    let payload = body.unwrap_or("");
    let extra = headers
        .iter()
        .map(|(name, value)| format!("{name}: {value}\r\n"))
        .collect::<String>();
    write!(
        sock,
        "{method} {path} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\n\
         {extra}Content-Length: {}\r\nConnection: close\r\n\r\n{payload}",
        payload.len()
    )
    .expect("write");

    let mut raw = String::new();
    sock.read_to_string(&mut raw).expect("read");

    let status = raw
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let body = raw.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("");
    (status, body.to_string())
}

fn tagged_json(port: u16, session: &str, method: &str, path: &str, body: Option<Value>) -> Value {
    let payload = body.map(|value| value.to_string());
    let (status, text) = request_with_headers(
        port,
        method,
        path,
        payload.as_deref(),
        &[("X-Juno-Test-Session", session)],
    );
    assert_eq!(status, 200, "{method} {path} answered {status}: {text}");
    serde_json::from_str(&text)
        .unwrap_or_else(|error| panic!("{method} {path} sent non-JSON: {error}\n{text}"))
}

fn get_json(port: u16, path: &str) -> Value {
    let (status, text) = request(port, "GET", path, None);
    assert_eq!(status, 200, "GET {path} answered {status}: {text}");
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("GET {path} sent non-JSON: {e}\n{text}"))
}

fn post_json(port: u16, path: &str, body: Value) -> Value {
    let (status, text) = request(port, "POST", path, Some(&body.to_string()));
    assert_eq!(status, 200, "POST {path} answered {status}: {text}");
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("POST {path} sent non-JSON: {e}\n{text}"))
}

#[test]
fn durable_memory_is_managed_matched_prompted_and_forgotten_over_http() {
    let port = start_demo();
    let saved = post_json(
        port,
        "/memory",
        json!({
            "scope": "household", "subject": {"kind": "house"},
            "kind": "preference", "key": "lighting.night_level", "value": 20,
            "summary": "Use 20 percent lighting at night", "source": "explicit",
            "applies_to": [{"tool": "room_command", "command": "all_lights_on", "field": "level", "dayparts": ["night"]}]
        }),
    );
    assert_eq!(saved["ok"], true, "{saved}");
    let id = saved["memory"].as_u64().unwrap();

    let list = get_json(port, "/memories");
    assert_eq!(list["count"], 1);
    assert_eq!(list["memories"][0]["source"], "manual");
    assert_eq!(
        list["memories"][0]["evidence"][0]["messages"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        get_json(
            port,
            "/memories?scope=household&subject=house&kind=preference&source=manual"
        )["count"],
        1
    );
    assert_eq!(get_json(port, "/memories?subject=room:999")["count"], 0);

    let matched = post_json(
        port,
        "/memories/match",
        json!({
            "room": "Kitchen", "daypart": "night",
            "calls": [{"name": "room_command", "arguments": {"room": "Kitchen", "command": "all_lights_on"}}]
        }),
    );
    assert_eq!(matched["matched"], true, "{matched}");
    assert_eq!(matched["memories"][0]["value"], 20);
    assert_eq!(matched["memories"][0]["applies_to"][0]["dayparts"][0], "night");
    let daytime = post_json(
        port,
        "/memories/match",
        json!({
            "room": "Kitchen", "daypart": "day",
            "calls": [{"name": "room_command", "arguments": {"room": "Kitchen", "command": "all_lights_on"}}]
        }),
    );
    assert_eq!(daytime["matched"], false, "{daytime}");

    let prompt = post_json(
        port,
        "/prompt",
        json!({"scope": "house", "room": "Kitchen"}),
    );
    assert!(
        prompt["prompt"]
            .as_str()
            .unwrap()
            .contains("Use 20 percent lighting at night")
    );
    assert!(
        !prompt["prompt"]
            .as_str()
            .unwrap()
            .contains("Manual memory edit:")
    );

    assert_eq!(
        post_json(port, "/memory/forget", json!({"memory": id}))["ok"],
        true
    );
    assert_eq!(get_json(port, "/memories")["count"], 0);
}

#[test]
fn guarded_batch_checks_preferences_and_executes_under_one_core_request() {
    let port = start_demo();
    let saved = post_json(
        port,
        "/memory",
        json!({
            "scope": "household", "subject": {"kind": "house"},
            "kind": "preference", "key": "lighting.night_level", "value": 20,
            "summary": "Use 20 percent lighting at night",
            "applies_to": [{
                "tool": "room_command", "command": "all_lights_on",
                "dayparts": ["night"]
            }]
        }),
    );
    assert_eq!(saved["ok"], true, "{saved}");
    let calls = json!([{"name": "room_command", "arguments": {
        "room": "Kitchen", "command": "all_lights_on"
    }}]);

    let guarded = post_json(
        port,
        "/calls/guarded",
        json!({"room": "Kitchen", "daypart": "night", "calls": calls}),
    );
    assert_eq!(guarded["matched"], true, "{guarded}");
    assert_eq!(guarded["results"], json!([]), "a matched guard executes nothing");
    assert_eq!(guarded["memories"][0]["value"], 20);

    let executed = post_json(
        port,
        "/calls/guarded",
        json!({"room": "Kitchen", "daypart": "day", "calls": calls}),
    );
    assert_eq!(executed["matched"], false, "{executed}");
    assert_eq!(executed["results"].as_array().unwrap().len(), 1);
}

fn local_clock(minute: u32) -> String {
    let minute = minute % (24 * 60);
    format!("{:02}:{:02}", minute / 60, minute % 60)
}

#[test]
fn personal_clock_rules_gate_cached_scene_actions_and_can_be_revised() {
    let port = start_demo();
    let scene = post_json(
        port,
        "/scene/capture",
        json!({"title": "Quiet Evening", "room": "Kitchen"}),
    );
    assert_eq!(scene["ok"], true, "{scene}");
    let scene_id = scene["scene"].as_u64().unwrap();
    let now = junod::house::clock::minute_of_day(junod::house::automation::unix_now());
    let active = [local_clock(now + 24 * 60 - 5), local_clock(now + 5)];
    let inactive = [local_clock(now + 60), local_clock(now + 120)];

    let saved = post_json(
        port,
        "/memory",
        json!({
            "scope": "person", "person": "Sam",
            "subject": {"kind": "scene", "id": scene_id},
            "kind": "preference", "key": "scene.preferred_after_9", "value": true,
            "summary": "Sam prefers Quiet Evening in this clock window",
            "applies_to": [{
                "tool": "room_command", "command": "activate_scene",
                "time_range": active
            }]
        }),
    );
    assert_eq!(saved["ok"], true, "{saved}");
    let memory_id = saved["memory"].as_u64().unwrap();
    let action = json!({
        "room": "Kitchen", "person": "Sam",
        "calls": [{"name": "room_command", "arguments": {
            "room": "Kitchen", "command": "activate_scene",
            "args": {"name": "Quiet Evening"}
        }}]
    });
    assert_eq!(
        post_json(port, "/memories/match", action.clone())["matched"],
        true
    );

    let another_person = {
        let mut value = action.clone();
        value["person"] = json!("Alex");
        value
    };
    assert_eq!(
        post_json(port, "/memories/match", another_person)["matched"],
        false
    );

    // The agent revises the same semantic record rather than adding another cache rule. Its new
    // applicability immediately changes the pre-replay decision made by /memories/match.
    let revised = post_json(
        port,
        "/memory",
        json!({
            "id": memory_id, "scope": "person", "person": "Sam",
            "subject": {"kind": "scene", "id": scene_id},
            "kind": "preference", "key": "scene.preferred_after_9", "value": true,
            "summary": "Sam prefers Quiet Evening in a different clock window",
            "applies_to": [{
                "tool": "room_command", "command": "activate_scene",
                "time_range": inactive
            }]
        }),
    );
    assert_eq!(revised["memory"], memory_id, "{revised}");
    assert_eq!(get_json(port, "/memories")["count"], 1);
    assert_eq!(post_json(port, "/memories/match", action)["matched"], false);
}

#[test]
fn conversations_survive_api_restart_until_explicitly_forgotten() {
    let store = Arc::new(Mutex::new(Store::memory().expect("conversation store")));
    let first = start_with(Some(Arc::clone(&store)));
    let saved = post_json(
        first,
        "/conversation/turn",
        json!({
            "conversation": "installer-chat",
            "said": "Create a kitchen night rule",
            "reply": "Done.",
            "room": "Kitchen",
            "surface": "expo",
            "seconds": 0.342,
            "route": "small",
            "tier": "local",
            "escalated": false,
            "timing": {
                "parse": 0.012,
                "small": 0.330,
                "large": 0.0,
                "review": 0.0,
                "rounds": 1
            },
            "completion_review": {
                "checked": true,
                "complete": true,
                "missing": "",
                "reason": "the complete plan and receipts match",
                "seconds": 0.021
            },
            "tool_calls": [{
                "name": "create_automation",
                "arguments": {"name": "Kitchen Night"},
                "result": {"ok": true, "automation": 41},
                "seconds": 0.018
            }]
        }),
    );
    assert_eq!(saved["ok"], true, "{saved}");

    // A new API/runtime process over the same Core store sees the prior exchange and identity.
    let restarted = start_with(Some(Arc::clone(&store)));
    let context = post_json(
        restarted,
        "/conversation/context",
        json!({
            "conversation": "installer-chat",
            "said": "make that wait ten minutes",
            "budget_chars": 4000
        }),
    );
    assert_eq!(context["stored_turns"], 1, "{context}");
    assert_eq!(
        context["messages"][0]["content"],
        "Create a kitchen night rule"
    );
    assert_eq!(context["references"][0]["kind"], "automation");
    assert_eq!(context["references"][0]["object_id"], "41");

    // The management list is intentionally full-fidelity and cross-client. Prompt context above
    // remains bounded words; the command tester gets provenance and the execution receipt.
    let conversations = get_json(restarted, "/conversations");
    assert_eq!(conversations["count"], 1, "{conversations}");
    assert_eq!(conversations["conversations"][0]["id"], "installer-chat");
    assert_eq!(
        conversations["conversations"][0]["turns"][0]["surface"],
        "expo"
    );
    assert_eq!(
        conversations["conversations"][0]["turns"][0]["tool_calls"][0]["name"],
        "create_automation"
    );
    assert_eq!(
        conversations["conversations"][0]["turns"][0]["route"],
        "small"
    );
    assert_eq!(
        conversations["conversations"][0]["turns"][0]["timing"]["small"],
        0.330
    );
    assert_eq!(
        conversations["conversations"][0]["turns"][0]["completion_review"]["complete"],
        true
    );
    assert_eq!(
        conversations["conversations"][0]["turns"][0]["tool_calls"][0]["seconds"],
        0.018
    );

    assert_eq!(
        post_json(
            restarted,
            "/conversation/forget",
            json!({"conversation": "installer-chat"}),
        )["removed"],
        true
    );
    assert_eq!(
        post_json(
            restarted,
            "/conversation/context",
            json!({"conversation": "installer-chat"}),
        )["stored_turns"],
        0
    );
}

#[test]
fn saved_benchmark_revisions_live_in_core_without_candidate_output() {
    let store = Arc::new(Mutex::new(Store::memory().expect("benchmark store")));
    let first = start_with(Some(Arc::clone(&store)));
    let case = |revision: u64, expected_result: &str| {
        json!({
            "id": "foyer-cleanup",
            "title": "Done in the foyer",
            "complexity": 2,
            "room": "Living Room",
            "person": "AI Test Resident",
            "prompts": ["We are done in the foyer."],
            "why": "Understand indirect room intent.",
            "setup": [{"id": "setup-1", "room": "Foyer", "state": "on", "level": 70}],
            "expected": [{"id": "expected-1", "type": "room_lights", "room": "Foyer", "state": "off"}],
            "benchmark": {
                "status": "saved", "revision": revision,
                "expected_result": expected_result, "setup_mode": "auditor",
                "approved_by": "human",
                "approved_at": "2026-08-22T12:01:00Z",
                "approved_run_at": "2026-08-22T12:00:00Z"
            },
            "result": {"reply": "candidate output must not become ground truth"}
        })
    };
    assert_eq!(
        post_json(
            first,
            "/ai-benchmarks",
            json!({ "cases": [case(1, "Foyer off")] })
        )["ok"],
        true
    );
    assert_eq!(
        post_json(
            first,
            "/ai-benchmarks",
            json!({ "cases": [case(2, "Foyer off; Living Room unchanged")] })
        )["count"],
        2
    );

    let restarted = start_with(Some(Arc::clone(&store)));
    let saved = get_json(restarted, "/ai-benchmarks");
    assert_eq!(saved["count"], 2, "{saved}");
    assert!(saved["cases"][0].get("result").is_none(), "{saved}");
    assert_eq!(saved["cases"][1]["benchmark"]["revision"], 2);

    let mut draft = case(3, "This must not be admitted");
    draft["benchmark"]["status"] = json!("draft");
    assert!(
        post_json(restarted, "/ai-benchmarks", json!({ "cases": [draft] }))["error"]
            .as_str()
            .is_some_and(|error| error.contains("draft"))
    );
    assert_eq!(get_json(restarted, "/ai-benchmarks")["count"], 2);
}

#[test]
fn editable_ai_system_configuration_is_active_and_durable() {
    let store = Arc::new(Mutex::new(Store::memory().expect("AI configuration store")));
    let first = start_with(Some(Arc::clone(&store)));
    let defaults = get_json(first, "/ai-system?scope=room");
    assert_eq!(defaults["scope"], "room");
    assert_eq!(defaults["customized"], false);
    assert!(
        defaults["template"]
            .as_str()
            .is_some_and(|template| template.contains("{{runtime_context}}"))
    );
    assert_eq!(defaults["fields"].as_array().map(Vec::len), Some(9));

    let mut tools = defaults["tools"].clone();
    let tool_list = tools.as_array_mut().expect("editable tool list");
    let disabled_name = tool_list[0]["name"].as_str().unwrap().to_string();
    tool_list[0]["enabled"] = json!(false);
    tool_list[1]["description"] = json!("A deliberately customized model-facing description.");
    let template = "CUSTOM HOUSE MANAGER\n{{house_name}}\n{{runtime_context}}";
    let saved = post_json(
        first,
        "/ai-system",
        json!({ "scope": "room", "template": template, "tools": tools }),
    );
    assert_eq!(saved["ok"], true, "{saved}");

    let active = get_json(first, "/ai-system?scope=room");
    assert_eq!(active["customized"], true);
    assert!(
        active["active_prompt"]
            .as_str()
            .is_some_and(|prompt| prompt.starts_with("CUSTOM HOUSE MANAGER"))
    );
    assert!(
        !get_json(first, "/tools")
            .as_array()
            .unwrap()
            .iter()
            .any(|tool| tool["function"]["name"] == disabled_name)
    );

    let restarted = start_with(Some(Arc::clone(&store)));
    let durable = get_json(restarted, "/ai-system?scope=room");
    assert_eq!(durable["template"], template);
    assert_eq!(
        get_json(restarted, "/prompt?scope=room")["prompt"],
        durable["active_prompt"]
    );

    let mut invalid_tools = durable["tools"].clone();
    invalid_tools.as_array_mut().unwrap()[0]["parameters"]["type"] = json!("string");
    let invalid = post_json(
        restarted,
        "/ai-system",
        json!({ "scope": "room", "template": template, "tools": invalid_tools }),
    );
    assert!(
        invalid["error"]
            .as_str()
            .is_some_and(|error| error.contains("type") && error.contains("object"))
    );
    assert_eq!(
        get_json(restarted, "/ai-system?scope=room")["template"],
        template
    );

    assert_eq!(
        post_json(
            restarted,
            "/ai-system",
            json!({ "scope": "room", "template": "", "tools": [], "reset_all": true }),
        )["ok"],
        true
    );
    let reset = get_json(restarted, "/ai-system?scope=room");
    assert_eq!(reset["customized"], false);
    assert!(
        reset["tools"]
            .as_array()
            .unwrap()
            .iter()
            .all(|tool| tool["enabled"] == true && tool["customized"] == false)
    );
}

#[test]
fn browser_ai_test_project_knowledge_is_restored_after_its_oracle_reads_it() {
    let store = Arc::new(Mutex::new(Store::memory().unwrap()));
    let server = start_with(Some(Arc::clone(&store)));
    let (preflight, _) = request_with_headers(
        server,
        "OPTIONS",
        "/snapshot",
        None,
        &[
            ("Origin", "http://localhost:7421"),
            ("Access-Control-Request-Headers", "x-juno-test-session"),
        ],
    );
    assert_eq!(
        preflight, 204,
        "tagged browser reads must pass CORS preflight"
    );
    let original = get_json(server, "/house-settings");
    let original_memories = get_json(server, "/memories");
    let original_notes = get_json(server, "/notes");

    let first = post_json(server, "/tests/sessions", json!({}));
    let second = post_json(server, "/tests/sessions", json!({}));
    let a = first["session_id"].as_str().expect("first session id");
    let b = second["session_id"].as_str().expect("second session id");
    assert_ne!(a, b);
    assert_eq!(first["testing_mode"], true);
    assert_eq!(first["live_testing_mode"], false);
    assert_eq!(get_json(server, "/house-settings")["testing_mode"], false);
    assert_eq!(
        tagged_json(server, a, "GET", "/house-settings", None)["testing_mode"],
        true
    );
    assert_eq!(
        tagged_json(server, b, "GET", "/house-settings", None)["testing_mode"],
        true
    );

    let memory = tagged_json(
        server,
        a,
        "POST",
        "/memory",
        Some(json!({
            "scope": "household",
            "subject": { "kind": "house" },
            "kind": "fact",
            "key": "test.sandbox",
            "value": "temporary",
            "summary": "Temporary browser test knowledge",
            "applies_to": []
        })),
    );
    assert_eq!(memory["ok"], true, "{memory}");
    let note = tagged_json(
        server,
        a,
        "POST",
        "/context/notes/propose",
        Some(json!({
            "subject": "house",
            "note": "Temporary browser-test observation",
            "because": "sandbox cleanup test"
        })),
    );
    assert_eq!(note["ok"], true, "{note}");
    let corrected = tagged_json(
        server,
        a,
        "POST",
        "/call",
        Some(json!({
            "name": "correct_house",
            "arguments": { "description": "Temporary test description" }
        })),
    );
    assert_eq!(corrected["ok"], true, "{corrected}");
    assert_eq!(
        tagged_json(server, a, "GET", "/memories", None)["count"],
        original_memories["count"].as_u64().unwrap() + 1
    );
    assert_eq!(
        tagged_json(server, a, "GET", "/house-settings", None)["description"],
        "Temporary test description"
    );
    assert_eq!(
        tagged_json(server, b, "GET", "/memories", None)["count"],
        original_memories["count"]
    );
    assert_eq!(
        get_json(server, "/memories")["count"],
        original_memories["count"]
    );
    assert_eq!(
        get_json(server, "/house-settings")["description"],
        original["description"]
    );
    assert_eq!(
        get_json(server, "/notes")["notes"]
            .as_array()
            .unwrap()
            .len(),
        original_notes["notes"].as_array().unwrap().len()
    );

    let ended = tagged_json(server, a, "DELETE", "/tests/session", None);
    assert_eq!(ended["ended"], true, "{ended}");
    assert!(tagged_json(server, a, "GET", "/snapshot", None)["error"].is_string());
    assert_eq!(
        tagged_json(server, b, "GET", "/snapshot", None)["testing_mode"],
        true
    );
    assert_eq!(
        tagged_json(server, b, "DELETE", "/tests/session", None)["ended"],
        true
    );

    // Dropping both in-memory databases leaves the persistent store byte-for-byte authoritative.
    assert!(store.lock().load_project().unwrap().is_none());
}

#[test]
fn executable_intent_records_are_refused_by_the_memory_api() {
    let port = start_demo();
    let saved = post_json(
        port,
        "/memory",
        json!({
            "scope": "household", "subject": {"kind": "house"},
            "kind": "preference", "key": "intent.1234",
            "value": {
                "version": 1, "utterance": "movie time", "normalized": "movie time",
                "calls": [{"name": "room_command", "arguments": {
                    "room": "Kitchen", "command": "all_lights_off"
                }}]
            },
            "summary": "Interpret movie time as a direct plan", "source": "inferred",
            "applies_to": [{"tool": "room_command", "command": "all_lights_off"}]
        }),
    );
    assert!(
        saved["error"]
            .as_str()
            .is_some_and(|error| error.contains("not commands")),
        "{saved}"
    );
    assert_eq!(get_json(port, "/memories")["count"], 0);
}

#[test]
fn a_distinct_preference_may_accompany_a_canonical_edit() {
    let store = Arc::new(Mutex::new(Store::memory().expect("memory store")));
    let port = start_with(Some(store));
    let answer = post_json(
        port,
        "/calls",
        json!({"calls": [
            {"name": "correct_house", "arguments": {"description": "A warm modern home"}},
            {"name": "upsert_memory", "arguments": {
                "kind": "preference", "key": "lighting.night_level", "value": 20,
                "summary": "Use 20 percent lighting at night",
                "applies_to": [{"tool": "room_command", "command": "all_lights_on", "field": "level", "dayparts": ["night"]}]
            }}
        ]}),
    );
    assert_eq!(answer["results"][0]["result"]["ok"], true, "{answer}");
    assert_eq!(answer["results"][1]["result"]["ok"], true, "{answer}");
    assert_eq!(get_json(port, "/memories")["count"], 1);
}

#[test]
fn light_groups_are_control_targets_but_never_world_model_fixtures() {
    let (port, physical, logical) = start_world_group();

    let exposed = get_json(port, "/world-model");
    assert!(
        exposed["placements"].get(&physical.to_string()).is_some(),
        "the member light remains placed"
    );
    assert!(
        exposed["placements"].get(&logical.to_string()).is_none(),
        "a stale logical group placement is hidden at the read boundary"
    );

    let (status, text) = request(
        port,
        "PUT",
        "/world-model",
        Some(&world_with_placements(physical, logical).to_string()),
    );
    assert_eq!(status, 200, "PUT answered {status}: {text}");
    let saved: Value = serde_json::from_str(&text).expect("save reply is JSON");
    assert_eq!(saved["ok"], true, "{saved}");
    assert_eq!(saved["unplaced"], json!([logical]));

    let after = get_json(port, "/world-model");
    assert!(after["placements"].get(&physical.to_string()).is_some());
    assert!(after["placements"].get(&logical.to_string()).is_none());
}

#[test]
fn microphone_zero_reference_survives_the_public_world_model_api() {
    let port = start();
    let model = json!({
        "version": 1,
        "north_bearing_deg": 15,
        "floors": [{
            "id": "ground", "name": "Ground floor", "elevation": 0,
            "width": 10, "depth": 8, "ceiling_height": 2.6
        }],
        "placements": {},
        "microphones": {
            "juno-c59c": {
                "floor_id": "ground", "x": 3.25, "y": 2.5,
                "height": 0.8, "usb_heading_deg": 270
            }
        }
    });

    let (status, text) = request(port, "PUT", "/world-model", Some(&model.to_string()));
    assert_eq!(status, 200, "PUT answered {status}: {text}");
    let saved: Value = serde_json::from_str(&text).expect("save reply is JSON");
    assert_eq!(saved["ok"], true, "{saved}");

    let exposed = get_json(port, "/world-model");
    assert_eq!(exposed["microphones"]["juno-c59c"]["floor_id"], "ground");
    assert_eq!(exposed["microphones"]["juno-c59c"]["x"], 3.25);
    assert_eq!(
        exposed["microphones"]["juno-c59c"]["usb_heading_deg"],
        json!(270.0)
    );
}

#[test]
fn the_whole_surface_answers_over_http() {
    let port = start();

    // -- the tool listing ---------------------------------------------------------------
    let (status, text) = request(port, "GET", "/tools", None);
    assert_eq!(status, 200);
    let tools: Value = serde_json::from_str(&text).expect("tools are JSON");
    assert_eq!(tools.as_array().unwrap().len(), junod::api::ai::TOOLS.len());

    // -- a batch ------------------------------------------------------------------------
    let reply = post_json(
        port,
        "/calls",
        json!({ "calls": [
            { "name": "list_rooms", "arguments": {} },
            { "name": "list_devices", "arguments": {} },
        ]}),
    );
    let results = reply["results"].as_array().expect("an array of results");
    assert_eq!(results.len(), 2, "one result per call, always");
    // Named, not just ordered — the caller has to pair each with a `tool_call_id`.
    assert_eq!(results[0]["name"], "list_rooms");
    assert_eq!(results[1]["name"], "list_devices");
    assert!(results[0]["result"]["rooms"].is_array());
    assert!(results[1]["result"]["devices"].is_array());
    assert!(
        results.iter().all(|result| result["seconds"].is_f64()),
        "each tool receipt carries its own execution time: {results:?}"
    );

    // A bad call inside a batch fails alone. Taking the whole batch down would lose the
    // results of calls that did work, and the model would have to redo them.
    let reply = post_json(
        port,
        "/calls",
        json!({ "calls": [
            { "name": "list_rooms", "arguments": {} },
            { "name": "not_a_tool", "arguments": {} },
        ]}),
    );
    let results = reply["results"].as_array().unwrap();
    assert!(results[0]["result"].get("error").is_none());
    assert!(results[1]["result"]["error"].is_string());

    let empty = post_json(port, "/calls", json!({ "calls": [] }));
    assert!(
        empty["error"].is_string(),
        "an empty batch is a mistake, not a no-op"
    );
}

#[test]
fn rooms_keep_the_legacy_count_and_offer_the_voice_device_directory() {
    let port = start_demo();
    let response = get_json(port, "/rooms");
    let rooms = response["rooms"].as_array().expect("room list");
    let named = rooms
        .iter()
        .find(|room| room["devices"].as_u64().unwrap_or(0) > 0)
        .expect("demo has a room with a device");
    let names = named["device_names"].as_array().expect("voice directory");
    let directory = named["device_directory"]
        .as_array()
        .expect("voice command directory");

    assert_eq!(names.len() as u64, named["devices"].as_u64().unwrap());
    assert_eq!(directory.len(), names.len());
    assert!(
        names.iter().all(|name| name.is_string()),
        "canonical names only: {names:?}"
    );
    assert!(
        directory.iter().all(|device| {
            device["name"].is_string()
                && device["aliases"].is_array()
                && device["commands"].is_array()
        }),
        "canonical names, spoken aliases and Core contract commands: {directory:?}"
    );
    assert!(named["scenes"].is_array(), "scene recall directory: {named}");
    assert!(named["floor"].is_string(), "plural floor selector: {named}");
    assert!(named["labels"].is_array(), "plural label selectors: {named}");

    let live = get_json(port, "/room?name=Kitchen");
    assert!(live["lighting"]["lights"].is_array(), "structured light state: {live}");
    assert!(
        matches!(live["lighting"]["state"].as_str(), Some("on" | "off" | "mixed" | "unknown" | "none")),
        "bounded aggregate state: {live}"
    );
}

#[test]
fn item_and_room_context_can_be_authored_over_the_configurator_api() {
    let port = start_demo();
    let before = get_json(port, "/project");
    let device = before["devices"][0]["id"].as_u64().expect("a demo device");
    let room = before["rooms"][0]["id"].as_u64().expect("a demo room");
    let previous_room_title = before["rooms"][0]["title"]
        .as_str()
        .expect("a titled demo room")
        .to_string();

    let item = post_json(
        port,
        "/device/context",
        json!({
            "device": device,
            "aliases": [" reading light ", "Reading Light"],
            "description": " Beside the sofa ",
            "notes": ["Used for books"],
            "facts": {"purpose": "reading", "watts": 9},
        }),
    );
    assert_eq!(item["ok"], true, "{item}");

    let room_reply = post_json(
        port,
        "/room/update",
        json!({
            "room": room,
            "title": "Conversation Room",
            "aliases": [" den "],
            "labels": ["Open-Plan", "open-plan"],
            "description": " West-facing windows ",
            "notes": ["Bright after lunch"],
            "facts": {"seating": 6},
        }),
    );
    assert_eq!(room_reply["ok"], true, "{room_reply}");

    let after = get_json(port, "/project");
    let item = after["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|candidate| candidate["id"].as_u64() == Some(device))
        .unwrap();
    assert_eq!(item["aliases"], json!(["reading light"]));
    assert_eq!(item["description"], "Beside the sofa");
    assert_eq!(item["facts"]["watts"], 9);

    let room = after["rooms"]
        .as_array()
        .unwrap()
        .iter()
        .find(|candidate| candidate["id"].as_u64() == Some(room))
        .unwrap();
    assert_eq!(room["labels"], json!(["open-plan"]));
    assert_eq!(room["facts"]["seating"], 6);
    assert_eq!(room["title"], "Conversation Room");
    let aliases = room["aliases"].as_array().expect("room aliases");
    assert!(aliases.iter().any(|alias| alias == "den"));
    assert!(
        aliases
            .iter()
            .any(|alias| alias == previous_room_title.as_str())
    );
}

#[test]
fn dummy_sensor_reports_cross_the_real_core_event_path() {
    let (port, binding) = start_simulator();

    let project = get_json(port, "/project");
    let device = project["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|device| device["name"] == "Test Motion")
        .expect("simulator is in the configurator project");
    assert_eq!(device["dummy"], true, "configurator labels it: {device}");

    let offered: Vec<_> = project["drivers"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|driver| driver["driver_id"].as_str())
        .collect();
    assert!(
        offered.iter().all(|driver| !driver.starts_with("dummy.")),
        "simulators are an internal implementation, not addable drivers: {offered:?}"
    );

    let before = get_json(port, "/snapshot");
    let tile = &before["rooms"][0]["devices"][0];
    assert_eq!(tile["dummy"], true, "webui labels it: {tile}");
    assert!(
        tile["states"]
            .as_array()
            .is_some_and(|states| !states.is_empty()),
        "webui receives a schema for fake reports: {tile}"
    );

    let sent = post_json(
        port,
        "/dev/set",
        json!({ "binding": binding, "key": "detected", "value": true }),
    );
    assert_eq!(sent["ok"], true, "{sent}");
    assert!(
        sent["events"].as_array().is_some(),
        "events are returned: {sent}"
    );

    let after = get_json(port, "/snapshot");
    assert_eq!(
        after["rooms"][0]["devices"][0]["raw"]["detected"], true,
        "the injected report becomes Core state"
    );
}

/// A stand-in device that answers one request with whatever bytes it is given.
fn serve_once(payload: Vec<u8>) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a free port");
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let Ok((mut sock, _)) = listener.accept() else {
            return;
        };
        let mut discard = [0u8; 1024];
        let _ = sock.read(&mut discard);
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n",
            payload.len()
        );
        let _ = sock.write_all(head.as_bytes());
        let _ = sock.write_all(&payload);
    });
    port
}

#[test]
fn artwork_comes_back_byte_for_byte() {
    // The whole reason `fetch_binary` exists. The driver-facing fetch decodes the body as a
    // string, and `from_utf8_lossy` quietly replaces every byte that is not valid UTF-8 with
    // U+FFFD — which for a JPEG is most of them. Nothing about the image looks wrong until
    // you try to open it, so the check is that the bytes are the same bytes.
    let image: Vec<u8> = (0u8..=255).chain([0, 0, 0xFF, 0xD8, 0xFF]).collect();
    let port = serve_once(image.clone());

    let (status, mime, body) =
        junod::transport::Http::fetch_binary(&format!("http://127.0.0.1:{port}/query/icon/12"))
            .expect("the device answers");

    assert_eq!(status, 200);
    assert_eq!(mime, "image/jpeg");
    assert_eq!(
        body, image,
        "the picture must survive the round trip intact"
    );
}

#[test]
fn asking_for_artwork_that_is_not_there_is_a_404_not_a_hang() {
    let port = start();
    let (status, _) = request(port, "GET", "/artwork?binding=999&i=0", None);
    assert_eq!(status, 404);
}

// ---------------------------------------------------------------------------------------
// Suggestions, over the wire
// ---------------------------------------------------------------------------------------
//
// The miner is tested in `insight.rs` and the tools in `ai_tools.rs`. What is tested here is
// the seam between them: that a controller with a store offers what it noticed, that accepting
// one really installs a rule, and that a controller *without* a store says so instead of
// pretending it has nothing to suggest. The last one matters because "no suggestions" and "no
// history is being kept" look identical from outside and mean completely different things.

#[test]
fn a_controller_with_no_store_says_so_rather_than_looking_empty() {
    let port = start();
    let (status, text) = request(port, "GET", "/suggestions", None);
    assert_eq!(status, 200);
    let body: Value = serde_json::from_str(&text).unwrap();
    assert!(
        body["error"]
            .as_str()
            .is_some_and(|e| e.contains("history")),
        "it should name what is missing: {body}"
    );
}

#[test]
fn nothing_is_offered_to_a_household_until_something_has_reviewed_it() {
    let (port, store, house) = start_house();
    a_month_of_evenings(&store, &house);

    // Mining alone offers nothing. This is the gate: a routine nobody has checked must not reach
    // the people who live there.
    let mined = post_json(port, "/suggestions/refresh", json!({}));
    assert_eq!(
        mined["suggestions"].as_array().map(Vec::len),
        Some(0),
        "an unreviewed routine must not be offerable: {mined}"
    );

    // It is queued for a reviewer, with the house alongside it — a review of a routine without
    // the house is the arithmetic again, which core already did.
    let (_, text) = request(port, "GET", "/suggestions/unreviewed", None);
    let waiting: Value = serde_json::from_str(&text).unwrap();
    let routines = waiting["routines"].as_array().expect("a list");
    assert!(
        !routines.is_empty(),
        "it should be waiting for review: {waiting}"
    );
    let first = &routines[0];
    assert!(
        first["rule"].as_str().is_some_and(|r| r.contains("Hall")),
        "{first}"
    );
    assert!(first["touches"].is_array(), "the devices it names: {first}");
    assert!(
        waiting["house"]["rooms"]
            .as_array()
            .is_some_and(|r| !r.is_empty()),
        "and the house it is in: {waiting}"
    );
}

#[test]
fn suggestions_are_offered_accepted_and_then_not_offered_again() {
    let (port, store, house) = start_house();
    a_month_of_evenings(&store, &house);
    approve_everything(port);

    let (status, text) = request(port, "POST", "/suggestions/refresh", Some("{}"));
    assert_eq!(status, 200);
    let body: Value = serde_json::from_str(&text).unwrap();
    let offered = body["suggestions"].as_array().expect("a list").clone();
    assert!(!offered.is_empty(), "nothing was noticed: {body}");

    // Everything a person needs in order to answer, in the payload: the rule in words, the
    // reason it is being asked, and the compiled document so the editor can open it.
    let first = &offered[0];
    assert!(
        first["summary"]
            .as_str()
            .is_some_and(|s| s.contains("Hall")),
        "{first}"
    );
    assert!(
        first["evidence"].as_str().is_some_and(|s| !s.is_empty()),
        "{first}"
    );
    assert!(
        first["doc"]["trigger"].is_array(),
        "the rule itself travels too: {first}"
    );
    assert!(first["confidence"].as_i64().unwrap_or(0) >= 80, "{first}");

    // Accept it, and a real rule exists.
    let id = first["id"].as_i64().unwrap();
    let accepted = post_json(port, "/suggestions/accept", json!({ "suggestion": id }));
    assert_eq!(accepted["ok"], true, "{accepted}");
    let automation = accepted["automation"].as_i64().expect("a rule id");

    let (_, text) = request(port, "GET", "/automations", None);
    let listed: Value = serde_json::from_str(&text).unwrap();
    let rules = listed["automations"].as_array().unwrap();
    assert!(
        rules
            .iter()
            .any(|r| r["id"].as_i64() == Some(automation) && r["created_by"] == "suggested"),
        "the rule should be there and say where it came from: {listed}"
    );

    // And it is not offered a second time.
    let again = post_json(port, "/suggestions/refresh", json!({}));
    assert!(
        !again["suggestions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["id"].as_i64() == Some(id)),
        "already accepted: {again}"
    );
}

#[test]
fn initial_ai_setup_is_verified_and_waits_for_an_installer_before_activation() {
    let (port, lamp, sensor) = start_initial_setup_house();
    let before = get_json(port, "/automations");
    assert_eq!(before["automations"].as_array().map(Vec::len), Some(0));

    let document = json!({
        "name": "Hall motion light",
        "enabled": true,
        "created_by": "ai",
        "trigger": [{
            "kind": "state", "binding": sensor, "key": "detected", "to": true
        }],
        "condition": [],
        "action": [{
            "kind": "device", "binding": lamp, "command": "on", "args": {}
        }]
    });
    let staged = post_json(
        port,
        "/automation/setup/proposals",
        json!({"proposals": [{
            "automation": document,
            "why": "The Hall Sensor and Hall Light are placed together on the hall path."
        }]}),
    );
    assert_eq!(staged["ok"], true, "{staged}");
    assert_eq!(staged["proposals"][0]["kind"], "initial_setup");
    assert_eq!(staged["proposals"][0]["review"], "approved");
    assert_eq!(staged["proposals"][0]["verification"]["ok"], true);

    let still_waiting = get_json(port, "/automations");
    assert_eq!(
        still_waiting["automations"].as_array().map(Vec::len),
        Some(0),
        "generation must not make a live rule: {still_waiting}"
    );
    let queue = get_json(port, "/suggestions");
    let proposal = queue["suggestions"]
        .as_array()
        .and_then(|rows| rows.iter().find(|row| row["kind"] == "initial_setup"))
        .expect("the durable installer queue");
    let id = proposal["id"].as_i64().expect("proposal id");

    let accepted = post_json(port, "/suggestions/accept", json!({"suggestion": id}));
    assert_eq!(accepted["ok"], true, "{accepted}");
    let live = get_json(port, "/automations");
    assert!(
        live["automations"].as_array().is_some_and(|rules| {
            rules
                .iter()
                .any(|rule| rule["name"] == "Hall motion light" && rule["created_by"] == "ai")
        }),
        "installer approval should activate the AI-authored rule: {live}"
    );
}

#[test]
fn revising_a_setup_suggestion_stays_staged_until_the_revised_rule_is_approved() {
    let (port, lamp, sensor) = start_initial_setup_house();
    let document = json!({
        "name": "Hall motion light",
        "enabled": true,
        "created_by": "ai",
        "trigger": [{
            "kind": "state", "binding": sensor, "key": "detected", "to": true
        }],
        "condition": [],
        "action": [{
            "kind": "device", "binding": lamp, "command": "on", "args": {}
        }]
    });
    let staged = post_json(
        port,
        "/automation/setup/proposals",
        json!({"proposals": [{
            "automation": document,
            "why": "The sensor and light cover the same hall path."
        }]}),
    );
    let id = staged["proposals"][0]["id"].as_i64().expect("proposal id");

    let mut revised_document = document;
    revised_document["name"] = json!("Gentle hall arrival");
    let revised = post_json(
        port,
        "/suggestions/revise",
        json!({
            "suggestion": id,
            "automation": revised_document,
            "note": "Use a gentler installer-facing name.",
            "source": "ui"
        }),
    );
    assert_eq!(revised["ok"], true, "{revised}");
    assert_eq!(revised["suggestion"]["doc"]["name"], "Gentle hall arrival");
    assert_eq!(revised["suggestion"]["review"], "amended");
    assert_eq!(
        get_json(port, "/automations")["automations"]
            .as_array()
            .map(Vec::len),
        Some(0),
        "saving a revision must not activate it"
    );

    let accepted = post_json(port, "/suggestions/accept", json!({"suggestion": id}));
    assert_eq!(accepted["ok"], true, "{accepted}");
    let live = get_json(port, "/automations");
    assert!(
        live["automations"].as_array().is_some_and(|rules| {
            rules
                .iter()
                .any(|rule| rule["name"] == "Gentle hall arrival" && rule["created_by"] == "ui")
        }),
        "approval should activate the revised document: {live}"
    );
}

#[test]
fn a_dismissed_suggestion_stays_dismissed_across_a_refresh() {
    let (port, store, house) = start_house();
    a_month_of_evenings(&store, &house);
    approve_everything(port);

    let offered = post_json(port, "/suggestions/refresh", json!({}));
    let id = offered["suggestions"][0]["id"]
        .as_i64()
        .expect("something noticed");

    let no = post_json(port, "/suggestions/dismiss", json!({ "suggestion": id }));
    assert_eq!(no["status"], "dismissed");

    // The history has not changed, so the miner finds the same pattern. Asking again would be
    // the bug — this is the property that decides whether the feature is welcome at all.
    let again = post_json(port, "/suggestions/refresh", json!({}));
    assert!(
        !again["suggestions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["id"].as_i64() == Some(id)),
        "it was turned down: {again}"
    );
}

/// Stand in for the reviewer: approve everything waiting, over the real endpoint.
///
/// The tests below are about the household's half of the exchange, and nothing gets there
/// unreviewed — so they have to get past the gate first, the same way the `ai` layer does.
fn approve_everything(port: u16) {
    // Mine first: nothing is waiting for a reviewer until the miner has run, and on a real
    // controller that is the hourly pass rather than anything a test can wait for.
    let _ = post_json(port, "/suggestions/refresh", json!({}));
    let (_, text) = request(port, "GET", "/suggestions/unreviewed", None);
    let waiting: Value = serde_json::from_str(&text).unwrap();
    for routine in waiting["routines"].as_array().cloned().unwrap_or_default() {
        let id = routine["id"].as_i64().expect("an id");
        let reply = post_json(
            port,
            "/suggestions/review",
            json!({
                "routine": id,
                "verdict": "approve",
                "notes": "sensible for this house",
                "spoken": "Shall I take care of that for you?",
            }),
        );
        assert_eq!(reply["ok"], true, "{reply}");
        assert_eq!(reply["review"], "approved");
    }
}

/// The bindings a `start_house` controller has.
struct House {
    lamp: u32,
    sensor: u32,
}

/// Twenty evenings of somebody switching the hall light off a while after the room goes quiet.
///
/// Written straight into history rather than played through the runtime, because what these
/// tests are about is the HTTP surface — but it has to be a house the miner really finds
/// something in, or they would pass by finding nothing.
fn a_month_of_evenings(store: &Arc<Mutex<Store>>, house: &House) {
    use junod::runtime::{Cause, Journalled};
    let store = store.lock();
    // Counted back from today rather than from a fixed date, because these go through the real
    // endpoint and the miner only looks at the last month. A fixed date passes for a while and
    // then quietly stops finding anything.
    let today = junod::house::automation::unix_now();
    let state = |binding, key: &str, value, cause| Journalled::State {
        binding,
        key: key.into(),
        value,
        cause,
        by: Default::default(),
    };
    for day in 0..20 {
        let evening = today - (20 - day) * 86_400;
        for (at, entry) in [
            (
                evening,
                state(house.sensor, "detected", json!(true), Cause::Device),
            ),
            (
                evening + 10,
                state(house.lamp, "on", json!(true), Cause::PERSON),
            ),
            (
                evening + 300,
                state(house.sensor, "detected", json!(false), Cause::Device),
            ),
            (
                evening + 820,
                state(house.lamp, "on", json!(false), Cause::PERSON),
            ),
        ] {
            store.record_at(at, &[entry]).unwrap();
        }
    }
}

// ---------------------------------------------------------------------------------------
// What was asked for, not only what changed
// ---------------------------------------------------------------------------------------
//
// A request that fails changes nothing, so an effects-only history has no trace of it at all —
// and a request that keeps failing is the single clearest thing a household ever says about what
// it wants the house to have. These check that the call path writes it down, on both doors.

/// The intent rows, oldest first, as `(surface, tool, target, outcome)`.
fn intents(store: &Arc<Mutex<Store>>) -> Vec<(String, String, String, String)> {
    let store = store.lock();
    // Read through the public window rather than the table: `unmet_requests` is what anything
    // downstream actually sees, so a row it cannot see may as well not be there.
    let all = store.unmet_requests(0, 50).unwrap();
    all.into_iter()
        .map(|u| (String::new(), String::new(), u.target, u.outcome))
        .collect()
}

#[test]
fn a_request_for_a_device_this_house_does_not_have_is_recorded() {
    let (port, store, _house) = start_house();

    let answer = post_json(
        port,
        "/call",
        json!({
            "name": "device_command",
            "arguments": { "device": "Porch Light", "command": "on" },
            "said": "turn on the porch light",
            "surface": "voice",
        }),
    );
    assert!(
        answer.get("error").is_some(),
        "there is no porch light: {answer}"
    );

    let unmet = intents(&store);
    assert_eq!(unmet.len(), 1, "{unmet:?}");
    // Their words, not what core nearly matched them to. The whole point: when resolution failed
    // the words are the only thing there is.
    assert_eq!(unmet[0].2, "Porch Light");
    assert_eq!(unmet[0].3, "not_found");
}

#[test]
fn asking_the_same_missing_thing_repeatedly_aggregates_into_one_finding() {
    // Eleven failures are not eleven findings, and nothing downstream should have to work that
    // out — the aggregate is the shape a reviewer or a proposer can act on.
    let (port, store, _house) = start_house();

    for said in [
        "turn on the porch light",
        "porch light on",
        "can you put the porch light on",
        "turn on the porch light",
    ] {
        post_json(
            port,
            "/call",
            json!({
                "name": "device_command",
                "arguments": { "device": "Porch Light", "command": "on" },
                "said": said,
                "surface": "voice",
            }),
        );
    }

    let rows = store.lock().unmet_requests(0, 10).unwrap();
    assert_eq!(rows.len(), 1, "one target, one finding: {rows:?}");
    assert_eq!(rows[0].times, 4);
    // Three distinct phrasings out of four attempts: somebody hunting for the words for something
    // they expect to exist, which is a stronger signal than four identical retries.
    assert_eq!(rows[0].phrasings, 3, "{:?}", rows[0]);
}

#[test]
fn a_request_that_worked_is_not_an_unmet_one() {
    let (port, store, _house) = start_house();

    let answer = post_json(
        port,
        "/call",
        json!({
            "name": "device_command",
            "arguments": { "device": "Hall Light", "command": "on" },
            "said": "hall light on",
            "surface": "voice",
        }),
    );
    assert!(answer.get("error").is_none(), "{answer}");

    assert!(
        intents(&store).is_empty(),
        "a call that worked must not show up as something the house refused"
    );
    // It is still recorded — the summary counts it — because "412 requests, 3 refused" is a
    // different and useful statement from a list of failures with no denominator.
    let (total, refused) = store.lock().intent_summary(0).unwrap();
    assert_eq!((total, refused), (1, 0));
}

#[test]
fn a_command_the_device_cannot_do_is_recorded_as_unsupported_not_missing() {
    // A different finding with a different fix. `not_found` means the house lacks the thing;
    // `unsupported` means it has it and cannot do that — which is either an under-declared driver
    // (see `driver::lint`) or somebody who wants a dimmer where there is a switch.
    let (port, store, _house) = start_house();

    let answer = post_json(
        port,
        "/call",
        json!({
            "name": "device_command",
            "arguments": { "device": "Hall Light", "command": "play_favourite_song" },
            "said": "play something on the hall light",
        }),
    );
    assert!(answer.get("error").is_some(), "{answer}");

    let rows = store.lock().unmet_requests(0, 10).unwrap();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].outcome, "unsupported", "{:?}", rows[0]);
}

#[test]
fn a_batch_records_every_call_in_it_separately() {
    // Two calls in one message are two requests. Recording the batch as a unit would lose which
    // half failed, and the half that failed is the half worth keeping.
    let (port, store, _house) = start_house();

    post_json(
        port,
        "/calls",
        json!({
            "said": "turn on the hall light and the porch light",
            "surface": "voice",
            "calls": [
                { "name": "device_command", "arguments": { "device": "Hall Light", "command": "on" } },
                { "name": "device_command", "arguments": { "device": "Porch Light", "command": "on" } },
            ],
        }),
    );

    let (total, refused) = store.lock().intent_summary(0).unwrap();
    assert_eq!((total, refused), (2, 1), "both calls, one of them refused");
    let rows = store.lock().unmet_requests(0, 10).unwrap();
    assert_eq!(rows[0].target, "Porch Light");
    // And the sentence is the one the person said, shared across both calls of the turn — a
    // batch is one utterance, however many tools it took.
    assert_eq!(
        rows[0].example,
        "turn on the hall light and the porch light"
    );
}

#[test]
fn nothing_is_recorded_when_the_house_is_not_keeping_history() {
    // The consent boundary. `--no-history` has to mean it: a house told not to remember must not
    // start a second, quieter log of the same material under a different name.
    let port = start(); // no store
    let answer = post_json(
        port,
        "/call",
        json!({ "name": "device_command", "arguments": { "device": "Porch Light", "command": "on" } }),
    );
    assert!(answer.get("error").is_some(), "{answer}");
    // Nothing to assert against but the absence of a crash — which is the point: the call path
    // must work identically with nowhere to write.
}

#[test]
fn house_settings_are_shared_validated_and_persisted() {
    let store = Arc::new(Mutex::new(Store::memory().expect("an in-memory store")));
    let port = start_with(Some(Arc::clone(&store)));
    let initial = get_json(port, "/house-settings");
    assert_eq!(initial["name"], "Home", "{initial}");
    assert!(initial["timezone"].is_string(), "{initial}");

    let saved = post_json(
        port,
        "/house-settings",
        json!({
            "name": "Sanjeev House",
            "description": "Two floors joined by the foyer stairs.",
            "address": "123 Main St, San Francisco, CA 94105",
            "timezone": "America/Los_Angeles",
            "latitude": 37.7749,
            "longitude": -122.4194,
        }),
    );
    assert_eq!(saved["ok"], true, "{saved}");
    assert_eq!(saved["name"], "Sanjeev House");
    assert_eq!(saved["address"], "123 Main St, San Francisco, CA 94105");
    assert_eq!(saved["timezone"], "America/Los_Angeles");
    assert_eq!(saved["position"]["latitude"], 37.7749);
    assert_eq!(saved["testing_mode"], false);
    assert!(saved["local_time"].is_string());
    assert!(saved["sunrise"].is_string());

    let project = get_json(port, "/project");
    let snapshot = get_json(port, "/snapshot");
    assert_eq!(project["house"]["name"], "Sanjeev House");
    assert_eq!(snapshot["house"]["name"], "Sanjeev House");

    let global_testing = post_json(port, "/house-settings", json!({ "testing_mode": true }));
    assert!(global_testing["error"].is_string(), "{global_testing}");
    assert_eq!(get_json(port, "/house-settings")["testing_mode"], false);

    let rejected = post_json(
        port,
        "/house-settings",
        json!({ "name": "Should not stick", "timezone": "West/Of/The/Moon" }),
    );
    assert!(rejected["error"].is_string(), "{rejected}");
    assert_eq!(get_json(port, "/house-settings")["name"], "Sanjeev House");

    let on_disk = store.lock().load_project().unwrap().unwrap();
    assert_eq!(on_disk.settings.name, "Sanjeev House");
    assert_eq!(
        on_disk.settings.address,
        "123 Main St, San Francisco, CA 94105"
    );
    assert_eq!(on_disk.settings.timezone, "America/Los_Angeles");
    assert_eq!(on_disk.position.unwrap().longitude, -122.4194);
}

/// Core on a free port, with a store and a Hall holding one lamp and one occupancy sensor.
///
/// The binding ids are returned rather than assumed: they come off the same counter as device
/// ids, so the lamp is not 1, and a test that guessed would quietly mine a history about
/// devices that are not there and pass by finding nothing.
fn start_house() -> (u16, Arc<Mutex<Store>>, House) {
    use junod::driver::manifest::Manifest;
    use std::sync::Arc as StdArc;

    let store = Arc::new(Mutex::new(Store::memory().expect("an in-memory store")));
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let mut runtime = Runtime::new(ProxyRegistry::bundled().unwrap());

    runtime
        .load_driver(
            Manifest::parse(common::Lamp::MANIFEST).unwrap(),
            StdArc::new(common::Lamp),
        )
        .expect("lamp loads");
    let lamp_device = runtime.add_device("test.lamp", "Hall Light").unwrap();

    let manifest = Manifest::parse(&common::MotionSensor::manifest(0)).unwrap();
    let driver_id = manifest.driver.id.clone();
    runtime
        .load_driver(manifest, StdArc::new(common::MotionSensor))
        .expect("sensor loads");
    let sensor_device = runtime.add_device(&driver_id, "Hall Sensor").unwrap();

    let house = House {
        lamp: runtime.project.binding_of(lamp_device, 1).unwrap(),
        sensor: runtime.project.binding_of(sensor_device, 1).unwrap(),
    };

    let room = runtime.project.add_room("hall", "Hall");
    runtime.project.assign(room, house.lamp);
    runtime.project.assign(room, house.sensor);

    let rt = Arc::new(Mutex::new(runtime));
    {
        let store = store.clone();
        std::thread::spawn(move || {
            let _ = api::serve_with(rt, &format!("127.0.0.1:{port}"), Some(store));
        });
    }
    for _ in 0..100 {
        if TcpStream::connect(("127.0.0.1", port)).is_ok() {
            return (port, store, house);
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    panic!("core never came up on {port}");
}

/// The smallest completed installation: one drawn floor and both Hall devices placed on it.
fn start_initial_setup_house() -> (u16, u32, u32) {
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let mut hall = common::Hall::build(0);
    let lamp = hall.lamp;
    let sensor = hall.sensor;
    let mut placements = serde_json::Map::new();
    for (binding, x) in [(lamp, 2.0), (sensor, 3.0)] {
        placements.insert(
            binding.to_string(),
            json!({
                "floor_id": "ground", "x": x, "y": 2.0,
                "coverage": {"kind": "omni", "range": 5.0, "beam_deg": 360.0}
            }),
        );
    }
    hall.rt.project.world = serde_json::from_value(json!({
        "floors": [{
            "id": "ground", "name": "Ground floor", "elevation": 0.0,
            "width": 8.0, "depth": 6.0,
            "spaces": [{
                "id": "hall-space", "name": "Hall", "room_id": hall.room,
                "points": [
                    {"x": 0.0, "y": 0.0}, {"x": 8.0, "y": 0.0},
                    {"x": 8.0, "y": 6.0}, {"x": 0.0, "y": 6.0}
                ]
            }]
        }],
        "placements": Value::Object(placements)
    }))
    .expect("a valid completed world model");
    assert!(hall.rt.project.world.check().is_empty());

    let store = Arc::new(Mutex::new(Store::memory().expect("an in-memory store")));
    let rt = Arc::new(Mutex::new(hall.rt));
    std::thread::spawn(move || {
        let _ = api::serve_with(rt, &format!("127.0.0.1:{port}"), Some(store));
    });
    for _ in 0..100 {
        if TcpStream::connect(("127.0.0.1", port)).is_ok() {
            return (port, lamp, sensor);
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    panic!("core never came up on {port}");
}

#[test]
fn fake_reports_are_refused_for_real_devices() {
    let (port, _store, house) = start_house();
    let answer = post_json(
        port,
        "/dev/set",
        json!({ "binding": house.sensor, "key": "detected", "value": true }),
    );
    assert_eq!(
        answer["error"],
        "only a simulated device can be set by hand"
    );
}

#[test]
fn a_real_driver_can_be_added_as_persistent_simulation() {
    let (port, store, _house) = start_house();
    let project = get_json(port, "/project");
    assert_eq!(project["testing_mode"], false);
    let room = project["rooms"][0]["id"].as_u64().unwrap();

    let made = post_json(
        port,
        "/device/simulated",
        json!({ "driver_id": "test.lamp", "room": room }),
    );
    assert_eq!(made["ok"], true, "{made}");
    let device_id = made["device"].as_u64().unwrap();

    let after = get_json(port, "/project");
    let device = after["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|device| device["id"] == device_id)
        .unwrap();
    assert_eq!(device["driver_id"], "test.lamp");
    assert_eq!(device["dummy"], true, "compatibility field: {device}");
    assert_eq!(device["simulated"], true);
    assert_eq!(device["simulated_from"], "test.lamp");
    assert_eq!(device["missing"], json!([]));
    assert_eq!(device["bindings"][0]["room"], "Hall");

    let binding = device["bindings"][0]["id"].as_u64().unwrap();
    let command = post_json(
        port,
        "/call",
        json!({
            "name": "device_command",
            "arguments": {
                "device": binding.to_string(),
                "command": "set_level",
                "args": { "level": 42 }
            }
        }),
    );
    assert!(command.get("error").is_none(), "{command}");
    let snapshot = get_json(port, "/snapshot");
    let tile = snapshot["rooms"][0]["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tile| tile["id"] == binding)
        .unwrap();
    assert_eq!(tile["raw"]["level"], 42, "{tile}");

    let saved = store.lock().load_project().unwrap().unwrap();
    let saved_device = saved.device(device_id as u32).unwrap();
    assert_eq!(saved_device.driver_id, "test.lamp");
    assert!(saved_device.simulation.is_some());
}

#[test]
fn any_configured_device_can_be_copied_as_an_exact_persistent_simulation() {
    let (port, store, house) = start_house();
    let before = get_json(port, "/project");
    let source = before["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|device| {
            device["bindings"]
                .as_array()
                .is_some_and(|bindings| bindings.iter().any(|binding| binding["id"] == house.lamp))
        })
        .unwrap();
    let source_id = source["id"].as_u64().unwrap();
    let source_binding = &source["bindings"][0];

    let made = post_json(port, "/device/dummy-copy", json!({ "device": source_id }));
    assert_eq!(made["ok"], true, "{made}");
    let copy_id = made["device"].as_u64().unwrap();

    let after = get_json(port, "/project");
    let copy = after["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|device| device["id"] == copy_id)
        .unwrap();
    assert_eq!(copy["dummy"], true, "{copy}");
    assert_eq!(copy["simulated"], true, "{copy}");
    assert_eq!(copy["driver_id"], "test.lamp");
    assert_eq!(copy["simulated_from"], "test.lamp");
    assert_eq!(copy["bindings"][0]["kind"], source_binding["kind"]);
    assert_eq!(copy["bindings"][0]["commands"], source_binding["commands"]);
    assert_eq!(
        copy["bindings"][0]["capabilities"],
        source_binding["capabilities"]
    );
    assert_eq!(copy["bindings"][0]["room"], "Hall");

    let copy_binding = copy["bindings"][0]["id"].as_u64().unwrap();
    let command = post_json(
        port,
        "/call",
        json!({
            "name": "device_command",
            "arguments": {
                "device": copy_binding.to_string(),
                "command": "set_level",
                "args": { "level": 35 }
            }
        }),
    );
    assert!(command.get("error").is_none(), "{command}");
    let snapshot = get_json(port, "/snapshot");
    let tile = snapshot["rooms"][0]["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tile| tile["id"] == copy_binding)
        .unwrap();
    assert_eq!(tile["raw"]["level"], 35, "{tile}");

    let saved = store.lock().load_project().unwrap().unwrap();
    let saved_copy = saved.device(copy_id as u32).expect("copy was persisted");
    assert_eq!(
        saved_copy
            .simulation
            .as_ref()
            .map(|copy| copy.source_driver.as_str()),
        Some("test.lamp")
    );

    // Restore retains the real driver's identity but does not bind it; commands continue
    // through the saved resolved contract and Core's simulator.
    use junod::driver::manifest::Manifest;
    use std::sync::Arc as StdArc;
    let mut restored = Runtime::new(ProxyRegistry::bundled().unwrap());
    restored.load_simulators();
    restored
        .load_driver(
            Manifest::parse(common::Lamp::MANIFEST).unwrap(),
            StdArc::new(common::Lamp),
        )
        .unwrap();
    let sensor_manifest = Manifest::parse(&common::MotionSensor::manifest(0)).unwrap();
    restored
        .load_driver(sensor_manifest, StdArc::new(common::MotionSensor))
        .unwrap();
    let problems = restored.restore(&store.lock()).unwrap();
    assert!(problems.is_empty(), "{problems:?}");
    restored.bind_all().expect("every restored device binds");
    restored
        .command(
            copy_binding as u32,
            "set_level",
            &junod::driver::Args::from([("level".into(), json!(61))]),
        )
        .expect("the restored copy is still controllable");
    assert_eq!(
        restored
            .state_of(copy_binding as u32)
            .and_then(|state| state.get("level")),
        Some(&json!(61))
    );
}

#[test]
fn tagged_test_controls_never_reach_live_or_other_sessions() {
    let (port, store, house) = start_house();
    let first = post_json(port, "/tests/sessions", json!({}));
    let second = post_json(port, "/tests/sessions", json!({}));
    let a = first["session_id"].as_str().unwrap();
    let b = second["session_id"].as_str().unwrap();

    let project = tagged_json(port, a, "GET", "/project", None);
    assert_eq!(project["testing_mode"], true);
    assert!(
        project["devices"]
            .as_array()
            .unwrap()
            .iter()
            .all(|device| device["simulated"] == true),
        "{project}"
    );
    let snapshot = tagged_json(port, a, "GET", "/snapshot", None);
    assert_eq!(snapshot["testing_mode"], true);
    assert!(
        snapshot["rooms"][0]["devices"]
            .as_array()
            .unwrap()
            .iter()
            .all(|tile| tile["dummy"] == true)
    );

    let report = tagged_json(
        port,
        a,
        "POST",
        "/dev/set",
        Some(json!({ "binding": house.sensor, "key": "detected", "value": true })),
    );
    assert_eq!(report["ok"], true, "{report}");
    let light = tagged_json(
        port,
        a,
        "POST",
        "/call",
        Some(json!({
            "name": "device_command",
            "arguments": {
                "device": "Hall Light",
                "command": "set_level",
                "args": { "level": 42 }
            }
        })),
    );
    assert!(light.get("error").is_none(), "{light}");
    let other_light = tagged_json(
        port,
        b,
        "POST",
        "/call",
        Some(json!({
            "name": "device_command",
            "arguments": {
                "device": "Hall Light",
                "command": "set_level",
                "args": { "level": 67 }
            }
        })),
    );
    assert!(other_light.get("error").is_none(), "{other_light}");

    let simulated = tagged_json(port, a, "GET", "/snapshot", None);
    let tiles = simulated["rooms"][0]["devices"].as_array().unwrap();
    assert_eq!(
        tiles
            .iter()
            .find(|tile| tile["id"] == house.sensor)
            .unwrap()["raw"]["detected"],
        true
    );
    assert_eq!(
        tiles.iter().find(|tile| tile["id"] == house.lamp).unwrap()["raw"]["level"],
        42
    );
    let other = tagged_json(port, b, "GET", "/snapshot", None);
    let other_tiles = other["rooms"][0]["devices"].as_array().unwrap();
    assert_ne!(
        other_tiles
            .iter()
            .find(|tile| tile["id"] == house.sensor)
            .unwrap()["raw"]["detected"],
        true
    );
    assert_eq!(
        other_tiles
            .iter()
            .find(|tile| tile["id"] == house.lamp)
            .unwrap()["raw"]["level"],
        67
    );

    let live = get_json(port, "/snapshot");
    assert_eq!(live["testing_mode"], false);
    let live_tiles = live["rooms"][0]["devices"].as_array().unwrap();
    assert_ne!(
        live_tiles
            .iter()
            .find(|tile| tile["id"] == house.lamp)
            .unwrap()["raw"]["level"],
        42
    );
    assert_ne!(
        live_tiles
            .iter()
            .find(|tile| tile["id"] == house.lamp)
            .unwrap()["raw"]["level"],
        67
    );
    assert!(live_tiles.iter().all(|tile| tile["dummy"] == false));

    let persisted = store.lock().load_state().unwrap();
    assert_ne!(
        persisted
            .get(&house.sensor)
            .and_then(|state| state.get("detected")),
        Some(&json!(true)),
        "test readings must never survive a restart"
    );
    assert!(post_json(port, "/testing-mode", json!({ "enabled": true }))["error"].is_string());
    assert_eq!(
        tagged_json(port, a, "DELETE", "/tests/session", None)["ended"],
        true
    );
    assert_eq!(
        tagged_json(port, b, "DELETE", "/tests/session", None)["ended"],
        true
    );
}

// ---------------------------------------------------------------------------------------
// Telling the house something about itself
// ---------------------------------------------------------------------------------------
//
// Prose about a room, over the wire. The check that matters is the same one the module tests make
// from the inside, made again here from the outside: nothing a caller can post to this endpoint
// changes what the house does until something has reviewed it.

#[test]
fn a_note_goes_in_pending_and_only_reaches_the_room_after_a_review() {
    let (port, _store, _house) = start_house();

    let posted = post_json(
        port,
        "/notes/propose",
        json!({
            "room": "Hall",
            "note": "This is the way through to the kitchen, so people cross it at night.",
            "because": "the sensor here trips at every hour",
        }),
    );
    assert!(posted.get("error").is_none(), "{posted}");
    let id = posted["note"].as_i64().expect("an id");

    // Not believed yet. The room card is what a model reads, and this must not be in it.
    let room = get_json(port, "/room?name=Hall");
    let card = room.to_string();
    assert!(
        !card.contains("way through to the kitchen"),
        "a pending note must not be in the room card: {card}"
    );

    let unreviewed = get_json(port, "/notes/unreviewed");
    assert_eq!(unreviewed["notes"].as_array().unwrap().len(), 1);
    // What the room already says comes along, so a reviewer can tell new information from a
    // restatement of what an installer typed on the first day.
    assert!(
        unreviewed["notes"][0]["already_known"].is_object(),
        "{unreviewed}"
    );

    let approved = post_json(
        port,
        "/notes/review",
        json!({ "note": id, "verdict": "approve", "notes": "true of this house" }),
    );
    assert!(approved["ok"].as_bool().unwrap_or(false), "{approved}");

    // Now it is in the room, and marked as something the house noticed rather than something a
    // person stated — a model should not give both the same weight.
    let room = get_json(port, "/room?name=Hall");
    let card = room.to_string();
    assert!(card.contains("way through to the kitchen"), "{card}");
    assert!(
        card.contains("noticed"),
        "a learned note must be marked as one: {card}"
    );
}

#[test]
fn a_note_that_tells_the_house_what_to_do_is_refused_over_the_wire_too() {
    // The one that matters. Prose in a room card *is* behavior — a model reading "always turn the
    // hall light off at midnight" will act on it — and it would have gone round the measurement,
    // the replay and the household's consent that a routine has to pass. Refused at the door.
    let (port, _store, _house) = start_house();
    let refused = post_json(
        port,
        "/notes/propose",
        json!({ "room": "Hall", "note": "Always turn the light off in here at midnight." }),
    );
    assert_eq!(
        refused["error"], "that is a routine, not a note",
        "{refused}"
    );
    // And it is told where that request does belong.
    assert!(
        refused["detail"].as_str().unwrap().contains("routine path"),
        "{refused}"
    );
    assert!(
        get_json(port, "/notes")["notes"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_note_can_be_taken_back_after_it_was_believed() {
    let (port, _store, _house) = start_house();
    let id = post_json(
        port,
        "/notes/propose",
        json!({ "room": "Hall", "note": "Nobody comes through here during the working day." }),
    )["note"]
        .as_i64()
        .unwrap();
    post_json(
        port,
        "/notes/review",
        json!({ "note": id, "verdict": "approve", "notes": "ok" }),
    );
    assert!(
        get_json(port, "/room?name=Hall")
            .to_string()
            .contains("working day")
    );

    let forgotten = post_json(port, "/notes/forget", json!({ "note": id }));
    assert!(forgotten["ok"].as_bool().unwrap_or(false), "{forgotten}");
    assert!(
        !get_json(port, "/room?name=Hall")
            .to_string()
            .contains("working day"),
        "forgetting has to withdraw the belief, not merely annotate it"
    );
    // The row goes too, so a better-founded version of the same thought can be proposed later.
    assert!(
        get_json(port, "/notes")["notes"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_house_with_no_history_says_so_rather_than_pretending_to_remember() {
    // No store means nowhere to keep a note. Answered as a refusal the caller can read, not a
    // silent success that loses it.
    let port = start();
    let answer = post_json(
        port,
        "/notes/propose",
        json!({ "room": "Hall", "note": "Something perfectly reasonable about a room." }),
    );
    assert!(answer.get("error").is_some(), "{answer}");
}

#[test]
fn learned_intents_stay_shadowed_until_three_reviews_and_match_exactly() {
    let store = Arc::new(Mutex::new(Store::memory().unwrap()));
    let port = start_with(Some(store));
    for _ in 0..3 {
        let recorded = post_json(
            port,
            "/resolutions/record",
            json!({
                "said": "turn everything on",
                "route": "large",
                "context": {
                    "room": "",
                    "person": "Sam",
                    "daypart": "evening",
                    "standalone": true
                },
                "calls": [{
                    "name": "room_command",
                    "arguments": {"room": "", "command": "all_lights_on"}
                }],
                "cacheable": true
            }),
        );
        let resolution = recorded["resolution"].as_i64().unwrap();
        let reviewed = post_json(
            port,
            "/resolutions/review",
            json!({
                "resolution": resolution,
                "cacheable": true,
                "room_sensitive": true,
                "person_sensitive": true,
                "daypart_sensitive": true,
                "reason": "explicit reversible command"
            }),
        );
        assert_eq!(reviewed["ok"], true, "{reviewed}");
    }

    let exact = post_json(
        port,
        "/learned-intents/match",
        json!({
            "said": "Turn everything on!",
            "room": "",
            "person": "Sam",
            "daypart": "evening",
            "standalone": true
        }),
    );
    assert!(exact["hit"].is_object(), "{exact}");
    let id = exact["hit"]["id"].as_i64().unwrap();

    let resolved = post_json(
        port,
        "/learned-intents/execute",
        json!({
            "said": "turn everything on",
            "room": "",
            "person": "Sam",
            "daypart": "evening",
            "standalone": true
        }),
    );
    assert_eq!(resolved["candidate"], id, "{resolved}");
    assert_eq!(resolved["call"]["name"], "room_command", "{resolved}");

    let stale = post_json(
        port,
        "/learned-intents/execute",
        json!({
            "id": id,
            "said": "turn it on",
            "room": "",
            "person": "Sam",
            "daypart": "evening",
            "standalone": true
        }),
    );
    assert_eq!(
        stale["error"],
        "learned intent is stale or no longer matches",
        "{stale}"
    );

    let other_person = post_json(
        port,
        "/learned-intents/match",
        json!({
            "said": "turn everything on",
            "room": "",
            "person": "Alex",
            "daypart": "evening",
            "standalone": true
        }),
    );
    assert!(other_person["hit"].is_null(), "{other_person}");
}

#[test]
fn alarm_timer_and_sleep_timer_routes_share_one_visible_task_list() {
    let port = start_demo();
    let snapshot = get_json(port, "/snapshot");
    let room = snapshot["rooms"][0]["id"].as_u64().expect("a demo room");

    let alarm = post_json(
        port,
        "/alarm",
        json!({
            "room": room, "after_seconds": 120, "owner": "sam",
            "label": "Wake up", "sound": "gentle", "volume": 64,
        }),
    );
    assert_eq!(alarm["ok"], true, "{alarm}");
    assert_eq!(alarm["task"]["kind"], "alarm");
    assert_eq!(alarm["task"]["sound"]["sound"], "gentle");

    let timer = post_json(
        port,
        "/timer",
        json!({ "room": room, "seconds": 300, "label": "Tea" }),
    );
    assert_eq!(timer["ok"], true, "{timer}");
    assert_eq!(timer["task"]["kind"], "timer");

    let sleep = post_json(
        port,
        "/sleep-timer",
        json!({ "room": room, "seconds": 1800, "owner": "sam" }),
    );
    assert_eq!(sleep["ok"], true, "{sleep}");
    assert_eq!(sleep["task"]["target"]["target"], "whole_room");

    let listed = get_json(port, &format!("/scheduled-tasks?room={room}&owner=sam"));
    let tasks = listed["tasks"].as_array().expect("task list");
    assert_eq!(tasks.len(), 3, "{listed}");
    assert_eq!(listed["sounds"].as_array().map(Vec::len), Some(5));

    let cancelled = post_json(
        port,
        "/scheduled-task/cancel",
        json!({ "task": alarm["task"]["id"] }),
    );
    assert_eq!(cancelled["ok"], true, "{cancelled}");
    assert_eq!(
        get_json(port, "/scheduled-tasks")["tasks"]
            .as_array()
            .map(Vec::len),
        Some(2),
    );
}

/// The home screen's arrangement is a fact about the house, not about a phone.
///
/// Three states, and they are all different: absent is a house nobody has arranged and draws a
/// default; an empty list is somebody choosing to show nothing; a list is an order. A screen that
/// cannot tell the first two apart shows an empty dashboard to every new household.
#[test]
fn a_house_remembers_what_its_home_screen_shows() {
    let port = start_demo();

    let before = get_json(port, "/house-settings");
    assert!(
        before["dashboard"].is_null(),
        "a house nobody has arranged should not claim an arrangement: {before}"
    );

    let saved = post_json(
        port,
        "/house-settings",
        json!({ "dashboard": ["scene:1", "device:7", "scene:1", "room:2"] }),
    );
    assert!(saved["error"].is_null(), "{saved}");

    let read = get_json(port, "/house-settings");
    assert_eq!(
        read["dashboard"],
        json!(["scene:1", "device:7", "room:2"]),
        "the order is kept and the duplicate dropped: {read}"
    );

    // Emptying it is a decision and must survive as one.
    post_json(port, "/house-settings", json!({ "dashboard": [] }));
    assert_eq!(get_json(port, "/house-settings")["dashboard"], json!([]));

    // Null is the way back to "nobody has arranged this".
    post_json(port, "/house-settings", json!({ "dashboard": null }));
    assert!(get_json(port, "/house-settings")["dashboard"].is_null());
}

/// A controller has a name of its own, and it defaults to something a person recognises.
///
/// Every controller used to announce itself as `juno-core`, so a network with two of them showed
/// `juno-core` and `juno-core (2)` — numbered by the responder, in arrival order, which changes.
/// The machine's own name is the one thing about a controller somebody already knows.
///
/// The name is stored beside the controller rather than in the project: a project can be carried
/// to another box or shared between two, and a name that travelled with it would arrive on a
/// machine it does not describe.
#[test]
fn a_controller_is_named_after_its_machine_until_somebody_says_otherwise() {
    // A store, because a name is kept beside the controller rather than in the project — which
    // is the whole point of the field, and a controller without one says so rather than
    // pretending to have saved.
    let store = Arc::new(Mutex::new(Store::memory().expect("a controller store")));
    let port = start_with(Some(Arc::clone(&store)));

    let before = get_json(port, "/house-settings");
    let default = before["controller"].as_str().unwrap_or_default().to_string();
    assert!(!default.is_empty(), "a controller should always answer with a name: {before}");
    assert_eq!(
        default,
        junod::discovery::default_controller_name(),
        "an unnamed controller should be called after its machine"
    );

    let named = post_json(port, "/house-settings", json!({ "controller": "  Hall Cupboard  " }));
    assert_eq!(named["controller"], json!("Hall Cupboard"), "trimmed: {named}");
    assert_eq!(get_json(port, "/house-settings")["controller"], json!("Hall Cupboard"));

    // The house's own name is a different field and must not have moved.
    assert_eq!(get_json(port, "/house-settings")["name"], before["name"]);

    // Empty means "back to the machine's name", not "call it nothing" — an unnamed row in a
    // picker is one nobody can identify.
    post_json(port, "/house-settings", json!({ "controller": "" }));
    assert_eq!(get_json(port, "/house-settings")["controller"], json!(default));

    let long: String = std::iter::repeat('a').take(64).collect();
    let refused = post_json(port, "/house-settings", json!({ "controller": long }));
    assert!(refused["error"].is_string(), "63 is the Bonjour label limit: {refused}");
}
