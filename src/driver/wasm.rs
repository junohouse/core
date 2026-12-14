//! Running a driver as a sandboxed WebAssembly module.
//!
//! The same JSON [`Request`]/[`Response`] boundary [`super::plugin`] uses, with the module in a
//! sandbox instead of in the controller's address space. That is the whole point: a native
//! plugin runs with the controller's privileges and is only acceptable because our own CI built
//! it, which is why the registry has to brand everything else third-party. A wasm driver cannot
//! open a file, a socket, or a second driver's memory, so it can be somebody else's code.
//!
//! # The sandbox is what we did *not* write
//!
//! A wasm module can only call what the host hands it. Every driver in this tree — including
//! the Apple TV one, which does SRP and ChaCha20-Poly1305 — imports at most these six, all of
//! them Rust's own std reaching for things it will not find:
//!
//! ```text
//! environ_get  environ_sizes_get   there are no environment variables
//! fd_write                         a panic message on the way to stderr
//! proc_exit                        std::process::abort, which is a trap here
//! random_get                       entropy, which the host owns
//! clock_time_get                   the time, which std links from Rust 1.100 on
//! ```
//!
//! So there is no `wasmtime-wasi` here. Linking it would pull a filesystem, sockets and clocks
//! into the build in order to then deny them by configuration; these shims deny them by
//! never existing. The list was measured from the built modules rather than guessed — if a
//! driver ever needs another, it fails to instantiate with the name of what it wanted, which is
//! the right place to have that conversation.
//!
//! # One module, one instance, many drivers
//!
//! Compiling is the expensive part and it happens once — see [`Cached`]. A package that
//! declares several drivers shares the one instance and tells it which driver each request is
//! for, exactly as a native package shares one mapped library.
//!
//! Instances are not per device: the module is `&self` and holds no device state, so five Roku
//! TVs are five [`Instance`]s of state passed *through* one instance of code.

use super::host::{
    Args, DriverModule, GroupRequest, GroupResponse, HostCall, Instance, Request, Response,
    SceneRequest, SceneResponse, SetupStep,
};
use crate::driver::manifest::LocalId;
use anyhow::{Context, Result, anyhow, bail};
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use wasmtime::{
    Caller, Config, Engine, Error as WasmError, Linker, Memory, Module, OptLevel, Store, TypedFunc,
};

