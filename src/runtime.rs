//! Dispatch: turning a command on a binding into whatever actually has to happen.
//!
//! The interesting part is that a driver's `Invoke` on a control connection re-enters
//! [`Runtime::dispatch`] against a *different* binding — the provider the installer wired it
//! to. That single recursion is what makes a fireplace driver and a relay-board driver, which
//! have never heard of each other, work together.
//!
//! Everything is synchronous and returns a list of [`Event`]s. Real I/O will hang off the
//! `Tx` events; the routing logic does not change when it does.

use crate::driver::host::HttpRequest;
use crate::driver::{Args, DeviceId, DriverModule, HostCall, Instance};
use crate::manifest::{LocalId, Manifest};
use crate::project::{BindingId, Project};
use crate::proxy::{CallError, ProxyRegistry, Resolved};
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::Arc;

/// A chain of control connections deeper than this is a wiring loop, not a design.
const MAX_DEPTH: u32 = 16;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub enum Event {
    Notification {
        binding: BindingId,
        name: String,
        args: Args,
    },
    /// A state value actually changed. Emitted only on change, so this is the automation
    /// trigger stream and the history feed.
    State {
        binding: BindingId,
        key: String,
        value: Value,
    },
    /// Bytes a driver wants on the wire. Not yet delivered anywhere — the I/O layer will
    /// consume these.
    Tx {
        device: DeviceId,
        control: LocalId,
        data: Vec<u8>,
    },
    Log {
        device: DeviceId,
        level: String,
        msg: String,
    },
    /// An HTTP request a driver wants made. The I/O layer performs these; the routing logic
    /// does not change when it does.
    Http {
        device: DeviceId,
        request: HttpRequest,
    },
}

#[derive(Debug, PartialEq)]
pub enum DispatchError {
    UnknownBinding(BindingId),
    UnknownProxy(String),
    NoDriver(DeviceId),
    Rejected(BindingId, CallError),
    /// A driver acted on a control connection nobody wired. The installer's problem, but the
    /// driver must not silently do nothing.
    UnwiredControl { device: DeviceId, control: LocalId },
    /// A driver emitted a notification its declared capabilities do not cover.
    BadNotification(BindingId, CallError),
    TooDeep,
}

impl std::fmt::Display for DispatchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DispatchError::UnknownBinding(b) => write!(f, "no binding {b}"),
            DispatchError::UnknownProxy(p) => write!(f, "no proxy `{p}` in this core"),
            DispatchError::NoDriver(d) => write!(f, "device {d} has no loaded driver"),
            DispatchError::Rejected(b, e) => write!(f, "binding {b}: {e}"),
            DispatchError::UnwiredControl { device, control } => write!(
                f,
                "device {device} used control connection {control}, which is not wired"
            ),
            DispatchError::BadNotification(b, e) => {
                write!(f, "binding {b} emitted an invalid notification: {e}")
            }
            DispatchError::TooDeep => write!(f, "control connections nest too deeply — a loop?"),
        }
    }
}

impl std::error::Error for DispatchError {}

/// A loaded driver plus the manifest it came from. Shared by every device using it.
struct LoadedDriver {
    manifest: Manifest,
    module: Arc<dyn DriverModule>,
    /// Resolved contract per declared proxy, computed once at load.
    contracts: BTreeMap<LocalId, Resolved>,
    /// `built-in`, `package`, or `sideloaded` — shown beside the driver in the configurator.
    origin: String,
    readme: Option<String>,
}

pub struct Runtime {
    pub proxies: ProxyRegistry,
    pub project: Project,
    /// One entry per *driver*, not per device. Five Roku TVs share one.
    drivers: BTreeMap<String, LoadedDriver>,
    /// One entry per device — the thing that makes those five TVs different.
    instances: BTreeMap<DeviceId, Instance>,
    state: BTreeMap<BindingId, Args>,
    /// Room-level state. Rooms have no driver, so this is core's own bookkeeping: which
    /// source is selected, which device owns the volume, whether the room is on.
    pub(crate) rooms: BTreeMap<crate::project::RoomId, Args>,
    pub(crate) automations: Vec<crate::automation::Automation>,
    pub(crate) next_automation: u32,
    plugin_dir: std::path::PathBuf,
}

