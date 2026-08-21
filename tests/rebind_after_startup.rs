//! Asking again a device that could not answer when the controller started.
//!
//! Startup asks everything where it stands rather than trusting saved state, because the house
//! kept running while the controller was down. Some devices cannot answer at that moment — a
//! bridge whose network is still coming up, a television that is asleep — and only devices
//! declaring a `Poll interval` were ever asked a second time. Everything else kept whatever it
//! reported before the restart, shown as fact with nothing saying it was hours old.

use driver_sdk::proxy::ProxyRegistry;
use junod::driver::manifest::Manifest;
use junod::driver::{Args, DriverModule, HostCall, Instance};
use junod::runtime::Runtime;
use serde_json::json;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

/// Refuses the first `fails` binds — an unreachable device — and answers after that.
struct Waking {
    binds: AtomicUsize,
    fails: usize,
}

impl DriverModule for Waking {
    fn on_command(&self, _: &mut Instance, _: u32, _: &str, _: &Args) -> Vec<HostCall> {
        Vec::new()
    }

    fn on_bind(&self, _: &mut Instance) -> Vec<HostCall> {
        if self.binds.fetch_add(1, Ordering::SeqCst) < self.fails {
            // A command aimed at a control connection nothing is wired to: the shape of a
            // driver that cannot reach its hardware, and a real dispatch error.
            return vec![HostCall::Invoke {
                control: 99,
                cmd: "on".into(),
                args: Args::new(),
            }];
        }
        vec![HostCall::SetState {
            proxy: 1,
            key: "on".into(),
            value: json!(true),
        }]
    }
}

const LAMP: &str = r#"
[driver]
id = "test.lamp"
name = "Lamp"
version = "1.0.0"
runtime = "wasm"

[[proxy]]
id = 1
type = "light"
primary = true
capabilities = { dimmer = true }
"#;

fn runtime(driver: Arc<dyn DriverModule>) -> Runtime {
    let mut rt = Runtime::new(ProxyRegistry::bundled().expect("bundled proxies parse"));
    rt.load_driver(Manifest::parse(LAMP).unwrap(), driver)
        .unwrap();
    rt
}

/// No `Poll interval` anywhere in this manifest, which is the point: before this, one failed
/// bind at startup meant the device was never asked again.
#[test]
fn a_device_that_could_not_answer_at_startup_is_asked_again() {
    let waking = Arc::new(Waking { binds: AtomicUsize::new(0), fails: 1 });
    let mut rt = runtime(waking.clone());
    let device = rt.add_device("test.lamp", "Landing").unwrap();
    let binding = rt.project.binding_of(device, 1).unwrap();

    // `add_device` does not bind; startup does, and this one refuses.
    let _ = rt.bind_all();
    assert!(
        rt.state_of(binding).is_none_or(|s| !s.contains_key("on")),
        "the refusing bind reported state anyway",
    );

    // Nothing is due yet — a retry every tick would hammer a bridge that is genuinely gone.
    assert!(rt.poll_due().is_empty(), "asked again immediately");
    assert_eq!(waking.binds.load(Ordering::SeqCst), 1);

    rt.retry_binds_now();
    let events = rt.poll_due();
    assert!(!events.is_empty(), "the second ask produced nothing");
    assert_eq!(
        rt.state_of(binding).and_then(|s| s.get("on").cloned()),
        Some(json!(true)),
        "it answered on the retry and the house did not hear it",
    );

    // And it stops: a device that has answered is not on the retry list any more.
    rt.retry_binds_now();
    rt.poll_due();
    assert_eq!(
        waking.binds.load(Ordering::SeqCst),
        2,
        "kept re-binding a device that had already answered",
    );
}

/// One that never comes back is backed off rather than asked forever at five-second intervals.
#[test]
fn something_genuinely_gone_is_not_asked_all_afternoon() {
    let waking = Arc::new(Waking { binds: AtomicUsize::new(0), fails: usize::MAX });
    let mut rt = runtime(waking.clone());
    rt.add_device("test.lamp", "Shed").unwrap();
    let _ = rt.bind_all();

    for _ in 0..4 {
        rt.retry_binds_now();
        rt.poll_due();
    }
    assert_eq!(waking.binds.load(Ordering::SeqCst), 5, "one bind plus four retries");

    // Each failure waits longer than the last, so by here the next attempt is minutes away
    // rather than seconds — nothing is due without winding the clock forward again.
    assert!(rt.poll_due().is_empty(), "retried without waiting");
}
