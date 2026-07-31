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
use crate::driver::manifest::{LocalId, Manifest};
use crate::house::project::{BindingId, Project};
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
pub(crate) struct LoadedDriver {
    pub(crate) manifest: Manifest,
    module: Arc<dyn DriverModule>,
    /// Resolved contract per declared proxy, computed once at load.
    contracts: BTreeMap<LocalId, Resolved>,
    /// `built-in`, `package`, or `sideloaded` — shown beside the driver in the configurator.
    pub(crate) origin: String,
    pub(crate) readme: Option<String>,
    /// The `.junodrv` this came from, when it came from one.
    ///
    /// Kept so an export can carry the driver as well as the project. A house restored onto a
    /// fresh controller without its drivers is a list of devices nothing can talk to, and the
    /// version that was running is not always the version the registry offers today.
    pub(crate) source: Option<std::path::PathBuf>,
}

pub struct Runtime {
    pub proxies: ProxyRegistry,
    pub project: Project,
    /// One entry per *driver*, not per device. Five Roku TVs share one.
    pub(crate) drivers: BTreeMap<String, LoadedDriver>,
    /// One entry per device — the thing that makes those five TVs different.
    instances: BTreeMap<DeviceId, Instance>,
    state: BTreeMap<BindingId, Args>,
    /// Room-level state. Rooms have no driver, so this is core's own bookkeeping: which
    /// source is selected, which device owns the volume, whether the room is on.
    pub(crate) rooms: BTreeMap<crate::house::project::RoomId, Args>,
    pub(crate) automations: Vec<crate::house::automation::Automation>,
    pub(crate) next_automation: u32,
    plugin_dir: std::path::PathBuf,
    /// Where installed `.junodrv` packages are kept, so a driver fetched from the registry
    /// is still there on the next start.
    driver_dir: std::path::PathBuf,
    pub(crate) next_session: u32,
    /// Requests and bytes waiting to go on the wire.
    ///
    /// Dispatch stays synchronous and pure — it decides *what* should happen and puts it
    /// here. [`crate::transport::Io`] drains this and does the blocking part, so one slow bridge
    /// cannot stall a command, and every path (voice, UI, a rule firing) gets its I/O
    /// performed without having to remember to ask.
    outbox: Vec<Event>,
    /// When each polled device is next due. See [`Runtime::poll_due`].
    next_poll: BTreeMap<DeviceId, std::time::Instant>,
    /// The wall-clock minute [`Runtime::tick_schedules`] last looked at, so a rule set for
    /// 07:00 runs once and not five times a second.
    pub(crate) last_schedule_minute: Option<i64>,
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
            driver_dir: std::path::PathBuf::from("dist"),
            next_session: 0,
            outbox: Vec::new(),
            next_poll: BTreeMap::new(),
            last_schedule_minute: None,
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
        self.load_driver_sourced(manifest, module, origin, readme, None)
    }

    /// As [`Self::load_driver_from`], remembering which package it came from.
    pub fn load_driver_sourced(
        &mut self,
        manifest: Manifest,
        module: Arc<dyn DriverModule>,
        origin: &str,
        readme: Option<String>,
        source: Option<std::path::PathBuf>,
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
                source: source.clone(),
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
        let payload = pkg.payload.clone();
        let payload_name = pkg.payload_name.clone();

        enum Kind {
            Declarative,
            Native,
        }
        let (module, module_kind): (Arc<dyn DriverModule>, Kind) =
            match pkg.manifest.driver.runtime {
                crate::driver::manifest::Runtime::Declarative => {
                    let spec = String::from_utf8_lossy(&payload).to_string();
                    let primary = pkg.manifest.primary_proxy().unwrap_or(1);
                    (
                        Arc::new(
                            crate::driver::Declarative::parse(&spec, primary)
                                .map_err(|e| anyhow::anyhow!("commands.toml: {e}"))?,
                        ),
                        Kind::Declarative,
                    )
                }
                crate::driver::manifest::Runtime::Native => (
                    Arc::new(
                        crate::driver::Plugin::from_bytes(&payload, &payload_name, &dir)?
                            .for_driver(&id),
                    ),
                    Kind::Native,
                ),
                // Named in the manifest format, but nothing here runs them yet. Saying so is
                // the point: the catch-all this replaces handed a `.py` to the native plugin
                // loader, which failed as "not a valid library" — a message about the wrong
                // thing entirely.
                other => anyhow::bail!(
                    "{id} declares runtime `{other:?}`, which this controller cannot run yet"
                ),
            };

        // Every driver in the package gets its own handle onto the same code, so the payload
        // is told which one it is answering as.
        let mut all = vec![pkg.manifest];
        all.extend(pkg.extra);

        for manifest in all {
            let this = manifest.driver.id.clone();
            let handle: Arc<dyn DriverModule> = match module_kind {
                Kind::Declarative => Arc::clone(&module),
                Kind::Native => Arc::new(
                    crate::driver::Plugin::from_bytes(&payload, &payload_name, &dir)?
                        .for_driver(&this),
                ),
            };
            self.load_driver_sourced(
                manifest,
                handle,
                origin,
                pkg.readme.clone(),
                pkg.source.clone(),
            )
                .map_err(|e| anyhow::anyhow!("{this}: {}", e.join("; ")))?;
        }
        Ok(id)
    }

    /// Where extracted plugin payloads live. Set before installing packages.
    pub fn driver_dir(&self) -> std::path::PathBuf {
        self.driver_dir.clone()
    }

    pub fn set_driver_dir(&mut self, dir: std::path::PathBuf) {
        self.driver_dir = dir;
    }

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

        // A driver *directory* — a manifest and a compiled library, not zipped. This is the
        // working copy of a driver being written: `cargo build` and restart, with no pack step
        // and nothing to copy. It is the same validation and the same loader; only the
        // container differs, so a driver that works here works packaged.
        //
        // Marked `sideloaded` whatever the caller said, because that is what it is: a local
        // build nobody has certified, and a controller must never present one as though we
        // vouched for it.
        let Ok(entries) = std::fs::read_dir(dir) else {
            return (loaded, failed);
        };
        // One level down as well: a repo shipping more than one driver keeps each in its own
        // subdirectory and has no manifest of its own, so stopping at the top would silently
        // skip exactly the repos with the most in them.
        let mut dirs = Vec::new();
        for path in entries.filter_map(std::result::Result::ok).map(|e| e.path()) {
            if !path.is_dir() {
                continue;
            }
            if Self::looks_like_a_driver(&path) {
                dirs.push(path);
                continue;
            }
            if let Ok(inner) = std::fs::read_dir(&path) {
                dirs.extend(
                    inner
                        .filter_map(std::result::Result::ok)
                        .map(|e| e.path())
                        .filter(|p| p.is_dir() && Self::looks_like_a_driver(p)),
                );
            }
        }
        dirs.sort();
        for path in dirs {
            match self.install_unpacked(&path) {
                Ok(id) => loaded.push(id),
                Err(e) => failed.push(format!("{}: {e:#}", path.display())),
            }
        }

        (loaded, failed)
    }

    /// A directory holding a manifest and at least one payload.
    fn looks_like_a_driver(dir: &std::path::Path) -> bool {
        dir.join("manifest.toml").is_file() || dir.join("manifests").is_dir()
    }

    /// Install a driver straight from its source directory, without packaging it first.
    ///
    /// Assembled somewhere else, never in the driver's own directory. That directory is
    /// someone's working copy and is often mounted read-only — a dev loop that writes into
    /// your source tree in order to read it back is one that breaks the moment you protect it.
    ///
    /// It packages in memory and hands the result to the ordinary loader, so the shortcut
    /// cannot accept a driver the packaged path would reject.
    pub fn install_unpacked(&mut self, dir: &std::path::Path) -> anyhow::Result<String> {
        use anyhow::Context;

        let staging = std::env::temp_dir().join(format!(
            "juno-dev-{}",
            dir.file_name().unwrap_or_default().to_string_lossy()
        ));
        let _ = std::fs::remove_dir_all(&staging);
        std::fs::create_dir_all(staging.join("manifests"))?;

        let mut manifests = 0;
        if dir.join("manifest.toml").is_file() {
            std::fs::copy(dir.join("manifest.toml"), staging.join("manifest.toml"))?;
            manifests += 1;
        }
        if dir.join("README.md").is_file() {
            std::fs::copy(dir.join("README.md"), staging.join("README.md"))?;
        }
        if let Ok(entries) = std::fs::read_dir(dir.join("manifests")) {
            for entry in entries.filter_map(std::result::Result::ok) {
                let path = entry.path();
                if path.extension().is_some_and(|x| x == "toml") {
                    std::fs::copy(&path, staging.join("manifests").join(entry.file_name()))?;
                    manifests += 1;
                }
            }
        }
        if manifests == 0 {
            anyhow::bail!("no manifest.toml and no manifests/*.toml");
        }

        // Whatever cargo last built, under the name this platform looks for. This is the step
        // that makes the loop "cargo build, restart": cargo writes `libjuno_driver_roku.so`
        // and the package format wants `driver-linux-aarch64.so`.
        let payload = crate::driver::package::platform_payload();
        if dir.join(&payload).is_file() {
            std::fs::copy(dir.join(&payload), staging.join(&payload))?;
        } else if let Some(built) = Self::newest_built_library(dir) {
            std::fs::copy(&built, staging.join(&payload))?;
        } else {
            anyhow::bail!(
                "nothing built for this machine — expected {payload}, or a cdylib in \
                 target/release. Has `cargo build --release` run for this platform?"
            );
        }

        let out = std::env::temp_dir();
        let built = crate::driver::Package::build(&staging, &out)
            .with_context(|| format!("packaging {}", dir.display()))?;
        let id = self.install_package(&built, "sideloaded");
        let _ = std::fs::remove_file(&built);
        let _ = std::fs::remove_dir_all(&staging);
        id
    }

    /// The most recently built cdylib belonging to this driver.
    ///
    /// Looks in the crate's own `target/` and its workspace's, because a driver in a
    /// multi-package repo shares one — and takes the newest, since a stale per-crate target
    /// left from before the workspace existed would otherwise shadow the build that just ran.
    fn newest_built_library(dir: &std::path::Path) -> Option<std::path::PathBuf> {
        let ext = crate::driver::package::platform_payload()
            .rsplit('.')
            .next()?
            .to_string();

        let mut best: Option<(std::time::SystemTime, std::path::PathBuf)> = None;
        for target in [dir.join("target/release"), dir.join("../target/release")] {
            let Ok(entries) = std::fs::read_dir(&target) else {
                continue;
            };
            for entry in entries.filter_map(std::result::Result::ok) {
                let path = entry.path();
                if path.extension().is_some_and(|x| x == ext.as_str())
                    && crate::driver::package::belongs_to(&path, dir)
                {
                    let when = entry
                        .metadata()
                        .and_then(|m| m.modified())
                        .unwrap_or(std::time::UNIX_EPOCH);
                    if best.as_ref().is_none_or(|(b, _)| when > *b) {
                        best = Some((when, path));
                    }
                }
            }
        }
        best.map(|(_, p)| p)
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
                parent: d.manifest.driver.parent.clone(),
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

    pub fn manifest_of_driver(&self, driver_id: &str) -> Option<&Manifest> {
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

    /// Put a request to a driver directly. The setup flow is a conversation with the driver
    /// rather than a command to a device, so it needs this rather than `command`.
    pub fn ask_driver(
        &self,
        driver_id: &str,
        request: crate::driver::host::Request,
    ) -> Result<crate::driver::host::Response, String> {
        let loaded = self
            .drivers
            .get(driver_id)
            .ok_or_else(|| format!("no driver `{driver_id}` is installed"))?;
        Ok(crate::driver::host::dispatch(loaded.module.as_ref(), request))
    }

    /// Remove a device and everything core remembers about it.
    ///
    /// Dropping it from the project alone leaves its instance, its scratch, and its state
    /// behind — invisible until an id is reused and a brand new device inherits an old one's
    /// memory.
    pub fn forget_device(&mut self, device: DeviceId) {
        let bindings: Vec<BindingId> =
            self.project.bindings_of(device).map(|b| b.id).collect();

        for room in self.project.rooms.iter_mut() {
            room.bindings.retain(|b| !bindings.contains(b));
        }
        // Anything wired to this device's bindings is now wired to nothing.
        self.project
            .control_links
            .retain(|l| l.device != device && !bindings.contains(&l.to));
        self.project
            .signal_links
            .retain(|l| l.from_device != device && l.to_device != device);
        // A rule pointing at a device that no longer exists would fail on every run.
        self.automations
            .retain(|a| !crate::house::automation::mentions(a, &bindings));

        for b in &bindings {
            self.state.remove(b);
        }
        self.project.bindings.retain(|b| b.device != device);
        self.project.devices.retain(|d| d.id != device);
        self.instances.remove(&device);
    }

    /// Every loaded driver's manifest. What the controller can already drive, as opposed to
    /// what the catalog says exists.
    pub fn manifests(&self) -> impl Iterator<Item = &Manifest> {
        self.drivers.values().map(|d| &d.manifest)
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

    /// Re-bind every device whose poll interval has come due.
    ///
    /// A device that only answers when asked — a cloud API, a HomeKit accessory reached one
    /// request at a time — has no way to tell the house that someone turned the heat up at the
    /// wall. Without this its state is whatever it was at startup, forever.
    ///
    /// A driver opts in by declaring a `Poll interval` property; that is the whole contract,
    /// so core needs no list of which drivers poll. `on_bind` is reused deliberately rather
    /// than inventing an `on_poll`: "tell me where you stand" is the same question.
    pub fn poll_due(&mut self) -> Vec<Event> {
        let now = std::time::Instant::now();
        let due: Vec<(DeviceId, u64)> = self
            .project
            .devices
            .iter()
            .map(|d| d.id)
            .collect::<Vec<_>>()
            .into_iter()
            .filter_map(|device| {
                let seconds = self
                    .project
                    .resolved_properties(device)
                    .get("Poll interval")
                    .and_then(Value::as_u64)
                    .filter(|s| *s > 0)?;
                match self.next_poll.get(&device) {
                    // First sight of a polled device: schedule it rather than firing now.
                    // Adoption already binds it, and a restart should not stampede every
                    // cloud API at once.
                    None => {
                        self.next_poll
                            .insert(device, now + std::time::Duration::from_secs(seconds));
                        None
                    }
                    Some(at) if *at <= now => Some((device, seconds)),
                    Some(_) => None,
                }
            })
            .collect();

        let mut events = Vec::new();
        for (device, seconds) in due {
            self.next_poll
                .insert(device, now + std::time::Duration::from_secs(seconds));
            match self.bind_device(device) {
                Ok(e) => events.extend(e),
                // A device that cannot be reached must not stop the ones that can, and it is
                // already due to be tried again on its own schedule.
                Err(e) => events.push(Event::Log {
                    device,
                    level: "warn".into(),
                    msg: format!("poll failed: {e}"),
                }),
            }
        }
        events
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
        if let Some(d) = self.project.devices.iter_mut().find(|d| d.id == device) {
            d.properties.insert(name.to_string(), value);
        }
        // Editing a bridge changes every device behind it, so refresh them all rather than
        // just the one that was touched.
        self.refresh_properties(device);
        for child in self
            .project
            .children_of(device)
            .map(|c| c.id)
            .collect::<Vec<_>>()
        {
            self.refresh_properties(child);
        }
    }

    /// Rebuild a device's instance properties from the project, parent included.
    pub(crate) fn refresh_properties(&mut self, device: DeviceId) {
        let resolved = self.project.resolved_properties(device);
        if let Some(inst) = self.instances.get_mut(&device) {
            inst.properties = resolved;
        }
    }

    /// Attach a device to a bridge. Its properties are inherited from that point on.
    pub fn set_parent(&mut self, device: DeviceId, parent: DeviceId) -> Result<(), String> {
        let expected = self
            .manifest_of(device)
            .and_then(|m| m.needs_parent().map(str::to_string));
        let parent_driver = self
            .project
            .device(parent)
            .map(|d| d.driver_id.clone())
            .ok_or_else(|| format!("no device {parent}"))?;

        match expected {
            Some(want) if want != parent_driver => {
                return Err(format!(
                    "this device belongs behind a `{want}`, not a `{parent_driver}`"
                ));
            }
            None => return Err("this device does not live behind a bridge".into()),
            _ => {}
        }

        if let Some(d) = self.project.devices.iter_mut().find(|d| d.id == device) {
            d.parent = Some(parent);
        }
        self.refresh_properties(device);
        Ok(())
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

    pub(crate) fn put_automation(&mut self, a: crate::house::automation::Automation) {
        self.automations.push(a);
    }

    pub(crate) fn bump_automation_counter(&mut self, seen: u32) {
        self.next_automation = self.next_automation.max(seen);
    }

    /// Take everything waiting for the wire. Called by the I/O layer.
    pub fn take_outbox(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.outbox)
    }

    pub fn outbox_len(&self) -> usize {
        self.outbox.len()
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
                HostCall::Tx { control, data } => {
                    let e = Event::Tx {
                        device,
                        control,
                        data,
                    };
                    self.outbox.push(e.clone());
                    events.push(e);
                }
                HostCall::Log { level, msg } => events.push(Event::Log {
                    device,
                    level,
                    msg,
                }),
                HostCall::Http(request) => {
                    let e = Event::Http { device, request };
                    self.outbox.push(e.clone());
                    events.push(e);
                }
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