impl Runtime {
    pub fn new(proxies: ProxyRegistry) -> Self {
        Runtime {
            proxies,
            project: Project::default(),
            drivers: BTreeMap::new(),
            instances: BTreeMap::new(),
            state: BTreeMap::new(),
            rooms: BTreeMap::new(),
            automations: Vec::new(),
            next_automation: 0,
            plugin_dir: std::env::temp_dir().join("juno-plugins"),
        }
    }

    /// Load a driver once. Idempotent: installing a second device with the same driver reuses
    /// the module rather than loading a second copy.
    pub fn load_driver(
        &mut self,
        manifest: Manifest,
        module: Arc<dyn DriverModule>,
    ) -> Result<Vec<String>, Vec<String>> {
        let errs = manifest.validate(&self.proxies);
        if !errs.is_empty() {
            return Err(errs);
        }
        self.load_driver_from(manifest, module, "built-in", None)
    }

    /// Load a driver, recording where it came from.
    pub fn load_driver_from(
        &mut self,
        manifest: Manifest,
        module: Arc<dyn DriverModule>,
        origin: &str,
        readme: Option<String>,
    ) -> Result<Vec<String>, Vec<String>> {
        let errs = manifest.validate(&self.proxies);
        if !errs.is_empty() {
            return Err(errs);
        }
        let contracts = manifest.resolve_all(&self.proxies)?;
        let warnings = module.unsupported();
        self.drivers.insert(
            manifest.driver.id.clone(),
            LoadedDriver {
                manifest,
                module,
                contracts,
                origin: origin.to_string(),
                readme,
            },
        );
        Ok(warnings)
    }

    /// Install a `.junodrv`: validate it, load its code, and add it to the available list.
    ///
    /// The manifest is checked against the proxy contracts *before* any driver code runs, so
    /// a bad package is refused without ever executing.
    pub fn install_package(
        &mut self,
        path: &std::path::Path,
        origin: &str,
    ) -> anyhow::Result<String> {
        let pkg = crate::driver::Package::open(path, &self.proxies)?;
        let id = pkg.manifest.driver.id.clone();

        // A native plugin has to exist on disk to be loaded, so keep the extracted copy
        // somewhere stable rather than a temp file that vanishes under us.
        let dir = self.plugin_dir.join(&id);
        let module: Arc<dyn DriverModule> = match pkg.manifest.driver.runtime {
            crate::manifest::Runtime::Declarative => {
                let spec = String::from_utf8_lossy(&pkg.payload).to_string();
                let primary = pkg.manifest.primary_proxy().unwrap_or(1);
                Arc::new(
                    crate::driver::Declarative::parse(&spec, primary)
                        .map_err(|e| anyhow::anyhow!("commands.toml: {e}"))?,
                )
            }
            _ => Arc::new(crate::driver::Plugin::from_bytes(
                &pkg.payload,
                &pkg.payload_name,
                &dir,
            )?),
        };

        self.load_driver_from(pkg.manifest, module, origin, pkg.readme)
            .map_err(|e| anyhow::anyhow!("{}", e.join("; ")))?;
        Ok(id)
    }

    /// Where extracted plugin payloads live. Set before installing packages.
    pub fn set_plugin_dir(&mut self, dir: std::path::PathBuf) {
        self.plugin_dir = dir;
    }

