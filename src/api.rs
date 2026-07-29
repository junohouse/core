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
//!   POST /calls                 {"room":"...", "calls":[{name, arguments}, …]} — one round trip
//!   POST /mcp                   Model Context Protocol, JSON-RPC 2.0 over HTTP
//!   GET  /                      the live dashboard
//!   GET  /ui                    the React configurator
//!   GET  /project               everything the configurator draws
//!   GET  /drivers               available drivers; POST /drivers/install, /drivers/remove
//!   POST /setup/start           begin a driver's own setup flow; /setup/advance, /setup/adopt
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
    let io: Arc<Mutex<crate::io::Io>> = Arc::new(Mutex::new(crate::io::Io::new()));

    // Devices push as well as answer — a wall dimmer press, a receiver's front panel. Without
    // something reading the open sockets, the house only ever learns what it did itself.
    {
        let rt = Arc::clone(&rt);
        let io = Arc::clone(&io);
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(std::time::Duration::from_millis(200));
                let (mut rt, mut io) = (rt.lock().unwrap(), io.lock().unwrap());
                // Ask whatever is due where it stands, then carry out the requests that
                // asking queued. A thermostat behind a cloud API or a HomeKit session has no
                // other way to tell us someone changed it at the wall.
                rt.poll_due();
                io.pump(&mut rt);
                io.poll_lines(&mut rt);
            }
        });
    }

    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        let rt = Arc::clone(&rt);
        let io = Arc::clone(&io);
        // A panic while handling one request must not take the house down with it.
        std::thread::spawn(move || {
            if let Err(e) = handle(stream, rt, io) {
                eprintln!("api: {e}");
            }
        });
    }
    Ok(())
}

