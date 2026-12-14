//! Dummy houses — a house with nothing behind it.
//!
//! Everything else in core assumes the devices are real: a driver talks to hardware, and a
//! room with no hardware in it is an empty room. That is right for a controller in a
//! cupboard and wrong for everything you do before there is one — drawing a floorplan,
//! showing somebody the dashboard, writing a rule against a house you have not installed yet.
//!
//! So: [`Virtual`], a driver that implements a proxy contract by *remembering what it was
//! told*. Ask a virtual light to dim to 30 and it reports back that it dimmed to 30, through
//! the same command dispatch, the same contract, and the same notification path as a real
//! one. The house cannot tell the difference and neither can anything reading it.
//!
//! # What this is not
//!
//! It is not a simulator. Nothing here models a room warming up, a bulb taking 400 ms to
//! ramp, or a bridge dropping off. It answers, it remembers, and that is all — because the
//! moment it starts predicting what hardware *would* do, the demo and the house disagree,
//! and the demo is the one people will believe.
//!
//! # Why it comes with rooms
//!
//! [`house`] builds a small flat: five rooms with lights, a television, a thermostat and a
//! couple of sensors. Rooms are the part that matters — a floorplan is drawn *against* them,
//! and a shape that cannot be linked to a room is a picture rather than a plan.
//!
//! It does **not** come with a floorplan. Building one is the point; a plan already drawn
//! would be somebody else's flat.

use crate::driver::manifest::LocalId;
use crate::driver::{Args, DriverModule, HostCall, Instance};
use crate::house::project::RoomId;
use crate::runtime::Runtime;
use driver_sdk::proxy::ProxyRegistry;
use serde_json::{Value, json};

/// Every virtual driver's id starts with this, which is how anything that cares — an export
/// being read on a real controller, an installer looking at a device list — can tell that
/// there is nothing on the other end of it.
pub const PREFIX: &str = "juno.virtual.";

/// What a sensor reads when nothing has told it otherwise.
///
/// A sensor takes no commands, so without a seed a virtual one reports nothing at all and
/// shows up as a blank tile — which looks like a broken sensor rather than a demo one.
#[derive(Debug, Clone, Copy)]
pub enum Seed {
    /// A measurement: temperature, humidity, lux.
    Number(f64),
    /// A detection: motion, a door.
    Boolean(bool),
}

/// A driver with no hardware behind it.
///
/// One value per virtual driver, not per device: like every other module it is shared, and
/// what makes two virtual lights different is their [`Instance`].
pub struct Virtual {
    /// The proxy each of this driver's bindings implements. A virtual television declares
    /// two — the screen and the player — exactly as a real one does.
    proxies: &'static [(LocalId, &'static str)],
    sensor: Option<Seed>,
}

/// What a virtual channel list looks like. Deliberately without artwork: a real player
/// reports one icon URL per app and core fetches it from the device, and there is no device
/// here to fetch from. A control surface draws the initials instead, which is the fallback it
/// has to have anyway for the seconds a real player spends unreachable.
const APPS: &[&str] = &[
    "Netflix",
    "YouTube",
    "Prime Video",
    "Disney+",
    "iPlayer",
    "Spotify",
];

