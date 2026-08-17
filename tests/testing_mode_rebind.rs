use driver_sdk::proxy::ProxyRegistry;
use junod::driver::manifest::{LocalId, Manifest};
use junod::driver::{Args, DriverModule, HostCall, Instance};
use junod::runtime::Runtime;
use std::sync::Arc;

const MANIFEST: &str = r#"
[driver]
id = "test.stream"
name = "Stream owner"
version = "1.0.0"
runtime = "builtin"

[[proxy]]
id = 1
type = "bridge"
primary = true
"#;

const FAILING_MANIFEST: &str = r#"
[driver]
id = "test.failing"
name = "Unreachable first device"
version = "1.0.0"
runtime = "builtin"

[[proxy]]
id = 1
type = "bridge"
primary = true
"#;

struct StreamOwner;

struct FailingOwner;

impl DriverModule for FailingOwner {
    fn on_bind(&self, _instance: &mut Instance) -> Vec<HostCall> {
        vec![HostCall::Invoke {
            control: 1,
            cmd: "status".into(),
            args: Args::new(),
        }]
    }

    fn on_command(
        &self,
        _instance: &mut Instance,
        _proxy: LocalId,
        _command: &str,
        _args: &Args,
    ) -> Vec<HostCall> {
        Vec::new()
    }
}

impl DriverModule for StreamOwner {
    fn on_bind(&self, _instance: &mut Instance) -> Vec<HostCall> {
        vec![HostCall::Tx {
            control: 0,
            data: b"GET /events HTTP/1.1\r\nAccept: text/event-stream\r\n\r\n".to_vec(),
        }]
    }

    fn on_command(
        &self,
        _instance: &mut Instance,
        _proxy: LocalId,
        _command: &str,
        _args: &Args,
    ) -> Vec<HostCall> {
        Vec::new()
    }
}

#[test]
fn leaving_testing_mode_restarts_stream_owning_devices() {
    let mut runtime = Runtime::new(ProxyRegistry::bundled().unwrap());
    runtime
        .load_driver(Manifest::parse(MANIFEST).unwrap(), Arc::new(StreamOwner))
        .unwrap();
    runtime.add_device("test.stream", "Bridge").unwrap();

    runtime.bind_all().unwrap();
    runtime.take_outbox();
    runtime.set_testing_mode(true);
    assert!(runtime.take_outbox().is_empty());

    runtime.set_testing_mode(false);

    assert!(runtime.take_outbox().iter().any(|event| matches!(
        event,
        junod::runtime::Event::Tx { data, .. }
            if String::from_utf8_lossy(data).contains("text/event-stream")
    )));
}

#[test]
fn persistent_simulation_never_binds_the_real_driver() {
    let mut runtime = Runtime::new(ProxyRegistry::bundled().unwrap());
    runtime
        .load_driver(Manifest::parse(MANIFEST).unwrap(), Arc::new(StreamOwner))
        .unwrap();
    runtime.add_simulated_device("test.stream", None).unwrap();

    runtime.bind_all().unwrap();
    assert!(runtime.take_outbox().is_empty());

    // Leaving whole-house Testing Mode rebinds physical devices, but persistent simulations
    // stay permanently behind Core's simulator and must not open the driver's event stream.
    runtime.set_testing_mode(true);
    runtime.set_testing_mode(false);
    assert!(runtime.take_outbox().is_empty());
}

#[test]
fn one_failed_startup_bind_does_not_block_later_devices() {
    let mut runtime = Runtime::new(ProxyRegistry::bundled().unwrap());
    runtime
        .load_driver(
            Manifest::parse(FAILING_MANIFEST).unwrap(),
            Arc::new(FailingOwner),
        )
        .unwrap();
    runtime
        .load_driver(Manifest::parse(MANIFEST).unwrap(), Arc::new(StreamOwner))
        .unwrap();
    runtime
        .add_device("test.failing", "Offline bridge")
        .unwrap();
    runtime.add_device("test.stream", "Healthy bridge").unwrap();

    assert!(runtime.bind_all().is_err());
    assert!(runtime.take_outbox().iter().any(|event| matches!(
        event,
        junod::runtime::Event::Tx { data, .. }
            if String::from_utf8_lossy(data).contains("text/event-stream")
    )));
}
