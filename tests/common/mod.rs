//! Shared fixtures for the integration tests.

use junod::driver::{Args, DriverModule, HostCall, Instance};
use junod::driver::manifest::LocalId;
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub fn args(pairs: &[(&str, Value)]) -> Args {
    pairs.iter().map(|(k, v)| (k.to_string(), v.clone())).collect()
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
