//! A garage door made of the parts it is actually made of: a relay and a reed switch.
//!
//! Almost every garage door in a controlled house is driven this way — a relay wired across the
//! opener's wall-button terminals, and a contact on the track that says whether it is shut. Neither
//! part knows it is a garage door. This driver is what does: it consumes both as control
//! connections (ARCHITECTURE.md §2) and presents the `garage_door` contract, so a room, a rule and
//! the assistant see "Garage Door, open" rather than "Relay 3, closed" and "Contact 2, open".
//!
//! # Why the position decides, not the command
//!
//! The opener has one button. Pressed, the door does the opposite of whatever it last did — so
//! "close" pressed on a door that is already shut opens it. Control4 models this as a lock whose
//! unlock pulses the relay, and the consequence is exactly that: a rule meaning to close the door
//! at night opens it. Here a command is honoured only by moving from the other position; asked
//! for where it already is, nothing is pressed.
//!
//! Before the sensor has reported anything — a controller just started, a contact that has not
//! changed since — the position is unknown and the button is pressed anyway, with a warning. The
//! alternative is a door nobody can operate until it has been moved by hand, which is worse, and a
//! rule written against `open` cannot reach this path: its condition needs a known state.
//!
//! # Stuck
//!
//! After pressing, the driver asks to be woken after the door's travel time. Still not where it
//! was sent, and it says `stuck` — the event Control4's "Garage Stuck / Door Open" alarm was built
//! from, here something any rule can notify on.

use crate::driver::{Args, DriverModule, HostCall, Instance};
use driver_sdk::{LocalId, Value, json};

pub const DRIVER_ID: &str = "juno.garage_door";
pub const MANIFEST: &str = include_str!("manifest.toml");

const DOOR: LocalId = 1;
const OPENER: LocalId = 1;
const SENSOR: LocalId = 2;
/// The wake-up note. One per device, so pressing again restarts the clock rather than leaving an
/// older check to fire mid-travel.
const CHECK: &str = "travel";

pub struct GarageDoor;

/// Whether the door is open, from what the sensor last said. `None` until it has said anything.
fn open(inst: &Instance) -> Option<bool> {
    inst.scratch.get("open").and_then(Value::as_bool)
}

/// A number property, whether it arrived as a number or as the string a form typed.
fn number(inst: &Instance, name: &str, default: u64) -> u64 {
    match inst.property(name) {
        Value::Number(n) => n.as_u64().unwrap_or(default),
        Value::String(s) => s.trim().parse().unwrap_or(default),
        _ => default,
    }
}

impl DriverModule for GarageDoor {
    fn on_command(&self, inst: &mut Instance, _proxy: LocalId, cmd: &str, _args: &Args) -> Vec<HostCall> {
        let want_open = match cmd {
            "open" => true,
            "close" => false,
            other => return vec![HostCall::warn(format!("garage door: no command `{other}`"))],
        };
        let mut calls = Vec::new();
        match open(inst) {
            Some(now) if now == want_open => return calls,
            Some(_) => {}
            None => calls.push(HostCall::warn(
                "garage door: position not known yet, pressing the button anyway",
            )),
        }
        inst.scratch.insert("wanted".into(), json!(want_open));
        let mut pulse = Args::new();
        pulse.insert("ms".into(), json!(number(inst, "Pulse ms", 500)));
        calls.push(HostCall::Invoke {
            control: OPENER,
            cmd: "pulse".into(),
            args: pulse,
        });
        calls.push(HostCall::After {
            ms: (number(inst, "Travel seconds", 30) * 1000) as u32,
            note: CHECK.into(),
        });
        calls
    }

    fn on_event(&self, inst: &mut Instance, control: LocalId, note: &str, args: &Args) -> Vec<HostCall> {
        match (control, note) {
            (SENSOR, "contact_changed") => {
                let Some(closed) = args.get("closed").and_then(Value::as_bool) else {
                    return Vec::new();
                };
                let closed_means_open = inst.property("Sensor closed means").as_str() == Some("door open");
                let is_open = closed == closed_means_open;
                inst.scratch.insert("open".into(), json!(is_open));
                let mut door = Args::new();
                door.insert("open".into(), json!(is_open));
                vec![HostCall::notify(DOOR, "door_changed", door)]
            }
            (_, "timer") if args.get("note").and_then(Value::as_str) == Some(CHECK) => {
                let Some(wanted) = inst.scratch.remove("wanted").and_then(|v| v.as_bool()) else {
                    return Vec::new();
                };
                if open(inst) == Some(wanted) {
                    return Vec::new();
                }
                let mut stuck = Args::new();
                stuck.insert("wanted".into(), json!(if wanted { "open" } else { "closed" }));
                vec![HostCall::notify(DOOR, "stuck", stuck)]
            }
            _ => Vec::new(),
        }
    }

    /// Reachable as soon as it exists: there is no protocol here to be down. Whether the relay and
    /// sensor behind it are reachable is theirs to report.
    fn on_bind(&self, _inst: &mut Instance) -> Vec<HostCall> {
        let mut online = Args::new();
        online.insert("online".into(), json!(true));
        vec![HostCall::notify(DOOR, "online_changed", online)]
    }
}

pub fn load(rt: &mut crate::runtime::Runtime) -> Result<(), String> {
    let manifest = crate::driver::manifest::Manifest::parse(MANIFEST)
        .map_err(|e| format!("{DRIVER_ID}: {e}"))?;
    rt.load_driver_from(manifest, std::sync::Arc::new(GarageDoor), "built-in", None)
        .map_err(|errs| format!("{DRIVER_ID}: {}", errs.join(", ")))?;
    Ok(())
}
