//! Dummy drivers — one per proxy contract, plus the sensors a house is full of.
//!
//! There is no hardware in a container. Without something to stand in for it, the configurator
//! has an empty Items list, no room has anything in it, and no rule can be built or watched
//! firing. Core synthesises a driver for every contract it holds: a Dummy Light dims, a Dummy
//! Lock locks, a Dummy Motion Sensor trips when you tell it to — enough to lay out a whole house
//! and run its automations before a single bulb exists.
//!
//! Nothing here is generated from a table of device classes. A dummy's behavior is read off
//! the contract itself — `set_level{level}` is answered with `level_changed{level}` because
//! those are the only two things in the `light` contract that speak of a level — so a proxy
//! written tomorrow gets a working dummy the day it lands, with no edit here.
//!
//! These devices are labelled as dummy at every API and UI boundary. Whole-house Testing Mode
//! can temporarily apply the same behavior to configured hardware while physical I/O is stopped.

use crate::driver::manifest::{DriverMeta, Manifest, ProxyDecl, Runtime as RuntimeKind};
use crate::driver::{Args, DriverModule, HostCall, Instance};
use driver_sdk::LocalId;
use driver_sdk::proxy::ProxyRegistry;
use driver_sdk::proxy::schema::{Param, Proxy, ValueType};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// The origin every dummy carries, so the configurator can label them and `/dev/set` can
/// refuse anything else.
pub const ORIGIN: &str = "dummy";

/// Internal driver used by persistent contract-accurate copies. Its manifest gets the device
/// through the normal project/restore lifecycle; each copied device carries its own resolved
/// contracts, so this driver's placeholder proxy is never used for routing.
pub const DEVICE_DRIVER: &str = "dummy.device";

/// The sensors a house is actually full of: `(kind, name, unit, auto-clear seconds)`.
///
/// `kind` is the capability everything downstream reads — occupancy for whether anybody is
/// home, door and window for whether the house is shut — so one dummy per kind is what makes a
/// mocked house behave like one. An empty unit means it reports detected/clear rather than a
/// number.
///
/// Auto-clear is the difference between a sensor and a latch: real motion detectors report
/// detection and then say nothing, and core clears them on a timer. A door contact reports its
/// own close, so it gets none.
const SENSORS: &[(&str, &str, &str, u32)] = &[
    ("motion", "Dummy Motion Sensor", "", 60),
    ("occupancy", "Dummy Occupancy Sensor", "", 300),
    ("door", "Dummy Door Contact", "", 0),
    ("window", "Dummy Window Contact", "", 0),
    ("water", "Dummy Water Leak Sensor", "", 0),
    ("smoke", "Dummy Smoke Detector", "", 0),
    ("co", "Dummy CO Detector", "", 0),
    ("temperature", "Dummy Temperature Sensor", "°C", 0),
    ("humidity", "Dummy Humidity Sensor", "%", 0),
    ("lux", "Dummy Light Level Sensor", "lx", 0),
];

/// What a zero-argument command leaves behind: the state key it moves, and where to.
///
/// Applied in order, and the first entry whose key this contract actually declares wins —
/// which is how one `stop` means "stopped moving" to a blind and "stopped playing" to a
/// player, without either proxy being named here.
///
/// Everything that takes an argument is handled without a table at all; see [`Dummy::echoed`].
const OUTCOMES: &[(&str, &str, &str)] = &[
    ("on", "on", "true"),
    ("off", "on", "false"),
    ("open", "position", "true"),
    ("close", "position", "false"),
    ("open", "open", "true"),
    ("close", "open", "false"),
    ("lock", "locked", "true"),
    ("unlock", "locked", "false"),
    ("mute", "mute", "true"),
    ("unmute", "mute", "false"),
    ("play", "transport", "playing"),
    ("pause", "transport", "paused"),
    ("stop", "transport", "stopped"),
    ("stop", "moving", "stopped"),
];