fn handle(
    mut stream: TcpStream,
    rt: Arc<Mutex<Runtime>>,
    io: Arc<Mutex<crate::io::Io>>,
) -> std::io::Result<()> {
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

    // The configurator is a built React app. It is served from disk rather than embedded so
    // it can be rebuilt without recompiling the controller; JUNO_UI points at the build.
    if method == "GET" && let Some(served) = serve_ui(path) {
        let (body, mime) = served;
        stream.write_all(
            format!(
                "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nContent-Length: {}\r\n\
                 Connection: close\r\n\r\n",
                body.len()
            )
            .as_bytes(),
        )?;
        stream.write_all(&body)?;
        return stream.flush();
    }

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

    // MCP frames its own responses — a notification gets no body at all, and a batch gets an
    // array — so it cannot go through `route`, which always answers with one JSON object.
    if path == "/mcp" {
        return serve_mcp(&mut stream, &method, &rt, &io, &param, &body);
    }

    let response = route(&rt, &method, path, &param, &body);

    // Carry out whatever that request asked the house to do, before answering — so a caller
    // that turns a light on and immediately reads the state sees the truth.
    {
        let (mut rt, mut io) = (rt.lock().unwrap(), io.lock().unwrap());
        if rt.outbox_len() > 0 {
            for problem in io.pump(&mut rt) {
                eprintln!("io: {problem}");
            }
        }
    }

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

        // A model that decides to dim three lights emits three tool calls in *one* message.
        // Sending them one at a time is three round trips and three separate grabs of the
        // runtime lock, with the house half-changed in between if one fails. Take them
        // together: same order, same lock, one answer.
        ("POST", "/calls") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            // Accept a bare array too — it is what anyone writes first.
            let calls = req
                .get("calls")
                .or(Some(&req))
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            if calls.is_empty() {
                return json!({ "error": "calls must be a non-empty array" });
            }

            let mut rt = rt.lock().unwrap();
            let room = req
                .get("room")
                .and_then(Value::as_str)
                .and_then(|r| ai::resolve_room(&rt.project, r).ok());

            let results: Vec<Value> = calls
                .iter()
                .map(|c| {
                    let Some(name) = c.get("name").and_then(Value::as_str) else {
                        return json!({ "error": "each call needs a name" });
                    };
                    let call = ai::ToolCall {
                        name: name.to_string(),
                        arguments: c.get("arguments").cloned().unwrap_or(json!({})),
                    };
                    // Carry the name back. The caller has to pair each result with the
                    // `tool_call_id` the model gave it, and position alone is a bug waiting
                    // for the first time someone filters this list.
                    json!({ "name": name, "result": ai::execute(&mut rt, &call, room) })
                })
                .collect();
            json!({ "results": results })
        }

        ("GET", "/snapshot") => {
            let rt = rt.lock().unwrap();
            snapshot(&rt)
        }

        ("GET", "/automations") => {
            let rt = rt.lock().unwrap();
            json!({ "automations": automations_json(&rt) })
        }

        // The editor posts the rule document itself — the same shape stored on disk and the
        // same shape the assistant will emit. An `id` means replace that rule rather than add
        // one, so reopening a rule and saving it does not leave a copy behind.
        ("POST", "/automation") => {
            let Ok(doc) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let replace = doc
                .get("id")
                .and_then(Value::as_u64)
                .map(|i| i as u32)
                .filter(|i| *i != 0);
            let rule: crate::automation::Automation = match serde_json::from_value(doc) {
                Ok(a) => a,
                Err(e) => return json!({ "error": format!("could not read that rule: {e}") }),
            };
            let mut rt = rt.lock().unwrap();
            let outcome = match replace {
                Some(id) => rt.replace_automation(id, rule).map(|_| id),
                None => rt.add_automation(rule),
            };
            match outcome {
                Ok(id) => json!({ "ok": true, "automation": id }),
                Err(problems) => json!({ "error": problems.join("; ") }),
            }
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

        ("GET", "/drivers") => {
            let rt = rt.lock().unwrap();
            json!({ "drivers": rt.available_drivers() })
        }

        // Install a package already on the controller — what the configurator calls after an
        // upload lands, and what a registry download uses.
        ("POST", "/drivers/install") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(path) = req.get("path").and_then(Value::as_str) else {
                return json!({ "error": "path is required" });
            };
            let origin = req.get("origin").and_then(Value::as_str).unwrap_or("sideloaded");
            let mut rt = rt.lock().unwrap();
            match rt.install_package(std::path::Path::new(path), origin) {
                Ok(id) => json!({ "ok": true, "driver_id": id }),
                Err(e) => json!({ "error": format!("{e:#}") }),
            }
        }

        ("POST", "/drivers/remove") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(id) = req.get("driver_id").and_then(Value::as_str) else {
                return json!({ "error": "driver_id is required" });
            };
            let mut rt = rt.lock().unwrap();
            match rt.remove_driver(id) {
                Ok(()) => json!({ "ok": true }),
                Err(e) => json!({ "error": e }),
            }
        }

        // The configurator's view: everything it needs to draw the tree in one request.
        ("GET", "/project") => {
            let rt = rt.lock().unwrap();
            project_json(&rt)
        }

        // Attach a device to a bridge, or move it to a different one.
        ("POST", "/device/parent") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let (Some(device), Some(parent)) = (
                req.get("device").and_then(Value::as_u64),
                req.get("parent").and_then(Value::as_u64),
            ) else {
                return json!({ "error": "device and parent are both required" });
            };
            let mut rt = rt.lock().unwrap();
            match rt.set_parent(device as u32, parent as u32) {
                Ok(()) => json!({ "ok": true }),
                Err(e) => json!({ "error": e }),
            }
        }

        // Move a device's bindings into a room.
        ("POST", "/device/room") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let (Some(device), Some(room_q)) = (
                req.get("device").and_then(Value::as_u64),
                req.get("room").and_then(Value::as_str),
            ) else {
                return json!({ "error": "device and room are both required" });
            };
            let mut rt = rt.lock().unwrap();
            let Ok(room) = ai::resolve_room(&rt.project, room_q) else {
                return json!({ "error": format!("no room matching `{room_q}`") });
            };
            let bindings: Vec<u32> = rt
                .project
                .bindings_of(device as u32)
                .map(|b| b.id)
                .collect();
            for r in rt.project.rooms.iter_mut() {
                r.bindings.retain(|b| !bindings.contains(b));
            }
            for b in bindings {
                rt.project.assign(room, b);
            }
            json!({ "ok": true })
        }

        // Change one setting on a device. Editing a bridge changes everything behind it,
        // which is the entire reason a bridge is a device rather than a copied field.
        ("POST", "/device/property") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let (Some(device), Some(name)) = (
                req.get("device").and_then(Value::as_u64),
                req.get("name").and_then(Value::as_str),
            ) else {
                return json!({ "error": "device and name are both required" });
            };
            let value = req.get("value").cloned().unwrap_or(Value::Null);

            let mut rt = rt.lock().unwrap();
            let device = device as u32;
            if rt.project.device(device).is_none() {
                return json!({ "error": format!("no device {device}") });
            }
            rt.set_property(device, name, value);

            // Re-read the device with its new settings rather than making anyone guess
            // whether the change took.
            let affected: Vec<u32> = std::iter::once(device)
                .chain(rt.project.children_of(device).map(|c| c.id))
                .collect();
            for d in affected {
                let _ = rt.bind_device(d);
            }
            json!({ "ok": true })
        }

        // Room context: what the assistant is told about a room beyond its device list.
        ("POST", "/room/update") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(id) = req.get("room").and_then(Value::as_u64) else {
                return json!({ "error": "room is required" });
            };
            let mut rt = rt.lock().unwrap();
            let Some(room) = rt.project.rooms.iter_mut().find(|r| r.id == id as u32) else {
                return json!({ "error": format!("no room {id}") });
            };
            if let Some(v) = req.get("title").and_then(Value::as_str) {
                room.title = v.to_string();
            }
            if let Some(v) = req.get("floor").and_then(Value::as_str) {
                room.floor = v.to_string();
            }
            if let Some(v) = req.get("description").and_then(Value::as_str) {
                room.context.description = v.to_string();
            }
            if let Some(v) = req.get("aliases").and_then(Value::as_array) {
                room.aliases = v
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect();
            }
            if let Some(v) = req.get("notes").and_then(Value::as_array) {
                room.context.notes = v
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect();
            }
            json!({ "ok": true })
        }

        ("POST", "/room/remove") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(id) = req.get("room").and_then(Value::as_u64) else {
                return json!({ "error": "room is required" });
            };
            let mut rt = rt.lock().unwrap();
            let id = id as u32;
            // Devices outlive the room; they just stop being anywhere.
            rt.project.rooms.retain(|r| r.id != id);
            json!({ "ok": true })
        }

        ("POST", "/device/rename") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let (Some(device), Some(name)) = (
                req.get("device").and_then(Value::as_u64),
                req.get("name").and_then(Value::as_str),
            ) else {
                return json!({ "error": "device and name are both required" });
            };
            let mut rt = rt.lock().unwrap();
            let device = device as u32;
            let old = rt.project.device(device).map(|d| d.name.clone());
            if let Some(d) = rt.project.devices.iter_mut().find(|d| d.id == device) {
                d.name = name.to_string();
            }
            // Bindings named after the device follow it, so a rename does not leave
            // "Old Name Occupancy" behind.
            if let Some(old) = old {
                for b in rt.project.bindings.iter_mut().filter(|b| b.device == device) {
                    if b.name == old {
                        b.name = name.to_string();
                    } else if let Some(rest) = b.name.strip_prefix(&old) {
                        b.name = format!("{name}{rest}");
                    }
                }
            }
            json!({ "ok": true })
        }

        ("POST", "/device/remove") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(device) = req.get("device").and_then(Value::as_u64) else {
                return json!({ "error": "device is required" });
            };
            let mut rt = rt.lock().unwrap();
            let device = device as u32;
            // Removing a bridge would strand everything behind it.
            let children = rt.project.children_of(device).count();
            if children > 0 {
                return json!({
                    "error": format!("{children} device(s) live behind this one — remove them first"),
                });
            }
            rt.forget_device(device);
            json!({ "ok": true })
        }

        ("POST", "/room") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(title) = req.get("title").and_then(Value::as_str) else {
                return json!({ "error": "title is required" });
            };
            let key = req
                .get("key")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| title.to_lowercase().replace(' ', "_"));
            let mut rt = rt.lock().unwrap();
            let id = rt.project.add_room(&key, title);
            json!({ "ok": true, "room": id })
        }

        // Setup is a conversation with a driver: core renders whatever it returns and
        // performs the I/O, without knowing anything about the vendor.
        ("POST", "/setup/start") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let mut rt = rt.lock().unwrap();

            // Browsing an existing bridge rather than pairing a new one: a second bulb should
            // not mean pressing the link button again.
            if let Some(bridge) = req.get("device").and_then(Value::as_u64) {
                return match rt.setup_browse(bridge as u32) {
                    Ok(session) => json!({ "ok": true, "session": session }),
                    Err(e) => json!({ "error": e }),
                };
            }

            let Some(driver) = req.get("driver_id").and_then(Value::as_str) else {
                return json!({ "error": "driver_id or device is required" });
            };
            match rt.setup_start(driver) {
                Ok(session) => json!({ "ok": true, "session": session }),
                Err(e) => json!({ "error": e }),
            }
        }

        ("POST", "/setup/advance") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Ok(session) = serde_json::from_value(
                req.get("session").cloned().unwrap_or(Value::Null),
            ) else {
                return json!({ "error": "session is required" });
            };
            let input: crate::driver::Args = req
                .get("input")
                .and_then(Value::as_object)
                .map(|m| m.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
                .unwrap_or_default();

            let mut rt = rt.lock().unwrap();
            match rt.setup_advance(session, &input) {
                Ok(session) => json!({ "ok": true, "session": session }),
                Err(e) => json!({ "error": e }),
            }
        }

        // Adopt what a finished flow confirmed.
        ("POST", "/setup/adopt") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(room_q) = req.get("room").and_then(Value::as_str) else {
                return json!({ "error": "room is required" });
            };
            let driver = req.get("driver_id").and_then(Value::as_str).unwrap_or("");
            let devices: Vec<crate::driver::host::Candidate> = req
                .get("devices")
                .and_then(|d| serde_json::from_value(d.clone()).ok())
                .unwrap_or_default();

            let mut rt = rt.lock().unwrap();
            let Ok(room) = ai::resolve_room(&rt.project, room_q) else {
                return json!({ "error": format!("no room matching `{room_q}`") });
            };

            // Which bridge these go behind. The flow says so when it just paired one; the
            // configurator says so when adding to an existing one.
            let parent = req
                .get("parent")
                .and_then(Value::as_u64)
                .map(|p| p as u32);

            let mut added = Vec::new();
            let mut problems = Vec::new();
            let mut fresh_bridge: Option<u32> = None;

            for candidate in &devices {
                // A bridge in the same batch is the parent of everything after it.
                let under = parent.or(fresh_bridge);
                match rt.adopt_under(candidate, driver, room, None, under) {
                    Ok(a) => {
                        if rt
                            .manifest_of(a.device)
                            .is_some_and(|m| m.needs_parent().is_none())
                            && rt
                                .project
                                .bindings_of(a.device)
                                .any(|b| b.proxy_type == "bridge")
                        {
                            fresh_bridge = Some(a.device);
                        }
                        added.push(json!({
                            "name": a.name, "verified": a.verified, "device": a.device,
                        }));
                    }
                    Err(e) => problems.push(format!("{}: {e}", candidate.label)),
                }
            }
            json!({ "ok": problems.is_empty(), "added": added, "problems": problems })
        }

        _ => json!({ "error": format!("no route for {method} {path}") }),
    }
}

