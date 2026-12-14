//! The wasm driver boundary: the ABI, and what happens when a driver misbehaves.
//!
//! The fixtures are written in WebAssembly text rather than built from a Rust driver, and that
//! is the point of them. A real driver would test Rust's toolchain as much as this code, would
//! need the `wasm32-wasip1` target installed to run `cargo test`, and would take a minute to
//! build. These are twenty lines each, they run everywhere, and they can express things a
//! well-behaved driver cannot — a module that returns a null pointer, one that traps, one that
//! never returns. Those are the cases worth having a test for.
//!
//! What is *not* covered here is that a real driver compiles to this ABI at all. That is
//! checked by building one, which is `driver-ci`'s job on every push.

use driver_sdk::host::{Args, DriverModule, HostCall, Instance};
use junod::driver::WasmDriver;

/// A module implementing the driver ABI with a bump allocator and a canned answer.
///
/// `juno_call` ignores the request and writes back `body`, which is enough to prove the host
/// side: that the request reaches guest memory, that the out-parameter is read, and that the
/// response is decoded. `$extra` is spliced into the call body so a fixture can misbehave.
fn fixture(body: &str, extra: &str) -> Vec<u8> {
    let bytes: Vec<String> = body.bytes().map(|b| format!("\\{b:02x}")).collect();
    let wat = format!(
        r#"(module
  (memory (export "memory") 2)
  ;; The canned response, parked at a fixed address well clear of the bump arena.
  (data (i32.const 65536) "{data}")
  (global $next (mut i32) (i32.const 1024))

  (func (export "juno_abi_version") (result i32) (i32.const 1))

  ;; Bump allocator. Never frees, which is all a fixture needs.
  (func (export "juno_alloc") (param $len i32) (result i32)
    (local $at i32)
    (local.set $at (global.get $next))
    (global.set $next (i32.add (global.get $next) (local.get $len)))
    (local.get $at))

  (func (export "juno_free") (param i32) (param i32))

  (func (export "juno_call") (param $ptr i32) (param $len i32) (param $out i32) (result i32)
    {extra}
    ;; Tell the host how long the answer is, then hand back where it lives.
    (i32.store (local.get $out) (i32.const {len}))
    (i32.const 65536))
)"#,
        data = bytes.concat(),
        len = body.len(),
        extra = extra,
    );
    wat::parse_str(&wat).expect("fixture assembles")
}

