//! A small HTTP API over the AI tool surface.
//!
//! Deliberately dependency-free: `std::net` only. The controller is a fanless box whose whole
//! job is to be up, and the AI service talks to it over the LAN — an async runtime and a web
//! framework can come later, when there is something that actually needs them.
//!
//! ```text
//!   GET  /health
//!   GET  /rooms                 every room, with aliases
//!   GET  /room?name=...         the room digest — what the model reads
//!   GET  /tools                 tool definitions, OpenAI function-calling shape
//!   GET  /prompt?room=...       the system prompt for a room
//!   POST /call                  {"name":..., "arguments":{...}, "room":"..."}
//!   GET  /                      the live dashboard
//!   GET  /snapshot              rooms, devices, automations — what the dashboard polls
//!   POST /simulate              make a sensor report, for demonstrating a rule
//! ```
//!
//! ponytail: one thread per connection, no TLS, no auth. It is a LAN service on a trusted
//! network, and the request rate is "a person talking". Revisit when it fronts the internet.

use crate::ai;
use crate::runtime::Runtime;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

pub fn serve(rt: Arc<Mutex<Runtime>>, addr: &str) -> std::io::Result<()> {
    let listener = TcpListener::bind(addr)?;
    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        let rt = Arc::clone(&rt);
        // A panic while handling one request must not take the house down with it.
        std::thread::spawn(move || {
            if let Err(e) = handle(stream, rt) {
                eprintln!("api: {e}");
            }
        });
    }
    Ok(())
}

fn handle(mut stream: TcpStream, rt: Arc<Mutex<Runtime>>) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut request_line = String::new();
    if reader.read_line(&mut request_line)? == 0 {
        return Ok(());
    }

    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let target = parts.next().unwrap_or("/").to_string();

    let mut content_length = 0usize;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if let Some(v) = line.to_lowercase().strip_prefix("content-length:") {
            content_length = v.trim().parse().unwrap_or(0);
        }
    }
    let mut body = vec![0u8; content_length];
    if content_length > 0 {
        reader.read_exact(&mut body)?;
    }

    let (path, query) = target.split_once('?').unwrap_or((target.as_str(), ""));
    let param = |key: &str| {
        query.split('&').find_map(|kv| {
            let (k, v) = kv.split_once('=')?;
            (k == key).then(|| percent_decode(v))
        })
    };

    if method == "GET" && (path == "/" || path == "/index.html") {
        let page = crate::dashboard::HTML;
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n{page}",
            page.len()
        )?;
        return stream.flush();
    }

    let response = route(&rt, &method, path, &param, &body);
    let payload = response.to_string();
    write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
         Access-Control-Allow-Origin: *\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
        payload.len()
    )?;
    stream.flush()
}