// ---------------------------------------------------------------------------------------
// MCP
// ---------------------------------------------------------------------------------------
//
// The same ten tools, spoken as the Model Context Protocol, so a client that already knows
// MCP — Claude, an SDK agent, an IDE — points at `http://controller:7420/mcp` and has the
// house, with no Juno-specific integration in between. `ai` does not need this (it has
// `/tools` and `/calls`, which are cheaper), but everything that is not `ai` does, and the
// alternative is a shim per client.
//
// Stateless on purpose: no session ids, no SSE stream, JSON in and JSON out. The spec allows
// it, and a controller whose job is to stay up should not be holding conversation state for
// something that may never come back.

/// The revision of MCP this speaks, stated at `initialize`.
const MCP_VERSION: &str = "2025-06-18";

fn serve_mcp(
    stream: &mut TcpStream,
    method: &str,
    rt: &Arc<Mutex<Runtime>>,
    io: &Arc<Mutex<crate::io::Io>>,
    param: &dyn Fn(&str) -> Option<String>,
    body: &[u8],
) -> std::io::Result<()> {
    // Browser-hosted clients preflight before they will POST anything.
    if method == "OPTIONS" {
        write!(
            stream,
            "HTTP/1.1 204 No Content\r\nAccess-Control-Allow-Origin: *\r\n\
             Access-Control-Allow-Methods: POST, OPTIONS\r\n\
             Access-Control-Allow-Headers: content-type, mcp-protocol-version\r\n\
             Content-Length: 0\r\nConnection: close\r\n\r\n"
        )?;
        return stream.flush();
    }

    // A GET here means the client wants a server-opened SSE stream. We have nothing to push
    // that it did not ask for, and saying so plainly is what the spec asks of a server that
    // does not offer one.
    if method != "POST" {
        return write_status(stream, 405, "Method Not Allowed", b"", "text/plain");
    }

    let Ok(incoming) = serde_json::from_slice::<Value>(body) else {
        let e = rpc_error(Value::Null, -32700, "parse error");
        return write_json(stream, 200, &e.to_string());
    };

    // The room the client speaks for, configured once in its URL: /mcp?room=kitchen.
    let default_room = param("room");

    // A JSON-RPC payload is one message or a batch of them; the reply mirrors the shape.
    let batch = incoming.as_array().cloned();
    let messages = batch.clone().unwrap_or_else(|| vec![incoming]);

    let mut replies = Vec::new();
    for message in &messages {
        if let Some(reply) = mcp_dispatch(rt, message, default_room.as_deref()) {
            replies.push(reply);
        }
    }

    // Whatever the tools queued has to reach the wire before we answer, or a client that
    // turns a light on and immediately reads the room sees the old value.
    {
        let (mut rt, mut io) = (rt.lock().unwrap(), io.lock().unwrap());
        if rt.outbox_len() > 0 {
            for problem in io.pump(&mut rt) {
                eprintln!("io: {problem}");
            }
        }
    }

    // Every message was a notification — there is genuinely nothing to say back, and an
    // empty object is not "nothing" to a strict client.
    if replies.is_empty() {
        return write_status(stream, 202, "Accepted", b"", "text/plain");
    }

    let payload = if batch.is_some() {
        Value::Array(replies).to_string()
    } else {
        replies.remove(0).to_string()
    };
    write_json(stream, 200, &payload)
}

