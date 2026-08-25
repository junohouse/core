//! Shared fixtures for the integration tests.
//!
//! Every test binary compiles this whole module but uses only the fixtures it needs, so
//! without this each target warns about the ones it does not touch.
#![allow(dead_code)]

use junod::driver::manifest::LocalId;
use junod::driver::{Args, DriverModule, HostCall, Instance};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub fn args(pairs: &[(&str, Value)]) -> Args {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.clone()))
        .collect()
}

/// A directory that lives beside this checkout — `dist`, `docs`, a sibling repo.
///
/// Found by walking up rather than by one `../name`, because a git worktree sits several
/// levels below the checkout its siblings are beside. From `.claude/worktrees/x` the relative
/// path resolves to nothing, and a test that loads packaged drivers then reports zero of them
/// — which reads as "the driver is broken" rather than "this is not where you think it is",
/// and costs an hour before anybody checks the path.
///
/// Resolved against the checkout, not against the nearest ancestor that happens to have a
/// directory of that name — `core/dist` holds two fixtures and `../dist` holds the seven real
/// driver packages, and picking the wrong one loads nothing while looking like it worked.
pub fn beside(name: &str) -> std::path::PathBuf {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    // A worktree lives at `<checkout>/.claude/worktrees/<branch>`, so the checkout is the
    // ancestor holding that directory. In an ordinary clone there is none and `root` already
    // is the checkout, which is why this falls back to it rather than searching harder.
    let checkout = root
        .ancestors()
        .find(|a| a.join(".claude/worktrees").is_dir())
        .unwrap_or(root);
    checkout.join("..").join(name)
}

/// A stand-in for real relay hardware. Keeps each relay's position in the *instance*, so two
/// boards running this same module do not share state — which is the property we care about.
pub struct RelayBoard;

impl RelayBoard {
    /// An n-relay board's manifest: one `relay` proxy binding per physical relay.
    pub fn manifest(id: &str, relays: u32) -> String {
        let mut s = format!(
            "[driver]\nid = \"{id}\"\nname = \"Relay Board\"\nversion = \"1.0.0\"\n\
             runtime = \"wasm\"\n\n"
        );
        for i in 1..=relays {
            s.push_str(&format!(
                "[[proxy]]\nid = {i}\ntype = \"relay\"\nname = \"Relay {i}\"\n\
                 capabilities = {{ supports_pulse = true, max_pulse_ms = 30000 }}\n\n"
            ));
        }
        s
    }

    fn key(proxy: LocalId) -> String {
        format!("relay{proxy}")
    }

    pub fn is_closed(inst: &Instance, proxy: LocalId) -> bool {
        inst.scratch
            .get(&Self::key(proxy))
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }
}

impl DriverModule for RelayBoard {
    fn on_command(
        &self,
        inst: &mut Instance,
        proxy: LocalId,
        cmd: &str,
        _args: &Args,
    ) -> Vec<HostCall> {
        let was = Self::is_closed(inst, proxy);
        let closed = match cmd {
            "close" | "pulse" => true,
            "open" => false,
            "toggle" => !was,
            other => return vec![HostCall::warn(format!("relay board: unknown `{other}`"))],
        };
        inst.scratch.insert(Self::key(proxy), json!(closed));

        if closed == was {
            return Vec::new(); // real hardware does not re-report an unchanged contact
        }
        vec![HostCall::Notify {
            proxy,
            name: "relay_changed".into(),
            args: args(&[("closed", json!(closed))]),
        }]
    }
}

/// The fireplace from the SDK docs, verbatim. No code — it is a `commands.toml`.
pub const FIREPLACE_MANIFEST: &str = r#"
[driver]
id = "generic.fireplace.relay"
name = "Fireplace (relay)"
manufacturer = "Generic"
version = "1.0.0"
runtime = "declarative"

[[proxy]]
id = 1
type = "switch"

[[control]]
id = 1
kind = "relay"
name = "Fireplace valve"
required = true
"#;

pub const FIREPLACE_COMMANDS: &str = r#"
command.on     = { control = 1, invoke = "close" }
command.off    = { control = 1, invoke = "open" }
command.toggle = { control = 1, invoke = "toggle" }

[[follow]]
control = 1
on      = "relay_changed"
notify  = "switch_changed"
args    = { on = "$closed" }
"#;

// ---------------------------------------------------------------------------------------
// A room with a light and an occupancy sensor
// ---------------------------------------------------------------------------------------
//
// The house every learned-automation test needs, and the smallest one that can express the
// example everybody asks for: lights on when somebody walks in, off once the room empties.