    /// Install every `.junodrv` in a directory. Returns what loaded and what did not.
    pub fn install_dir(
        &mut self,
        dir: &std::path::Path,
        origin: &str,
    ) -> (Vec<String>, Vec<String>) {
        let (mut loaded, mut failed) = (Vec::new(), Vec::new());
        let Ok(entries) = std::fs::read_dir(dir) else {
            return (loaded, failed);
        };
        let mut paths: Vec<_> = entries
            .filter_map(std::result::Result::ok)
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "junodrv"))
            .collect();
        paths.sort();
        for path in paths {
            match self.install_package(&path, origin) {
                Ok(id) => loaded.push(id),
                Err(e) => failed.push(format!("{}: {e}", path.display())),
            }
        }
        (loaded, failed)
    }

    /// Every driver this controller can use — the list the configurator adds devices from.
    pub fn available_drivers(&self) -> Vec<crate::driver::Available> {
        self.drivers
            .values()
            .map(|d| crate::driver::Available {
                driver_id: d.manifest.driver.id.clone(),
                name: d.manifest.driver.name.clone(),
                manufacturer: d.manifest.driver.manufacturer.clone(),
                version: d.manifest.driver.version.clone(),
                runtime: format!("{:?}", d.manifest.driver.runtime).to_lowercase(),
                proxies: d.manifest.proxy.iter().map(|p| p.ty.clone()).collect(),
                origin: d.origin.clone(),
                devices: self
                    .project
                    .devices
                    .iter()
                    .filter(|x| x.driver_id == d.manifest.driver.id)
                    .count(),
                readme: d.readme.clone(),
            })
            .collect()
    }

    /// Remove a driver. Refused while devices still use it — otherwise the project would
    /// reference something that no longer exists.
    pub fn remove_driver(&mut self, driver_id: &str) -> Result<(), String> {
        let in_use = self
            .project
            .devices
            .iter()
            .filter(|d| d.driver_id == driver_id)
            .count();
        if in_use > 0 {
            return Err(format!(
                "{in_use} device(s) still use `{driver_id}` — remove them first"
            ));
        }
        match self.drivers.remove(driver_id) {
            Some(_) => Ok(()),
            None => Err(format!("`{driver_id}` is not installed")),
        }
    }

    /// Add a device running an already-loaded driver.
    pub fn add_device(&mut self, driver_id: &str, name: &str) -> Result<DeviceId, String> {
        let manifest = &self
            .drivers
            .get(driver_id)
            .ok_or_else(|| format!("driver `{driver_id}` is not loaded"))?
            .manifest;
        let device = self.project.install(&manifest.clone(), Some(name));
        self.instances.insert(device, Instance::new(device));
        Ok(device)
    }

    pub fn manifest_of(&self, device: DeviceId) -> Option<&Manifest> {
        let driver_id = &self.project.device(device)?.driver_id;
        Some(&self.drivers.get(driver_id)?.manifest)
    }

    /// Wire a device's control connection to a provider binding.
    pub fn wire(
        &mut self,
        device: DeviceId,
        control: LocalId,
        to: BindingId,
    ) -> Result<(), String> {
        let manifest = self
            .manifest_of(device)
            .ok_or_else(|| format!("no device {device}"))?
            .clone();
        self.project
            .link_control(&manifest, device, control, to)
            .map_err(|e| e.to_string())
    }

    pub fn driver_loaded(&self, driver_id: &str) -> bool {
        self.drivers.contains_key(driver_id)
    }

    /// Bind one device — ask it where it stands. Used when a device is adopted after start-up.
    pub fn bind_device(&mut self, device: DeviceId) -> Result<Vec<Event>, DispatchError> {
        let mut events = Vec::new();
        let Some((module, _)) = self.driver_for(device) else {
            return Err(DispatchError::NoDriver(device));
        };
        let Some(inst) = self.instances.get_mut(&device) else {
            return Err(DispatchError::NoDriver(device));
        };
        let calls = module.on_bind(inst);
        self.process(device, calls, 0, &mut events)?;
        Ok(events)
    }

    /// Run every loaded device's `on_bind`. Serial ports get configured here.
    pub fn bind_all(&mut self) -> Result<Vec<Event>, DispatchError> {
        let mut events = Vec::new();
        for device in self.project.devices.iter().map(|d| d.id).collect::<Vec<_>>() {
            let Some((module, _)) = self.driver_for(device) else {
                continue;
            };
            let Some(inst) = self.instances.get_mut(&device) else {
                continue;
            };
            let calls = module.on_bind(inst);
            self.process(device, calls, 0, &mut events)?;
        }
        Ok(events)
    }

    /// Feed something from the outside world to a device's driver: bytes off its network
    /// socket (`rx`), or a reply to a request it made (`http_response`).
    ///
    /// Control-connection traffic does not come through here — that arrives as a notification
    /// from the provider binding and routes itself. This is only for the transports core owns
    /// directly, where there is no second driver in the path.
    pub fn deliver(
        &mut self,
        device: DeviceId,
        note: &str,
        args: &Args,
    ) -> Result<Vec<Event>, DispatchError> {
        let mut events = Vec::new();
        let Some((module, _)) = self.driver_for(device) else {
            return Err(DispatchError::NoDriver(device));
        };
        let Some(inst) = self.instances.get_mut(&device) else {
            return Err(DispatchError::NoDriver(device));
        };
        let calls = module.on_event(inst, 0, note, args);
        self.process(device, calls, 0, &mut events)?;
        Ok(events)
    }

    /// Installer-set values from the manifest's `property` blocks.
    pub fn set_property(&mut self, device: DeviceId, name: &str, value: Value) {
        if let Some(inst) = self.instances.get_mut(&device) {
            inst.properties.insert(name.to_string(), value.clone());
        }
        if let Some(d) = self.project.devices.iter_mut().find(|d| d.id == device) {
            d.properties.insert(name.to_string(), value);
        }
    }

    pub fn instance(&self, device: DeviceId) -> Option<&Instance> {
        self.instances.get(&device)
    }

    /// Restore hooks. Loading a saved project rebuilds these directly rather than replaying
    /// `add_device`, which would allocate fresh ids and lose every binding reference.
    pub(crate) fn put_instance(&mut self, device: DeviceId, inst: Instance) {
        self.instances.insert(device, inst);
    }

    pub(crate) fn set_state(&mut self, state: BTreeMap<BindingId, Args>) {
        self.state = state;
    }

    pub(crate) fn put_automation(&mut self, a: crate::automation::Automation) {
        self.automations.push(a);
    }

    pub(crate) fn bump_automation_counter(&mut self, seen: u32) {
        self.next_automation = self.next_automation.max(seen);
    }

    pub fn state_of(&self, binding: BindingId) -> Option<&Args> {
        self.state.get(&binding)
    }

    /// Every binding's last-known state, for the API and the AI's room digest.
    pub fn all_state(&self) -> &BTreeMap<BindingId, Args> {
        &self.state
    }

    pub fn contract_of(&self, binding: BindingId) -> Option<&Resolved> {
        let b = self.project.binding(binding)?;
        let driver_id = &self.project.device(b.device)?.driver_id;
        self.drivers.get(driver_id)?.contracts.get(&b.local)
    }

    /// The module and its driver id for a device. Returns an `Arc` clone so the caller can
    /// then borrow `self` mutably to reach the instance.
    fn driver_for(&self, device: DeviceId) -> Option<(Arc<dyn DriverModule>, String)> {
        let driver_id = self.project.device(device)?.driver_id.clone();
        let loaded = self.drivers.get(&driver_id)?;
        Some((loaded.module.clone(), driver_id))
    }

    // -- dispatch ------------------------------------------------------------------------

    /// Issue a command. The single entry point for the UI, automations, and the AI.
    pub fn command(
        &mut self,
        binding: BindingId,
        cmd: &str,
        args: &Args,
    ) -> Result<Vec<Event>, DispatchError> {
        let mut events = Vec::new();
        self.dispatch(binding, cmd, args, 0, &mut events)?;
        Ok(events)
    }

    fn dispatch(
        &mut self,
        binding: BindingId,
        cmd: &str,
        args: &Args,
        depth: u32,
        events: &mut Vec<Event>,
    ) -> Result<(), DispatchError> {
        if depth > MAX_DEPTH {
            return Err(DispatchError::TooDeep);
        }

        let (device, local) = {
            let b = self
                .project
                .binding(binding)
                .ok_or(DispatchError::UnknownBinding(binding))?;
            (b.device, b.local)
        };

        // Gate: does this device actually support this command, with these arguments?
        {
            let contract = self
                .contract_of(binding)
                .ok_or(DispatchError::UnknownBinding(binding))?;
            let proxy = self
                .proxies
                .get(&contract.proxy_type)
                .ok_or_else(|| DispatchError::UnknownProxy(contract.proxy_type.clone()))?;
            proxy
                .validate_call(contract, cmd, args)
                .map_err(|e| DispatchError::Rejected(binding, e))?;
        }

        let (module, _) = self
            .driver_for(device)
            .ok_or(DispatchError::NoDriver(device))?;
        let inst = self
            .instances
            .get_mut(&device)
            .ok_or(DispatchError::NoDriver(device))?;
        let calls = module.on_command(inst, local, cmd, args);

        self.process(device, calls, depth, events)
    }

    fn process(
        &mut self,
        device: DeviceId,
        calls: Vec<HostCall>,
        depth: u32,
        events: &mut Vec<Event>,
    ) -> Result<(), DispatchError> {
        for call in calls {
            match call {
                HostCall::Invoke { control, cmd, args } => {
                    // The hinge: resolve the driver's control connection to whatever binding
                    // the installer wired it to, then dispatch there as a normal command.
                    let target = self
                        .project
                        .control_target(device, control)
                        .ok_or(DispatchError::UnwiredControl { device, control })?;
                    self.dispatch(target, &cmd, &args, depth + 1, events)?;
                }
                HostCall::Notify { proxy, name, args } => {
                    let binding = self
                        .project
                        .binding_of(device, proxy)
                        .ok_or(DispatchError::NoDriver(device))?;
                    self.emit(binding, &name, &args, depth, events)?;
                }
                HostCall::Tx { control, data } => events.push(Event::Tx {
                    device,
                    control,
                    data,
                }),
                HostCall::Log { level, msg } => events.push(Event::Log {
                    device,
                    level,
                    msg,
                }),
                HostCall::Http(request) => events.push(Event::Http { device, request }),
                HostCall::SetState { proxy, key, value } => {
                    let binding = self
                        .project
                        .binding_of(device, proxy)
                        .ok_or(DispatchError::NoDriver(device))?;
                    let entry = self.state.entry(binding).or_default();
                    if entry.get(&key) != Some(&value) {
                        entry.insert(key.clone(), value.clone());
                        events.push(Event::State { binding, key, value });
                    }
                }
            }
        }
        Ok(())
    }

    fn emit(
        &mut self,
        binding: BindingId,
        name: &str,
        args: &Args,
        depth: u32,
        events: &mut Vec<Event>,
    ) -> Result<(), DispatchError> {
        // Validate and collect what we need while borrowing immutably, then mutate.
        let state_keys: Vec<(String, String)> = {
            let contract = self
                .contract_of(binding)
                .ok_or(DispatchError::UnknownBinding(binding))?;
            let proxy = self
                .proxies
                .get(&contract.proxy_type)
                .ok_or_else(|| DispatchError::UnknownProxy(contract.proxy_type.clone()))?;
            proxy
                .validate_notification(contract, name, args)
                .map_err(|e| DispatchError::BadNotification(binding, e))?;
            proxy
                .state
                .iter()
                .map(|(k, f)| (k.clone(), f.source(k).to_string()))
                .collect()
        };

        events.push(Event::Notification {
            binding,
            name: name.to_string(),
            args: args.clone(),
        });

        // A notification parameter whose name matches a state key updates that state. The
        // proxies are written so these line up: `level_changed{level}` -> state `level`.
        let entry = self.state.entry(binding).or_default();
        let mut changed = Vec::new();
        for (key, param) in &state_keys {
            let Some(v) = args.get(param) else { continue };
            if entry.get(key) != Some(v) {
                entry.insert(key.clone(), v.clone());
                changed.push((key.clone(), v.clone()));
            }
        }
        for (key, value) in changed {
            events.push(Event::State {
                binding,
                key,
                value,
            });
        }

        // Anything wired to this binding hears about it. This is the return path that lets a
        // fireplace mirror its relay's state as its own.
        for (fdev, fctl) in self.project.followers(binding) {
            let Some((module, _)) = self.driver_for(fdev) else {
                continue;
            };
            let Some(inst) = self.instances.get_mut(&fdev) else {
                continue;
            };
            let calls = module.on_event(inst, fctl, name, args);
            if !calls.is_empty() {
                self.process(fdev, calls, depth + 1, events)?;
            }
        }
        Ok(())
    }
}
