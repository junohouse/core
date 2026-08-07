//! The MCP endpoint, at the protocol layer.
//!
//! An MCP client is not ours and cannot be adjusted when we get a field name wrong — it will
//! simply disconnect, usually without saying why. So the shape is worth asserting: the
//! handshake, the listing, and the distinction between a tool that refused and a request that
//! was malformed.

use junod::api::mcp::dispatch;
use driver_sdk::proxy::ProxyRegistry;
use junod::runtime::Runtime;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

fn core() -> Arc<Mutex<Runtime>> {
    Arc::new(Mutex::new(Runtime::new(
        ProxyRegistry::bundled().expect("bundled proxies load"),
    )))
}

fn ask(rt: &Arc<Mutex<Runtime>>, method: &str, params: Value) -> Value {
    // No store: an MCP client talking to a controller that keeps no history still gets every
    // tool that does not need one, and a clear refusal from the ones that do.
    dispatch(
        rt,
        &json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }),
        None,
        None,
    )
    .expect("a request with an id gets a reply")
}

#[test]
fn the_handshake_names_the_server_and_its_tools() {
    let rt = core();
    let reply = ask(
        &rt,
        "initialize",
        json!({ "protocolVersion": "2025-06-18" }),
    );

    let result = &reply["result"];
    assert_eq!(reply["jsonrpc"], "2.0");
    assert_eq!(reply["id"], 1);
    assert!(result["protocolVersion"].is_string());
    assert_eq!(result["serverInfo"]["name"], "juno-core");
    assert!(
        result["capabilities"]["tools"].is_object(),
        "a client that is not told we have tools will never ask for them"
    );
}

/// A notification has no `id`, and answering one is a protocol violation — some clients
/// treat the stray reply as a response to a *later* request and desynchronise.
#[test]
fn a_notification_gets_no_reply() {
    let rt = core();
    let sent = dispatch(
        &rt,
        &json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
        None,
        None,
    );
    assert!(sent.is_none());
}

#[test]
fn tools_list_matches_the_registry() {
    let rt = core();
    let reply = ask(&rt, "tools/list", json!({}));
    let tools = reply["result"]["tools"].as_array().expect("a tools array");

    assert_eq!(tools.len(), junod::api::ai::TOOLS.len());
    for t in tools {
        assert!(t["name"].is_string());
        assert!(t["description"].is_string());
        // MCP's name for it. Sending `parameters` here is the classic mistake, and the
        // symptom is a client that lists the tools and then refuses to call any of them.
        assert_eq!(t["inputSchema"]["type"], "object");
    }
}

#[test]
fn a_tool_call_comes_back_as_content_and_structure() {
    let rt = core();
    let reply = ask(
        &rt,
        "tools/call",
        json!({ "name": "list_rooms", "arguments": {} }),
    );
    let result = &reply["result"];

    assert_eq!(result["isError"], false);
    assert_eq!(result["content"][0]["type"], "text");
    // The text is the transport for clients that only read text; the structure is for the
    // ones that can do better. They must not disagree.
    let text: Value = serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(text, result["structuredContent"]);
    assert!(result["structuredContent"]["rooms"].is_array());
}

/// A tool that refuses is a result the model should read and retry from. Only a malformed
/// request is an RPC error. Collapsing the two is how a recoverable "no such device" turns
/// into a dropped connection.
#[test]
fn a_refusing_tool_is_a_result_not_an_rpc_error() {
    let rt = core();
    let reply = ask(
        &rt,
        "tools/call",
        json!({ "name": "get_room", "arguments": { "room": "the moon" } }),
    );

    assert!(
        reply.get("error").is_none(),
        "should not be an RPC error: {reply}"
    );
    assert_eq!(reply["result"]["isError"], true);
}

#[test]
fn an_unknown_tool_is_an_rpc_error() {
    let rt = core();
    let reply = ask(&rt, "tools/call", json!({ "name": "launch_missiles" }));
    assert_eq!(reply["error"]["code"], -32602);
}

#[test]
fn an_unknown_method_is_refused_by_number() {
    let rt = core();
    let reply = ask(&rt, "sampling/createMessage", json!({}));
    assert_eq!(reply["error"]["code"], -32601, "method not found");
}

/// Clients probe for these whatever `initialize` said. An empty list ends the conversation
/// politely; an error makes some of them give up on the server entirely.
#[test]
fn probes_for_capabilities_we_lack_answer_empty() {
    let rt = core();
    assert_eq!(
        ask(&rt, "resources/list", json!({}))["result"]["resources"],
        json!([])
    );
    assert_eq!(
        ask(&rt, "prompts/list", json!({}))["result"]["prompts"],
        json!([])
    );
    assert!(ask(&rt, "ping", json!({}))["result"].is_object());
}