/// A dimmable lamp. Reports its level back, so core derives `on` from it the way a real light's
/// contract says to.
pub struct Lamp;

impl Lamp {
    pub const MANIFEST: &'static str = r#"
[driver]
id = "test.lamp"
name = "Lamp"
version = "1.0.0"
runtime = "native"

[[proxy]]
id = 1
type = "light"
capabilities = { dimmer = true }
"#;
}

impl DriverModule for Lamp {
    fn on_command(
        &self,
        inst: &mut Instance,
        proxy: LocalId,
        cmd: &str,
        call: &Args,
    ) -> Vec<HostCall> {
        let was = inst
            .scratch
            .get("level")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let level = match cmd {
            "on" => 100,
            "off" => 0,
            "toggle" => {
                if was > 0 {
                    0
                } else {
                    100
                }
            }
            "set_level" => call.get("level").and_then(Value::as_u64).unwrap_or(0),
            other => return vec![HostCall::warn(format!("lamp: unknown `{other}`"))],
        };
        inst.scratch.insert("level".into(), json!(level));
        if level == was {
            return Vec::new(); // real hardware does not re-report an unchanged level
        }
        vec![HostCall::Notify {
            proxy,
            name: "level_changed".into(),
            args: args(&[("level", json!(level))]),
        }]
    }
}

/// A media player that answers `browse` and `search` the way a real one does — with a
/// notification rather than a return value, because a command cannot hand anything back.
///
/// Answering *immediately* is the one thing it does that a real device cannot: a Sonos player
/// replies over a websocket a moment later. That difference does not matter to what these
/// tests check, which is that a page reaches whoever asked and is matched to the right
/// question — and it lets the whole exchange happen inside one dispatch.
pub struct Jukebox;

impl Jukebox {
    pub const MANIFEST: &'static str = r#"
[driver]
id = "test.jukebox"
name = "Jukebox"
version = "1.0.0"
runtime = "native"

[[proxy]]
id = 1
type = "media_player"
capabilities = { has_browse = true, has_search = true, has_queue = true }
"#;
}

impl DriverModule for Jukebox {
    fn on_command(
        &self,
        _inst: &mut Instance,
        proxy: LocalId,
        cmd: &str,
        call: &Args,
    ) -> Vec<HostCall> {
        let token = call
            .get("token")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let (name, items) = match cmd {
            "browse" => (
                "browse_results",
                json!([
                    { "id": "fav:1", "name": "Morning", "playable": true, "container": false },
                    { "id": "fav:2", "name": "Dinner", "playable": true, "container": false },
                ]),
            ),
            "search" => {
                let q = call
                    .get("query")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                (
                    "search_results",
                    json!([{ "id": format!("hit:{q}"), "name": q, "playable": true }]),
                )
            }
            "play_item" => return Vec::new(),
            other => return vec![HostCall::warn(format!("jukebox: unknown `{other}`"))],
        };
        let count = items.as_array().map(Vec::len).unwrap_or(0) as u64;
        vec![HostCall::Notify {
            proxy,
            name: name.into(),
            args: args(&[
                ("token", json!(token)),
                ("items", items),
                ("total", json!(count)),
            ]),
        }]
    }
}

/// A provider-owned search service. Unlike `Jukebox`, it has no room player surface: Core asks it
/// for a stable URI now and may route that URI through whichever output the room has hours later.
pub struct MusicSearch;

impl MusicSearch {
    pub const MANIFEST: &'static str = r#"
[driver]
id = "test.music_search"
name = "Music Search"
version = "1.0.0"
runtime = "native"

[[proxy]]
id = 1
type = "media_service"
capabilities = { protocol = "test", is_pushed = false, has_search = true }
"#;
}

impl DriverModule for MusicSearch {
    fn on_command(
        &self,
        _inst: &mut Instance,
        proxy: LocalId,
        cmd: &str,
        call: &Args,
    ) -> Vec<HostCall> {
        if cmd != "search" {
            return vec![HostCall::warn(format!("music search: unknown `{cmd}`"))];
        }
        let query = call
            .get("query")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let token = call
            .get("token")
            .and_then(Value::as_str)
            .unwrap_or_default();
        vec![HostCall::Notify {
            proxy,
            name: "search_results".into(),
            args: args(&[
                ("token", json!(token)),
                ("total", json!(1)),
                (
                    "items",
                    json!([{
                        "id": "spotify://track/good-morning",
                        "uri": "spotify://track/good-morning",
                        "name": "Good Morning",
                        "title": "Good Morning",
                        "artist": "Kanye West",
                        "subtitle": "Kanye West",
                        "query": query,
                        "kind": "track",
                        "playable": true,
                    }]),
                ),
            ]),
        }]
    }
}