/// Zero-argument relative commands whose result depends on current numeric state.
///
/// Like `toggle`, these cannot be derived by echoing arguments because there are none. Keeping
/// the mapping about command/state vocabulary rather than proxy classes lets Testing Mode behave
/// correctly for any current or future contract that exposes the same operation.
const RELATIVE_OUTCOMES: &[(&str, &str, f64)] = &[
    ("volume_up", "volume", 5.0),
    ("volume_down", "volume", -5.0),
];

/// The note [`Runtime::deliver`](crate::runtime::Runtime::deliver) carries when the
/// configurator sets a value by hand. Not a proxy command — sensors have none — so it comes in
/// the same door as bytes off a socket would.
pub const SET: &str = "dummy.set";

/// Restore-only module for persistent copies. Commands never reach this module — Runtime sends
/// them through the per-device resolved contract — and a no-op bind avoids inventing a sensor
/// report for an arbitrary copied light, television or multi-proxy device.
pub(crate) struct DeviceCopy;

impl DriverModule for DeviceCopy {
    fn on_command(
        &self,
        _inst: &mut Instance,
        _proxy: LocalId,
        _cmd: &str,
        _args: &Args,
    ) -> Vec<HostCall> {
        Vec::new()
    }
}

// -----------------------------------------------------------------------------------------
// The manifests
// -----------------------------------------------------------------------------------------

/// Every dummy this build offers: one per contract, plus one per sensor kind.
pub fn manifests(registry: &ProxyRegistry) -> Vec<Manifest> {
    let mut out: Vec<Manifest> = registry
        .iter()
        .map(|p| manifest(&p.name, &format!("Dummy {}", p.title), &p.name, flags(p)))
        .collect();

    for (kind, name, unit, clear) in SENSORS {
        let boolean = unit.is_empty();
        let caps = BTreeMap::from([
            ("kind".to_string(), json!(kind)),
            ("unit".to_string(), json!(unit)),
            ("is_boolean".to_string(), json!(boolean)),
            ("auto_clear_seconds".to_string(), json!(clear)),
            ("has_battery".to_string(), json!(true)),
        ]);
        out.push(manifest(&format!("sensor.{kind}"), name, "sensor", caps));
    }
    out
}

/// Every virtual device, available on a real controller under the configurator's Dummy group.
/// The internal placeholder is only used to restore persistent copies and is hidden from the
/// add-device catalog.
pub fn simulator_manifests(registry: &ProxyRegistry) -> Vec<Manifest> {
    let mut out = manifests(registry);
    if registry.get("sensor").is_some() {
        out.push(manifest(
            "device",
            "Device copy (dummy)",
            "sensor",
            BTreeMap::new(),
        ));
    }
    out
}

/// Every boolean capability turned on.
///
/// A dummy exists to be driven, and a capability left at its default takes the command that
/// needs it out of the contract — a Dummy Light that forgot `dimmer` has no slider, which is
/// exactly the thing you came here to try.
fn flags(proxy: &Proxy) -> BTreeMap<String, Value> {
    proxy
        .capabilities
        .iter()
        .filter(|(_, c)| c.ty == ValueType::Bool)
        .map(|(k, _)| (k.clone(), Value::Bool(true)))
        .collect()
}