/// One JSON-RPC message in, one reply out — or `None` for a notification, which by
/// definition gets no reply.
///
/// Public because it is the whole protocol: everything around it is socket framing, and a
/// test that has to open a socket to check `tools/list` is a test nobody keeps running.
pub fn mcp_dispatch(
    rt: &Arc<Mutex<Runtime>>,
    message: &Value,
    default_room: Option<&str>,
) -> Option<Value> {
    let method = message.get("method").and_then(Value::as_str).unwrap_or("");
    // No `id` means a notification. `initialized` is the one that matters and it wants
    // silence, not an ack.
    let id = message.get("id").cloned()?;
    let params = message.get("params").cloned().unwrap_or(json!({}));

    let result = match method {
        // The client states the revision it wants; we state the one we speak, and it decides
        // whether to continue. Echoing its number back would be a lie about what this serves.
        "initialize" => {
            json!({
                "protocolVersion": MCP_VERSION,
                "capabilities": { "tools": { "listChanged": false } },
                "serverInfo": { "name": "juno-core", "version": env!("CARGO_PKG_VERSION") },
                "instructions": "Control this house: rooms, devices, and rules. Only the \
                                 commands a device actually reports are valid — read a room \
                                 before acting in it.",
            })
        }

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
            let outcome = ai::execute(&mut rt, &call, room);

            // A tool that refused is a *result*, not a protocol error — the model is meant
            // to read it and try again. Only a malformed request earns an RPC error.
            json!({
                "content": [{ "type": "text", "text": outcome.to_string() }],
                "structuredContent": outcome,
                "isError": ai::failed(&outcome),
            })
        }

        // Declared unsupported in `initialize`, but clients probe anyway; an empty list is a
        // kinder answer than an error.
        "resources/list" => json!({ "resources": [] }),
        "prompts/list" => json!({ "prompts": [] }),

        other => return Some(rpc_error(id, -32601, &format!("no method `{other}`"))),
    };

    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