/// An occupancy sensor. `deliver`ing `motion` to its device makes it report — the same path a
/// real one's network push takes, so anything it produces is attributed to the device rather
/// than to whoever ran the test.
pub struct MotionSensor;

impl MotionSensor {
    /// `auto_clear` seconds of 0 means it reports its own clear, as most network sensors do.
    pub fn manifest(auto_clear: u32) -> String {
        format!(
            r#"
[driver]
id = "test.sensor{auto_clear}"
name = "Occupancy Sensor"
version = "1.0.0"
runtime = "native"

[[proxy]]
id = 1
type = "sensor"
capabilities = {{ kind = "occupancy", is_boolean = true, auto_clear_seconds = {auto_clear} }}
"#
        )
    }
}

impl DriverModule for MotionSensor {
    /// A sensor takes no commands — `sensor` declares none, so nothing can reach this.
    fn on_command(
        &self,
        _inst: &mut Instance,
        _proxy: LocalId,
        cmd: &str,
        _call: &Args,
    ) -> Vec<HostCall> {
        vec![HostCall::warn(format!("a sensor has no `{cmd}`"))]
    }

    fn on_event(
        &self,
        _inst: &mut Instance,
        _control: LocalId,
        note: &str,
        call: &Args,
    ) -> Vec<HostCall> {
        if note != "motion" {
            return Vec::new();
        }
        let detected = call
            .get("detected")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        vec![HostCall::Notify {
            proxy: 1,
            name: "detected_changed".into(),
            args: args(&[("detected", json!(detected))]),
        }]
    }
}

/// A room called Hall holding one lamp and one occupancy sensor.
///
/// Returns the runtime, the lamp's binding, the sensor's binding, and the sensor's device — the
/// last because reporting movement goes to the *device*, which is how the outside world reaches
/// a driver.
pub struct Hall {
    pub rt: junod::runtime::Runtime,
    pub lamp: u32,
    pub sensor: u32,
    pub sensor_device: u32,
    pub room: u32,
}

impl Hall {
    pub fn build(auto_clear: u32) -> Hall {
        use driver_sdk::proxy::ProxyRegistry;
        use junod::driver::manifest::Manifest;
        use junod::runtime::Runtime;
        use std::sync::Arc;

        let mut rt = Runtime::new(ProxyRegistry::bundled().expect("bundled proxies parse"));

        rt.load_driver(Manifest::parse(Lamp::MANIFEST).unwrap(), Arc::new(Lamp))
            .expect("lamp loads");
        let lamp_device = rt.add_device("test.lamp", "Hall Light").unwrap();

        let sensor_manifest = MotionSensor::manifest(auto_clear);
        let manifest = Manifest::parse(&sensor_manifest).unwrap();
        let driver_id = manifest.driver.id.clone();
        rt.load_driver(manifest, Arc::new(MotionSensor))
            .expect("sensor loads");
        let sensor_device = rt.add_device(&driver_id, "Hall Sensor").unwrap();

        let lamp = rt.project.binding_of(lamp_device, 1).unwrap();
        let sensor = rt.project.binding_of(sensor_device, 1).unwrap();

        let room = rt.project.add_room("hall", "Hall");
        rt.project.assign(room, lamp);
        rt.project.assign(room, sensor);

        Hall {
            rt,
            lamp,
            sensor,
            sensor_device,
            room,
        }
    }

    /// Report movement, or the lack of it, and run whatever rules that sets off.
    pub fn report(&mut self, detected: bool) {
        self.rt
            .deliver_and_fire(
                self.sensor_device,
                "motion",
                &args(&[("detected", json!(detected))]),
            )
            .expect("the sensor reports");
    }

    /// The same, at a given moment — for anything that cares how long ago something happened.
    pub fn report_at(&mut self, detected: bool, at: i64) {
        self.rt.at_time_for_test(at, |rt| {
            rt.deliver_and_fire(
                self.sensor_device,
                "motion",
                &args(&[("detected", json!(detected))]),
            )
            .expect("the sensor reports");
        });
    }

    /// A television in the same room, for the "not over the top of a film" checks.
    pub fn add_tv(&mut self) -> u32 {
        use junod::driver::manifest::Manifest;
        use std::sync::Arc;

        self.rt
            .load_driver(Manifest::parse(Telly::MANIFEST).unwrap(), Arc::new(Telly))
            .expect("tv loads");
        let device = self.rt.add_device("test.tv", "Hall TV").unwrap();
        let binding = self.rt.project.binding_of(device, 1).unwrap();
        self.rt.project.assign(self.room, binding);
        binding
    }

