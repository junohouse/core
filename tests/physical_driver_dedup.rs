//! Two protocol routes to one controller stay one project device.

use driver_sdk::host::{Args, Candidate, DriverModule, HostCall, Instance};
use driver_sdk::proxy::ProxyRegistry;
use junod::driver::manifest::Manifest;
use junod::runtime::Runtime;
use serde_json::json;
use std::sync::Arc;

#[derive(Default)]
struct Panel;

impl DriverModule for Panel {
    fn on_command(
        &self,
        _instance: &mut Instance,
        _proxy: u32,
        _command: &str,
        _args: &Args,
    ) -> Vec<HostCall> {
        Vec::new()
    }
}

fn manifest(id: &str, secret: &str) -> Manifest {
    Manifest::parse(&format!(
        r#"
[driver]
id = "{id}"
name = "Panel"
manufacturer = "Test"
version = "1.0.0"
runtime = "builtin"

[[proxy]]
id = 1
type = "bridge"
primary = true

[[property]]
name = "Address"
type = "string"
required = true

[[property]]
name = "{secret}"
type = "password"
required = true
"#
    ))
    .unwrap()
}

fn candidate(secret: (&str, &str), priority: i64) -> Candidate {
    Candidate {
        label: "Alarm panel".into(),
        verified: "answered".into(),
        properties: [
            ("Address".into(), json!("192.168.1.163")),
            (secret.0.into(), json!(secret.1)),
            ("Hardware family".into(), json!("test-panel")),
            (
                "Hardware identity".into(),
                json!("test-panel:192.168.1.163"),
            ),
            ("Integration priority".into(), json!(priority)),
        ]
        .into(),
        ..Default::default()
    }
}

#[test]
fn richer_protocol_replaces_the_same_panel_without_duplicate_bindings() {
    let mut rt = Runtime::new(ProxyRegistry::bundled().unwrap());
    rt.load_driver(manifest("test.panel.basic", "Token"), Arc::new(Panel))
        .unwrap();
    rt.load_driver(
        manifest("test.panel.remote", "Client certificate"),
        Arc::new(Panel),
    )
    .unwrap();

    let basic = rt
        .adopt_under(
            &candidate(("Token", "token"), 10),
            "test.panel.basic",
            None,
            None,
            None,
        )
        .unwrap();
    let remote = rt
        .adopt_under(
            &candidate(("Client certificate", "certificate"), 20),
            "test.panel.remote",
            None,
            None,
            None,
        )
        .unwrap();

    assert_eq!(remote.device, basic.device);
    assert_eq!(rt.project.devices.len(), 1);
    assert_eq!(rt.project.bindings.len(), 1);
    let configured = rt.project.device(basic.device).unwrap();
    assert_eq!(configured.driver_id, "test.panel.remote");
    assert!(configured.properties.get("Token").is_none());
    assert_eq!(configured.properties["Client certificate"], "certificate");
}

#[test]
fn adding_the_lower_priority_route_afterwards_keeps_the_richer_one() {
    let mut rt = Runtime::new(ProxyRegistry::bundled().unwrap());
    rt.load_driver(manifest("test.panel.basic", "Token"), Arc::new(Panel))
        .unwrap();
    rt.load_driver(
        manifest("test.panel.remote", "Client certificate"),
        Arc::new(Panel),
    )
    .unwrap();
    let remote = rt
        .adopt_under(
            &candidate(("Client certificate", "certificate"), 20),
            "test.panel.remote",
            None,
            None,
            None,
        )
        .unwrap();
    let basic = rt
        .adopt_under(
            &candidate(("Token", "token"), 10),
            "test.panel.basic",
            None,
            None,
            None,
        )
        .unwrap();

    assert_eq!(basic.device, remote.device);
    assert_eq!(rt.project.devices.len(), 1);
    assert_eq!(
        rt.project.device(remote.device).unwrap().driver_id,
        "test.panel.remote"
    );
}
