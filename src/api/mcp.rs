//! The Model Context Protocol, over HTTP.
//!
//! The same ten tools as [`crate::api::ai`], spoken as MCP, so a client that already knows the
//! protocol — Claude, an SDK agent, an IDE — points at `http://controller:7420/mcp` and has
//! the house with no Juno-specific integration in between. The `ai` repo does not use this:
//! it has `/tools` and `/calls`, which are cheaper, and the token budget is why. Everything
//! that is *not* `ai` needs this, and the alternative is a shim per client.
//!
//! # What lives here and what does not
//!
//! This module owns the protocol and the parts of its HTTP binding that are MCP's own rules —
//! a notification answered with `202` and no body, a batch answered with an array, a `GET`
//! refused because no stream is offered. Generic socket framing stays in [`crate::api`],
//! which owns the listener.
//!
//! # Stateless, on purpose
//!
//! No session ids, no SSE stream, JSON in and JSON out. The spec allows it, and a controller
//! whose whole job is to stay up should not be holding conversation state for a client that
//! may never come back.

use crate::api::ai;
use crate::api::{byte_response, header, json_response};
use crate::runtime::Runtime;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use tiny_http::Request;

/// The revision of MCP this speaks, stated at `initialize`.
pub const VERSION: &str = "2025-06-18";

// ---------------------------------------------------------------------------------------
// The HTTP binding
// ---------------------------------------------------------------------------------------

/// Answer one request to `/mcp`.
///
/// Framed here rather than through `api::route` because MCP decides its own response shape:
/// a notification gets no body at all, and a batch gets an array, neither of which is "one
/// JSON object".
pub fn serve(
    request: Request,
    method: &str,
    rt: &Arc<Mutex<Runtime>>,
    io: &Arc<Mutex<crate::transport::Io>>,
    store: Option<&Arc<Mutex<crate::house::store::Store>>>,
    param: &dyn Fn(&str) -> Option<String>,
    body: &[u8],
) -> std::io::Result<()> {
    // Browser-hosted clients preflight before they will POST anything.
    if method == "OPTIONS" {
        return request.respond(
            byte_response(204, Vec::new(), "text/plain")
                .with_header(header("access-control-allow-methods", "POST, OPTIONS"))
                .with_header(header(
                    "access-control-allow-headers",
                    "content-type, mcp-protocol-version",
                )),
        );
    }

    // A GET here means the client wants a server-opened SSE stream. We have nothing to push
    // that it did not ask for, and saying so plainly is what the spec asks of a server that
    // does not offer one — better than a client blocking on a stream that never opens.
    if method != "POST" {
        return request.respond(byte_response(405, Vec::new(), "text/plain"));
    }

    let Ok(incoming) = serde_json::from_slice::<Value>(body) else {
        let e = rpc_error(Value::Null, -32700, "parse error");
        return request.respond(json_response(200, &e.to_string()));
    };

    // The room the client speaks for, configured once in its URL: /mcp?room=kitchen.
    let default_room = param("room");

    // A JSON-RPC payload is one message or a batch of them; the reply mirrors the shape.
    let batch = incoming.as_array().cloned();
    let messages = batch.clone().unwrap_or_else(|| vec![incoming]);

    let mut replies = Vec::new();
    {
        // Held across the whole batch rather than per message: the tools in one batch should
        // all see the same history, and re-locking between them would let a write land in the
        // middle of a round.
        let held = store.map(|s| s.lock().unwrap());
        for message in &messages {
            if let Some(reply) = dispatch(rt, message, default_room.as_deref(), held.as_deref()) {
                replies.push(reply);
            }
        }
    }

    // Carry out what the tools queued, and write down anything they changed. This handler
    // frames its own response and so returns before `api::handle` would have done either —
    // which is how a device paired over MCP ends up paired only until the next restart.
    //
    // Only `tools/call` can change the house; the handshake and `tools/list` cannot, and a
    // client polling those should not be rewriting config.db. Asked of the *request* rather
    // than the result: a call that changed nothing costs one redundant save, while a call
    // wrongly judged harmless costs a pairing key.
    let acted = messages
        .iter()
        .any(|m| m.get("method").and_then(Value::as_str) == Some("tools/call"));
    crate::api::settle(rt, io, store, acted);

    // Every message was a notification — there is genuinely nothing to say back, and an
    // empty object is not "nothing" to a strict client.
    if replies.is_empty() {
        return request.respond(byte_response(202, Vec::new(), "text/plain"));
    }

    let payload = if batch.is_some() {
        Value::Array(replies).to_string()
    } else {
        replies.remove(0).to_string()
    };
    request.respond(json_response(200, &payload))
}