fn load(wasm: &[u8], name: &str) -> anyhow::Result<WasmDriver> {
    let dir = std::env::temp_dir().join(format!("juno-wasm-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    WasmDriver::from_bytes(wasm, name, &dir)
}

/// The happy path, and the reason the ABI did not have to change to come to wasm: a request
/// serialized into guest memory, a response read back out of it.
#[test]
fn a_request_crosses_into_the_module_and_an_answer_comes_back() {
    let driver = load(
        &fixture(
            r#"{"calls":[{"call":"log","level":"warn","msg":"hello"}]}"#,
            "",
        ),
        "happy",
    )
    .expect("fixture loads");

    let mut inst = Instance::new(1);
    let calls = driver.on_command(&mut inst, 1, "on", &Args::new());

    assert_eq!(calls.len(), 1, "expected the one call the fixture returns");
    assert!(
        matches!(&calls[0], HostCall::Log { msg, .. } if msg == "hello"),
        "got {:?}",
        calls[0]
    );
}

/// Presented nodes are controlled through their parent's module. The guest ABI already carries
/// that request; the host wrapper must forward it instead of falling back to the trait's empty
/// default, which otherwise turns every packaged child command into a silent success.
#[test]
fn a_presented_node_command_crosses_the_wasm_boundary() {
    let driver = load(
        &fixture(
            r#"{"calls":[{"call":"log","level":"warn","msg":"node reached"}]}"#,
            "",
        ),
        "node-command",
    )
    .expect("fixture loads");

    let mut inst = Instance::new(1);
    let calls = driver.on_node_command(
        &mut inst,
        "RINCON_MOVE",
        "media_player",
        "set_volume",
        &Args::new(),
    );

    assert!(
        matches!(&calls[..], [HostCall::Log { msg, .. }] if msg == "node reached"),
        "the host swallowed the node command: {calls:?}"
    );
}

/// A driver that panics reaches the host as `proc_exit`, because there is no unwinder on this
/// target. It must come back as a warning on that one device — not a poisoned instance that
/// makes every later call fail, and not a controller that goes down with it.
#[test]
fn a_trap_is_one_warning_and_the_driver_still_works_afterwards() {
    let driver = load(
        &fixture(
            r#"{"calls":[{"call":"log","level":"warn","msg":"fine"}]}"#,
            "(unreachable)",
        ),
        "trap",
    )
    .expect("fixture loads");

    let mut inst = Instance::new(1);
    let calls = driver.on_command(&mut inst, 1, "on", &Args::new());
    assert_eq!(calls.len(), 1);
    assert!(
        matches!(&calls[0], HostCall::Log { msg, .. } if msg.contains("trap")),
        "a trap should be reported as a warning naming it, got {:?}",
        calls[0]
    );

    // The instance was rebuilt, so the *next* call works. This is the assertion that matters:
    // a driver holds no state, so one bad dispatch must not cost the device until restart.
    let again = driver.on_command(&mut inst, 1, "on", &Args::new());
    assert_eq!(again.len(), 1);
    assert!(
        matches!(&again[0], HostCall::Log { msg, .. } if msg.contains("trap")),
        "the re-instantiated module should behave the same, got {:?}",
        again[0]
    );
}

/// A driver that returns a null pointer has answered nothing. The host has to say so rather
/// than read address zero.
#[test]
fn returning_nothing_is_reported_not_dereferenced() {
    let wat = r#"(module
  (memory (export "memory") 1)
  (func (export "juno_abi_version") (result i32) (i32.const 1))
  (func (export "juno_alloc") (param i32) (result i32) (i32.const 1024))
  (func (export "juno_free") (param i32) (param i32))
  (func (export "juno_call") (param i32) (param i32) (param i32) (result i32) (i32.const 0))
)"#;
    let driver = load(&wat::parse_str(wat).unwrap(), "null").expect("fixture loads");

    let mut inst = Instance::new(1);
    let calls = driver.on_command(&mut inst, 1, "on", &Args::new());
    assert!(
        matches!(&calls[0], HostCall::Log { msg, .. } if msg.contains("returned nothing")),
        "got {:?}",
        calls[0]
    );
}

/// Rust 1.100's std imports `clock_time_get` into every wasip1 module. A driver built on
/// current stable must load, and the clock it gets must be the real one: realtime after 2020,
/// monotonic answering, and a CPU-time clock refused rather than faked. Any check that fails
/// traps, which reports differently from the "returned nothing" this module ends on.
#[test]
fn the_clock_std_links_is_provided() {
    let wat = r#"(module
  (import "wasi_snapshot_preview1" "clock_time_get" (func $clock (param i32 i64 i32) (result i32)))
  (memory (export "memory") 1)
  (func (export "juno_abi_version") (result i32) (i32.const 1))
  (func (export "juno_alloc") (param i32) (result i32) (i32.const 1024))
  (func (export "juno_free") (param i32) (param i32))
  (func (export "juno_call") (param i32) (param i32) (param i32) (result i32)
    (if (call $clock (i32.const 0) (i64.const 0) (i32.const 4096)) (then unreachable))
    ;; 1_577_836_800 s, 2020-01-01, in nanoseconds.
    (if (i64.lt_u (i64.load (i32.const 4096)) (i64.const 1577836800000000000)) (then unreachable))
    (if (call $clock (i32.const 1) (i64.const 0) (i32.const 4104)) (then unreachable))
    (if (i32.ne (call $clock (i32.const 2) (i64.const 0) (i32.const 4112)) (i32.const 28)) (then unreachable))
    (i32.const 0))
)"#;
    let driver =
        load(&wat::parse_str(wat).unwrap(), "clock").expect("a module importing the clock loads");
    let calls = driver.on_command(&mut Instance::new(1), 1, "on", &Args::new());
    assert!(
        matches!(&calls[0], HostCall::Log { msg, .. } if msg.contains("returned nothing")),
        "the clock checks trapped: {:?}",
        calls[0]
    );
}