impl Virtual {
    fn proxy_type(&self, proxy: LocalId) -> &'static str {
        self.proxies
            .iter()
            .find(|(id, _)| *id == proxy)
            .map(|(_, ty)| *ty)
            .unwrap_or("")
    }

    /// Per-binding memory. Keyed by proxy id as well as name, or a television's screen and
    /// its player would share one `on`.
    fn get(inst: &Instance, proxy: LocalId, key: &str) -> Value {
        inst.scratch
            .get(&format!("{proxy}.{key}"))
            .cloned()
            .unwrap_or(Value::Null)
    }

    fn put(inst: &mut Instance, proxy: LocalId, key: &str, v: Value) {
        inst.scratch.insert(format!("{proxy}.{key}"), v);
    }

    fn num(inst: &Instance, proxy: LocalId, key: &str, fallback: f64) -> f64 {
        Self::get(inst, proxy, key).as_f64().unwrap_or(fallback)
    }

    fn flag(inst: &Instance, proxy: LocalId, key: &str) -> bool {
        Self::get(inst, proxy, key).as_bool().unwrap_or(false)
    }

    fn light(&self, inst: &mut Instance, proxy: LocalId, cmd: &str, args: &Args) -> Vec<HostCall> {
        if cmd == "set_color" {
            let hue = args.get("hue").cloned().unwrap_or(json!(0.0));
            let sat = args.get("sat").cloned().unwrap_or(json!(0.0));
            Self::put(inst, proxy, "hue", hue.clone());
            Self::put(inst, proxy, "sat", sat.clone());
            return vec![HostCall::Notify {
                proxy,
                name: "color_changed".into(),
                args: [("hue".to_string(), hue), ("sat".to_string(), sat)]
                    .into_iter()
                    .collect(),
            }];
        }
        if cmd == "set_cct" {
            let kelvin = args.get("kelvin").cloned().unwrap_or(json!(2700));
            Self::put(inst, proxy, "kelvin", kelvin.clone());
            return vec![HostCall::notify(
                proxy,
                "cct_changed",
                pair("kelvin", kelvin),
            )];
        }
        let now = Self::num(inst, proxy, "level", 0.0);
        // A dimmer that comes back on at full when it was at 20 is a dimmer nobody trusts.
        let last = Self::num(inst, proxy, "last", 100.0);
        let level = match cmd {
            "on" => last,
            "off" => 0.0,
            "toggle" => {
                if now > 0.0 {
                    0.0
                } else {
                    last
                }
            }
            "set_level" => args.get("level").and_then(Value::as_f64).unwrap_or(now),
            // `ramp_start`/`ramp_stop` are a held keypad button. There is no keypad.
            _ => return Vec::new(),
        }
        .clamp(0.0, 100.0)
        // `level` is a `u8` in the contract, and the contract is checked: a notification
        // carrying 40.0 where 40 was promised is refused, and rightly — a driver that is
        // loose about types is one core cannot range-check.
        .round() as u64;

        Self::put(inst, proxy, "level", json!(level));
        if level > 0 {
            Self::put(inst, proxy, "last", json!(level));
        }
        // Real hardware does not re-report an unchanged level, and neither does this: it is
        // the behavior every notification consumer is written against.
        if level as f64 == now {
            return Vec::new();
        }
        vec![HostCall::notify(
            proxy,
            "level_changed",
            pair("level", json!(level)),
        )]
    }

    /// A fan. Whether it is on and what speed it was set to are remembered apart, so that
    /// turning it back on returns to that speed rather than to the slowest.
    fn fan(&self, inst: &mut Instance, proxy: LocalId, cmd: &str, args: &Args) -> Vec<HostCall> {
        if cmd == "set_reverse" {
            let reverse = args.get("reverse").cloned().unwrap_or(json!(false));
            Self::put(inst, proxy, "reverse", reverse.clone());
            return vec![HostCall::notify(
                proxy,
                "reverse_changed",
                pair("reverse", reverse),
            )];
        }
        let was = Self::flag(inst, proxy, "on");
        let on = match cmd {
            "on" | "set_speed" => true,
            "off" => false,
            "toggle" => !was,
            _ => return Vec::new(),
        };
        let speed = Self::fan_speed(inst, proxy);
        if let Some(to) = args.get("speed") {
            Self::put(inst, proxy, "speed", to.clone());
        }
        Self::put(inst, proxy, "on", json!(on));
        if on == was && Self::fan_speed(inst, proxy) == speed {
            return Vec::new();
        }
        vec![Self::fan_report(inst, proxy)]
    }

    /// The speed it is set to, or the slowest if it has never been set.
    fn fan_speed(inst: &Instance, proxy: LocalId) -> Value {
        match Self::get(inst, proxy, "speed") {
            Value::Null => json!("low"),
            speed => speed,
        }
    }

    fn fan_report(inst: &Instance, proxy: LocalId) -> HostCall {
        HostCall::Notify {
            proxy,
            name: "speed_changed".into(),
            args: [
                ("speed".to_string(), Self::fan_speed(inst, proxy)),
                ("on".to_string(), json!(Self::flag(inst, proxy, "on"))),
            ]
            .into_iter()
            .collect(),
        }
    }

    fn switch(&self, inst: &mut Instance, proxy: LocalId, cmd: &str) -> Vec<HostCall> {
        let was = Self::flag(inst, proxy, "on");
        let on = match cmd {
            "on" => true,
            "off" => false,
            "toggle" => !was,
            _ => return Vec::new(),
        };
        Self::put(inst, proxy, "on", json!(on));
        if on == was {
            return Vec::new();
        }
        vec![HostCall::notify(
            proxy,
            "switch_changed",
            pair("on", json!(on)),
        )]
    }

    /// A relay speaks `relay_changed { closed }`, not a switch's `switch_changed { on }` — it was
    /// routed through [`Self::switch`] once, which made every house with a virtual I/O board fail
    /// to bind on a notification its contract does not declare, and left `pulse` doing nothing.
    fn relay(&self, inst: &mut Instance, proxy: LocalId, cmd: &str) -> Vec<HostCall> {
        let was = Self::flag(inst, proxy, "closed");
        let said = |closed: bool| HostCall::notify(proxy, "relay_changed", pair("closed", json!(closed)));
        let closed = match cmd {
            "close" => true,
            "open" => false,
            "toggle" => !was,
            // Closed for the pulse and open again after it: both edges, because a consumer
            // watching the relay is what a pulse exists to be seen by.
            "pulse" => {
                Self::put(inst, proxy, "closed", json!(false));
                return vec![said(true), said(false)];
            }
            _ => return Vec::new(),
        };
        Self::put(inst, proxy, "closed", json!(closed));
        if closed == was { Vec::new() } else { vec![said(closed)] }
    }

    fn tv(&self, inst: &mut Instance, proxy: LocalId, cmd: &str, args: &Args) -> Vec<HostCall> {
        let on = Self::flag(inst, proxy, "on");
        let volume = Self::num(inst, proxy, "volume", 20.0);
        match cmd {
            "on" | "off" | "power_toggle" => {
                let next = match cmd {
                    "on" => true,
                    "off" => false,
                    _ => !on,
                };
                Self::put(inst, proxy, "on", json!(next));
                if next == on {
                    return Vec::new();
                }
                vec![HostCall::notify(
                    proxy,
                    "power_changed",
                    pair("on", json!(next)),
                )]
            }
            "set_volume" | "volume_up" | "volume_down" => {
                let next = match cmd {
                    "volume_up" => volume + 5.0,
                    "volume_down" => volume - 5.0,
                    _ => args.get("level").and_then(Value::as_f64).unwrap_or(volume),
                }
                .clamp(0.0, 100.0)
                .round() as u64;
                Self::put(inst, proxy, "volume", json!(next));
                if next as f64 == volume {
                    return Vec::new();
                }
                vec![HostCall::notify(
                    proxy,
                    "volume_changed",
                    pair("level", json!(next)),
                )]
            }
            "set_mute" | "mute_toggle" => {
                let was = Self::flag(inst, proxy, "mute");
                let next = match cmd {
                    "mute_toggle" => !was,
                    _ => args.get("mute").and_then(Value::as_bool).unwrap_or(!was),
                };
                Self::put(inst, proxy, "mute", json!(next));
                if next == was {
                    return Vec::new();
                }
                vec![HostCall::notify(
                    proxy,
                    "mute_changed",
                    pair("mute", json!(next)),
                )]
            }
            "set_input" => {
                let c = args.get("connection").cloned().unwrap_or(json!(0));
                Self::put(inst, proxy, "connection", c.clone());
                vec![HostCall::notify(
                    proxy,
                    "input_changed",
                    pair("connection", c),
                )]
            }
            _ => Vec::new(),
        }
    }

    fn player(&self, inst: &mut Instance, proxy: LocalId, cmd: &str, args: &Args) -> Vec<HostCall> {
        match cmd {
            "play" | "pause" | "stop" => {
                let state = match cmd {
                    "play" => "playing",
                    "pause" => "paused",
                    _ => "stopped",
                };
                Self::put(inst, proxy, "transport", json!(state));
                vec![HostCall::notify(
                    proxy,
                    "transport_changed",
                    pair("state", json!(state)),
                )]
            }
            "set_volume" | "volume_up" | "volume_down" => {
                let was = Self::num(inst, proxy, "volume", 20.0);
                let level = match cmd {
                    "set_volume" => args.get("level").and_then(Value::as_f64).unwrap_or(was),
                    "volume_up" => was + 5.0,
                    _ => was - 5.0,
                }
                .clamp(0.0, 100.0)
                .round() as u64;
                Self::put(inst, proxy, "volume", json!(level));
                vec![HostCall::notify(
                    proxy,
                    "volume_changed",
                    pair("level", json!(level)),
                )]
            }
            "set_mute" | "mute_toggle" => {
                let was = Self::flag(inst, proxy, "mute");
                let mute = if cmd == "mute_toggle" {
                    !was
                } else {
                    args.get("mute").and_then(Value::as_bool).unwrap_or(was)
                };
                Self::put(inst, proxy, "mute", json!(mute));
                vec![HostCall::notify(
                    proxy,
                    "mute_changed",
                    pair("mute", json!(mute)),
                )]
            }
            "launch_app" => {
                let Some(app) = args.get("app").and_then(Value::as_str) else {
                    return vec![HostCall::warn("launch_app needs an app")];
                };
                Self::put(inst, proxy, "app", json!(app));
                Self::put(inst, proxy, "transport", json!("playing"));
                vec![
                    HostCall::notify(proxy, "app_changed", pair("app", json!(app))),
                    HostCall::notify(proxy, "transport_changed", pair("state", json!("playing"))),
                ]
            }
            // A d-pad press moves a cursor on a screen that does not exist. Accepted and
            // dropped: refusing it would make the remote look broken.
            _ => Vec::new(),
        }
    }

    /// A blind. Position is what it *is*: `open` and `close` are the ends of one axis rather
    /// than separate states, because a flag makes a half-open blind unrepresentable and then a
    /// rule that closes the blinds at dusk cannot leave the kitchen one at 40%.
    fn blind(&self, inst: &mut Instance, proxy: LocalId, cmd: &str, args: &Args) -> Vec<HostCall> {
        match cmd {
            // -- blinds --------------------------------------------------------------------
            //
            // Position is what a blind is: `open` and `close` are the ends of the same axis, not
            // separate states. Modelling them as a flag is how a half-open blind becomes
            // unrepresentable, and then a rule that closes the blinds at dusk cannot leave the
            // kitchen one at 40%.
            "open" | "close" | "set_position" => {
                let to = match cmd {
                    "open" => 100.0,
                    "close" => 0.0,
                    _ => args.get("position").and_then(Value::as_f64).unwrap_or(0.0),
                }
                .clamp(0.0, 100.0);
                Self::put(inst, proxy, "position", json!(to));
                Self::put(inst, proxy, "moving", json!(false));
                vec![
                    HostCall::notify(proxy, "position_changed", pair("position", json!(to))),
                    HostCall::notify(proxy, "moving_changed", pair("moving", json!(false))),
                ]
            }
            "stop" => {
                // A real blind stops where it is, so the position is left alone deliberately —
                // reporting it as open or closed would be the lie that makes `stop` useless.
                Self::put(inst, proxy, "moving", json!(false));
                vec![HostCall::notify(
                    proxy,
                    "moving_changed",
                    pair("moving", json!(false)),
                )]
            }
            "set_tilt" => {
                let tilt = args
                    .get("tilt")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0)
                    .clamp(0.0, 100.0);
                Self::put(inst, proxy, "tilt", json!(tilt));
                vec![HostCall::notify(
                    proxy,
                    "tilt_changed",
                    pair("tilt", json!(tilt)),
                )]
            }
            _ => Vec::new(),
        }
    }

    fn lock(&self, inst: &mut Instance, proxy: LocalId, cmd: &str, args: &Args) -> Vec<HostCall> {
        match cmd {
            // -- locks ---------------------------------------------------------------------
            "lock" | "unlock" => {
                let locked = cmd == "lock";
                Self::put(inst, proxy, "locked", json!(locked));
                vec![HostCall::notify(
                    proxy,
                    "lock_changed",
                    pair("locked", json!(locked)),
                )]
            }
            "set_auto_lock" => {
                Self::put(
                    inst,
                    proxy,
                    "auto_lock",
                    args.get("enabled").cloned().unwrap_or(json!(false)),
                );
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    /// A security partition, which is a state machine and not a switch.
    ///
    /// Arming is deliberately not instant: a real panel counts an exit delay, and a demo where
    /// `arm_away` snaps straight to armed teaches a shape that no rule written against it will
    /// meet in a house. `instant` is the escape, exactly as it is on the contract.
    fn partition(
        &self,
        inst: &mut Instance,
        proxy: LocalId,
        cmd: &str,
        args: &Args,
    ) -> Vec<HostCall> {
        let go = |status: &str| {
            vec![HostCall::notify(
                proxy,
                "status_changed",
                pair("status", json!(status)),
            )]
        };
        match cmd {
            "arm_away" | "arm_stay" => {
                let armed = if cmd == "arm_away" {
                    "armed_away"
                } else {
                    "armed_stay"
                };
                Self::put(inst, proxy, "status", json!(armed));
                if args
                    .get("instant")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
                {
                    return go(armed);
                }
                // There is no clock here to finish the delay — `POST /simulate` moves it on,
                // which is the same way every other virtual device is made to report.
                vec![HostCall::Notify {
                    proxy,
                    name: "status_changed".into(),
                    args: [
                        ("status".to_string(), json!("exit_delay")),
                        ("seconds".to_string(), json!(60)),
                    ]
                    .into_iter()
                    .collect(),
                }]
            }
            "disarm" => {
                Self::put(inst, proxy, "status", json!("disarmed"));
                go("disarmed")
            }
            "panic" => go("alarm"),
            _ => Vec::new(),
        }
    }

    /// A matrix, routed per output. One that sends a single source everywhere is not a matrix,
    /// and pathfinding tested against one would pass on hardware that cannot do what the test
    /// assumed.
    fn matrix(&self, inst: &mut Instance, proxy: LocalId, cmd: &str, args: &Args) -> Vec<HostCall> {
        match cmd {
            // -- matrix switching ----------------------------------------------------------
            //
            // Per output, not per device. A matrix routing one source everywhere is a matrix
            // that is not a matrix, and pathfinding tested against it would pass on hardware
            // that cannot do what the test assumed.
            "set_output_input" => {
                let out = args.get("output").and_then(Value::as_u64).unwrap_or(0);
                let input = args.get("input").and_then(Value::as_u64).unwrap_or(0);
                Self::put(inst, proxy, &format!("out{out}"), json!(input));
                let mut a = Args::new();
                a.insert("output".into(), json!(out));
                a.insert("input".into(), json!(input));
                vec![HostCall::notify(proxy, "input_changed", a)]
            }
            "disconnect_output" => {
                let out = args.get("output").and_then(Value::as_u64).unwrap_or(0);
                Self::put(inst, proxy, &format!("out{out}"), json!(0));
                let mut a = Args::new();
                a.insert("output".into(), json!(out));
                a.insert("input".into(), json!(0));
                vec![HostCall::notify(proxy, "input_changed", a)]
            }
            // A momentary pulse leaves no state behind, which is the whole point of it.
            "pulse_input" => Vec::new(),
            _ => Vec::new(),
        }
    }

    fn thermostat(
        &self,
        inst: &mut Instance,
        proxy: LocalId,
        cmd: &str,
        args: &Args,
    ) -> Vec<HostCall> {
        match cmd {
            "set_mode" => {
                let mode = args.get("mode").cloned().unwrap_or(json!("off"));
                Self::put(inst, proxy, "mode", mode.clone());
                vec![HostCall::notify(proxy, "mode_changed", pair("mode", mode))]
            }
            "set_heat_setpoint" | "set_cool_setpoint" => {
                let which = if cmd == "set_heat_setpoint" {
                    "heat"
                } else {
                    "cool"
                };
                let c = args.get("celsius").cloned().unwrap_or(json!(20.0));
                Self::put(inst, proxy, which, c.clone());
                vec![HostCall::Notify {
                    proxy,
                    name: "setpoint_changed".into(),
                    args: [
                        ("which".to_string(), json!(which)),
                        ("celsius".to_string(), c),
                    ]
                    .into_iter()
                    .collect(),
                }]
            }
            // The contract has no notification for the fan, so there is nothing truthful to
            // report. Remembered, and silent.
            "set_fan_mode" => {
                Self::put(
                    inst,
                    proxy,
                    "fan",
                    args.get("mode").cloned().unwrap_or(json!("auto")),
                );
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    /// What this binding reports when asked where it stands.
    ///
    /// Reached on adoption and on every re-bind, so a tile is never blank waiting for
    /// somebody to press something.
    fn standing(&self, inst: &mut Instance, proxy: LocalId, ty: &str) -> Vec<HostCall> {
        // A CEC link reports nothing, including this. Its contract declares no notifications at
        // all — deliberately, because CEC is a shout down a wire and gives a device no way to
        // ask — so `online_changed` is undeclared, `process` refuses it, and refusing anything
        // during a bind schedules a retry and marks the device unreachable. The tile then drew
        // struck through with "the controller cannot reach this", about the one device in the
        // house that can never answer by design. The real driver has no `on_bind` at all, which
        // is the same silence arrived at by not writing anything.
        if ty == "cec_link" {
            return Vec::new();
        }
        let mut calls = vec![HostCall::notify(
            proxy,
            "online_changed",
            pair("online", json!(true)),
        )];
        match ty {
            "light" => {
                let level = Self::num(inst, proxy, "level", 0.0).round() as u64;
                calls.push(HostCall::notify(
                    proxy,
                    "level_changed",
                    pair("level", json!(level)),
                ));
            }
            "relay" => {
                let closed = Self::flag(inst, proxy, "closed");
                calls.push(HostCall::notify(
                    proxy,
                    "relay_changed",
                    pair("closed", json!(closed)),
                ));
            }
            "switch" => {
                let on = Self::flag(inst, proxy, "on");
                calls.push(HostCall::notify(
                    proxy,
                    "switch_changed",
                    pair("on", json!(on)),
                ));
            }
            "fan" => {
                calls.push(Self::fan_report(inst, proxy));
                calls.push(HostCall::notify(
                    proxy,
                    "reverse_changed",
                    pair("reverse", json!(Self::flag(inst, proxy, "reverse"))),
                ));
            }
            // Nothing can be asked of an input, so all there is to say is what is plugged in.
            "input" => {
                calls.push(HostCall::notify(
                    proxy,
                    "kind_changed",
                    pair("kind", json!("console")),
                ));
            }
            "blind" => {
                let at = Self::num(inst, proxy, "position", 0.0);
                calls.push(HostCall::notify(
                    proxy,
                    "position_changed",
                    pair("position", json!(at)),
                ));
                calls.push(HostCall::notify(
                    proxy,
                    "moving_changed",
                    pair("moving", json!(false)),
                ));
            }
            // Where a reply would be delivered. A demo house has no player behind it, and saying
            // so plainly — an empty endpoint — is what makes a room fall back to answering out of
            // the speaker rather than posting audio at an address that is not there.
            "media_output" => {
                calls.push(HostCall::notify(
                    proxy,
                    "endpoint_changed",
                    pair("endpoint", json!("")),
                ));
            }
            // A demo house has no camera to point at, and says so: no picture rather than a stock
            // photograph of a porch, which would read as a house watching somebody else's door.
            "camera" => {
                let mut args = pair("snapshot", json!(""));
                args.insert("stream".into(), json!(""));
                calls.push(HostCall::notify(proxy, "addresses_changed", args));
            }
            "lock" => {
                let locked = Self::flag(inst, proxy, "locked");
                calls.push(HostCall::notify(
                    proxy,
                    "lock_changed",
                    pair("locked", json!(locked)),
                ));
            }
            "security_partition" => {
                let status = Self::get(inst, proxy, "status");
                let status = if status.is_null() {
                    json!("disarmed")
                } else {
                    status
                };
                calls.push(HostCall::notify(
                    proxy,
                    "status_changed",
                    pair("status", status),
                ));
                calls.push(HostCall::notify(
                    proxy,
                    "code_required_changed",
                    pair("required", json!(true)),
                ));
            }
            "tv" => {
                let on = Self::flag(inst, proxy, "on");
                let volume = Self::num(inst, proxy, "volume", 20.0).round() as u64;
                calls.push(HostCall::notify(
                    proxy,
                    "power_changed",
                    pair("on", json!(on)),
                ));
                calls.push(HostCall::notify(
                    proxy,
                    "volume_changed",
                    pair("level", json!(volume)),
                ));
            }
            "media_player" => {
                let transport = Self::get(inst, proxy, "transport");
                let transport = if transport.is_null() {
                    json!("stopped")
                } else {
                    transport
                };
                calls.push(HostCall::notify(
                    proxy,
                    "transport_changed",
                    pair("state", transport),
                ));
                // The stand-alone virtual speaker owns volume. A TV's player binding and a
                // receiver's player binding do not declare it; their screen/receiver binding is
                // the actual volume control.
                if self.proxies.len() == 1 {
                    let volume = Self::num(inst, proxy, "volume", 20.0).round() as u64;
                    calls.push(HostCall::notify(
                        proxy,
                        "volume_changed",
                        pair("level", json!(volume)),
                    ));
                }
                // A television player advertises apps; a plain speaker and receiver do not.
                // Sending apps_changed for every media_player violates the capability-gated
                // contract and makes otherwise valid virtual speakers fail to bind.
                if self.proxies.iter().any(|(_, kind)| *kind == "tv") {
                    calls.push(HostCall::Notify {
                        proxy,
                        name: "apps_changed".into(),
                        args: [
                            ("apps".to_string(), json!(APPS)),
                            // One entry per app, as the contract requires, all empty — there is
                            // no device to fetch a picture from.
                            ("app_icons".to_string(), json!(vec![""; APPS.len()])),
                        ]
                        .into_iter()
                        .collect(),
                    });
                }
            }
            "thermostat" => {
                let temp = Self::num(inst, proxy, "temperature", 20.5);
                let mode = Self::get(inst, proxy, "mode");
                let mode = if mode.is_null() { json!("heat") } else { mode };
                let heat = Self::num(inst, proxy, "heat", 20.0);
                calls.push(HostCall::notify(
                    proxy,
                    "temperature_changed",
                    pair("celsius", json!(temp)),
                ));
                calls.push(HostCall::notify(proxy, "mode_changed", pair("mode", mode)));
                calls.push(HostCall::Notify {
                    proxy,
                    name: "setpoint_changed".into(),
                    args: [
                        ("which".to_string(), json!("heat")),
                        ("celsius".to_string(), json!(heat)),
                    ]
                    .into_iter()
                    .collect(),
                });
            }
            "sensor" => match self.sensor {
                Some(Seed::Number(v)) => {
                    let v = Self::num(inst, proxy, "value", v);
                    calls.push(HostCall::notify(
                        proxy,
                        "value_changed",
                        pair("value", json!(v)),
                    ));
                }
                Some(Seed::Boolean(b)) => {
                    let b = Self::get(inst, proxy, "detected").as_bool().unwrap_or(b);
                    calls.push(HostCall::notify(
                        proxy,
                        "detected_changed",
                        pair("detected", json!(b)),
                    ));
                }
                None => {}
            },
            _ => {}
        }
        calls
    }
}

impl DriverModule for Virtual {
    fn on_command(
        &self,
        inst: &mut Instance,
        proxy: LocalId,
        cmd: &str,
        args: &Args,
    ) -> Vec<HostCall> {
        match self.proxy_type(proxy) {
            "light" => self.light(inst, proxy, cmd, args),
            "switch" => self.switch(inst, proxy, cmd),
            "fan" => self.fan(inst, proxy, cmd, args),
            "tv" => self.tv(inst, proxy, cmd, args),
            "media_player" => self.player(inst, proxy, cmd, args),
            "thermostat" => self.thermostat(inst, proxy, cmd, args),
            "blind" => self.blind(inst, proxy, cmd, args),
            "lock" => self.lock(inst, proxy, cmd, args),
            "security_partition" => self.partition(inst, proxy, cmd, args),
            "av_switch" => self.matrix(inst, proxy, cmd, args),
            "relay" => self.relay(inst, proxy, cmd),
            // Says what it was handed, so a demo house shows something playing and a test can see
            // a chime arrive. There is no audio to make.
            "media_output" if cmd == "play" => {
                let mut now = Args::new();
                for key in ["url", "title"] {
                    if let Some(v) = args.get(key) {
                        now.insert(key.into(), v.clone());
                    }
                }
                vec![HostCall::notify(proxy, "now_playing_changed", now)]
            }
            // A sensor is read-only. `POST /simulate` is how a demo makes one report.
            _ => Vec::new(),
        }
    }

    fn on_bind(&self, inst: &mut Instance) -> Vec<HostCall> {
        let mut calls = Vec::new();
        for (proxy, ty) in self.proxies {
            calls.extend(self.standing(inst, *proxy, ty));
        }
        calls
    }
}

fn pair(key: &str, v: Value) -> Args {
    [(key.to_string(), v)].into_iter().collect()
}

// ---------------------------------------------------------------------------------------
// The catalog
// ---------------------------------------------------------------------------------------

/// One kind of dummy device: a manifest, and the module that answers for it.
pub struct Kind {
    pub id: &'static str,
    pub manifest: &'static str,
    /// Public so a test can check every device contract has one of these behind it — the
    /// gap is otherwise invisible until somebody looks for a tile that is not there.
    pub proxies: &'static [(LocalId, &'static str)],
    sensor: Option<Seed>,
}

impl Kind {
    /// Public so a test can drive one without standing a controller up. A manifest declaring
    /// a contract and a driver implementing it are different things, and the gap between them
    /// is invisible from outside: the device installs, the command validates, the button
    /// appears, and nothing happens.
    pub fn module(&self) -> Virtual {
        Virtual {
            proxies: self.proxies,
            sensor: self.sensor,
        }
    }
}

/// Every dummy device core can make. Deliberately one per tile the control surfaces know how
/// to draw — a demo house that cannot show a thermostat is a demo of half a product.
pub const KINDS: &[Kind] = &[
    Kind {
        id: "juno.virtual.blind",
        proxies: &[(1, "blind")],
        sensor: None,
        manifest: r#"
[driver]
id = "juno.virtual.blind"
name = "Blind (virtual)"
manufacturer = "Juno"
version = "1.0.0"
runtime = "builtin"

[[proxy]]
id = 1
type = "blind"
primary = true
capabilities = { supports_position = true, supports_stop = true }
"#,
    },
    // The three interface contracts. They have real builtin drivers — a Navigator screen, a
    // voice endpoint — but a demo house could not show one, so `run --demo` was a demonstration
    // of everything except the parts somebody stands in front of.
    Kind {
        id: "juno.virtual.navigator",
        proxies: &[(1, "navigator"), (2, "media_output")],
        sensor: None,
        manifest: r#"
[driver]
id = "juno.virtual.navigator"
name = "Navigator (virtual)"
manufacturer = "Juno"
version = "1.0.0"
runtime = "builtin"

[[proxy]]
id = 1
type = "navigator"
primary = true
name = "Screen"
capabilities = { has_cec = true }

# The audio half, as the real one has it: a screen behind a television is also a place sound
# comes out. Carried here rather than given a virtual device of its own, because nobody buys a
# media output — it arrives attached to something, and a demo house with a free-floating one
# would teach the wrong shape.
[[proxy]]
id = 2
type = "media_output"
name = "Audio"
capabilities = { has_media = true, has_voice = true, has_mixing = true, has_volume = true }
"#,
    },
    // A CEC link, and a child rather than a device of its own — which is the whole shape of the
    // thing. Nobody buys one and nobody adds one: it exists because a screen is plugged into a
    // television, so a demo house that offered a free-standing one would teach that a CEC link
    // is somewhere a cable goes rather than what a screen already has. `seed` hangs it under the
    // virtual screen, and `parent` is what makes that the only place it can go.
    //
    // The real one is `juno.ui.navigator.cec`, grown automatically by `Runtime::ensure_cec_link`
    // and parented to the real navigator. It cannot be reused here for exactly that reason.
    Kind {
        id: "juno.virtual.cec_link",
        proxies: &[(1, "cec_link")],
        sensor: None,
        manifest: r#"
[driver]
id = "juno.virtual.cec_link"
name = "Television CEC link (virtual)"
manufacturer = "Juno"
version = "1.0.0"
runtime = "builtin"
parent = "juno.virtual.navigator"

[[proxy]]
id = 1
type = "cec_link"
primary = true
name = "CEC Controller"
"#,
    },
    Kind {
        id: "juno.virtual.voice",
        proxies: &[(1, "voice_speaker")],
        sensor: None,
        manifest: r#"
[driver]
id = "juno.virtual.voice"
name = "Voice speaker (virtual)"
manufacturer = "Juno"
version = "1.0.0"
runtime = "builtin"

[[proxy]]
id = 1
type = "voice_speaker"
primary = true
name = "Speaker"
capabilities = { has_adjustable_wake_word = true, has_route = true, has_monitor = true }
"#,
    },
    Kind {
        id: "juno.virtual.remote",
        proxies: &[(1, "remote")],
        sensor: None,
        manifest: r#"
[driver]
id = "juno.virtual.remote"
name = "Remote (virtual)"
manufacturer = "Juno"
version = "1.0.0"
runtime = "builtin"

# A handset with the keys most of them have. `has_hold` and `has_repeat` are on because they
# are what turns a volume step into a ramp, and a demo that cannot show a held key cannot show
# the behaviour those two exist for.
[[proxy]]
id = 1
type = "remote"
primary = true
name = "Handset"
capabilities = { has_transport = true, has_dpad = true, has_menu = true, has_volume = true, has_channel = true, has_power = true, has_hold = true, has_repeat = true }
"#,
    },
    Kind {
        id: "juno.virtual.lock",
        proxies: &[(1, "lock")],
        sensor: None,
        manifest: r#"
[driver]
id = "juno.virtual.lock"
name = "Lock (virtual)"
manufacturer = "Juno"
version = "1.0.0"
runtime = "builtin"

[[proxy]]
id = 1
type = "lock"
primary = true
capabilities = { has_battery = true }
"#,
    },
    Kind {
        id: "juno.virtual.garage_door",
        proxies: &[(1, "garage_door")],
        sensor: None,
        manifest: r#"
[driver]
id = "juno.virtual.garage_door"
name = "Garage Door (virtual)"
manufacturer = "Juno"
version = "1.0.0"
runtime = "builtin"

[[proxy]]
id = 1
type = "garage_door"
primary = true
"#,
    },
    Kind {
        id: "juno.virtual.camera",
        proxies: &[(1, "camera")],
        sensor: None,
        manifest: r#"
[driver]
id = "juno.virtual.camera"
name = "Camera (virtual)"
manufacturer = "Juno"
version = "1.0.0"
runtime = "builtin"

[[proxy]]
id = 1
type = "camera"
primary = true
"#,
    },
    Kind {
        id: "juno.virtual.security_partition",
        proxies: &[(1, "security_partition")],
        sensor: None,
        manifest: r#"
[driver]
id = "juno.virtual.security_partition"
name = "Security Partition (virtual)"
manufacturer = "Juno"
version = "1.0.0"
runtime = "builtin"

[[proxy]]
id = 1
type = "security_partition"
primary = true
capabilities = { has_stay = true, has_away = true, has_panic = true }
"#,
    },
    Kind {
        id: "juno.virtual.receiver",
        proxies: &[(1, "receiver"), (2, "media_player")],
        sensor: None,
        manifest: r#"
[driver]
id = "juno.virtual.receiver"
name = "AV Receiver (virtual)"
manufacturer = "Juno"
version = "1.0.0"
runtime = "builtin"

[[proxy]]
id = 1
type = "receiver"
primary = true
capabilities = { audio_consumer_count = 4, video_consumer_count = 4, has_discrete_power = true, has_discrete_input = true, volume_max = 100 }

# A receiver plays as well as switches, the same way the virtual TV carries both. Two proxies on
# one device is what real hardware looks like, and a demo house that splits them teaches the
# wrong shape.
[[proxy]]
id = 2
type = "media_player"
capabilities = { has_transport = true }
"#,
    },
    Kind {
        id: "juno.virtual.av_switch",
        proxies: &[(1, "av_switch")],
        sensor: None,
        manifest: r#"
[driver]
id = "juno.virtual.av_switch"
name = "AV Matrix (virtual)"
manufacturer = "Juno"
version = "1.0.0"
runtime = "builtin"

[[proxy]]
id = 1
type = "av_switch"
primary = true
# A 4x4 matrix, which is the shape that exercises pathfinding: anything smaller has one route
# and never tests choosing between two.
capabilities = { is_matrix = true, audio_consumer_count = 4, audio_provider_count = 4, video_consumer_count = 4, video_provider_count = 4 }
"#,
    },
    Kind {
        id: "juno.virtual.weather",
        proxies: &[(1, "weather")],
        sensor: None,
        manifest: r#"
[driver]
id = "juno.virtual.weather"
name = "Weather (virtual)"
manufacturer = "Juno"
version = "1.0.0"
runtime = "builtin"

[[proxy]]
id = 1
type = "weather"
primary = true
capabilities = { has_forecast = true, has_rain = true, has_wind = true }
"#,
    },
    Kind {
        id: "juno.virtual.io",
        proxies: &[
            (1, "relay"),
            (2, "relay"),
            (3, "contact"),
            (4, "ir_out"),
            (5, "serial_port"),
        ],
        sensor: None,
        manifest: r#"
[driver]
id = "juno.virtual.io"
name = "I/O Interface (virtual)"
manufacturer = "Juno"
version = "1.0.0"
runtime = "builtin"

# The ports a real interface offers, so the *provider* half of the proxy layer has something
# behind it in a demo house. Everything else here is a consumer: it is driven over IP and binds
# to nothing. A relay is the other shape — a driver asks for one and gets bound to whatever
# hardware provides it, which is the whole abstraction and was previously untestable without a
# physical interface on the bench.
[[proxy]]
id = 1
type = "relay"
primary = true
name = "Relay 1"

[[proxy]]
id = 2
type = "relay"
name = "Relay 2"

[[proxy]]
id = 3
type = "contact"
name = "Contact 1"

[[proxy]]
id = 4
type = "ir_out"
name = "IR 1"

[[proxy]]
id = 5
type = "serial_port"
name = "Serial 1"
"#,
    },
    Kind {
        id: "juno.virtual.fan",
        proxies: &[(1, "fan")],
        sensor: None,
        manifest: r#"
[driver]
id = "juno.virtual.fan"
name = "Fan (virtual)"
manufacturer = "Juno"
version = "1.0.0"
runtime = "builtin"

[[proxy]]
id = 1
type = "fan"
primary = true
capabilities = { speeds = ["low", "medium", "high"], supports_reverse = true }
"#,
    },
    Kind {
        id: "juno.virtual.input",
        proxies: &[(1, "input")],
        sensor: None,
        manifest: r#"
[driver]
id = "juno.virtual.input"
name = "Input (virtual)"
manufacturer = "Juno"
version = "1.0.0"
runtime = "builtin"

[[proxy]]
id = 1
type = "input"
primary = true
"#,
    },
    Kind {
        id: "juno.virtual.light",
        proxies: &[(1, "light")],
        sensor: None,
        manifest: r#"
[driver]
id = "juno.virtual.light"
name = "Light (virtual)"
manufacturer = "Juno"
version = "1.0.0"
runtime = "builtin"

[[proxy]]
id = 1
type = "light"
primary = true
capabilities = { dimmer = true, supports_color = true, supports_cct = true, cct_min = 2000, cct_max = 6500 }
"#,
    },
    Kind {
        id: "juno.virtual.speaker",
        proxies: &[(1, "media_player")],
        sensor: None,
        manifest: r#"
[driver]
id = "juno.virtual.speaker"
name = "Speaker (virtual)"
manufacturer = "Juno"
version = "1.0.0"
runtime = "builtin"

[[proxy]]
id = 1
type = "media_player"
primary = true
capabilities = { has_transport = true, has_discrete_volume = true, has_up_down_volume = true, has_mute = true }
"#,
    },
    Kind {
        id: "juno.virtual.switch",
        proxies: &[(1, "switch")],
        sensor: None,
        manifest: r#"
[driver]
id = "juno.virtual.switch"
name = "Switch (virtual)"
manufacturer = "Juno"
version = "1.0.0"
runtime = "builtin"

[[proxy]]
id = 1
type = "switch"
primary = true
"#,
    },
    // One device, two bindings — the screen and the box behind it — because that is what a
    // smart television actually is, and a demo that split them into two devices would teach
    // the wrong shape.
    Kind {
        id: "juno.virtual.tv",
        proxies: &[(1, "tv"), (2, "media_player")],
        sensor: None,
        manifest: r#"
[driver]
id = "juno.virtual.tv"
name = "Television (virtual)"
manufacturer = "Juno"
version = "1.0.0"
runtime = "builtin"

[[proxy]]
id = 1
type = "tv"
primary = true
name = "Screen"
capabilities = { has_discrete_power = true, has_discrete_volume = true, has_discrete_mute = true, has_discrete_input = true }

[[proxy]]
id = 2
type = "media_player"
name = "Player"
capabilities = { has_apps = true, has_dpad = true, has_transport = true, is_video_source = true }
"#,
    },
    Kind {
        id: "juno.virtual.thermostat",
        proxies: &[(1, "thermostat")],
        sensor: None,
        manifest: r#"
[driver]
id = "juno.virtual.thermostat"
name = "Thermostat (virtual)"
manufacturer = "Juno"
version = "1.0.0"
runtime = "builtin"

[[proxy]]
id = 1
type = "thermostat"
primary = true
capabilities = { has_heat = true, has_cool = true, has_fan_control = true }
"#,
    },
    Kind {
        id: "juno.virtual.motion",
        proxies: &[(1, "sensor")],
        sensor: Some(Seed::Boolean(false)),
        manifest: r#"
[driver]
id = "juno.virtual.motion"
name = "Motion sensor (virtual)"
manufacturer = "Juno"
version = "1.0.0"
runtime = "builtin"

[[proxy]]
id = 1
type = "sensor"
primary = true
capabilities = { kind = "motion", is_boolean = true }
"#,
    },
    Kind {
        id: "juno.virtual.occupancy",
        proxies: &[(1, "sensor")],
        sensor: Some(Seed::Boolean(false)),
        manifest: r#"
[driver]
id = "juno.virtual.occupancy"
name = "Occupancy sensor (virtual)"
manufacturer = "Juno"
version = "1.0.0"
runtime = "builtin"

[[proxy]]
id = 1
type = "sensor"
primary = true
capabilities = { kind = "occupancy", is_boolean = true }
"#,
    },
    Kind {
        id: "juno.virtual.door",
        proxies: &[(1, "sensor")],
        sensor: Some(Seed::Boolean(false)),
        manifest: r#"
[driver]
id = "juno.virtual.door"
name = "Door contact (virtual)"
manufacturer = "Juno"
version = "1.0.0"
runtime = "builtin"

[[proxy]]
id = 1
type = "sensor"
primary = true
capabilities = { kind = "door", is_boolean = true }
"#,
    },
    Kind {
        id: "juno.virtual.temperature",
        proxies: &[(1, "sensor")],
        sensor: Some(Seed::Number(20.5)),
        manifest: r#"
[driver]
id = "juno.virtual.temperature"
name = "Temperature sensor (virtual)"
manufacturer = "Juno"
version = "1.0.0"
runtime = "builtin"

[[proxy]]
id = 1
type = "sensor"
primary = true
capabilities = { kind = "temperature", unit = "°C" }
"#,
    },
    // A keypad, and the first virtual device that takes no commands at all — a button reports and
    // does not obey, so there is nothing on its tile to press and `Virtual` has no `on_event` to
    // press it through. It is here to be *shown*: a demo house with no keypad cannot demonstrate a
    // rule that starts with somebody pressing something, which is most of what a keypad is for.
    // Firing one by hand in dev is `POST /dev/set` against `dummy.keypad`, which every contract
    // gets for free and which does have that door.
    //
    // One binding with four keys on it, which is what the contract asks for and what the thing on
    // the wall is. Which key was touched travels as a parameter, and a rule names it there.
    Kind {
        id: "juno.virtual.keypad",
        proxies: &[(1, "keypad")],
        sensor: None,
        manifest: r#"
[driver]
id = "juno.virtual.keypad"
name = "Keypad (virtual)"
manufacturer = "Juno"
version = "1.0.0"
runtime = "builtin"

[[proxy]]
id = 1
type = "keypad"
primary = true
capabilities = { key_count = 4, key_labels = "On,Brighter,Dimmer,Off", has_hold = true, has_repeat = true, has_battery = true }
"#,
    },
];

/// Load every virtual driver into a runtime, so dummy devices can be added to it.
///
/// Separate from [`house`] on purpose: this is also how you put a dummy device into a *real*
/// house — the light that has not been delivered yet, so the rest of the install can be
/// wired, drawn and demonstrated around it.
pub fn load(rt: &mut Runtime) -> Result<(), String> {
    if !rt.driver_loaded(crate::group::DRIVER_ID) {
        crate::group::load(rt)?;
    }
    for kind in KINDS {
        let manifest = crate::driver::manifest::Manifest::parse(kind.manifest)
            .map_err(|e| format!("{}: {e}", kind.id))?;
        rt.load_driver_from(
            manifest,
            std::sync::Arc::new(kind.module()),
            "virtual",
            None,
        )
        .map_err(|errs| format!("{}: {}", kind.id, errs.join(", ")))?;
    }
    Ok(())
}

/// A small flat with nothing behind it: five rooms, and enough in them to show every kind of
/// tile a control surface draws.
///
/// The floorplan is left empty. Drawing one is what this exists for.
pub fn house(proxies: ProxyRegistry) -> Result<Runtime, String> {
    let mut rt = Runtime::new(proxies);
    load(&mut rt)?;
    seed(&mut rt)?;
    Ok(rt)
}

/// Put the flat into a runtime that already has [`load`] run on it.
///
/// Separate from [`house`] because a controller reaches this the other way round: it opens
/// its store, restores whatever is saved, and only then decides there is nothing there yet.
pub fn seed(rt: &mut Runtime) -> Result<(), String> {
    let living = room(rt, "living_room", "Living Room", &["lounge", "front room"]);
    let kitchen = room(rt, "kitchen", "Kitchen", &[]);
    let bedroom = room(rt, "bedroom", "Bedroom", &["main bedroom"]);
    let bathroom = room(rt, "bathroom", "Bathroom", &[]);
    let hall = room(rt, "hall", "Hall", &["hallway", "entry"]);

    add(rt, living, "juno.virtual.light", "Ceiling Light")?;
    let floor_lamp = add(rt, living, "juno.virtual.light", "Floor Lamp")?;
    let left_lamp = add(rt, living, "juno.virtual.light", "Left Lamp")?;
    let right_lamp = add(rt, living, "juno.virtual.light", "Right Lamp")?;
    if let Some(device) = rt.project.device_mut(floor_lamp) {
        device.context.description =
            "Next to the television, in the corner away from the window.".into();
    }
    if let Some(device) = rt.project.device_mut(left_lamp) {
        device.context.description = "The couch lamp by the window.".into();
    }
    if let Some(device) = rt.project.device_mut(right_lamp) {
        device.context.description = "The other couch lamp, on the kitchen side.".into();
    }
    let couch_lamps = rt.add_device(crate::group::DRIVER_ID, "Couch Lamps")?;
    rt.set_group(left_lamp, Some(couch_lamps))?;
    rt.set_group(right_lamp, Some(couch_lamps))?;
    for binding in rt
        .project
        .bindings_of(couch_lamps)
        .map(|binding| binding.id)
        .collect::<Vec<_>>()
    {
        rt.project.assign(living, binding);
    }
    rt.recompute_group_contract(couch_lamps);
    add(rt, living, "juno.virtual.speaker", "Living Room Speaker")?;
    add(
        rt,
        living,
        "juno.virtual.occupancy",
        "Living Room Occupancy Sensor",
    )?;
    let tv = add(rt, living, "juno.virtual.tv", "Television")?;

    add(rt, kitchen, "juno.virtual.light", "Kitchen Lights")?;
    add(rt, kitchen, "juno.virtual.speaker", "Kitchen Speaker")?;
    add(rt, kitchen, "juno.virtual.switch", "Extractor Fan")?;
    add(
        rt,
        kitchen,
        "juno.virtual.occupancy",
        "Kitchen Occupancy Sensor",
    )?;
    add(rt, kitchen, "juno.virtual.door", "Back Door Sensor")?;
    add(rt, kitchen, "juno.virtual.temperature", "Temperature")?;

    add(rt, bedroom, "juno.virtual.light", "Bedroom Lights")?;
    add(rt, bedroom, "juno.virtual.light", "Bedside Lamp")?;
    add(rt, bedroom, "juno.virtual.speaker", "Bedroom Speaker")?;
    add(rt, bedroom, "juno.virtual.thermostat", "Thermostat")?;
    add(rt, bedroom, "juno.virtual.switch", "Air Purifier")?;
    add(
        rt,
        bedroom,
        "juno.virtual.occupancy",
        "Bedroom Occupancy Sensor",
    )?;

    add(rt, bathroom, "juno.virtual.light", "Bathroom Lights")?;
    let bathroom_speaker = add(rt, bathroom, "juno.virtual.speaker", "Bathroom Speaker")?;
    if let Some(device) = rt.project.device_mut(bathroom_speaker) {
        device.context.description = "Beside the sink.".into();
    }
    add(
        rt,
        bathroom,
        "juno.virtual.occupancy",
        "Bathroom Occupancy Sensor",
    )?;

    add(rt, hall, "juno.virtual.light", "Ceiling Light")?;
    add(rt, hall, "juno.virtual.door", "Front Door Sensor")?;

    // The screen in front of the television, and with it the CEC link core grows underneath —
    // see `Runtime::ensure_cec_link`. A `cec_link` is the one device contract nobody adds: it
    // exists because a screen is plugged into a set, so the way to demonstrate one is to have a
    // screen, not to invent a free-standing virtual link that teaches the wrong shape.
    // The screen in front of the television, and the CEC line it has by construction. A real
    // house grows that link on its own — see `Runtime::ensure_cec_link`; here it is placed, so
    // that `run --demo` can show one at all.
    let navigator = add(rt, living, "juno.virtual.navigator", "Living Room Screen")?;
    let cec = add(rt, living, "juno.virtual.cec_link", "Television (CEC)")?;
    rt.set_parent(cec, navigator)?;

    // Where the living room's picture and sound are supposed to end up, so "watch something"
    // has an answer in the one room that can.
    if let Some(screen) = rt.project.binding_of(tv, 1) {
        if let Some(r) = rt.project.rooms.iter_mut().find(|r| r.id == living) {
            r.video_sink = Some(screen);
            r.audio_sink = Some(screen);
        }
    }

    // Ask everything where it stands, so nothing opens as a blank tile.
    let _ = rt.bind_all();
    Ok(())
}

fn room(rt: &mut Runtime, key: &str, title: &str, aliases: &[&str]) -> RoomId {
    let id = rt.project.add_room(key, title);
    if let Some(r) = rt.project.rooms.iter_mut().find(|r| r.id == id) {
        r.aliases = aliases.iter().map(|a| a.to_string()).collect();
    }
    id
}

fn add(
    rt: &mut Runtime,
    room: RoomId,
    driver: &str,
    name: &str,
) -> Result<crate::driver::DeviceId, String> {
    let device = rt.add_device(driver, name)?;
    let bindings: Vec<u32> = rt.project.bindings_of(device).map(|b| b.id).collect();
    for b in bindings {
        rt.project.assign(room, b);
    }
    Ok(device)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn demo() -> Runtime {
        let proxies = ProxyRegistry::bundled().unwrap();
        house(proxies).unwrap()
    }

    #[test]
    fn every_virtual_manifest_satisfies_the_real_contracts() {
        // The point of the whole exercise: a dummy device is dummy behind the proxy
        // boundary, not in front of it. If these stopped validating, the demo would be
        // showing controls no real device of that class would have.
        let proxies = ProxyRegistry::bundled().unwrap();
        let mut rt = Runtime::new(proxies);
        load(&mut rt).unwrap();
        for kind in KINDS {
            assert!(rt.driver_loaded(kind.id), "{} did not load", kind.id);
        }
    }

    #[test]
    fn the_house_has_rooms_to_draw_against() {
        let rt = demo();
        assert_eq!(rt.project.rooms.len(), 5);
        assert!(rt.project.devices.len() >= 12);
        // Every binding is in a room. A device belonging to nowhere cannot be placed on a
        // plan, which would make it invisible in the one view this house exists for.
        let placed: usize = rt.project.rooms.iter().map(|r| r.bindings.len()).sum();
        assert_eq!(placed, rt.project.bindings.len());
    }

    #[test]
    fn it_comes_with_no_floorplan() {
        assert!(demo().project.floorplan.is_empty());
    }

    /// Through the runtime, so that what these two report is held to the real contracts.
    #[test]
    fn a_virtual_fan_keeps_its_speed_and_an_input_says_what_it_is() {
        let mut rt = demo();
        let hall = rt.project.rooms[4].id;
        let fan = add(&mut rt, hall, "juno.virtual.fan", "Extractor").unwrap();
        let input = add(&mut rt, hall, "juno.virtual.input", "Console").unwrap();
        // An input takes no commands, so binding is the only time it says anything.
        rt.bind_all().unwrap();
        let fan = rt.project.binding_of(fan, 1).unwrap();
        let input = rt.project.binding_of(input, 1).unwrap();

        rt.command(fan, "set_speed", &args(&[("speed", json!("high"))]))
            .unwrap();
        rt.command(fan, "off", &Args::new()).unwrap();
        assert_eq!(rt.state_of(fan).unwrap()["on"], json!(false));
        // Back at the speed somebody chose, not at the slowest.
        rt.command(fan, "on", &Args::new()).unwrap();
        assert_eq!(rt.state_of(fan).unwrap()["on"], json!(true));
        assert_eq!(rt.state_of(fan).unwrap()["speed"], json!("high"));

        assert_eq!(rt.state_of(input).unwrap()["kind"], json!("console"));
    }

    #[test]
    fn a_virtual_light_dims_and_remembers() {
        let mut rt = demo();
        let lamp = rt
            .project
            .devices
            .iter()
            .find(|d| d.name == "Floor Lamp")
            .map(|d| d.id)
            .unwrap();
        let binding = rt.project.binding_of(lamp, 1).unwrap();

        rt.command(binding, "set_level", &args(&[("level", json!(30))]))
            .unwrap();
        assert_eq!(rt.state_of(binding).unwrap()["level"], json!(30));

        rt.command(binding, "off", &Args::new()).unwrap();
        assert_eq!(rt.state_of(binding).unwrap()["level"], json!(0));

        // Back on at 30, not at full. This is the behavior a real dimmer has, and getting
        // it wrong is the sort of thing a demo teaches people to expect.
        rt.command(binding, "on", &Args::new()).unwrap();
        assert_eq!(rt.state_of(binding).unwrap()["level"], json!(30));
    }

    #[test]
    fn the_benchmark_house_exposes_color_lights_spatial_context_and_speakers() {
        let mut rt = demo();
        let names = rt
            .project
            .devices
            .iter()
            .map(|device| device.name.as_str())
            .collect::<Vec<_>>();
        for name in [
            "Left Lamp",
            "Right Lamp",
            "Couch Lamps",
            "Living Room Speaker",
            "Kitchen Speaker",
            "Bedroom Speaker",
            "Bathroom Speaker",
        ] {
            assert!(names.contains(&name), "missing {name}");
        }

        let floor = rt
            .project
            .devices
            .iter()
            .find(|device| device.name == "Floor Lamp")
            .unwrap();
        assert!(floor.context.description.contains("television"));

        let left = rt
            .project
            .devices
            .iter()
            .find(|device| device.name == "Left Lamp")
            .unwrap()
            .id;
        let light = rt.project.binding_of(left, 1).unwrap();
        assert!(rt.contract_of(light).unwrap().supports("set_color"));
        rt.command(
            light,
            "set_color",
            &args(&[("hue", json!(280.0)), ("sat", json!(60.0))]),
        )
        .unwrap();
        assert_eq!(rt.state_of(light).unwrap()["hue"], json!(280.0));

        let speaker = rt
            .project
            .devices
            .iter()
            .find(|device| device.name == "Bathroom Speaker")
            .unwrap()
            .id;
        let player = rt.project.binding_of(speaker, 1).unwrap();
        rt.command(player, "volume_down", &Args::new()).unwrap();
        assert_eq!(rt.state_of(player).unwrap()["volume"], json!(15));
    }

    #[test]
    fn the_benchmark_house_has_realistic_automation_inputs_and_switches() {
        let rt = demo();
        let expected = [
            ("Living Room Occupancy Sensor", "occupancy", "Living Room"),
            ("Kitchen Occupancy Sensor", "occupancy", "Kitchen"),
            ("Bedroom Occupancy Sensor", "occupancy", "Bedroom"),
            ("Bathroom Occupancy Sensor", "occupancy", "Bathroom"),
            ("Front Door Sensor", "door", "Hall"),
            ("Back Door Sensor", "door", "Kitchen"),
        ];
        for (name, sensor_kind, room) in expected {
            let device = rt
                .project
                .devices
                .iter()
                .find(|device| device.name == name)
                .unwrap_or_else(|| panic!("missing {name}"));
            let binding = rt.project.binding_of(device.id, 1).expect("sensor binding");
            assert_eq!(
                rt.contract_of(binding).unwrap().cap("kind").as_str(),
                Some(sensor_kind)
            );
            assert_eq!(
                rt.project
                    .room_of(binding)
                    .and_then(|id| rt.project.room(id))
                    .map(|r| r.title.as_str()),
                Some(room)
            );
            assert_eq!(rt.state_of(binding).unwrap()["detected"], json!(false));
        }

        for name in ["Extractor Fan", "Air Purifier"] {
            let device = rt
                .project
                .devices
                .iter()
                .find(|device| device.name == name)
                .unwrap_or_else(|| panic!("missing {name}"));
            let binding = rt.project.binding_of(device.id, 1).expect("switch binding");
            let contract = rt.contract_of(binding).unwrap();
            assert!(contract.supports("on"));
            assert!(contract.supports("off"));
        }
    }

    #[test]
    fn two_virtual_lights_do_not_share_a_level() {
        // They run the same module. Anything that made them share state would make the whole
        // demo a lie about how drivers work.
        let mut rt = demo();
        let ids: Vec<u32> = rt
            .project
            .devices
            .iter()
            .filter(|d| d.driver_id == "juno.virtual.light")
            .map(|d| d.id)
            .collect();
        let (a, b) = (
            rt.project.binding_of(ids[0], 1).unwrap(),
            rt.project.binding_of(ids[1], 1).unwrap(),
        );
        rt.command(a, "set_level", &args(&[("level", json!(40))]))
            .unwrap();
        assert_eq!(rt.state_of(a).unwrap()["level"], json!(40));
        assert_eq!(rt.state_of(b).unwrap()["level"], json!(0));
    }

    #[test]
    fn the_television_is_one_device_with_two_bindings() {
        let mut rt = demo();
        let tv = rt
            .project
            .devices
            .iter()
            .find(|d| d.name == "Television")
            .map(|d| d.id)
            .unwrap();
        let screen = rt.project.binding_of(tv, 1).unwrap();
        let player = rt.project.binding_of(tv, 2).unwrap();

        rt.command(screen, "on", &Args::new()).unwrap();
        rt.command(player, "play", &Args::new()).unwrap();
        assert_eq!(rt.state_of(screen).unwrap()["on"], json!(true));
        assert_eq!(rt.state_of(player).unwrap()["transport"], json!("playing"));
        // The screen's own state is untouched by the player's, which is the thing keying
        // scratch by proxy id buys.
        assert!(rt.state_of(screen).unwrap().get("transport").is_none());
    }

    #[test]
    fn a_sensor_reports_something_rather_than_nothing() {
        let rt = demo();
        let temp = rt
            .project
            .devices
            .iter()
            .find(|d| d.driver_id == "juno.virtual.temperature")
            .map(|d| d.id)
            .unwrap();
        let binding = rt.project.binding_of(temp, 1).unwrap();
        assert_eq!(rt.state_of(binding).unwrap()["value"], json!(20.5));
    }

    #[test]
    fn a_virtual_device_only_advertises_what_its_contract_allows() {
        // The plain switch has no `set_level`, whatever the module would do if asked.
        let rt = demo();
        let fan = rt
            .project
            .devices
            .iter()
            .find(|d| d.name == "Extractor Fan")
            .map(|d| d.id)
            .unwrap();
        let binding = rt.project.binding_of(fan, 1).unwrap();
        let contract = rt.contract_of(binding).unwrap();
        assert!(contract.supports("on"));
        assert!(!contract.supports("set_level"));
    }

    fn args(pairs: &[(&str, Value)]) -> Args {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect()
    }
}

#[cfg(test)]
mod cec_demo_tests {
    use super::*;

    /// Every virtual device binds cleanly — which is a different question from whether it
    /// exists, and the one that decides how its tile draws.
    ///
    /// A refusal during `on_bind` schedules a retry and marks the device unreachable, so a
    /// driver that reports something its contract does not declare gets a tile struck through
    /// with "the controller cannot reach this". That is how the virtual CEC link shipped: it
    /// announced `online_changed` like everything else here, and `cec_link` declares no
    /// notifications at all, because CEC gives a device no way to answer.
    #[test]
    fn every_virtual_device_binds_without_being_refused() {
        let mut rt = house(ProxyRegistry::bundled().unwrap()).unwrap();
        rt.bind_all().expect("every virtual device binds");
        let unreachable: Vec<&str> = rt
            .project
            .devices
            .iter()
            .filter(|d| !rt.reachable(d.id))
            .map(|d| d.name.as_str())
            .collect();
        assert!(
            unreachable.is_empty(),
            "a demo house has no hardware to be out of reach of: {unreachable:?}"
        );
    }

    /// The demo flat has a screen, and the screen has the CEC line that drives the television.
    ///
    /// A `cec_link` is the one device contract nobody adds — a real house grows it under a
    /// screen, so the only way `run --demo` can show one is for the flat to be built with it.
    #[test]
    fn the_demo_flat_has_a_screen_with_its_cec_link_under_it() {
        let rt = house(ProxyRegistry::bundled().unwrap()).unwrap();
        let find = |kind: &str| {
            rt.project
                .devices
                .iter()
                .find(|d| rt.project.bindings_of(d.id).any(|b| b.proxy_type == kind))
        };
        let screen = find("navigator").expect("the flat has a screen");
        let link = find("cec_link").expect("and the screen's CEC line is a device of its own");
        assert_eq!(
            link.parent,
            Some(screen.id),
            "a CEC link hangs under the screen whose lead it is, not beside it",
        );
    }
}
