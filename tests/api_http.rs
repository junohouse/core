//! The API over a real socket.
//!
//! The tool logic is tested elsewhere; what is tested here is the framing around it, because
//! that is what an outside client actually meets. A batch that answers with an object instead
//! of an array, or a notification that gets a body when the spec says it must not, is a bug no
//! amount of correct tool dispatch saves you from — and neither shows up in a test that calls
//! the functions directly.

mod common;

use junod::api;
use junod::house::store::Store;
use driver_sdk::proxy::ProxyRegistry;
use junod::runtime::Runtime;
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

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

/// A request, and the raw response. `(status, body)`.
fn request(port: u16, method: &str, path: &str, body: Option<&str>) -> (u16, String) {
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

    let status = raw
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let body = raw.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("");
    (status, body.to_string())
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
fn mcp_answers_a_real_client_handshake() {
    let port = start();

    let reply = post_json(
        port,
        "/mcp",
        json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize",
                "params": { "protocolVersion": "2025-06-18",
                            "clientInfo": { "name": "test", "version": "1" } } }),
    );
    assert_eq!(reply["result"]["serverInfo"]["name"], "juno-core");

    // The notification that follows every handshake. A body here desynchronises strict
    // clients, which read it as the answer to whatever they send next.
    let (status, body) = request(
        port,
        "POST",
        "/mcp",
        Some(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }).to_string()),
    );
    assert_eq!(status, 202, "a notification is accepted, not answered");
    assert!(body.is_empty(), "expected no body, got `{body}`");

    let reply = post_json(
        port,
        "/mcp",
        json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
    );
    assert_eq!(
        reply["result"]["tools"].as_array().unwrap().len(),
        junod::api::ai::TOOLS.len()
    );

    let reply = post_json(
        port,
        "/mcp",
        json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/call",
                "params": { "name": "list_rooms", "arguments": {} } }),
    );
    assert_eq!(reply["result"]["isError"], false);
}

/// A JSON-RPC batch answers with an array, and a single message with an object. Getting this
/// backwards is the classic way to be unreachable from a client that follows the spec.
#[test]
fn mcp_mirrors_the_shape_it_was_sent() {
    let port = start();

    let single = post_json(
        port,
        "/mcp",
        json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }),
    );
    assert!(single.is_object());

    let batch = post_json(
        port,
        "/mcp",
        json!([
            { "jsonrpc": "2.0", "id": 1, "method": "ping" },
            { "jsonrpc": "2.0", "id": 2, "method": "tools/list" },
        ]),
    );
    let replies = batch.as_array().expect("a batch answers with an array");
    assert_eq!(replies.len(), 2);
    assert_eq!(replies[0]["id"], 1);
    assert_eq!(replies[1]["id"], 2);

    // Notifications mixed into a batch are dropped from the reply, not padded with nulls.
    let mixed = post_json(
        port,
        "/mcp",
        json!([
            { "jsonrpc": "2.0", "method": "notifications/initialized" },
            { "jsonrpc": "2.0", "id": 7, "method": "ping" },
        ]),
    );
    let replies = mixed.as_array().unwrap();
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0]["id"], 7);
}

/// A tool call over MCP has to be written down like any other. It frames its own response and
/// so returns before the normal save, which is exactly how a device paired over MCP ends up
/// paired only until the next restart — and on HomeKit the way back from a lost long-term key
/// is a factory reset of the accessory.
#[test]
fn a_tool_call_over_mcp_is_saved() {
    let store = Arc::new(Mutex::new(Store::memory().expect("an in-memory store")));
    let port = start_with(Some(Arc::clone(&store)));

    // Reading is not changing. A client polling the tool list should not be rewriting config.
    post_json(
        port,
        "/mcp",
        json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
    );
    assert!(
        store.lock().unwrap().load_project().unwrap().is_none(),
        "listing tools must not write the project"
    );

    post_json(
        port,
        "/mcp",
        json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call",
                "params": { "name": "list_rooms", "arguments": {} } }),
    );
    assert!(
        store.lock().unwrap().load_project().unwrap().is_some(),
        "a tools/call must reach the store"
    );
}

#[test]
fn mcp_says_it_has_no_stream_rather_than_hanging() {
    let port = start();
    let (status, _) = request(port, "GET", "/mcp", None);
    assert_eq!(
        status, 405,
        "a client waiting on an SSE stream we never open is worse"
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
    let store = store.lock().unwrap();
    // Counted back from today rather than from a fixed date, because these go through the real
    // endpoint and the miner only looks at the last month. A fixed date passes for a while and
    // then quietly stops finding anything.
    let today = junod::house::automation::unix_now();
    let state = |binding, key: &str, value, cause| Journalled::State {
        binding,
        key: key.into(),
        value,
        cause,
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
    let store = store.lock().unwrap();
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

    let rows = store.lock().unwrap().unmet_requests(0, 10).unwrap();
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
    let (total, refused) = store.lock().unwrap().intent_summary(0).unwrap();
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

    let rows = store.lock().unwrap().unmet_requests(0, 10).unwrap();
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

    let (total, refused) = store.lock().unwrap().intent_summary(0).unwrap();
    assert_eq!((total, refused), (2, 1), "both calls, one of them refused");
    let rows = store.lock().unwrap().unmet_requests(0, 10).unwrap();
    assert_eq!(rows[0].target, "Porch Light");
    // And the sentence is the one the person said, shared across both calls of the turn — a
    // batch is one utterance, however many tools it took.
    assert_eq!(
        rows[0].example,
        "turn on the hall light and the porch light"
    );
}

#[test]
fn the_same_history_is_written_when_the_request_arrives_over_mcp() {
    // An MCP client is somebody's assistant too. A house that only learned from its own front door
    // would go blind the moment a household used a different one.
    let store = Arc::new(Mutex::new(Store::memory().expect("an in-memory store")));
    let port = start_with(Some(Arc::clone(&store)));

    post_json(
        port,
        "/mcp",
        json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": { "name": "get_room", "arguments": { "room": "Conservatory" } } }),
    );

    let rows = store.lock().unwrap().unmet_requests(0, 10).unwrap();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].target, "Conservatory");
    assert_eq!(rows[0].outcome, "not_found");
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
    // The one that matters. Prose in a room card *is* behaviour — a model reading "always turn the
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