fn route(
    rt: &Arc<Mutex<Runtime>>,
    method: &str,
    path: &str,
    param: &dyn Fn(&str) -> Option<String>,
    body: &[u8],
) -> Value {
    match (method, path) {
        ("GET", "/health") => json!({ "ok": true }),

        ("GET", "/tools") => ai::tools(),

        ("GET", "/rooms") => {
            let mut rt = rt.lock().unwrap();
            ai::execute(
                &mut rt,
                &ai::ToolCall {
                    name: "list_rooms".into(),
                    arguments: json!({}),
                },
                None,
            )
        }

        ("GET", "/room") => {
            let Some(name) = param("name") else {
                return json!({ "error": "name is required" });
            };
            let mut rt = rt.lock().unwrap();
            ai::execute(
                &mut rt,
                &ai::ToolCall {
                    name: "get_room".into(),
                    arguments: json!({ "room": name }),
                },
                None,
            )
        }

        ("GET", "/prompt") => {
            let rt = rt.lock().unwrap();
            let room = param("room").and_then(|r| ai::resolve_room(&rt.project, &r).ok());
            json!({ "prompt": ai::system_prompt(&rt, room) })
        }

        ("POST", "/call") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(name) = req.get("name").and_then(Value::as_str) else {
                return json!({ "error": "name is required" });
            };
            let mut rt = rt.lock().unwrap();
            let room = req
                .get("room")
                .and_then(Value::as_str)
                .and_then(|r| ai::resolve_room(&rt.project, r).ok());
            let call = ai::ToolCall {
                name: name.to_string(),
                arguments: req.get("arguments").cloned().unwrap_or(json!({})),
            };
            ai::execute(&mut rt, &call, room)
        }

        ("GET", "/snapshot") => {
            let rt = rt.lock().unwrap();
            snapshot(&rt)
        }

        ("GET", "/automations") => {
            let rt = rt.lock().unwrap();
            json!({ "automations": automations_json(&rt) })
        }

        // Make a sensor report something, so a rule can be demonstrated without waiting for
        // someone to physically walk into a room.
        ("POST", "/simulate") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(device) = req.get("device").and_then(Value::as_u64) else {
                return json!({ "error": "device is required" });
            };
            let sensor_id = req
                .get("sensor_id")
                .and_then(Value::as_str)
                .unwrap_or("rs:200");
            let detected = req.get("detected").and_then(Value::as_bool).unwrap_or(true);

            let mut args = crate::driver::Args::new();
            args.insert(
                "body".into(),
                json!({ "thermostatList": [{ "remoteSensors": [
                    { "id": sensor_id, "capability": [
                        { "type": "occupancy", "value": detected.to_string() } ] }]}]}),
            );

            let mut rt = rt.lock().unwrap();
            match rt.deliver_and_fire(device as u32, "http_response", &args) {
                Ok((_, fired)) => json!({ "ok": true, "fired": fired }),
                Err(e) => json!({ "error": e.to_string() }),
            }
        }

        _ => json!({ "error": format!("no route for {method} {path}") }),
    }
}

fn percent_decode(s: &str) -> String {
    let bytes = s.replace('+', " ").into_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(b) = u8::from_str_radix(&String::from_utf8_lossy(&bytes[i + 1..i + 3]), 16) {
                out.push(b);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}


fn automations_json(rt: &Runtime) -> Vec<Value> {
    rt.automations()
        .iter()
        .map(|a| {
            json!({
                "id": a.id,
                "name": a.name,
                "enabled": a.enabled,
                "summary": ai::describe(rt, a),
                "runs": a.runs,
                "last_run": a.last_run,
                "created_by": a.created_by,
            })
        })
        .collect()
}

/// Everything the dashboard draws, in one request.
fn snapshot(rt: &Runtime) -> Value {
    let rooms: Vec<Value> = rt
        .project
        .rooms
        .iter()
        .map(|r| {
            let devices: Vec<Value> = r
                .bindings
                .iter()
                .filter_map(|b| {
                    let binding = rt.project.binding(*b)?;
                    let state = rt.state_of(*b);
                    // "Active" is what makes the dot light up: on, or detecting something.
                    let active = state.is_some_and(|s| {
                        s.get("on").and_then(Value::as_bool).unwrap_or(false)
                            || s.get("detected").and_then(Value::as_bool).unwrap_or(false)
                            || s.get("level").and_then(Value::as_u64).unwrap_or(0) > 0
                    });
                    Some(json!({
                        "id": binding.id,
                        "name": binding.name,
                        "kind": binding.proxy_type,
                        "state": ai::state_summary(rt, *b),
                        "active": active,
                    }))
                })
                .collect();
            json!({ "id": r.id, "title": r.title, "devices": devices })
        })
        .collect();

    // Occupancy sensors get a button on the dashboard, so a rule can be shown firing.
    let sensors: Vec<Value> = rt
        .project
        .bindings
        .iter()
        .filter(|b| b.proxy_type == "sensor")
        .filter(|b| {
            rt.contract_of(b.id)
                .is_some_and(|c| c.cap("kind") == "occupancy")
        })
        .filter_map(|b| {
            let sensor_id = rt
                .instance(b.device)?
                .properties
                .get("Sensor id")
                .and_then(Value::as_str)
                .unwrap_or("rs:100");
            Some(json!({
                "device": b.device,
                "sensor_id": sensor_id,
                "name": b.name,
            }))
        })
        .collect();

    json!({
        "rooms": rooms,
        "device_count": rt.project.devices.len(),
        "automations": automations_json(rt),
        "sensors": sensors,
    })
}