/// Put a wasmtime error into an anyhow one with a note attached.
///
/// Since 47 wasmtime has an error type of its own that deliberately does not implement
/// `StdError`, so anyhow's `.context()` does not reach it and `?` only converts one way. Both
/// types have everything needed; this is the one line of glue, in one place, rather than a
/// `map_err` at every call into the guest.
trait Ctx<T> {
    fn ctx(self, note: &'static str) -> Result<T>;
}

impl<T> Ctx<T> for std::result::Result<T, WasmError> {
    fn ctx(self, note: &'static str) -> Result<T> {
        self.map_err(|e| anyhow::Error::from(e).context(note))
    }
}

/// Bumped when the request/response shape changes incompatibly, and checked the same way the
/// native loader checks it. Shared deliberately: a driver is the same driver whichever way it
/// was compiled, so it cannot be at ABI 1 as wasm and ABI 2 as a dylib.
pub use super::plugin::ABI_VERSION;

/// How long a single dispatch may run before it is cut off.
///
/// A driver is called synchronously from the runtime loop, so one that never returns wedges
/// the house — and native drivers give us no way to stop them. Here we do, for the cost of a
/// counter in loop headers, so take it. Generous on purpose: the slowest legitimate thing any
/// driver does is a 3072-bit SRP exchange during pairing, which is a few hundred milliseconds
/// on a small ARM box, and cutting off a pairing handshake to save four seconds would be a
/// worse bug than the one this prevents.
const DEADLINE: Duration = Duration::from_secs(5);
const TICK: Duration = Duration::from_millis(100);

/// Everything the guest can reach into the host for. Deliberately almost nothing — see the
/// module docs.
#[derive(Default)]
struct Host {
    /// Bytes the guest wrote to stdout or stderr. In practice this is a Rust panic message on
    /// its way to `abort`, and it is the only account of *why* a driver trapped, so it is kept
    /// and reported rather than dropped on the floor.
    said: String,
}

/// A compiled module and the one instance of it that every driver in the package shares.
struct Cached {
    module: Module,
    live: Mutex<Live>,
    name: String,
}

/// The instantiated module. Rebuilt from `module` if a trap poisons it.
struct Live {
    store: Store<Host>,
    memory: Memory,
    alloc: TypedFunc<u32, u32>,
    free: TypedFunc<(u32, u32), ()>,
    call: TypedFunc<(u32, u32, u32), u32>,
    /// Four bytes inside the guest for `juno_call`'s out-parameter, allocated once and reused.
    ///
    /// The native signature is `juno_call(ptr, len, *mut usize) -> *mut u8` and it compiles to
    /// a perfectly good wasm signature, so the ABI did not have to change to come here. The
    /// only thing wasm adds is that the host cannot lend the guest a pointer to its own stack —
    /// hence a cell in guest memory, and hence one cell for the life of the instance rather
    /// than an allocation per call.
    out_cell: u32,
}

pub struct WasmDriver {
    inner: Arc<Cached>,
    /// Which driver of the package this handle speaks for. One module can carry several — a
    /// bridge and the devices behind it — and the payload has to be told which.
    driver_id: String,
}

/// The engine, and the thread that lets [`DEADLINE`] mean anything.
///
/// One for the whole controller: an `Engine` holds the compilation settings and the code
/// caches, and two of them would compile the same driver twice.
fn engine() -> &'static Engine {
    static ENGINE: OnceLock<Engine> = OnceLock::new();
    ENGINE.get_or_init(|| {
        let mut config = Config::new();

        // A driver traps instead of wedging the controller. Cheaper than fuel, which meters
        // every instruction; this only checks at loop headers and function entries, which is
        // all that is needed to catch something that is not coming back.
        config.epoch_interruption(true);

        // Drivers are idle almost all the time and there may be twenty of them, so the code
        // they compile to matters more as bytes than as cycles. Nothing here is on a path
        // where a few percent of execution speed is measurable against a device that answers
        // over the network in milliseconds.
        config.cranelift_opt_level(OptLevel::SpeedAndSize);

        // Wasmtime's default reserves 4 GiB of address space per memory so that bounds checks
        // can be elided against a guard region. That is free on a big machine and not free on
        // a controller that might be a Pi with twenty drivers loaded — it is only virtual, but
        // it is 80 GiB of virtual, and it makes the process unreadable to anyone looking at it.
        // 32 MiB is far more than a driver that shuffles JSON will ever touch, and a driver
        // that wants more gets a dynamic memory rather than a refusal.
        config.memory_reservation(32 << 20);
        config.memory_guard_size(64 << 10);

        let engine = Engine::new(&config).expect("wasm engine config is static and valid");

        // Nothing increments the epoch on its own, and without this the deadline above is a
        // number nobody reads. One thread for the whole controller, asleep ~always.
        let ticker = engine.clone();
        std::thread::Builder::new()
            .name("juno-wasm-epoch".into())
            .spawn(move || {
                loop {
                    std::thread::sleep(TICK);
                    ticker.increment_epoch();
                }
            })
            .expect("spawning the epoch ticker");

        engine
    })
}

