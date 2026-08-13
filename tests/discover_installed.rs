//! What claims a thing somebody just found.
//!
//! The catalog is not the only thing that knows what a driver can drive. A house whose registry
//! is unreachable — no internet, or `driver.juno.house` serving something that is not an index —
//! has an empty catalog, and every sighting used to come back "No certified driver claims this
//! yet" with the driver for it installed and running. A sideloaded driver never appears in a
//! catalog at all, so it could never claim anything.

use driver_sdk::catalog::Index;
use driver_sdk::proxy::ProxyRegistry;
use junod::runtime::Runtime;

/// A driver that says it finds itself over mDNS.
const LISTENS: &str = r#"
[driver]
id = "test.finder"
name = "Finder (test)"
manufacturer = "Test"
version = "1.0.0"
runtime = "builtin"

[[proxy]]
id = 1
type = "bridge"
primary = true

[discovery]
mdns = ["_test-finder._tcp"]
"#;

struct Nothing;
impl driver_sdk::host::DriverModule for Nothing {
    fn on_command(
        &self,
        _i: &mut driver_sdk::host::Instance,
        _p: driver_sdk::LocalId,
        _c: &str,
        _a: &driver_sdk::host::Args,
    ) -> Vec<driver_sdk::host::HostCall> {
        Vec::new()
    }
}

fn rt() -> Runtime {
    let mut rt = Runtime::new(ProxyRegistry::bundled().expect("bundled proxies parse"));
    let m = junod::driver::manifest::Manifest::parse(LISTENS).expect("parses");
    rt.load_driver(m, std::sync::Arc::new(Nothing))
        .expect("loads");
    rt
}

/// The registry is empty — the offline case — and the driver is installed. It still claims it.
#[test]
fn an_installed_driver_claims_what_it_declared_with_no_catalog() {
    let rt = rt();
    let empty =
        Index::parse("{\"schema\":1,\"drivers\":[]}").expect("an empty catalog — the offline case");

    let raw = junod::discovery::survey::RawScan {
        mdns: vec![junod::discovery::mdns::Found {
            name: "thing._test-finder._tcp.local.".into(),
            service: "_test-finder._tcp".into(),
            address: "192.168.1.50".into(),
            port: 1234,
            txt: Default::default(),
        }],
        ..Default::default()
    };

    let seen = rt.describe_scan(&empty, raw);
    assert_eq!(seen.len(), 1);
    assert_eq!(
        seen[0].installed.as_deref(),
        Some("test.finder"),
        "the installed driver that declared this service should claim it",
    );
}

/// And something nobody declared is still unclaimed — the fix must not claim everything.
#[test]
fn a_service_no_installed_driver_declared_is_not_claimed() {
    let rt = rt();
    let empty =
        Index::parse("{\"schema\":1,\"drivers\":[]}").expect("an empty catalog — the offline case");

    let raw = junod::discovery::survey::RawScan {
        mdns: vec![junod::discovery::mdns::Found {
            name: "other._someone-else._tcp.local.".into(),
            service: "_someone-else._tcp".into(),
            address: "192.168.1.51".into(),
            port: 80,
            txt: Default::default(),
        }],
        ..Default::default()
    };

    let seen = rt.describe_scan(&empty, raw);
    assert_eq!(seen.len(), 1);
    assert_eq!(
        seen[0].installed, None,
        "nothing declared this, so nothing claims it"
    );
}
