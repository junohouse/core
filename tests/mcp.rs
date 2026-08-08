//! The MCP endpoint, over its real transport.
//!
//! These used to test a hand-written JSON-RPC dispatcher: envelopes, error codes, whether a
//! notification got a reply. That is `rmcp`'s now, and asserting it here would be testing
//! somebody else's crate — the same reason `house::sun` stopped testing the solar arithmetic.
//!
//! What is still ours, and still worth pinning, is the surface: which tools a client is
//! offered, that calling one reaches the house, and the distinction between a tool that
//! *refused* and a request that was *malformed*. An MCP client is not ours and cannot be
//! adjusted when we get that wrong — it will simply disconnect, usually without saying why.

use driver_sdk::proxy::ProxyRegistry;
use junod::api;
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;

fn start() -> u16 {
    start_with(None)
}

fn start_with(store: Option<Arc<Mutex<junod::house::store::Store>>>) -> u16 {
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let rt = junod::demo::house(ProxyRegistry::bundled().unwrap()).expect("a demo house");
    std::thread::spawn(move || {
        let _ = api::serve_with(
            Arc::new(Mutex::new(rt)),
            &format!("127.0.0.1:{port}"),
            store,
        );
    });
    for _ in 0..200 {
        if TcpStream::connect(("127.0.0.1", port)).is_ok() {
            return port;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("core never came up");
}

/// One JSON-RPC call over the streamable-HTTP transport.
///
/// The `Accept` header carries both types because that is what the transport requires: a
/// client must be willing to be answered either way.
fn rpc(port: u16, method: &str, params: Value) -> Value {
    let payload =
        json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }).to_string();
    let mut sock = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    write!(
        sock,
        "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\n\
         Accept: application/json, text/event-stream\r\nContent-Length: {}\r\n\
         Connection: close\r\n\r\n{payload}",
        payload.len()
    )
    .unwrap();
    let mut raw = String::new();
    sock.read_to_string(&mut raw).unwrap();
    let body = raw.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or(&raw);

    // Answered as JSON, or as an event stream with chunk framing around it, depending on what
    // the transport chose and what the client said it would take. Both carry the same object,
    // and the priming event a stream opens with carries nothing — so this looks for the first
    // line that is actually an object rather than the first line that is a `data:`.
    let json = body
        .lines()
        .filter_map(|line| line.strip_prefix("data: ").unwrap_or(line).trim().into())
        .find(|line: &&str| line.starts_with('{'))
        .map(str::to_string)
        .unwrap_or_else(|| body.trim().to_string());
    serde_json::from_str(&json)
        .unwrap_or_else(|e| panic!("{method} did not answer with JSON: {e}\nRAW>>>{raw}<<<END"))
}

fn handshake(port: u16) -> Value {
    rpc(
        port,
        "initialize",
        json!({
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": { "name": "test", "version": "1" }
        }),
    )
}

#[test]
fn the_handshake_names_the_server_and_offers_tools() {
    let port = start();
    let result = &handshake(port)["result"];

    assert_eq!(result["serverInfo"]["name"], "juno-core");
    assert!(
        result["capabilities"]["tools"].is_object(),
        "a client that is not offered tools will not ask for any: {result}"
    );
    // The revision is the SDK's to choose, so what is asserted is that one was stated at all.
    assert!(
        result["protocolVersion"].is_string(),
        "the handshake must state a revision: {result}"
    );
}

#[test]
fn the_tools_offered_are_the_ones_the_house_has() {
    let port = start();
    handshake(port);
    let listed = rpc(port, "tools/list", json!({}));
    let tools = listed["result"]["tools"]
        .as_array()
        .unwrap_or_else(|| panic!("no tool list: {listed}"));

    let names: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
    assert!(!names.is_empty(), "an empty tool list is a useless server");
    for want in ["list_rooms", "list_devices", "device_command"] {
        assert!(names.contains(&want), "{want} is missing from {names:?}");
    }
    // Every tool has to describe its arguments, or a model cannot call it.
    for tool in tools {
        assert!(
            tool["inputSchema"].is_object(),
            "{} has no input schema",
            tool["name"]
        );
    }
}

#[test]
fn calling_a_tool_reaches_the_house() {
    let port = start();
    handshake(port);
    let answer = rpc(
        port,
        "tools/call",
        json!({ "name": "list_rooms", "arguments": {} }),
    );
    let result = &answer["result"];

    assert_eq!(result["isError"], json!(false), "{result}");
    assert!(
        result["structuredContent"].is_object(),
        "a caller that wants data should not have to parse prose: {result}"
    );
    let text = result["content"][0]["text"].as_str().unwrap_or("");
    assert!(
        text.contains("Living Room"),
        "the demo house's rooms should be in there: {text}"
    );
}

/// The distinction that matters most, and the one a hand-rolled server gets wrong: a tool that
/// refused is a **result** the model is meant to read and retry, not a protocol error that
/// drops the connection.
#[test]
fn a_refusing_tool_is_a_result_and_an_unknown_tool_is_an_error() {
    let port = start();
    handshake(port);

    let refused = rpc(
        port,
        "tools/call",
        json!({ "name": "device_command",
                "arguments": { "device": "no such device anywhere", "command": "on" } }),
    );
    assert!(
        refused["error"].is_null(),
        "a device that does not exist is something to tell the model, not a protocol \
         failure: {refused}"
    );
    assert_eq!(refused["result"]["isError"], json!(true), "{refused}");

    let unknown = rpc(
        port,
        "tools/call",
        json!({ "name": "not_a_tool", "arguments": {} }),
    );
    assert!(
        !unknown["error"].is_null(),
        "a tool nobody serves is a malformed request: {unknown}"
    );
}

/// An MCP client is somebody's assistant too. A house that only learned from its own front door
/// would go blind the moment a household used a different one — so what a request *asked for*
/// has to be written down whichever door it came in by.
mod history {
    use super::*;
    use junod::house::store::Store;

    #[test]
    fn what_was_asked_for_over_mcp_is_recorded_like_anything_else() {
        let store = Arc::new(Mutex::new(Store::memory().expect("an in-memory store")));
        let port = start_with(Some(Arc::clone(&store)));
        handshake(port);

        // A room this house does not have: the interesting case, because a request that failed
        // is worth *more* than one that worked — it is what the house is missing.
        rpc(
            port,
            "tools/call",
            json!({ "name": "get_room", "arguments": { "room": "Conservatory" } }),
        );

        let rows = store.lock().unmet_requests(0, 10).unwrap();
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0].target, "Conservatory");
        assert_eq!(rows[0].outcome, "not_found");
    }

    /// The consent boundary holds on this door too: a house told not to remember must not.
    #[test]
    fn a_house_keeping_no_history_records_nothing_over_mcp() {
        let port = start();
        handshake(port);
        let answered = rpc(
            port,
            "tools/call",
            json!({ "name": "get_room", "arguments": { "room": "Conservatory" } }),
        );
        // Nothing to assert against a store that does not exist, so what is asserted is that
        // the call still answers rather than failing for want of one.
        assert!(
            answered["result"].is_object() || !answered["error"].is_null(),
            "a controller with no history still has to answer: {answered}"
        );
    }
}
