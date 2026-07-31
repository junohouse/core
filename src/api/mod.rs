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
//!   POST /mcp                   Model Context Protocol — see [`crate::api::mcp`]
//!   GET  /                      the live dashboard
//!   GET  /ui                    the React configurator
//!   GET  /project               everything the configurator draws
//!   GET  /export                the whole house as one file — carries live credentials
//!   POST /import                replace this controller's project with an exported one
//!   GET  /drivers               available drivers; POST /drivers/install, /drivers/remove
//!   POST /setup/start           begin a driver's own setup flow; /setup/advance, /setup/adopt
//!   GET  /snapshot              rooms, devices, automations — what the dashboard polls
//!   GET  /artwork?binding=..&i=..  one channel logo, fetched from the device by us
//!   POST /simulate              make a sensor report, for demonstrating a rule
//! ```
//!
//! ponytail: one thread per connection, no TLS, no auth. It is a LAN service on a trusted
//! network, and the request rate is "a person talking". Revisit when it fronts the internet.
//! - [`ai`] the assistant's tool surface, [`mcp`] the same surface as MCP, and
//!   [`dashboard`] the resident-facing page this server also hosts.

pub mod ai;
pub mod dashboard;
pub mod mcp;

use crate::runtime::Runtime;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

/// Serve without writing anything down. The demo house is rebuilt from code each start, so
/// there is nothing worth keeping; a real controller uses [`serve_with`].
/// The largest request this will read into memory.
///
/// Sized for what actually arrives: a driver package is around a megabyte, and a project
/// exported with its drivers bundled in is a few tens. Generous enough not to be met in
/// normal use, small enough that meeting it is not fatal.
const MAX_BODY: usize = 128 * 1024 * 1024;

pub fn serve(rt: Arc<Mutex<Runtime>>, addr: &str) -> std::io::Result<()> {
    serve_with(rt, addr, None)
}

/// Serve, persisting after anything that changes the house.
///
/// The store matters more than it looks. A device's properties are where a driver keeps what
/// it was issued at setup — a Caséta client certificate, a HomeKit long-term key. Losing those
/// is not "re-run the wizard": the accessory still believes it is paired, and on HomeKit,
/// which allows exactly one controller, the only way back is a factory reset of the
/// accessory. So a controller that can pair must be a controller that can save.
pub fn serve_with(
    rt: Arc<Mutex<Runtime>>,
    addr: &str,
    store: Option<Arc<Mutex<crate::house::store::Store>>>,
) -> std::io::Result<()> {
    let listener = TcpListener::bind(addr)?;
    let io: Arc<Mutex<crate::transport::Io>> = Arc::new(Mutex::new(crate::transport::Io::new()));
    // The last network scan. Shared rather than per-request so the configurator gets an answer
    // the moment it asks, and one scan serves everyone looking at the same page.
    let survey: Arc<Mutex<crate::discovery::survey::SurveyCache>> = Arc::new(Mutex::new(Default::default()));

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
                // A rule set for 07:00 has nothing to wait for but the clock.
                rt.tick_schedules();
                io.pump(&mut rt);
                io.poll_lines(&mut rt);
            }
        });
    }

    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        let rt = Arc::clone(&rt);
        let io = Arc::clone(&io);
        let survey = Arc::clone(&survey);
        let store = store.clone();
        // A panic while handling one request must not take the house down with it.
        std::thread::spawn(move || {
            if let Err(e) = handle(stream, rt, io, survey, store) {
                eprintln!("api: {e}");
            }
        });
    }
    Ok(())
}