/// The six imports, and nothing else. See the module docs for why this is written out rather
/// than delegated to `wasmtime-wasi`.
fn linker() -> &'static Linker<Host> {
    static LINKER: OnceLock<Linker<Host>> = OnceLock::new();
    LINKER.get_or_init(|| {
        let mut linker = Linker::new(engine());
        let wasi = "wasi_snapshot_preview1";

        // No environment. Zero variables, zero bytes: std asks at startup and is content.
        linker
            .func_wrap(
                wasi,
                "environ_sizes_get",
                |mut caller: Caller<'_, Host>, count: u32, size: u32| -> wasmtime::Result<u32> {
                    let mem = memory_of(&mut caller)?;
                    write_u32(&mut caller, mem, count, 0)?;
                    write_u32(&mut caller, mem, size, 0)?;
                    Ok(0)
                },
            )
            .expect("environ_sizes_get");
        linker
            .func_wrap(
                wasi,
                "environ_get",
                |_: Caller<'_, Host>, _: u32, _: u32| -> u32 { 0 },
            )
            .expect("environ_get");

        // Whatever the driver was about to say as it died. Kept on the host so the trap can be
        // reported as something more useful than "it trapped".
        linker
            .func_wrap(
                wasi,
                "fd_write",
                |mut caller: Caller<'_, Host>,
                 _fd: u32,
                 iovs: u32,
                 iovs_len: u32,
                 nwritten: u32|
                 -> wasmtime::Result<u32> {
                    let mem = memory_of(&mut caller)?;
                    let mut total = 0u32;
                    let mut text = String::new();
                    for i in 0..iovs_len {
                        let head = iovs + i * 8;
                        let ptr = read_u32(&caller, mem, head)?;
                        let len = read_u32(&caller, mem, head + 4)?;
                        let mut buf = vec![0u8; len as usize];
                        mem.read(&caller, ptr as usize, &mut buf)
                            .map_err(|e| WasmError::msg(format!("fd_write out of bounds: {e}")))?;
                        text.push_str(&String::from_utf8_lossy(&buf));
                        total += len;
                    }
                    // Bounded: a driver looping on stderr must not become the way it takes the
                    // controller's memory instead of its CPU.
                    let said = &mut caller.data_mut().said;
                    if said.len() < 4096 {
                        said.push_str(&text);
                    }
                    write_u32(&mut caller, mem, nwritten, total)?;
                    Ok(0)
                },
            )
            .expect("fd_write");

        // `std::process::abort`, which is where a panic ends up on a target with no unwinder.
        // Returning an error is what makes it a trap the host catches rather than a driver
        // deciding the process is over.
        linker
            .func_wrap(
                wasi,
                "proc_exit",
                |_: Caller<'_, Host>, code: u32| -> wasmtime::Result<()> {
                    Err(WasmError::msg(format!("driver called proc_exit({code})")))
                },
            )
            .expect("proc_exit");

        // The one capability worth the name. Core owns the entropy: `ring` is already here
        // seeding the controller's own TLS, and a driver doing a pairing handshake should be
        // drawing from the same place rather than from whatever it linked.
        linker
            .func_wrap(
                wasi,
                "random_get",
                |mut caller: Caller<'_, Host>, ptr: u32, len: u32| -> wasmtime::Result<u32> {
                    use ring::rand::SecureRandom;
                    static RNG: OnceLock<ring::rand::SystemRandom> = OnceLock::new();
                    let mut buf = vec![0u8; len as usize];
                    RNG.get_or_init(ring::rand::SystemRandom::new)
                        .fill(&mut buf)
                        .map_err(|_| WasmError::msg("the system random source refused"))?;
                    let mem = memory_of(&mut caller)?;
                    mem.write(&mut caller, ptr as usize, &buf)
                        .map_err(|e| WasmError::msg(format!("random_get out of bounds: {e}")))?;
                    Ok(0)
                },
            )
            .expect("random_get");

        // The time. Rust 1.100's std links this into every wasip1 module whether or not the
        // driver reads a clock, so a driver built on current stable failed to instantiate
        // without it. Realtime and monotonic are what std asks for; the CPU-time clocks are
        // refused with EINVAL rather than answered with a number that means something else.
        // Knowing the time grants nothing — the sandbox is the absence of files and sockets.
        linker
            .func_wrap(
                wasi,
                "clock_time_get",
                |mut caller: Caller<'_, Host>,
                 id: u32,
                 _precision: u64,
                 out: u32|
                 -> wasmtime::Result<u32> {
                    static BASE: OnceLock<std::time::Instant> = OnceLock::new();
                    let nanos = match id {
                        0 => std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .unwrap_or_default()
                            .as_nanos() as u64,
                        1 => BASE
                            .get_or_init(std::time::Instant::now)
                            .elapsed()
                            .as_nanos() as u64,
                        _ => return Ok(28), // EINVAL
                    };
                    let mem = memory_of(&mut caller)?;
                    mem.write(&mut caller, out as usize, &nanos.to_le_bytes())
                        .map_err(|e| {
                            WasmError::msg(format!("clock_time_get out of bounds: {e}"))
                        })?;
                    Ok(0)
                },
            )
            .expect("clock_time_get");

        linker
    })
}

fn memory_of(caller: &mut Caller<'_, Host>) -> wasmtime::Result<Memory> {
    caller
        .get_export("memory")
        .and_then(|e| e.into_memory())
        .ok_or_else(|| WasmError::msg("driver exports no memory"))
}

fn read_u32(store: impl wasmtime::AsContext, mem: Memory, at: u32) -> wasmtime::Result<u32> {
    let mut b = [0u8; 4];
    mem.read(store, at as usize, &mut b)
        .map_err(|e| WasmError::msg(format!("read out of bounds at {at}: {e}")))?;
    Ok(u32::from_le_bytes(b))
}

fn write_u32(
    store: impl wasmtime::AsContextMut,
    mem: Memory,
    at: u32,
    v: u32,
) -> wasmtime::Result<()> {
    mem.write(store, at as usize, &v.to_le_bytes())
        .map_err(|e| WasmError::msg(format!("write out of bounds at {at}: {e}")))
}

