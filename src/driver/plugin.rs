//! Loading a separately-compiled driver.
//!
//! A driver crate builds to a `cdylib` and is shipped inside a `.junodrv`. Core loads it,
//! calls it over the JSON [`Request`]/[`Response`] boundary, and never links its types.
//!
//! # Why JSON and not a trait object
//!
//! Rust has no stable ABI. Handing a `Box<dyn DriverModule>` across a `dylib` boundary works
//! right up until the driver and core are built by different compiler versions, at which
//! point it corrupts memory silently. Serializing the call costs microseconds and cannot do
//! that. It is also exactly the boundary a WASM runtime needs, so drivers do not change shape
//! when sandboxing arrives.
//!
//! # What this does not do
//!
//! A native plugin runs in-process with full privileges: a bad one can take the house down.
//! That is acceptable for **first-party drivers built by our own CI** and is why the registry
//! marks anything else as third-party. WASM is the answer for untrusted code, and this
//! module's interface is already the one it will use.

use super::host::{
    Args, DriverModule, GroupRequest, GroupResponse, HostCall, Instance, Request, Response,
    SceneRequest, SceneResponse,
    SetupStep,
};
use crate::driver::manifest::LocalId;
use anyhow::{Context, Result, bail};
use libloading::{Library, Symbol};
use serde_json::Value;
use std::path::Path;

/// Bumped when the request/response shape changes incompatibly. A driver built against an
/// older ABI is refused rather than half-understood.
pub const ABI_VERSION: u32 = 1;

type AbiFn = unsafe extern "C" fn() -> u32;
type CallFn = unsafe extern "C" fn(*const u8, usize, *mut usize) -> *mut u8;
type FreeFn = unsafe extern "C" fn(*mut u8, usize);

pub struct Plugin {
    /// Kept alive for as long as the driver is loaded — dropping it unmaps the code.
    _library: Library,
    call: RawCall,
    name: String,
    /// Which driver of the package this handle speaks for. One file can carry several — a
    /// bridge and the devices behind it — and the payload has to be told which.
    driver_id: String,
}

/// The raw entry points, captured once so each dispatch is not a symbol lookup.
struct RawCall {
    call: CallFn,
    free: FreeFn,
}

// The library stays mapped for the process's life and the entry points are re-entrant: they
// take a buffer, return a buffer, and hold no state between calls.
unsafe impl Send for Plugin {}
unsafe impl Sync for Plugin {}

impl Plugin {
    /// Load a compiled driver from a file on disk.
    ///
    /// # Safety
    ///
    /// This runs arbitrary code from `path` with the privileges of the controller. Only load
    /// packages you trust — see the module docs.
    pub fn load(path: &Path) -> Result<Plugin> {
        let library =
            unsafe { Library::new(path) }.with_context(|| format!("loading {}", path.display()))?;

        unsafe {
            let abi: Symbol<AbiFn> = library
                .get(b"juno_abi_version")
                .context("not a Juno driver: no juno_abi_version")?;
            let found = abi();
            if found != ABI_VERSION {
                bail!(
                    "{} was built against driver ABI {found}, this core speaks {ABI_VERSION}",
                    path.display()
                );
            }

            let call: Symbol<CallFn> = library.get(b"juno_call").context("no juno_call")?;
            let free: Symbol<FreeFn> = library.get(b"juno_free").context("no juno_free")?;
            let raw = RawCall {
                call: *call,
                free: *free,
            };

            Ok(Plugin {
                _library: library,
                call: raw,
                driver_id: String::new(),
                name: path
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default(),
            })
        }
    }

    /// Write the payload somewhere loadable and open it. A `dylib` cannot be loaded from
    /// memory on any platform we target.
    ///
    /// The file is named after a hash of its contents, and written only if it is not already
    /// there. Overwriting a library another thread has mapped is not a stale-cache problem —
    /// it is a `SIGBUS` the moment that thread touches a page that changed underneath it.
    /// Content addressing means identical payloads share one file and nothing is ever
    /// rewritten in place.
    /// Same code, told which driver it is answering as.
    pub fn for_driver(mut self, driver_id: &str) -> Plugin {
        self.driver_id = driver_id.to_string();
        self
    }

    pub fn from_bytes(bytes: &[u8], name: &str, dir: &Path) -> Result<Plugin> {
        std::fs::create_dir_all(dir)?;

        // SHA-256, and it used to be a hand-written FNV-1a on the grounds that this only has
        // to tell one build of a driver from another. That is true of *accidental* collisions
        // and this is a content-addressed filename: the name decides which shared library gets
        // loaded, and `if !path.exists()` means a name that already exists is trusted without
        // looking. A hash somebody can aim is the wrong tool for choosing which native code to
        // run, and `sha2` is already here verifying these same packages against the registry.
        //
        // Changing it renames every cached plugin, so the first start after this re-extracts
        // them and leaves the old files behind. One-off, and they are rewritable from the
        // packages they came from.
        let digest = hex::encode(<sha2::Sha256 as sha2::Digest>::digest(bytes));
        let extension = Path::new(name)
            .extension()
            .map(|e| e.to_string_lossy().to_string())
            .unwrap_or_else(|| "dylib".into());
        let path = dir.join(format!("{digest}.{extension}"));

        if !path.exists() {
            // Write elsewhere and rename, so a reader never sees a half-written library.
            let staging = dir.join(format!("{digest}.{}.partial", std::process::id()));
            std::fs::write(&staging, bytes)?;
            // A concurrent writer may have won; its bytes are identical, so either is fine.
            let _ = std::fs::rename(&staging, &path);
            let _ = std::fs::remove_file(&staging);
        }
        Plugin::load(&path)
    }