fn handle(
    mut stream: TcpStream,
    rt: Arc<Mutex<Runtime>>,
    io: Arc<Mutex<crate::transport::Io>>,
    survey: Arc<Mutex<crate::discovery::survey::SurveyCache>>,
    store: Option<Arc<Mutex<crate::house::store::Store>>>,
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
    // A claimed length is not a promise. Uploads made this reachable with a file on the other
    // end, and allocating whatever a client says it is about to send is how a typo in a header
    // becomes an out-of-memory kill.
    if content_length > MAX_BODY {
        let msg = format!(
            "{{\"error\":\"body of {content_length} bytes exceeds the {MAX_BODY} byte limit\"}}"
        );
        write!(
            stream,
            "HTTP/1.1 413 Payload Too Large\r\nContent-Type: application/json\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n{msg}",
            msg.len()
        )?;
        return stream.flush();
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
        let page = crate::api::dashboard::HTML;
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n{page}",
            page.len()
        )?;
        return stream.flush();
    }

    // MCP frames its own responses — a notification gets no body at all, and a batch gets an
    // array — so it cannot go through `route`, which always answers with one JSON object. It
    // settles for itself too, which is why `store` goes with it.
    if path == "/mcp" {
        return crate::api::mcp::serve(&mut stream, &method, &rt, &io, store.as_ref(), &param, &body);
    }

    // Artwork answers with an image, not JSON, so it cannot go through `route` either.
    if method == "GET" && path == "/artwork" {
        return serve_artwork(&mut stream, &rt, &param);
    }

    // A project archive is a zip, so it cannot go through `route`, which answers with JSON.
    // The filename is set here rather than left to the browser: a download called `export`
    // with no extension is one nobody can open six months later.
    if method == "GET" && path == "/export" {
        let archive = { rt.lock().unwrap().export_archive() };
        return match archive {
            Ok(bytes) => {
                let name = format!(
                    "juno-{}.junoproj",
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_secs())
                        .unwrap_or(0)
                );
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/zip\r\n\
                     Content-Disposition: attachment; filename=\"{name}\"\r\n\
                     Access-Control-Allow-Origin: *\r\nContent-Length: {}\r\n\
                     Connection: close\r\n\r\n",
                    bytes.len()
                )?;
                stream.write_all(&bytes)?;
                stream.flush()
            }
            Err(e) => {
                let msg = json!({ "error": e.to_string() }).to_string();
                write!(
                    stream,
                    "HTTP/1.1 500 Internal Server Error\r\nContent-Type: application/json\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n{msg}",
                    msg.len()
                )?;
                stream.flush()
            }
        };
    }

    let response = route(&rt, &survey, &method, path, &param, &body);

    // Only a non-GET can have changed anything, so a dashboard polling `/snapshot` four times
    // a second costs nothing.
    settle(&rt, &io, store.as_ref(), method != "GET");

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
    survey: &Arc<Mutex<crate::discovery::survey::SurveyCache>>,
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
            // `daypart` comes from the caller because the caller is the one with a real
            // local clock — core's own wall time is a fixed offset that is wrong twice a
            // year (see `automation::tz_offset`). It is matched against a fixed set rather
            // than interpolated, so a query string can never write the prompt.
            let daypart = param("daypart").as_deref().and_then(ai::Daypart::named);
            json!({ "prompt": ai::system_prompt(&rt, room, daypart) })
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
            let rule: crate::house::automation::Automation = match serde_json::from_value(doc) {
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

        // What is on the network and what could drive it — including drivers that are not
        // installed. Looking installs nothing: the answer says what *would* be fetched, and
        // the decision stays with whoever is reading it.
        // Whatever the last scan found, straight away. A listen window is seconds long, so
        // asking the network on every request would mean the configurator could not draw its
        // own page until it finished — and doing it under the runtime lock, as this used to,
        // stalled every other request in the house for the same seconds.
        ("GET", "/discover") => {
            let cache = survey.lock().unwrap();
            let mut out = cache.snapshot();
            // A controller that has never scanned should start one by being asked, so the
            // configurator loading is enough to fill the pane.
            if cache.finished_at.is_none() && !cache.scanning {
                drop(cache);
                start_scan(rt, survey, param("channel").as_deref() == Some("beta"));
                out = json!({ "found": [], "scanning": true, "age_secs": null });
            }
            out
        }

        // Every driver that exists, installed or not, in one list.
        //
        // The configurator's driver search reads this: someone looking for "Roku" wants to
        // find it whether or not this controller has it yet, and wants to be told which.
        // Merged here rather than in the browser so "installed" means what the controller
        // says it means.
        ("GET", "/catalog") => {
            let channel = if param("channel").as_deref() == Some("beta") {
                crate::driver::catalog::Channel::Beta
            } else {
                crate::driver::catalog::Channel::Stable
            };
            let index = crate::driver::catalog::Index::fetch(&channel.url()).ok();
            let rt = rt.lock().unwrap();
            let core_version = semver::Version::parse(env!("CARGO_PKG_VERSION")).ok();

            let mut out: Vec<Value> = rt
                .available_drivers()
                .into_iter()
                .map(|d| {
                    json!({
                        "driver_id": d.driver_id, "name": d.name,
                        "manufacturer": d.manufacturer, "proxies": d.proxies,
                        "version": d.version, "parent": d.parent, "devices": d.devices,
                        "where": "local", "origin": d.origin,
                    })
                })
                .collect();

            if let Some(index) = index {
                for e in &index.drivers {
                    if rt.driver_loaded(&e.id) {
                        continue;
                    }
                    // Only what this controller could actually run. Offering a build it would
                    // refuse to install is worse than not listing it.
                    let Some(release) = core_version.as_ref().and_then(|v| e.best_for(v)) else {
                        continue;
                    };
                    out.push(json!({
                        "driver_id": e.id, "name": e.name, "manufacturer": e.manufacturer,
                        "proxies": e.proxies, "version": release.version, "parent": null,
                        "devices": 0, "where": "remote", "repo": e.repo,
                        "size": release.size,
                    }));
                }
            }
            out.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
            json!({ "drivers": out })
        }

        // Ask again now.
        ("POST", "/discover/scan") => {
            let beta = serde_json::from_slice::<Value>(body)
                .ok()
                .and_then(|v| v.get("channel").and_then(Value::as_str).map(str::to_string))
                .as_deref()
                == Some("beta");
            let started = start_scan(rt, survey, beta);
            json!({ "ok": true, "scanning": true, "started": started })
        }

        // Fetch and install one driver the survey offered. Separate from the survey on
        // purpose: a broadcast on a network must not be able to cause code to be downloaded
        // and loaded without someone saying yes.
        ("POST", "/discover/install") => {
            let Ok(req) = serde_json::from_slice::<Value>(body) else {
                return json!({ "error": "body must be JSON" });
            };
            let Some(driver_id) = req.get("driver_id").and_then(Value::as_str) else {
                return json!({ "error": "driver_id is required" });
            };
            let channel = if req.get("channel").and_then(Value::as_str) == Some("beta") {
                crate::driver::catalog::Channel::Beta
            } else {
                crate::driver::catalog::Channel::Stable
            };
            let mut rt = rt.lock().unwrap();
            match rt.install_from_registry(driver_id, channel) {
                Ok(installed) => json!({ "ok": true, "installed": installed }),
                Err(e) => json!({ "error": e }),
            }
        }

        ("GET", "/drivers") => {
            let rt = rt.lock().unwrap();
            json!({ "drivers": rt.available_drivers() })
        }

        // Install a package already on the controller — what the configurator calls after an
        // upload lands, and what a registry download uses.
        // A `.junodrv` sent as bytes, rather than a path on the controller.
        //
        // /drivers/install takes a path, which is only useful to someone with a shell on the
        // box. Dragging a file onto the configurator is the same act performed by someone who
        // has a browser, so the file has to arrive over the wire.
        //
        // Validated before it is written: `Package::read` checks the manifest against the
        // proxy contracts, so a file that would not install never lands on disk. Marked
        // sideloaded — nobody certified this — and never auto-updated.
        ("POST", "/drivers/upload") => {
            let proxies = { rt.lock().unwrap().proxies.clone() };
            let pkg = match crate::driver::Package::read(std::io::Cursor::new(body), &proxies) {
                Ok(p) => p,
                Err(e) => return json!({ "error": format!("{e:#}") }),
            };

            let name = format!("{}-{}.junodrv", pkg.manifest.driver.id, pkg.manifest.driver.version);
            let mut rt = rt.lock().unwrap();
            let dir = rt.driver_dir();
            if let Err(e) = std::fs::create_dir_all(&dir) {
                return json!({ "error": format!("creating {}: {e}", dir.display()) });
            }
            let path = dir.join(&name);
            if let Err(e) = std::fs::write(&path, body) {
                return json!({ "error": format!("writing {}: {e}", path.display()) });
            }
            match rt.install_package(&path, "sideloaded") {
                Ok(id) => json!({
                    "ok": true, "driver_id": id, "file": name,
                    // Every driver the package carried — a Hue bulb arrives with its bridge.
                    "installed": std::iter::once(pkg.manifest.driver.id.clone())
                        .chain(pkg.extra.iter().map(|m| m.driver.id.clone()))
                        .collect::<Vec<_>>(),
                }),
                Err(e) => {
                    // It validated but would not load — a platform mismatch, most likely.
                    // Leaving it on disk would mean it failing again at every restart.
                    let _ = std::fs::remove_file(&path);
                    json!({ "error": format!("{e:#}") })
                }
            }
        }

        // What a `.junodrv` contains, without installing it. What the drop prompt reads.
        ("POST", "/drivers/inspect") => {
            let proxies = { rt.lock().unwrap().proxies.clone() };
            match crate::driver::Package::read(std::io::Cursor::new(body), &proxies) {
                Ok(pkg) => {
                    let rt = rt.lock().unwrap();
                    json!({
                        "ok": true,
                        "name": pkg.manifest.driver.name,
                        "version": pkg.manifest.driver.version,
                        "manufacturer": pkg.manifest.driver.manufacturer,
                        "drivers": std::iter::once(&pkg.manifest).chain(pkg.extra.iter())
                            .map(|m| json!({
                                "driver_id": m.driver.id,
                                "name": m.driver.name,
                                "proxies": m.proxy.iter().map(|p| p.ty.clone()).collect::<Vec<_>>(),
                                "replaces": rt.driver_loaded(&m.driver.id),
                            }))
                            .collect::<Vec<_>>(),
                        "size": body.len(),
                    })
                }
                Err(e) => json!({ "error": format!("{e:#}") }),
            }
        }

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

        // The whole house as one file — see [`crate::house::bundle`]. This carries live credentials,
        // so it is exactly as sensitive as the controller, and the same LAN-only assumption
        // that lets everything else here go unauthenticated applies to it.

        // Replace this controller's project with an exported one.
        // Takes an archive or a bare project.json — every export before archives existed was
        // one, and refusing to read your own backups is not an upgrade.
        ("POST", "/import") => {
            let mut rt = rt.lock().unwrap();
            let into = rt.driver_dir();
            match rt.import_archive(body, &into) {
                Ok((problems, installed)) => json!({
                    "ok": true,
                    "rooms": rt.project.rooms.len(),
                    "devices": rt.project.devices.len(),
                    // Drivers the project needs and this controller has not got. Those devices
                    // are still imported — their credentials are the point of the file — so
                    // this is something to act on, not a failure.
                    "problems": problems,
                    // Drivers the archive carried and this controller now has.
                    "installed": installed,
                }),
                Err(e) => json!({ "error": e.to_string() }),
            }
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
            if rt.is_infrastructure(device as u32) {
                return json!({
                    "error": "a bridge serves the whole house, so it does not live in a room \
                              — the devices behind it do",
                });
            }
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

/// Carry out what a request queued, then write down anything it changed.
///
/// Both halves are easy to forget from a handler that frames its own response, and both fail
/// quietly. Without the pump, a caller that turns a light on and reads it straight back sees
/// the old value. Without the save, a device paired through that handler stays paired only
/// until the next restart — and on HomeKit, which allows one controller, the way back from a
/// lost long-term key is a factory reset of the accessory.
///
/// The order matters: adopting a device runs its `on_bind`, and what that reads back is part
/// of what should survive.
pub(crate) fn settle(
    rt: &Arc<Mutex<Runtime>>,
    io: &Arc<Mutex<crate::transport::Io>>,
    store: Option<&Arc<Mutex<crate::house::store::Store>>>,
    persist: bool,
) {
    {
        let (mut rt, mut io) = (rt.lock().unwrap(), io.lock().unwrap());
        if rt.outbox_len() > 0 {
            for problem in io.pump(&mut rt) {
                eprintln!("io: {problem}");
            }
        }
    }

    if persist && let Some(store) = store {
        let (rt, store) = (rt.lock().unwrap(), store.lock().unwrap());
        if let Err(e) = rt.save(&store) {
            // Losing a pairing key silently is the failure this whole path exists to avoid,
            // so it is said out loud even though the request itself succeeded.
            eprintln!("could not save the project — changes will not survive a restart: {e:#}");
        }
    }
}

// ---------------------------------------------------------------------------------------
// Response framing
// ---------------------------------------------------------------------------------------
//
// `route` answers every request the same way: 200, one JSON object. These are for the
// handlers that cannot — today that is [`crate::api::mcp`], which has to answer a notification
// with no body at all and a batch with an array.

pub(crate) fn write_json(
    stream: &mut TcpStream,
    status: u16,
    payload: &str,
) -> std::io::Result<()> {
    write_status(stream, status, "OK", payload.as_bytes(), "application/json")
}

pub(crate) fn write_status(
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

/// Which picture `GET /artwork?binding=..&i=..` means, or `None` if that is not a picture.
///
/// The index is into the binding's own `app_icons` — a `media_player` contract state, not
/// anything Roku-shaped. A driver that knows where its artwork lives reports the URLs; this
/// is the only place they are dereferenced, and a client can only ask for one *by position*
/// in a list the device itself supplied. That is deliberate: an endpoint that fetched a URL
/// the caller handed it would be an open proxy into the LAN, pointed at anything.
pub fn artwork_url(rt: &Runtime, binding: u32, index: usize) -> Option<String> {
    let url = rt
        .state_of(binding)?
        .get("app_icons")?
        .as_array()?
        .get(index)?
        .as_str()?
        .trim()
        .to_string();
    // Drivers report artwork on the device; nothing here should be reaching the internet, and
    // an empty entry means "this one has no picture" — an HDMI input, a bare tuner.
    (!url.is_empty() && url.starts_with("http://")).then_some(url)
}

/// Serve one piece of artwork, fetched by the controller.
///
/// The point of it being here at all: the browser is not necessarily on the same network as
/// the device, and it should not need to be. Core can already reach everything it controls,
/// so it fetches the picture and hands it on. Nothing about this is Roku-specific — any
/// `media_player` that reports `app_icons` is served the same way.
fn serve_artwork(
    stream: &mut TcpStream,
    rt: &Arc<Mutex<Runtime>>,
    param: &dyn Fn(&str) -> Option<String>,
) -> std::io::Result<()> {
    let binding = param("binding").and_then(|b| b.parse::<u32>().ok());
    let index = param("i").and_then(|i| i.parse::<usize>().ok()).unwrap_or(0);

    // Resolve under the lock, fetch outside it. Holding the runtime across a network call
    // would stop the whole house every time a slow device is asked for a picture.
    let url = binding.and_then(|b| artwork_url(&rt.lock().unwrap(), b, index));
    let Some(url) = url else {
        return write_status(stream, 404, "Not Found", b"no artwork there", "text/plain");
    };

    match crate::transport::Http::fetch_binary(&url) {
        Ok((200, mime, bytes)) => {
            // A channel logo changes about as often as the channel is renamed. Let the browser
            // keep it, so opening a remote is one request rather than twenty.
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\n\
                 Cache-Control: public, max-age=86400\r\n\
                 Access-Control-Allow-Origin: *\r\nContent-Length: {}\r\n\
                 Connection: close\r\n\r\n",
                bytes.len()
            )?;
            stream.write_all(&bytes)?;
            stream.flush()
        }
        Ok((status, _, _)) => {
            let msg = format!("device answered {status}");
            write_status(stream, 502, "Bad Gateway", msg.as_bytes(), "text/plain")
        }
        Err(e) => write_status(stream, 502, "Bad Gateway", e.as_bytes(), "text/plain"),
    }
}

/// Serve the built configurator, when there is one. `/ui` is its root; `/ui/...` its assets.
/// Start a scan on its own thread, unless one is already running.
///
/// Everything slow happens with no lock held: the runtime is locked briefly to work out what
/// to listen for, released for the listening, and locked again to match what came back.
/// Returns whether this call is what started it.
fn start_scan(
    rt: &Arc<Mutex<Runtime>>,
    survey: &Arc<Mutex<crate::discovery::survey::SurveyCache>>,
    beta: bool,
) -> bool {
    {
        let mut cache = survey.lock().unwrap();
        if cache.scanning {
            return false;
        }
        cache.scanning = true;
    }

    let rt = Arc::clone(rt);
    let survey = Arc::clone(survey);
    std::thread::spawn(move || {
        let channel = if beta {
            crate::driver::catalog::Channel::Beta
        } else {
            crate::driver::catalog::Channel::Stable
        };
        // No catalog is not an error. A controller with no internet still surveys, and still
        // matches whatever it already has installed.
        let index = crate::driver::catalog::Index::fetch(&channel.url()).unwrap_or_else(|e| {
            eprintln!("registry unreachable, surveying with installed drivers only: {e}");
            crate::driver::catalog::Index {
                schema: crate::driver::catalog::SUPPORTED_SCHEMA,
                generated: String::new(),
                drivers: Vec::new(),
            }
        });

        let (mdns, ssdp) = { rt.lock().unwrap().survey_targets(&index) };
        let raw = crate::discovery::survey::scan(&mdns, &ssdp);
        let found = { rt.lock().unwrap().describe_scan(&index, raw) };

        let mut cache = survey.lock().unwrap();
        cache.found = found;
        cache.finished_at = Some(std::time::Instant::now());
        cache.scanning = false;
    });
    true
}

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
                        // The device behind it. A Roku TV is one box with two bindings — a
                        // remote that drives both has no other way to know they are one thing.
                        "device": binding.device,
                        "name": binding.name,
                        "kind": binding.proxy_type,
                        "state": ai::state_summary(rt, *b),
                        "active": active,
                        // The state as the device reported it. `state` above is a sentence for
                        // a person; a UI drawing a dimmer or a channel grid needs the numbers
                        // and the lists behind it.
                        "raw": state,
                        // What this binding will actually accept — a control surface should
                        // offer a volume slider only where there is one.
                        "commands": rt.contract_of(*b).map(|c| c.commands.clone())
                            .unwrap_or_default(),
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
                        // The summary is prose for a person to read; the controls need the
                        // numbers behind it, so a slider opens where the load actually sits
                        // rather than snapping there on first drag.
                        "values": rt.state_of(b.id).cloned().unwrap_or_default(),
                        // What this device can be triggered on: the state keys its contract
                        // declares, and the notifications it actually emits. Each carries the
                        // name a person uses for it — nobody should have to read
                        // `level_changed` to build a rule.
                        "states": proxy.map(|p| p.state.iter().map(|(k, f)| json!({
                            "key": k, "type": f.ty, "title": f.label(k),
                        })).collect::<Vec<_>>()).unwrap_or_default(),
                        "events": contract.map(|c| c.notifications.iter().map(|n| json!({
                            "name": n,
                            "title": proxy.and_then(|p| p.notifications.get(n))
                                .map(|sig| sig.label(n))
                                .unwrap_or_else(|| crate::proxy::schema::humanize(n)),
                        })).collect::<Vec<_>>()).unwrap_or_default(),
                        // Name, a rendered signature, and the same parameters structured.
                        // The configurator builds its controls from `params` — a slider needs
                        // the range, and a channel list needs the values — so that a proxy
                        // gets a usable control surface the day it is written, without anyone
                        // hand-writing a panel per device class.
                        "commands": contract.map(|c| c.commands.iter().map(|cmd| json!({
                            "name": cmd,
                            "signature": ai::signature(rt, b.id, cmd),
                            "params": ai::params(rt, b.id, cmd),
                            "title": proxy.and_then(|p| p.commands.get(cmd))
                                .map(|sig| sig.label(cmd))
                                .unwrap_or_else(|| crate::proxy::schema::humanize(cmd)),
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