impl Live {
    /// Instantiate `module` and take handles to everything the boundary needs.
    fn new(module: &Module) -> Result<Live> {
        let mut store = Store::new(engine(), Host::default());
        store.set_epoch_deadline(deadline_ticks());

        let instance = linker()
            .instantiate(&mut store, module)
            .ctx("instantiating the driver")?;

        let memory = instance
            .get_memory(&mut store, "memory")
            .ok_or_else(|| anyhow!("driver exports no memory"))?;
        let abi: TypedFunc<(), u32> = instance
            .get_typed_func(&mut store, "juno_abi_version")
            .ctx("not a Juno driver: no juno_abi_version")?;
        let alloc: TypedFunc<u32, u32> = instance
            .get_typed_func(&mut store, "juno_alloc")
            .ctx("no juno_alloc: driver built with an SDK older than wasm support")?;
        let free: TypedFunc<(u32, u32), ()> = instance
            .get_typed_func(&mut store, "juno_free")
            .ctx("no juno_free")?;
        let call: TypedFunc<(u32, u32, u32), u32> = instance
            .get_typed_func(&mut store, "juno_call")
            .ctx("no juno_call")?;

        let found = abi
            .call(&mut store, ())
            .ctx("reading the driver's ABI version")?;
        if found != ABI_VERSION {
            bail!("built against driver ABI {found}, this core speaks {ABI_VERSION}");
        }

        let out_cell = alloc
            .call(&mut store, 4)
            .ctx("allocating the out-parameter")?;

        Ok(Live {
            store,
            memory,
            alloc,
            free,
            call,
            out_cell,
        })
    }
}

fn deadline_ticks() -> u64 {
    (DEADLINE.as_millis() / TICK.as_millis()).max(1) as u64
}

impl WasmDriver {
    /// Compile a driver, or load the compilation we already did.
    ///
    /// Compiling is by far the most expensive thing in this file — one to three seconds per
    /// driver on a small ARM box — and doing it at every start would mean a controller that
    /// takes a minute to come up. So the machine code is cached beside the module, keyed by
    /// the hash of the wasm it came from, and start-up is a mapping rather than a compile.
    ///
    /// The cache is not versioned in its name on purpose. A `.cwasm` is only loadable by the
    /// wasmtime that produced it, and wasmtime says so itself when handed one that is not —
    /// so an upgrade is a failed deserialize, a recompile, and a rewrite, rather than a naming
    /// convention that has to be remembered. The alternative leaves the old files behind
    /// forever and gets the version string wrong exactly once.
    pub fn from_bytes(bytes: &[u8], name: &str, dir: &Path) -> Result<WasmDriver> {
        // A package with a bridge and its bulbs asks for the same payload once per manifest.
        // They share the compiled module *and* the instance, which is what makes a twenty-
        // driver package cost one linear memory rather than twenty.
        static LOADED: OnceLock<Mutex<HashMap<String, Arc<Cached>>>> = OnceLock::new();
        let loaded = LOADED.get_or_init(Default::default);

        let digest = hex::encode(<sha2::Sha256 as sha2::Digest>::digest(bytes));
        if let Some(hit) = loaded.lock().expect("driver cache").get(&digest) {
            return Ok(WasmDriver {
                inner: Arc::clone(hit),
                driver_id: String::new(),
            });
        }

        let module = compile(bytes, &digest, dir).with_context(|| format!("compiling {name}"))?;
        let live = Live::new(&module).with_context(|| format!("loading {name}"))?;
        let inner = Arc::new(Cached {
            module,
            live: Mutex::new(live),
            name: name.to_string(),
        });

        loaded
            .lock()
            .expect("driver cache")
            .insert(digest, Arc::clone(&inner));
        Ok(WasmDriver {
            inner,
            driver_id: String::new(),
        })
    }

    /// Same code, told which driver it is answering as.
    pub fn for_driver(mut self, driver_id: &str) -> WasmDriver {
        self.driver_id = driver_id.to_string();
        self
    }

    fn dispatch(&self, request: &Request) -> Response {
        match self.try_dispatch(request) {
            Ok(response) => {
                self.drain_printed();
                response
            }
            Err(e) => {
                // A trap poisons the store, and every subsequent call would fail against it.
                // Rebuilding is safe precisely because a driver holds no state: everything a
                // device is lives in `Instance`, which arrives with the next request. So a
                // driver that panics costs one warning and one re-instantiation, not a device
                // that stays dead until the controller restarts.
                let mut live = self.inner.live.lock().expect("driver instance");
                let said = std::mem::take(&mut live.store.data_mut().said);
                let detail = if said.trim().is_empty() {
                    String::new()
                } else {
                    format!(" ({})", said.trim())
                };
                match Live::new(&self.inner.module) {
                    Ok(fresh) => *live = fresh,
                    Err(e2) => {
                        return Self::failed(format!(
                            "{} failed and could not be restarted: {e:#}; {e2:#}",
                            self.inner.name
                        ));
                    }
                }
                Self::failed(format!("{}: {e:#}{detail}", self.inner.name))
            }
        }
    }