fn manifest(id: &str, name: &str, proxy: &str, capabilities: BTreeMap<String, Value>) -> Manifest {
    Manifest {
        driver: DriverMeta {
            id: format!("dummy.{id}"),
            name: name.to_string(),
            manufacturer: "Juno (dev)".into(),
            // A test fixture has no maker to link to.
            icon: String::new(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            // Nearest of the four to the truth: there is no compiled payload, and what it does
            // follows from the contract rather than from code anybody shipped.
            runtime: RuntimeKind::Declarative,
            // Decided from the runtime, like every driver that has no opinion. See
            // `DriverDecl::internal`.
            internal: None,
            api: 1,
            min_core: None,
            primary: false,
            // A simulator is one contract standing in for a device, not a product on a shelf:
            // it never reaches the catalog (see `Runtime::available_drivers`), so there is no
            // product to name, no group to file it under and no other way in.
            product: None,
            kind: None,
            variant_of: None,
            group_control: false,
            scene_control: false,
            parent: None,
            // A simulated box has no platform to launch an app on: whatever `apps` it reports is
            // its own contract-generated list, and a catalog id for it would name nothing.
            app_platform: None,
            // Nothing to turn down. A simulator's output is core's own narration of what it
            // pretended to do, so a level control here would be adjusting the controller.
            log_level: None,
        },
        proxy: vec![ProxyDecl {
            // A simulator is one contract standing in for a device; there is no jack to
            // repurpose and nothing physical to have plugged something else into.
            alternates: Vec::new(),
            id: 1,
            ty: proxy.to_string(),
            name: None,
            primary: true,
            capabilities,
        }],
        control: Vec::new(),
        connection: Vec::new(),
        property: Vec::new(),
        discovery: Default::default(),
        action: Vec::new(),
        tab: Vec::new(),
        adapter: None,
        // A dummy stands in for one device, not for a hub. Nothing here presents nodes.
        children: None,
    }
}

// -----------------------------------------------------------------------------------------
// The module
// -----------------------------------------------------------------------------------------

/// A driver that pretends.
///
/// Commands land in state as though the hardware had obeyed, and [`SET`] lets the configurator
/// put a value there by hand — which is the only way to move a sensor, since a sensor contract
/// has no commands at all.
#[derive(Debug)]
pub struct Dummy {
    /// What this one is called. Every sensor kind resolves to the same contract, so the
    /// contract's own title would offer three identically-named "Dummy Sensor"s to somebody
    /// adding a motion sensor, a door contact and a smoke detector.
    name: String,
    contract: Proxy,
    proxy: LocalId,
    /// A real device's capabilities can narrow the base proxy. Testing Mode and persistent
    /// copies retain that exact notification set so a simulation cannot claim extra hardware.
    allowed_notifications: Option<BTreeSet<String>>,
}

impl Dummy {
    pub fn new(name: String, contract: Proxy, proxy: LocalId) -> Self {
        Dummy {
            name,
            contract,
            proxy,
            allowed_notifications: None,
        }
    }

    pub fn resolved(
        name: String,
        contract: Proxy,
        proxy: LocalId,
        resolved: &driver_sdk::proxy::Resolved,
    ) -> Self {
        Dummy {
            name,
            contract,
            proxy,
            allowed_notifications: Some(resolved.notifications.iter().cloned().collect()),
        }
    }

    fn can_emit(&self, name: &str) -> bool {
        self.allowed_notifications
            .as_ref()
            .is_none_or(|allowed| allowed.contains(name))
    }

    /// The notification a device would send having done what it was just told.
    ///
    /// Matched on parameter names rather than a per-class table: `set_level{level}` is answered
    /// by `level_changed{level}` because those are the only two things in the contract that
    /// speak of a level. Optional parameters the command did not carry are simply left out.
    fn echoed(&self, args: &Args) -> Option<(String, Args)> {
        self.contract
            .notifications
            .iter()
            .filter(|(name, _)| self.can_emit(name))
            .filter_map(|(name, sig)| {
                let mut out = Args::new();
                for (param, spec) in &sig.params {
                    match args.get(param) {
                        Some(v) => {
                            out.insert(param.clone(), v.clone());
                        }
                        // A notification we cannot fill in is not the answer to this command.
                        None if !spec.optional => return None,
                        None => {}
                    }
                }
                (!out.is_empty()).then(|| (name.clone(), out))
            })
            // Most parameters matched wins; a tie goes to the settled report rather than the
            // mid-ramp one, which is what `level_changed` over `level_changing` means.
            .max_by_key(|(name, out)| (out.len(), usize::from(name.ends_with("_changed"))))
    }

    /// Report a state key as having taken a value.
    ///
    /// State is not written directly — the notification that *feeds* that key is emitted, so a
    /// hand-set sensor crosses the same validation gate, journals the same way and fires the
    /// same rules as a real one. A key core derives from another (`on`, which a light computes
    /// from `level`) is followed back to the one a driver can actually report.
    fn report(&self, key: &str, value: &Value) -> Option<HostCall> {
        let field = self.contract.state.get(key)?;
        if let Some(source) = &field.truthy_of {
            return self.report(source, value);
        }

        let param = field.source(key);
        let (name, spec) = self
            .contract
            .notifications
            .iter()
            .find(|(name, sig)| self.can_emit(name) && sig.params.contains_key(param))?;

        let mut args = Args::new();
        args.insert(param.to_string(), coerce(value, &spec.params[param]));
        // A notification with more than one required parameter needs the rest filled in or the
        // gate refuses it. Nothing knows better than the contract's own bounds.
        for (other, other_spec) in &spec.params {
            if other != param && !other_spec.optional {
                args.insert(other.clone(), coerce(&Value::Null, other_spec));
            }
        }
        Some(HostCall::notify(self.proxy, name, args))
    }

    /// Emit a notification named outright, for the contracts where the event *is* the point.
    ///
    /// [`Dummy::report`] works backwards from a state key to whatever notification feeds it, which
    /// is the right move for a sensor and no move at all for a button: a press changes nothing that
    /// can be read back, so there is no state key to work backwards from. Naming the event is then
    /// the only honest handle on it, and it is also the more direct one — `{"key": "held"}` says
    /// what happened rather than describing its residue.
    ///
    /// Required parameters are filled from the contract's own bounds, exactly as `report` does, so
    /// what comes out crosses the same validation gate a real driver's would.
    fn fire(&self, name: &str, given: &Args) -> Option<HostCall> {
        if !self.can_emit(name) {
            return None;
        }
        let spec = self.contract.notifications.get(name)?;
        let mut args = Args::new();
        for (param, param_spec) in &spec.params {
            if let Some(value) = given.get(param) {
                args.insert(param.clone(), coerce(value, param_spec));
                continue;
            }
            if param_spec.optional {
                continue;
            }
            // Bottom of the declared range, not zero. A keypad's `key` starts at 1, and a
            // zero there is refused by the same gate a real driver crosses — so the dummy
            // would be unable to press the one contract that most needs pressing.
            let floor = param_spec
                .min
                .map(|m| serde_json::json!(m as i64))
                .unwrap_or(Value::Null);
            args.insert(param.clone(), coerce(&floor, param_spec));
        }
        Some(HostCall::notify(self.proxy, name, args))
    }
}

/// A value in whatever shape the parameter wants.
///
/// The interesting case is a boolean asked of a number: "on" for a light means its level, and
/// the level a light comes on at is the top of its declared range, not 1. Integer types get an
/// integer — a `u8` handed 100.0 is refused by the same gate a real driver crosses.
fn coerce(value: &Value, param: &Param) -> Value {
    let number = || match value {
        Value::Bool(true) => param.max.unwrap_or(100.0),
        Value::Bool(false) => param.min.unwrap_or(0.0),
        Value::Number(n) => n.as_f64().unwrap_or(0.0),
        Value::String(s) => s.parse().unwrap_or(0.0),
        // Nothing to go on, so the bottom of what the contract allows rather than zero. A
        // keypad numbers its keys from 1, so a filled-in zero is refused by the very gate this
        // is trying to satisfy — and the refusal names the parameter, not the fact that nobody
        // supplied one, which is a confusing place to start looking.
        _ => param.min.unwrap_or(0.0),
    };
    match param.ty {
        ValueType::Bool => Value::Bool(truthy(value)),
        ValueType::U8 | ValueType::U32 | ValueType::I32 => json!(number() as i64),
        ValueType::F32 => json!(number()),
        ValueType::String => match value {
            Value::String(_) => value.clone(),
            Value::Null => json!(param.values.first().cloned().unwrap_or_default()),
            other => json!(other.to_string()),
        },
        ValueType::StringList => match value {
            Value::Array(_) => value.clone(),
            _ => json!([]),
        },
        ValueType::Bytes => json!(""),
        // A structure only the driver knows the shape of, so pass one through if we were given
        // one and otherwise answer with the empty page. `{}` would satisfy the type and then
        // fail to render anywhere: every consumer of a `json` parameter draws it as a list.
        ValueType::Json => match value {
            Value::Array(_) | Value::Object(_) => value.clone(),
            _ => json!([]),
        },
    }
}

fn truthy(v: &Value) -> bool {
    match v {
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().unwrap_or(0.0) != 0.0,
        Value::String(s) => !matches!(s.as_str(), "" | "false" | "0" | "off" | "no"),
        Value::Null => false,
        _ => true,
    }
}

impl DriverModule for Dummy {
    fn on_command(
        &self,
        inst: &mut Instance,
        _proxy: LocalId,
        cmd: &str,
        args: &Args,
    ) -> Vec<HostCall> {
        // Core has already checked the call against the contract, so anything arriving here is
        // callable on this device with these arguments.
        if !args.is_empty() {
            return match self.echoed(args) {
                Some((name, out)) => {
                    remember(inst, &out);
                    vec![HostCall::notify(self.proxy, &name, out)]
                }
                None => Vec::new(),
            };
        }

        // `toggle` is the one command whose outcome depends on where the device already is,
        // and the only reason this module keeps any per-device memory at all.
        let cmd = if cmd == "toggle" {
            if truthy(inst.scratch.get("on").unwrap_or(&Value::Null)) {
                "off"
            } else {
                "on"
            }
        } else {
            cmd
        };

        for (name, key, delta) in RELATIVE_OUTCOMES {
            if *name != cmd || !self.contract.state.contains_key(*key) {
                continue;
            }
            let current = inst.scratch.get(*key).and_then(Value::as_f64).unwrap_or(0.0);
            let next = (current + delta).clamp(0.0, 100.0).round();
            let value = json!(next as i64);
            let Some(call) = self.report(key, &value) else {
                continue;
            };
            inst.scratch.insert((*key).to_string(), value);
            return vec![call];
        }

        for (name, key, value) in OUTCOMES {
            if *name != cmd {
                continue;
            }
            let value = parse(value);
            let Some(call) = self.report(key, &value) else {
                // The right command, but not a key this contract has — `stop` on a player when
                // we are a blind. Keep looking.
                continue;
            };
            inst.scratch.insert((*key).to_string(), value);
            return vec![call];
        }
        Vec::new()
    }

    /// The configurator setting a value by hand: `{ key, value }`.
    ///
    /// A sensor takes no commands, so this is the only way to trip one — and it is the same
    /// door a real driver's socket traffic arrives through, which is why a hand-set motion
    /// sensor fires rules exactly as the real thing would.
    fn on_event(
        &self,
        inst: &mut Instance,
        _control: LocalId,
        note: &str,
        args: &Args,
    ) -> Vec<HostCall> {
        if note != SET {
            return Vec::new();
        }
        let Some(key) = args.get("key").and_then(Value::as_str) else {
            return vec![HostCall::warn("dummy: no `key` to set")];
        };
        let value = args.get("value").cloned().unwrap_or(Value::Null);
        if let Some(call) = self.report(key, &value) {
            inst.scratch.insert(key.to_string(), value);
            return vec![call];
        }
        // Not a state key, so try it as the name of an event. This is the only handle there is on a
        // contract whose whole point is that it leaves no state behind — a keypad's `held` changes
        // nothing readable, so there is no state key to name and `report` can never find it.
        // Without this a virtual button is a device that cannot be pressed.
        // `params` carries the rest of the event: which key of a keypad was touched. Without it
        // a dev-mode press could only ever be key 1, and the thing worth exercising about a
        // keypad is telling its keys apart.
        let given: Args = args
            .get("params")
            .and_then(Value::as_object)
            .map(|m| m.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
            .unwrap_or_default();
        if let Some(call) = self.fire(key, &given) {
            return vec![call];
        }
        vec![HostCall::warn(format!(
            "dummy: `{key}` is not something a {} reports",
            self.contract.name
        ))]
    }

    /// A dummy is always reachable. Said out loud so a freshly added one reads as present
    /// rather than as a device nobody has heard from.
    fn on_bind(&self, _inst: &mut Instance) -> Vec<HostCall> {
        self.report("online", &Value::Bool(true))
            .into_iter()
            .collect()
    }

    /// There is exactly one of these and it is already here.
    ///
    /// The default would report finding nothing, which is honest for a cloud service and wrong
    /// here: the wizard would offer an empty list and a dummy could never be added at all.
    /// Finishing in one step is the point — dropping one on a room should put it there.
    fn discover(
        &self,
        driver_id: &str,
        _state: &Value,
        _input: &Args,
    ) -> (crate::driver::host::SetupStep, Value) {
        (
            crate::driver::host::SetupStep::Done {
                devices: vec![crate::driver::host::Candidate {
                    label: self.name.clone(),
                    kind: self.contract.name.clone(),
                    driver_id: driver_id.to_string(),
                    properties: BTreeMap::new(),
                    verified: "nothing was looked for — there is no hardware behind this one"
                        .into(),
                    // No hardware, so nothing that could know where it lives.
                    ..Default::default()
                }],
                // Nor anything already automating it, nor any arrangement of it worth a name.
                rules: Vec::new(),
                scenes: Vec::new(),
            },
            Value::Null,
        )
    }
}

/// Keep whatever was just reported, so `toggle` has something to flip.
fn remember(inst: &mut Instance, args: &Args) {
    for (k, v) in args {
        inst.scratch.insert(k.clone(), v.clone());
    }
    // A light is on when its level is above zero — the same rule core applies to `truthy_of`,
    // applied here so `toggle` agrees with what the house can see.
    if let Some(level) = args.get("level") {
        inst.scratch.insert("on".into(), Value::Bool(truthy(level)));
    }
}

fn parse(raw: &str) -> Value {
    match raw {
        "true" => Value::Bool(true),
        "false" => Value::Bool(false),
        other => json!(other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn registry() -> ProxyRegistry {
        ProxyRegistry::bundled().expect("the shipped contracts load")
    }

    fn dummy(registry: &ProxyRegistry, proxy: &str) -> Dummy {
        let contract = registry.get(proxy).expect("proxy exists").clone();
        Dummy::new(format!("Dummy {}", contract.title), contract, 1)
    }

    fn notification(calls: &[HostCall]) -> (String, Args) {
        match calls.first().expect("the dummy said something") {
            HostCall::Notify { name, args, .. } => (name.clone(), args.clone()),
            other => panic!("expected a notification, got {other:?}"),
        }
    }

    /// Every dummy must be a driver core would accept from anybody else — same manifest
    /// validation, same contract resolution. A dummy that only loads because it is ours would
    /// be a mock of the wrong thing.
    #[test]
    fn every_dummy_is_a_valid_driver() {
        let registry = registry();
        let all = manifests(&registry);
        assert!(all.len() > registry.len(), "the sensor kinds are missing");
        for m in &all {
            let errs = m.validate(&registry);
            assert!(errs.is_empty(), "{}: {}", m.driver.id, errs.join("; "));
            m.resolve_all(&registry).expect("resolves");
        }
    }

    #[test]
    fn ordinary_projects_offer_every_contract_as_a_simulator() {
        let registry = registry();
        let ids: Vec<String> = simulator_manifests(&registry)
            .into_iter()
            .map(|manifest| manifest.driver.id)
            .collect();

        for proxy in registry.iter() {
            assert!(
                ids.contains(&format!("dummy.{}", proxy.name)),
                "{} is missing from {ids:?}",
                proxy.name,
            );
        }
        assert!(ids.contains(&"dummy.sensor.motion".to_string()), "{ids:?}");
        assert!(
            ids.contains(&"dummy.sensor.occupancy".to_string()),
            "{ids:?}"
        );
        assert!(ids.contains(&DEVICE_DRIVER.to_string()), "{ids:?}");
    }

    /// The point of reading behavior off the contract: a command with arguments finds its own
    /// notification, with no per-class table to keep up to date.
    #[test]
    fn a_command_with_arguments_is_answered_by_the_matching_notification() {
        let registry = registry();
        let light = dummy(&registry, "light");
        let mut inst = Instance::new(1);

        let args = Args::from([("level".to_string(), json!(40))]);
        let (name, out) = notification(&light.on_command(&mut inst, 1, "set_level", &args));
        // `level_changing` matches just as well on parameters; the settled one is the answer.
        assert_eq!(name, "level_changed");
        assert_eq!(out.get("level"), Some(&json!(40)));

        let args = Args::from([("kelvin".to_string(), json!(3000))]);
        let (name, _) = notification(&light.on_command(&mut inst, 1, "set_cct", &args));
        assert_eq!(name, "cct_changed");
    }

    /// `on` for a light is a level, because that is the only thing a light reports — the
    /// `truthy_of` link is followed rather than a second key being invented.
    #[test]
    fn on_and_off_reach_the_key_the_contract_can_actually_report() {
        let registry = registry();
        let light = dummy(&registry, "light");
        let mut inst = Instance::new(1);

        let (name, out) = notification(&light.on_command(&mut inst, 1, "on", &Args::new()));
        assert_eq!(name, "level_changed");
        assert_eq!(out.get("level"), Some(&json!(100)));

        // And toggle flips whatever it just said.
        let (_, out) = notification(&light.on_command(&mut inst, 1, "toggle", &Args::new()));
        assert_eq!(out.get("level"), Some(&json!(0)));
        let (_, out) = notification(&light.on_command(&mut inst, 1, "toggle", &Args::new()));
        assert_eq!(out.get("level"), Some(&json!(100)));
    }

    /// One `stop` command, two meanings, no proxy named in the table that resolves it.
    #[test]
    fn stop_means_what_the_contract_in_hand_says_it_means() {
        let registry = registry();
        let mut inst = Instance::new(1);

        let (name, out) =
            notification(&dummy(&registry, "blind").on_command(&mut inst, 1, "stop", &Args::new()));
        assert_eq!(name, "moving_changed");
        assert_eq!(out.get("moving"), Some(&json!("stopped")));

        let (name, out) = notification(&dummy(&registry, "media_player").on_command(
            &mut inst,
            1,
            "stop",
            &Args::new(),
        ));
        assert_eq!(name, "transport_changed");
        assert_eq!(out.get("state"), Some(&json!("stopped")));
    }

    #[test]
    fn relative_volume_uses_the_current_reported_level() {
        let registry = registry();
        let player = dummy(&registry, "media_player");
        let mut inst = Instance::new(1);
        inst.scratch.insert("volume".into(), json!(20));

        let (name, out) = notification(&player.on_command(
            &mut inst,
            1,
            "volume_down",
            &Args::new(),
        ));
        assert_eq!(name, "volume_changed");
        assert_eq!(out.get("level"), Some(&json!(15)));
    }

    /// The whole reason the sensors exist: a sensor takes no commands, so tripping one by hand
    /// has to produce the notification the hardware would have sent.
    #[test]
    fn a_sensor_can_be_tripped_by_hand() {
        let registry = registry();
        let sensor = dummy(&registry, "sensor");
        let mut inst = Instance::new(1);

        let args = Args::from([
            ("key".to_string(), json!("detected")),
            ("value".to_string(), json!(true)),
        ]);
        let (name, out) = notification(&sensor.on_event(&mut inst, 0, SET, &args));
        assert_eq!(name, "detected_changed");
        assert_eq!(out.get("detected"), Some(&json!(true)));

        // A key this contract does not report is said so rather than silently dropped.
        let args = Args::from([("key".to_string(), json!("kelvin"))]);
        assert!(matches!(
            sensor.on_event(&mut inst, 0, SET, &args).first(),
            Some(HostCall::Log { .. })
        ));
    }
}