/// A driver built against a different ABI is refused at load, rather than half-understood.
#[test]
fn the_abi_version_is_checked_before_anything_is_called() {
    let wat = r#"(module
  (memory (export "memory") 1)
  (func (export "juno_abi_version") (result i32) (i32.const 99))
  (func (export "juno_alloc") (param i32) (result i32) (i32.const 1024))
  (func (export "juno_free") (param i32) (param i32))
  (func (export "juno_call") (param i32) (param i32) (param i32) (result i32) (i32.const 0))
)"#;
    let err = load(&wat::parse_str(wat).unwrap(), "abi")
        .err()
        .expect("a driver at ABI 99 must not load");
    let err = format!("{err:#}");
    assert!(
        err.contains("99"),
        "the error should name the version it found: {err}"
    );
}

/// A module that is not a Juno driver fails with the name of what was missing, not with
/// whatever the first call into it happens to do.
#[test]
fn a_module_that_is_not_a_driver_says_which_export_is_missing() {
    let wat = r#"(module (memory (export "memory") 1))"#;
    let err = load(&wat::parse_str(wat).unwrap(), "notadriver")
        .err()
        .expect("an empty module is not a driver");
    let err = format!("{err:#}");
    assert!(
        err.contains("juno_abi_version"),
        "the error should name the missing export: {err}"
    );
}

/// What one dispatch costs, printed rather than asserted.
///
/// The bound is deliberately loose — this runs on whatever CI happens to be, and a test that
/// fails when a runner is busy teaches people to ignore it. The number in the output is the
/// point: it belongs next to the thing it has to be compared against, which is a device
/// answering over a network in milliseconds. If a dispatch ever costs a millisecond, that
/// comparison has changed and somebody should look.
#[test]
fn what_a_dispatch_costs() {
    let driver = load(
        &fixture(r#"{"calls":[{"call":"log","level":"warn","msg":"x"}]}"#, ""),
        "cost",
    )
    .expect("fixture loads");

    let mut inst = Instance::new(1);
    for _ in 0..100 {
        driver.on_command(&mut inst, 1, "on", &Args::new());
    }

    let rounds = 10_000;
    let started = std::time::Instant::now();
    for _ in 0..rounds {
        driver.on_command(&mut inst, 1, "on", &Args::new());
    }
    let each = started.elapsed() / rounds;

    println!("wasm dispatch: {each:?} per call");
    assert!(
        each < std::time::Duration::from_millis(1),
        "a dispatch should be microseconds against a device that answers in milliseconds, \
         and this took {each:?}"
    );
}

/// A driver that never returns is cut off, rather than wedging the runtime loop it was called
/// from. Native drivers give us no way to do this; it is the whole reason for the epoch ticker.
///
/// Deliberately the slowest test here — it waits out the real deadline, because a deadline that
/// is only tested with a shortened one is a test of a number, not of the mechanism.
#[test]
#[ignore = "waits out the five-second dispatch deadline; run with --ignored"]
fn a_driver_that_never_returns_is_cut_off() {
    let driver = load(
        &fixture(r#"{"calls":[]}"#, "(loop $spin (br $spin))"),
        "spin",
    )
    .expect("fixture loads");

    let started = std::time::Instant::now();
    let mut inst = Instance::new(1);
    let calls = driver.on_command(&mut inst, 1, "on", &Args::new());
    let took = started.elapsed();

    assert!(
        matches!(&calls[0], HostCall::Log { .. }),
        "a runaway driver should come back as a warning, got {:?}",
        calls[0]
    );
    assert!(
        took < std::time::Duration::from_secs(20),
        "it was cut off, but far too late: {took:?}"
    );
}
