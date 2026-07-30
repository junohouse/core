//! The API over a real socket.
//!
//! The tool logic is tested elsewhere; what is tested here is the framing around it, because
//! that is what an outside client actually meets. A batch that answers with an object instead
//! of an array, or a notification that gets a body when the spec says it must not, is a bug no
//! amount of correct tool dispatch saves you from — and neither shows up in a test that calls
//! the functions directly.

use junod::api;
use junod::proxy::ProxyRegistry;
use junod::runtime::Runtime;
use junod::house::store::Store;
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
    assert!(empty["error"].is_string(), "an empty batch is a mistake, not a no-op");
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
    assert_eq!(status, 405, "a client waiting on an SSE stream we never open is worse");
}

/// A stand-in device that answers one request with whatever bytes it is given.
fn serve_once(payload: Vec<u8>) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a free port");
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let Ok((mut sock, _)) = listener.accept() else { return };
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
    assert_eq!(body, image, "the picture must survive the round trip intact");
}

#[test]
fn asking_for_artwork_that_is_not_there_is_a_404_not_a_hang() {
    let port = start();
    let (status, _) = request(port, "GET", "/artwork?binding=999&i=0", None);
    assert_eq!(status, 404);
}
