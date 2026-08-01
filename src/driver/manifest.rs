//! `manifest.toml` — what a driver package declares about itself.
//!
//! The manifest is checked against the proxy registry before a driver is ever installed, so a
//! typo'd capability or a connection pointing at a proxy that does not exist fails at install
//! time with a list, not at 9pm in someone's living room.

use crate::proxy::{ProxyRegistry, Resolved};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// Ids are driver-local and chosen by the driver author. They must be stable across versions:
/// a project remembers what it was bound to by this number.
pub use driver_sdk::LocalId;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Runtime {
    Declarative,
    Python,
    Wasm,
    /// A compiled library the controller dlopens: `.dylib`, `.so`, `.dll`.
    ///
    /// Distinct from [`Runtime::Wasm`] because it is not sandboxed. A native plugin runs
    /// in-process with the controller's privileges, which is acceptable for drivers built by
    /// our own CI and is exactly why the registry marks anything else third-party. Calling
    /// these "wasm" — as every first-party manifest used to — meant the catalog advertised a
    /// sandbox that was not there.
    Native,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ControlKind {
    Relay,
    Contact,
    IrOut,
    Serial,
}

impl ControlKind {
    /// The proxy a provider must implement to satisfy this kind of control connection.
    /// This mapping is the hinge of the whole abstraction: a driver asks for `relay` and gets
    /// bound to *any* binding of the `relay` proxy, whatever hardware is underneath.
    pub fn provider_proxy(self) -> &'static str {
        match self {
            ControlKind::Relay => "relay",
            ControlKind::Contact => "contact",
            ControlKind::IrOut => "ir_out",
            ControlKind::Serial => "serial_port",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    Consumer,
    Provider,
}

fn default_true() -> bool {
    true
}
fn default_api() -> u32 {
    1
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DriverMeta {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub manufacturer: String,
    pub version: String,
    pub runtime: Runtime,
    #[serde(default = "default_api")]
    pub api: u32,
    pub min_core: Option<String>,
    /// Marks the driver a multi-driver package leads with — the one that names the artifact
    /// and that the installer reports.
    ///
    /// Only needed when a package's drivers are siblings, like a Roku TV and a Roku player:
    /// where one is another's `parent` the bridge leads on its own, and where there is a lone
    /// `manifest.toml` it leads by definition. Left unset everywhere, the choice would fall to
    /// alphabetical order, which is stable but says nothing.
    #[serde(default)]
    pub primary: bool,
    /// Driver id of the bridge these devices live behind, if they do.
    ///
    /// A child inherits its parent's properties, so a Hue bulb does not carry its own copy of
    /// the bridge address — it reads the one the bridge holds. That is the whole point: a
    /// bridge that moves to a new IP is edited once.
    pub parent: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ProxyDecl {
    pub id: LocalId,
    #[serde(rename = "type")]
    pub ty: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub primary: bool,
    #[serde(default)]
    pub capabilities: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ControlDecl {
    pub id: LocalId,
    pub kind: ControlKind,
    pub name: String,
    #[serde(default = "default_true")]
    pub required: bool,
    pub proxy: Option<LocalId>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ConnectionDecl {
    pub id: LocalId,
    pub proxy: LocalId,
    pub dir: Direction,
    pub class: String,
    pub name: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TransportDecl {
    pub kind: String,
    pub port: Option<u16>,
    #[serde(default)]
    pub discovery: String,
    #[serde(default)]
    pub keepalive: bool,
    /// Wrap the connection in mutual TLS — a client certificate property must be set on the
    /// device (or inherited from its bridge) or the connection is refused.
    #[serde(default)]
    pub tls: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PropertyDecl {
    pub name: String,
    #[serde(rename = "type")]
    pub ty: String,
    #[serde(default)]
    pub tooltip: String,
    pub default: Option<Value>,
    pub min: Option<f64>,
    pub max: Option<f64>,
    #[serde(default)]
    pub values: Vec<String>,
    #[serde(default)]
    pub unit: String,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Discovery {
    #[serde(default)]
    pub mdns: Vec<String>,
    #[serde(default)]
    pub ssdp: Vec<String>,
    /// SDDP is matched across several fields at once, so an entry is either a bare type
    /// string or a table — see [`crate::driver::catalog::SddpMatch`].
    #[serde(default)]
    pub sddp: Vec<crate::driver::catalog::SddpMatch>,
    #[serde(default)]
    pub mac_oui: Vec<String>,
    #[serde(default)]
    pub http: Vec<BTreeMap<String, String>>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub driver: DriverMeta,
    #[serde(default)]
    pub proxy: Vec<ProxyDecl>,
    #[serde(default)]
    pub control: Vec<ControlDecl>,
    #[serde(default)]
    pub connection: Vec<ConnectionDecl>,
    #[serde(default)]
    pub transport: Vec<TransportDecl>,
    #[serde(default)]
    pub property: Vec<PropertyDecl>,
    #[serde(default)]
    pub discovery: Discovery,
}

impl Manifest {
    pub fn parse(src: &str) -> Result<Self, toml::de::Error> {
        toml::from_str(src)
    }

    /// Whether this driver's devices must be attached to a bridge.
    pub fn needs_parent(&self) -> Option<&str> {
        self.driver.parent.as_deref()
    }

    /// The proxy the driver leads with — explicit `primary`, else the first declared.
    pub fn primary_proxy(&self) -> Option<LocalId> {
        self.proxy
            .iter()
            .find(|p| p.primary)
            .or_else(|| self.proxy.first())
            .map(|p| p.id)
    }

    pub fn control(&self, id: LocalId) -> Option<&ControlDecl> {
        self.control.iter().find(|c| c.id == id)
    }

    /// Every problem at once — a driver author wants the whole list, not the first line.
    pub fn validate(&self, registry: &ProxyRegistry) -> Vec<String> {
        let mut errs = Vec::new();

        if self.proxy.is_empty() {
            errs.push("driver declares no [[proxy]] — it would control nothing".into());
        }

        let mut seen = BTreeSet::new();
        for p in &self.proxy {
            if !seen.insert(p.id) {
                errs.push(format!("duplicate proxy id {}", p.id));
            }
            match registry.get(&p.ty) {
                None => errs.push(format!("proxy {}: unknown type `{}`", p.id, p.ty)),
                Some(proxy) => {
                    if let Err(e) = proxy.resolve(&p.capabilities) {
                        for msg in e {
                            errs.push(format!("proxy {}: {msg}", p.id));
                        }
                    }
                }
            }
        }
        if self.proxy.iter().filter(|p| p.primary).count() > 1 {
            errs.push("more than one proxy marked primary".into());
        }

        let mut seen = BTreeSet::new();
        for c in &self.control {
            if !seen.insert(c.id) {
                errs.push(format!("duplicate control id {}", c.id));
            }
            if registry.get(c.kind.provider_proxy()).is_none() {
                errs.push(format!(
                    "control {}: no `{}` proxy in this core",
                    c.id,
                    c.kind.provider_proxy()
                ));
            }
            if let Some(p) = c.proxy
                && !self.proxy.iter().any(|d| d.id == p)
            {
                errs.push(format!("control {}: proxy {p} is not declared", c.id));
            }
        }

        let mut seen = BTreeSet::new();
        for c in &self.connection {
            if !seen.insert(c.id) {
                errs.push(format!("duplicate connection id {}", c.id));
            }
            if !self.proxy.iter().any(|d| d.id == c.proxy) {
                errs.push(format!(
                    "connection {}: proxy {} is not declared",
                    c.id, c.proxy
                ));
            }
        }

        errs
    }

    /// Resolve every declared proxy against the registry. Call after [`Self::validate`].
    pub fn resolve_all(
        &self,
        registry: &ProxyRegistry,
    ) -> Result<BTreeMap<LocalId, Resolved>, Vec<String>> {
        let mut out = BTreeMap::new();
        let mut errs = Vec::new();
        for p in &self.proxy {
            match registry.get(&p.ty) {
                None => errs.push(format!("unknown proxy type `{}`", p.ty)),
                Some(proxy) => match proxy.resolve(&p.capabilities) {
                    Ok(r) => {
                        out.insert(p.id, r);
                    }
                    Err(e) => errs.extend(e),
                },
            }
        }
        if errs.is_empty() { Ok(out) } else { Err(errs) }
    }
}