    /// Another lamp in the same room, so a test can tell two lights apart.
    pub fn add_second_lamp(&mut self, name: &str) -> u32 {
        let device = self.rt.add_device("test.lamp", name).unwrap();
        let binding = self.rt.project.binding_of(device, 1).unwrap();
        self.rt.project.assign(self.room, binding);
        binding
    }

    /// A device with an address property, for the tests about following one that moves.
    ///
    /// Returns the device id rather than a binding: what moves is the device, and the property
    /// being rewritten is the device's own.
    pub fn add_bridge_at(&mut self, name: &str, address: &str) -> u32 {
        let device = self.rt.add_device("test.lamp", name).unwrap();
        self.rt
            .set_property(device, "Address", serde_json::json!(address));
        device
    }

    /// A lock in the same room. For the risk tiers: being wrong about one of these is a way into
    /// the house, and it should not be held to a lamp's standard.
    pub fn add_lock(&mut self) -> u32 {
        use junod::driver::manifest::Manifest;
        use std::sync::Arc;

        self.rt
            .load_driver(Manifest::parse(BOLT).unwrap(), Arc::new(Bolt))
            .expect("lock loads");
        let device = self.rt.add_device("test.lock", "Front Door Lock").unwrap();
        let binding = self.rt.project.binding_of(device, 1).unwrap();
        self.rt.project.assign(self.room, binding);
        binding
    }

    /// A door contact in the same room. Reports detection, and means nothing about whether
    /// anybody is standing there — which is the point.
    pub fn add_contact_sensor(&mut self) -> u32 {
        use junod::driver::manifest::Manifest;
        use std::sync::Arc;

        let manifest = Manifest::parse(DOOR_SENSOR).unwrap();
        let driver_id = manifest.driver.id.clone();
        self.rt
            .load_driver(manifest, Arc::new(MotionSensor))
            .expect("door sensor loads");
        let device = self.rt.add_device(&driver_id, "Front Door").unwrap();
        let binding = self.rt.project.binding_of(device, 1).unwrap();
        self.rt.project.assign(self.room, binding);
        device
    }
}

/// A lock, for the risk tiers.
pub const BOLT: &str = r#"
[driver]
id = "test.lock"
name = "Bolt"
version = "1.0.0"
runtime = "native"

[[proxy]]
id = 1
type = "lock"
"#;

pub struct Bolt;

impl DriverModule for Bolt {
    fn on_command(
        &self,
        inst: &mut Instance,
        proxy: LocalId,
        cmd: &str,
        _call: &Args,
    ) -> Vec<HostCall> {
        let locked = match cmd {
            "lock" => true,
            "unlock" => false,
            other => return vec![HostCall::warn(format!("lock: unknown `{other}`"))],
        };
        inst.scratch.insert("locked".into(), json!(locked));
        vec![HostCall::Notify {
            proxy,
            name: "lock_changed".into(),
            args: args(&[("locked", json!(locked))]),
        }]
    }
}

/// A sensor that reports a door, not a person.
pub const DOOR_SENSOR: &str = r#"
[driver]
id = "test.door"
name = "Door Sensor"
version = "1.0.0"
runtime = "native"

[[proxy]]
id = 1
type = "sensor"
capabilities = { kind = "door", is_boolean = true }
"#;

/// A television. On or off, and nothing else — enough to be something playing in a room.
pub struct Telly;

impl Telly {
    pub const MANIFEST: &'static str = r#"
[driver]
id = "test.tv"
name = "Television"
version = "1.0.0"
runtime = "native"

[[proxy]]
id = 1
type = "tv"
"#;
}

impl DriverModule for Telly {
    fn on_command(
        &self,
        inst: &mut Instance,
        proxy: LocalId,
        cmd: &str,
        _call: &Args,
    ) -> Vec<HostCall> {
        let was = inst
            .scratch
            .get("on")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let on = match cmd {
            "on" => true,
            "off" => false,
            "toggle" => !was,
            other => return vec![HostCall::warn(format!("tv: unknown `{other}`"))],
        };
        inst.scratch.insert("on".into(), json!(on));
        if on == was {
            return Vec::new();
        }
        vec![HostCall::Notify {
            proxy,
            name: "power_changed".into(),
            args: args(&[("on", json!(on))]),
        }]
    }
}

/// Pull the state value for one key, for terser assertions.
pub fn state(rt: &junod::runtime::Runtime, binding: u32, key: &str) -> Value {
    rt.state_of(binding)
        .and_then(|s| s.get(key))
        .cloned()
        .unwrap_or(Value::Null)
}

pub fn empty() -> Args {
    BTreeMap::new()
}