    /// Whatever the driver wrote to stdout or stderr on the way through.
    ///
    /// A `println!` in a driver is not addressed to anybody and carries no level, so it is
    /// taken as `debug` — a driver's own working-out, kept because it is often the only
    /// account of what it thought it was doing, and held to that driver's level like anything
    /// else it says. It used to be read only when the driver trapped, which meant a driver
    /// that printed its way through a problem it survived printed into nothing.
    ///
    /// Not attributed to a device: this layer is the module, one instance of which serves
    /// every device the package drives, and guessing which one printed would be a guess.
    fn drain_printed(&self) {
        let Ok(mut live) = self.inner.live.lock() else {
            return;
        };
        let said = std::mem::take(&mut live.store.data_mut().said);
        drop(live);
        if !said.trim().is_empty() {
            crate::log::driver_print(&self.driver_id, None, &said);
        }
    }

    fn try_dispatch(&self, request: &Request) -> Result<Response> {
        let payload = serde_json::to_vec(request).context("encoding the request")?;
        let len = u32::try_from(payload.len()).context("request too large for a wasm driver")?;

        let mut live = self.inner.live.lock().expect("driver instance");
        let Live {
            store,
            memory,
            alloc,
            free,
            call,
            out_cell,
        } = &mut *live;

        // Every call gets the full deadline; the ticker moves underneath us regardless.
        store.set_epoch_deadline(deadline_ticks());

        let ptr = alloc.call(&mut *store, len).ctx("allocating the request")?;
        memory
            .write(&mut *store, ptr as usize, &payload)
            .map_err(|e| anyhow!("writing the request: {e}"))?;

        let out = call.call(&mut *store, (ptr, len, *out_cell));
        // Freed whether or not the call worked — on the error path the store is about to be
        // thrown away anyway, but on the success path this is the only thing that returns the
        // request buffer, and a driver called every second would otherwise grow forever.
        let _ = free.call(&mut *store, (ptr, len));
        let out = out.ctx("calling the driver")?;

        if out == 0 {
            bail!("returned nothing");
        }
        let out_len = read_u32(&*store, *memory, *out_cell).ctx("reading the response length")?;
        let mut bytes = vec![0u8; out_len as usize];
        memory
            .read(&*store, out as usize, &mut bytes)
            .map_err(|e| anyhow!("reading the response: {e}"))?;
        // The driver allocated it, so the driver frees it — the same rule as the native
        // boundary, for the same reason.
        let _ = free.call(&mut *store, (out, out_len));

        serde_json::from_slice(&bytes).context("returned malformed JSON")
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

    /// A driver that misbehaves produces a warning, not a panic. One bad package must not take
    /// the rest of the house with it.
    fn failed(msg: String) -> Response {
        Response {
            calls: vec![HostCall::warn(msg)],
            ..Default::default()
        }
    }
}

/// Load `<dir>/<digest>.cwasm`, or compile the module and leave one there for next time.
fn compile(bytes: &[u8], digest: &str, dir: &Path) -> Result<Module> {
    let cached: PathBuf = dir.join(format!("{digest}.cwasm"));

    // # Safety
    //
    // `Module::deserialize` runs machine code from the file, so the file has to be as
    // trustworthy as the process reading it. This one is: it is in the controller's own
    // plugin directory, named after the SHA-256 of a payload core verified against the
    // registry, and written by the block below and nothing else. A `.cwasm` from anywhere
    // else is never loaded — a package carries `driver.wasm`, never a precompiled module,
    // which is also why the cache does not have to be signed.
    if cached.is_file()
        && let Ok(module) = unsafe { Module::deserialize_file(engine(), &cached) }
    {
        return Ok(module);
    }

    let module = Module::new(engine(), bytes)?;

    // Best effort. A controller with a read-only or full disk should start slowly, not fail —
    // the compiled module in hand is already good.
    if let Ok(serialized) = module.serialize() {
        let _ = std::fs::create_dir_all(dir);
        // Written elsewhere and renamed, so a concurrent reader never deserializes half a
        // file. Same reason the native loader does it; the failure here would be worse,
        // because half a `.cwasm` is half a page of machine code.
        let staging = dir.join(format!("{digest}.{}.partial", std::process::id()));
        if std::fs::write(&staging, &serialized).is_ok() {
            let _ = std::fs::rename(&staging, &cached);
        }
        let _ = std::fs::remove_file(&staging);
    }
    Ok(module)
}

impl DriverModule for WasmDriver {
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