    fn dispatch(&self, request: &Request) -> Response {
        let payload = match serde_json::to_vec(request) {
            Ok(p) => p,
            Err(e) => return Self::failed(format!("could not encode request: {e}")),
        };

        let mut out_len: usize = 0;
        let raw = unsafe { (self.call.call)(payload.as_ptr(), payload.len(), &mut out_len) };
        if raw.is_null() {
            return Self::failed(format!("{} returned nothing", self.name));
        }

        let bytes = unsafe { std::slice::from_raw_parts(raw, out_len) }.to_vec();
        // The driver allocated it, so the driver frees it. Freeing across allocators is the
        // other classic way this boundary corrupts memory.
        unsafe { (self.call.free)(raw, out_len) };

        match serde_json::from_slice(&bytes) {
            Ok(r) => r,
            Err(e) => Self::failed(format!("{} returned malformed JSON: {e}", self.name)),
        }
    }

    /// A driver that answered a setup call without a step has nothing to show; say so rather
    /// than leaving the installer on a blank screen.
    fn flow(response: Response) -> (SetupStep, Value) {
        match response.step {
            Some(step) => (step, response.state.unwrap_or(Value::Null)),
            None => (
                SetupStep::Failed {
                    reason: "this driver has no setup flow".into(),
                },
                Value::Null,
            ),
        }
    }

    /// A driver that misbehaves produces a warning, not a panic. One bad package must not
    /// take the rest of the house with it.
    fn failed(msg: String) -> Response {
        Response {
            calls: vec![HostCall::warn(msg)],
            ..Default::default()
        }
    }
}

impl DriverModule for Plugin {
    fn on_action(&self, inst: &mut Instance, action: &str, args: &Args) -> Vec<HostCall> {
        let response = self.dispatch(&Request::OnAction {
            driver_id: self.driver_id.clone(),
            action: action.to_string(),
            args: args.clone(),
            instance: inst.clone(),
        });
        inst.scratch = response.scratch;
        response.calls
    }

    fn on_command(
        &self,
        inst: &mut Instance,
        proxy: LocalId,
        cmd: &str,
        args: &Args,
    ) -> Vec<HostCall> {
        let response = self.dispatch(&Request::OnCommand {
            driver_id: self.driver_id.clone(),
            proxy,
            cmd: cmd.to_string(),
            args: args.clone(),
            instance: inst.clone(),
        });
        inst.scratch = response.scratch;
        response.calls
    }

    fn on_group(&self, inst: &mut Instance, request: &GroupRequest) -> GroupResponse {
        let response = self.dispatch(&Request::OnGroup {
            driver_id: self.driver_id.clone(),
            request: request.clone(),
            instance: inst.clone(),
        });
        inst.scratch = response.scratch;
        response.group.unwrap_or_default()
    }

    fn on_scene(&self, inst: &mut Instance, request: &SceneRequest) -> SceneResponse {
        let response = self.dispatch(&Request::OnScene {
            driver_id: self.driver_id.clone(),
            request: request.clone(),
            instance: inst.clone(),
        });
        inst.scratch = response.scratch;
        response.scene.unwrap_or_default()
    }

    fn on_node_command(
        &self,
        inst: &mut Instance,
        node: &str,
        kind: &str,
        cmd: &str,
        args: &Args,
    ) -> Vec<HostCall> {
        let response = self.dispatch(&Request::OnNodeCommand {
            driver_id: self.driver_id.clone(),
            node: node.to_string(),
            kind: kind.to_string(),
            cmd: cmd.to_string(),
            args: args.clone(),
            instance: inst.clone(),
        });
        inst.scratch = response.scratch;
        response.calls
    }

    fn on_event(
        &self,
        inst: &mut Instance,
        control: LocalId,
        note: &str,
        args: &Args,
    ) -> Vec<HostCall> {
        let response = self.dispatch(&Request::OnEvent {
            driver_id: self.driver_id.clone(),
            control,
            note: note.to_string(),
            args: args.clone(),
            instance: inst.clone(),
        });
        inst.scratch = response.scratch;
        response.calls
    }

    fn on_bind(&self, inst: &mut Instance) -> Vec<HostCall> {
        let response = self.dispatch(&Request::OnBind {
            driver_id: self.driver_id.clone(),
            instance: inst.clone(),
        });
        inst.scratch = response.scratch;
        response.calls
    }

    fn unsupported(&self) -> Vec<String> {
        self.dispatch(&Request::Unsupported).unsupported
    }

    /// Setup has to cross the boundary like everything else. Forgetting to forward these
    /// silently gives every packaged driver the *default* flow — which looks like a driver
    /// that found nothing rather than one that was never asked.
    fn discover(&self, driver_id: &str, state: &Value, input: &Args) -> (SetupStep, Value) {
        let response = self.dispatch(&Request::Discover {
            driver_id: driver_id.to_string(),
            state: state.clone(),
            input: input.clone(),
        });
        Self::flow(response)
    }

    fn setup(&self, driver_id: &str, state: &Value, input: &Args) -> (SetupStep, Value) {
        let response = self.dispatch(&Request::Setup {
            driver_id: driver_id.to_string(),
            state: state.clone(),
            input: input.clone(),
        });
        Self::flow(response)
    }
}
