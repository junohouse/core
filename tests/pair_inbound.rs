//! Pairing where the device dials us.
//!
//! Some devices pair the wrong way round: a Qolsys panel finds the thing being paired over
//! mDNS, connects to it, and signs the certificate request it finds there. A driver that could
//! only dial out could never be paired at all, so `SetupStep::Session` grew `accept`.
//!
//! Plaintext here. What is under test is the listener, the deadline and the handover into an
//! ordinary session — the TLS is the same `Line` every other test exercises, and asking CI to
//! do a handshake against itself would test rustls rather than this.

use driver_sdk::proxy::ProxyRegistry;
use junod::driver::host::{Accept, Args, DriverModule, HostCall, Instance, SetupStep};
use junod::driver::manifest::Manifest;
use junod::runtime::Runtime;
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::sync::Arc;

const MANIFEST: &str = r#"
[driver]
id = "test.inbound"
name = "Inbound Pairing"
manufacturer = "Test"
version = "1.0.0"
runtime = "builtin"

[[proxy]]
id = 1
type = "bridge"
primary = true
"#;

/// Waits to be dialled, answers whatever greeted it, and finishes.
#[derive(Default)]
struct Pairer;

impl DriverModule for Pairer {
    fn on_command(&self, _i: &mut Instance, _p: u32, _c: &str, _a: &Args) -> Vec<HostCall> {
        Vec::new()
    }

    /// The flow starts with a `Discover`, whose default is "this driver cannot find itself".
    /// A driver that is found by being dialled has the same answer either way.
    fn discover(&self, driver: &str, state: &Value, input: &Args) -> (SetupStep, Value) {
        self.setup(driver, state, input)
    }

    fn setup(&self, _driver: &str, state: &Value, input: &Args) -> (SetupStep, Value) {
        let port = state.get("port").and_then(Value::as_u64).unwrap_or(0) as u16;

        // Second time through: whatever the device said is in `received`.
        if let Some(received) = input.get("received").and_then(Value::as_str) {
            let mut candidate = junod::driver::host::Candidate {
                label: "Panel".into(),
                ..Default::default()
            };
            candidate
                .properties
                .insert("greeting".into(), json!(received));
            // The address of whoever dialled in, so a driver found this way does not have to
            // ask an installer to type one core already knows.
            candidate.properties.insert(
                "Address".into(),
                input.get("peer").cloned().unwrap_or(Value::Null),
            );
            return (SetupStep::done(vec![candidate]), Value::Null);
        }
        if let Some(error) = input.get("error").and_then(Value::as_str) {
            return (
                SetupStep::Failed {
                    reason: error.into(),
                },
                Value::Null,
            );
        }

        (
            SetupStep::Session {
                session: None,
                open: None,
                accept: Some(Accept {
                    // No mDNS: the test dials the port directly, and advertising on a CI box's
                    // network is not something a test should do.
                    mdns_type: String::new(),
                    mdns_name: String::new(),
                    port,
                    tls: false,
                    cert: None,
                    key: None,
                }),
                send: "hello from juno\n".into(),
                send_bytes: Vec::new(),
                read_ms: 3000,
                close: true,
                note: "waiting for the panel".into(),
            },
            state.clone(),
        )
    }
}

fn runtime() -> Runtime {
    let mut rt = Runtime::new(ProxyRegistry::bundled().unwrap());
    rt.load_driver(Manifest::parse(MANIFEST).unwrap(), Arc::new(Pairer))
        .expect("loads");
    rt
}

/// A free port, released before the driver asks for it. Racy in principle and not in practice —
/// nothing else on a test box is hunting for this one in the microseconds between.
fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

#[test]
fn a_device_that_dials_us_completes_the_flow() {
    let port = free_port();
    let mut rt = runtime();

    // The panel, walking over and pressing Pair.
    let device = std::thread::spawn(move || {
        for _ in 0..100 {
            if let Ok(mut socket) = std::net::TcpStream::connect(("127.0.0.1", port)) {
                let _ = socket.write_all(b"panel here\n");
                let mut buf = [0u8; 64];
                socket
                    .set_read_timeout(Some(std::time::Duration::from_millis(500)))
                    .ok();
                let read = socket.read(&mut buf).unwrap_or(0);
                return String::from_utf8_lossy(&buf[..read]).into_owned();
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        String::new()
    });

    let session = rt
        .setup_start_with("test.inbound", json!({ "port": port }))
        .expect("the flow runs");

    let heard_by_device = device.join().expect("the device thread finished");
    assert!(
        heard_by_device.contains("hello from juno"),
        "the driver's `send` should reach whoever dialled in, got {heard_by_device:?}"
    );

    match session.step {
        SetupStep::Done { devices, .. } => {
            assert_eq!(devices.len(), 1);
            assert_eq!(
                devices[0]
                    .properties
                    .get("greeting")
                    .and_then(Value::as_str),
                Some("panel here\n"),
                "what the device said should come back as `received`"
            );
            assert_eq!(
                devices[0].properties.get("Address").and_then(Value::as_str),
                Some("127.0.0.1"),
                "an accepted session should say who connected"
            );
        }
        other => panic!("expected the flow to finish, got {other:?}"),
    }
}

/// Nobody presses Pair. The flow has to give up and say so rather than park a thread on an
/// `accept()` that never returns.
#[test]
fn nothing_connecting_is_a_reason_not_a_hang() {
    let port = free_port();
    let mut rt = runtime();

    let started = std::time::Instant::now();
    let session = rt
        .setup_start_with("test.inbound", json!({ "port": port }))
        .expect("the flow runs");

    assert!(
        started.elapsed() < std::time::Duration::from_secs(10),
        "the listener must honour the driver's deadline"
    );
    match session.step {
        SetupStep::Failed { reason } => assert!(
            reason.to_lowercase().contains("nothing connected"),
            "the reason should say what to do about it, got {reason:?}"
        ),
        other => panic!("expected a Failed step, got {other:?}"),
    }
}