// ---------------------------------------------------------------------------------------
// The protocol
// ---------------------------------------------------------------------------------------

/// One JSON-RPC message in, one reply out — or `None` for a notification, which by
/// definition gets no reply.
///
/// Public because it is the whole protocol: everything around it is socket framing, and a
/// test that has to open a socket to check `tools/list` is a test nobody keeps running.
pub fn dispatch(
    rt: &Arc<Mutex<Runtime>>,
    message: &Value,
    default_room: Option<&str>,
    store: Option<&crate::house::store::Store>,
) -> Option<Value> {
    let method = message.get("method").and_then(Value::as_str).unwrap_or("");
    // No `id` means a notification. `initialized` is the one that matters and it wants
    // silence, not an ack — a stray reply gets read as the answer to the *next* request.
    let id = message.get("id").cloned()?;
    let params = message.get("params").cloned().unwrap_or(json!({}));

    let result = match method {
        // The client states the revision it wants; we state the one we speak, and it decides
        // whether to continue. Echoing its number back would be a lie about what this serves.
        "initialize" => json!({
            "protocolVersion": VERSION,
            "capabilities": { "tools": { "listChanged": false } },
            "serverInfo": { "name": "juno-core", "version": env!("CARGO_PKG_VERSION") },
            "instructions": "Control this house: rooms, devices, and rules. Only the \
                             commands a device actually reports are valid — read a room \
                             before acting in it.",
        }),

        "ping" => json!({}),

        "tools/list" => json!({ "tools": ai::mcp_tools() }),

        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            if ai::tool(name).is_none() {
                return Some(rpc_error(id, -32602, &format!("no such tool `{name}`")));
            }
            let call = ai::ToolCall {
                name: name.to_string(),
                arguments: params.get("arguments").cloned().unwrap_or(json!({})),
            };

            let mut rt = rt.lock().unwrap();
            let room = params
                .get("room")
                .and_then(Value::as_str)
                .or(default_room)
                .and_then(|r| ai::resolve_room(&rt.project, r).ok());
            let outcome = ai::execute(&mut rt, &call, &ai::Ctx { room, store });

            // The same intent log the HTTP call path writes. Recorded here too because an MCP
            // client is a person's assistant just as much as the built-in one is, and a request
            // that failed is worth the same amount whichever door it came in by. `said` is empty:
            // MCP carries the arguments, never the sentence.
            if let Some(store) = store {
                let intent = ai::intent_of(&call, &outcome, room, "", "voice");
                if let Err(e) = store.record_intent(&intent) {
                    eprintln!("history: intent: {e:#}");
                }
            }

            // A tool that refused is a *result*, not a protocol error — the model is meant
            // to read it and try again. Only a malformed request earns an RPC error, and
            // collapsing the two turns a recoverable "no such device" into a dropped
            // connection.
            json!({
                "content": [{ "type": "text", "text": outcome.to_string() }],
                "structuredContent": outcome,
                "isError": ai::failed(&outcome),
            })
        }

        // Declared unsupported in `initialize`, but clients probe anyway; an empty list is a
        // kinder answer than an error, which some of them treat as the server being broken.
        "resources/list" => json!({ "resources": [] }),
        "prompts/list" => json!({ "prompts": [] }),

        other => return Some(rpc_error(id, -32601, &format!("no method `{other}`"))),
    };

    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

fn rpc_error(id: Value, code: i32, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}