fn rpc_error(id: Value, code: i32, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

fn write_json(stream: &mut TcpStream, status: u16, payload: &str) -> std::io::Result<()> {
    write_status(stream, status, "OK", payload.as_bytes(), "application/json")
}

fn write_status(
    stream: &mut TcpStream,
    status: u16,
    reason: &str,
    body: &[u8],
    mime: &str,
) -> std::io::Result<()> {
    write!(
        stream,
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {mime}\r\n\
         Access-Control-Allow-Origin: *\r\nContent-Length: {}\r\n\
         Connection: close\r\n\r\n",
        body.len()
    )?;
    stream.write_all(body)?;
    stream.flush()
}

/// Serve the built configurator, when there is one. `/ui` is its root; `/ui/...` its assets.
fn serve_ui(path: &str) -> Option<(Vec<u8>, &'static str)> {
    let rest = path.strip_prefix("/ui")?;
    let root = std::env::var("JUNO_UI").unwrap_or_else(|_| {
        format!("{}/ui/dist", env!("CARGO_MANIFEST_DIR"))
    });
    let root = std::path::Path::new(&root);
    if !root.is_dir() {
        return None;
    }

    let rel = rest.trim_start_matches('/');
    // A single-page app: anything that is not a real file is the app itself.
    let candidate = root.join(if rel.is_empty() { "index.html" } else { rel });
    let file = if candidate.is_file() {
        candidate
    } else {
        root.join("index.html")
    };

    // Refuse to serve outside the build directory, whatever the request says.
    let (Ok(file), Ok(root)) = (file.canonicalize(), root.canonicalize()) else {
        return None;
    };
    if !file.starts_with(&root) {
        return None;
    }

    let mime = match file.extension().and_then(|e| e.to_str()) {
        Some("html") => "text/html; charset=utf-8",
        Some("js") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("json") => "application/json",
        _ => "application/octet-stream",
    };
    std::fs::read(file).ok().map(|b| (b, mime))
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
                // The rule itself, so the editor can reopen what was saved rather than a
                // rendering of it. One document, however it was authored.
                "doc": a,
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


/// Everything the configurator draws, in one request. It polls; one round trip beats five.
fn project_json(rt: &Runtime) -> Value {
    let devices: Vec<Value> = rt
        .project
        .devices
        .iter()
        .map(|d| {
            let bindings: Vec<Value> = rt
                .project
                .bindings_of(d.id)
                .map(|b| {
                    let contract = rt.contract_of(b.id);
                    let proxy = contract.and_then(|c| rt.proxies.get(&c.proxy_type));
                    json!({
                        "id": b.id,
                        "name": b.name,
                        "kind": b.proxy_type,
                        "state": ai::state_summary(rt, b.id),
                        // What this device can be triggered on: the state keys its contract
                        // declares, and the notifications it actually emits.
                        "states": proxy.map(|p| p.state.iter().map(|(k, f)| json!({
                            "key": k, "type": f.ty,
                        })).collect::<Vec<_>>()).unwrap_or_default(),
                        "events": contract.map(|c| c.notifications.clone()).unwrap_or_default(),
                        // Name plus signature, so the configurator can offer a plain button
                        // for a command that takes nothing and a form for one that does not.
                        "commands": contract.map(|c| c.commands.iter().map(|cmd| json!({
                            "name": cmd,
                            "signature": ai::signature(rt, b.id, cmd),
                        })).collect::<Vec<_>>()).unwrap_or_default(),
                        "room": rt.project.rooms.iter()
                            .find(|r| r.bindings.contains(&b.id))
                            .map(|r| r.title.clone()),
                    })
                })
                .collect();
            json!({
                "id": d.id,
                "name": d.name,
                "driver_id": d.driver_id,
                // A child shows its own properties; the inherited ones belong to the bridge
                // and are shown there, so nobody edits a copy that is not the real one.
                "properties": d.properties,
                "inherited": rt.project.resolved_properties(d.id),
                "parent": d.parent,
                "children": rt.project.children_of(d.id).map(|c| c.id).collect::<Vec<_>>(),
                "bindings": bindings,
            })
        })
        .collect();

    let rooms: Vec<Value> = rt
        .project
        .rooms
        .iter()
        .map(|r| {
            json!({
                "id": r.id,
                "key": r.key,
                "title": r.title,
                "floor": r.floor,
                "aliases": r.aliases,
                "description": r.context.description,
                "notes": r.context.notes,
                "bindings": r.bindings,
            })
        })
        .collect();

    json!({
        "rooms": rooms,
        "devices": devices,
        "drivers": rt.available_drivers(),
        "automations": automations_json(rt),
        "discoverable": rt.discoverable().iter().map(|(id, name)| json!({
            "driver_id": id, "name": name,
        })).collect::<Vec<_>>(),
        "proxies": rt.proxies.iter().map(|p| json!({
            "name": p.name, "title": p.title, "category": p.category,
            "commands": p.commands.keys().collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
    })
}
