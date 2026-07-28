//! The driver host: what a driver is, and what it can ask core to do.
//!
//! # One module, many devices
//!
//! A driver is loaded **once per driver, not once per device**. Five Roku TVs share one
//! loaded module; what makes them five different TVs is five [`Instance`]s — properties,
//! per-device scratch state, and their own control links and bindings. The module is `&self`
//! throughout, so it holds no device state and cannot accidentally leak one TV's state into
//! another.
//!
//! That matters concretely on the target hardware: for WASM the expensive part is compiling
//! the module, and it happens once; for Python it is one subprocess for all five, not five.

use crate::manifest::LocalId;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

pub type DeviceId = u32;
pub type Args = BTreeMap<String, Value>;

/// Something a driver asks core to do. Drivers return these rather than calling back into
/// core, which keeps them synchronous, pure, and trivially testable — and means core decides
/// what actually happens, including refusing.
#[derive(Debug, Clone, PartialEq)]
pub enum HostCall {
    /// Command a bound control connection. Core resolves `control` to whatever provider
    /// binding the installer wired it to — a relay, an IR port, a serial port.
    Invoke {
        control: LocalId,
        cmd: String,
        args: Args,
    },
    /// Raw bytes at a control connection. `control: 0` means the driver's own network
    /// transport — the one case core owns directly, because there is no physical port to
    /// bind and no second driver in the path.
    Tx { control: LocalId, data: Vec<u8> },
    /// An HTTP request. Core owns the client so drivers cannot each ship their own, and so
    /// timeouts, retries, and TLS are enforced in one place.
    Http(HttpRequest),
    /// Emit a proxy notification. Validated against the declared capabilities before it
    /// reaches anything else.
    Notify {
        proxy: LocalId,
        name: String,
        args: Args,
    },
    /// Set a state value directly. For state that no single notification parameter implies —
    /// a heat setpoint arriving as `setpoint_changed{which: "heat", celsius: 21}`, where the
    /// key to write depends on a sibling field.
    SetState {
        proxy: LocalId,
        key: String,
        value: Value,
    },
    Log { level: String, msg: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HttpRequest {
    pub method: String,
    pub url: String,
    #[serde(default)]
    pub headers: Vec<(String, String)>,
    #[serde(default)]
    pub body: Option<String>,
}

impl HttpRequest {
    pub fn new(method: &str, url: impl Into<String>) -> Self {
        HttpRequest {
            method: method.into(),
            url: url.into(),
            headers: Vec::new(),
            body: None,
        }
    }

    pub fn json(mut self, body: impl Into<String>) -> Self {
        self.headers
            .push(("content-type".into(), "application/json".into()));
        self.body = Some(body.into());
        self
    }

    pub fn header(mut self, k: &str, v: impl Into<String>) -> Self {
        self.headers.push((k.into(), v.into()));
        self
    }
}

impl HostCall {
    pub fn warn(msg: impl Into<String>) -> Self {
        HostCall::Log {
            level: "warn".into(),
            msg: msg.into(),
        }
    }

    pub fn notify(proxy: LocalId, name: &str, args: Args) -> Self {
        HostCall::Notify {
            proxy,
            name: name.into(),
            args,
        }
    }
}

/// Everything that makes one device different from another running the same driver.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Instance {
    pub device: DeviceId,
    /// Installer-set values from the manifest's `property` blocks.
    pub properties: BTreeMap<String, Value>,
    /// The driver's own per-device memory. Survives restart when persisted.
    pub scratch: BTreeMap<String, Value>,
}

impl Instance {
    pub fn new(device: DeviceId) -> Self {
        Instance {
            device,
            ..Default::default()
        }
    }

    pub fn property(&self, name: &str) -> &Value {
        self.properties.get(name).unwrap_or(&Value::Null)
    }
}

/// Loaded driver code, shared by every device using it.
///
/// `&self` is deliberate: a module that wanted per-device mutable state would have to put it
/// in [`Instance`], which is exactly where it belongs.
pub trait DriverModule: Send + Sync {
    fn on_command(
        &self,
        inst: &mut Instance,
        proxy: LocalId,
        cmd: &str,
        args: &Args,
    ) -> Vec<HostCall>;

    /// A notification arrived from a provider this device is bound to — the relay it drives
    /// changed state, bytes came back from its serial port.
    fn on_event(
        &self,
        inst: &mut Instance,
        control: LocalId,
        note: &str,
        args: &Args,
    ) -> Vec<HostCall> {
        let _ = (inst, control, note, args);
        Vec::new()
    }

    fn on_bind(&self, inst: &mut Instance) -> Vec<HostCall> {
        let _ = inst;
        Vec::new()
    }

    /// Features the manifest asked for that this build does not execute yet. Surfaced at
    /// install time so a driver author is not left guessing why nothing happens.
    fn unsupported(&self) -> Vec<String> {
        Vec::new()
    }
}
