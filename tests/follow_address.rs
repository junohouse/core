//! A device keeps working when DHCP moves it.

mod common;

use common::*;
use junod::discovery::survey::Sighting;
use serde_json::json;

fn seen(address: &str, bridgeid: &str) -> Sighting {
    Sighting {
        name: "Hue Bridge - 6010C6".into(),
        address: address.into(),
        via: "mdns".into(),
        service: "_hue._tcp".into(),
        port: 443,
        installed: Some("signify.hue.bridge".into()),
        candidates: Vec::new(),
        announced: [("bridgeid".to_string(), bridgeid.to_string())]
            .into_iter()
            .collect(),
        ..Default::default()
    }
}

/// The whole point: a bridge answers on a lease, the router hands it a different one, and the
/// house keeps working. Storing the address as though it were the bridge's identity is why the
/// usual advice is to go and set a reservation for every device — the controller's job, done by
/// hand.
#[test]
fn a_device_that_moves_is_followed() {
    let mut hall = Hall::build(0);
    let bridge = hall.add_bridge_at("Hue Bridge", "192.168.1.174:443");
    let rt = &mut hall.rt;

    // Answering where it is expected: learn what it calls itself.
    assert!(
        rt.follow_addresses(&[seen("192.168.1.174", "001788fffe6010c6")])
            .is_empty()
    );
    assert_eq!(
        rt.project
            .device(bridge)
            .and_then(|d| d.found_as.clone())
            .as_deref(),
        Some("bridgeid:001788fffe6010c6"),
    );

    // The router reboots and hands it a different lease. Same bridge, saying the same thing.
    let moved = rt.follow_addresses(&[seen("192.168.1.190", "001788fffe6010c6")]);
    assert_eq!(moved.len(), 1, "it should have been followed");
    assert_eq!(
        rt.project
            .device(bridge)
            .and_then(|d| d.properties.get("Address").cloned()),
        Some(json!("192.168.1.190:443")),
        "the port is ours, not the lease's — rewriting the whole value would drop it",
    );
}

/// A different device at the address is not the same device. Following on address alone would
/// point a Hue driver at whatever DHCP handed the old number to.
#[test]
fn a_stranger_at_the_old_address_is_not_followed() {
    let mut hall = Hall::build(0);
    let bridge = hall.add_bridge_at("Hue Bridge", "192.168.1.174:443");
    let rt = &mut hall.rt;
    rt.follow_addresses(&[seen("192.168.1.174", "001788fffe6010c6")]);

    // Gone, and something else is announcing itself elsewhere.
    let other = seen("192.168.1.190", "somebody-elses-bridge");
    assert!(rt.follow_addresses(&[other]).is_empty());
    assert_eq!(
        rt.project
            .device(bridge)
            .and_then(|d| d.properties.get("Address").cloned()),
        Some(json!("192.168.1.174:443")),
        "left alone: nothing it recognises has answered",
    );
}

/// Nothing durable was ever announced, so there is nothing to follow it by. This is the
/// behaviour everything had before, and it has to stay safe.
#[test]
fn a_device_with_no_identity_is_left_alone() {
    let mut hall = Hall::build(0);
    let bridge = hall.add_bridge_at("Hue Bridge", "192.168.1.174:443");
    let rt = &mut hall.rt;

    let mut anonymous = seen("192.168.1.174", "");
    anonymous.announced.clear();
    anonymous.name = "192.168.1.174".into(); // a name that is only the address
    assert!(rt.follow_addresses(&[anonymous]).is_empty());
    assert_eq!(
        rt.project.device(bridge).and_then(|d| d.found_as.clone()),
        None
    );
}
