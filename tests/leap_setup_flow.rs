//! End-to-end proof that the packaged LEAP driver actually loads and its pairing wizard
//! starts correctly — everything up to the point a real bridge is needed. Can't reach a real
//! bridge from CI, so the network legs (pairing, listing) are covered separately by the
//! `leap://`/`leaps://` round-trip tests in `core/src/io.rs`.

mod common;

use driver_sdk::proxy::ProxyRegistry;
use junod::driver::host::SetupStep;
use junod::runtime::Runtime;

fn rt_with_leap_driver() -> Runtime {
    let mut rt = Runtime::new(ProxyRegistry::bundled().expect("bundled proxies parse"));
    let dist = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../dist");
    let (loaded, failed) = rt.install_dir(&dist, "package");
    assert!(failed.is_empty(), "packages failed to load: {failed:?}");
    assert!(
        loaded.iter().any(|id| id == "lutron.caseta.leap_bridge"),
        "leap bridge did not load: {loaded:?}"
    );
    assert!(
        rt.driver_loaded("lutron.caseta.leap_dimmer"),
        "the dimmer manifest packaged alongside the bridge did not load"
    );
    rt
}

#[test]
fn pairing_asks_for_an_address_before_anything_else() {
    let mut rt = rt_with_leap_driver();
    // `setup_start_with(..., Null)` rather than `setup_start`: the latter kicks off a real
    // mDNS scan, and this test wants the no-candidates-found branch deterministically rather
    // than depending on whatever happens to be on whichever LAN runs it.
    let session = rt
        .setup_start_with("lutron.caseta.leap_bridge", serde_json::Value::Null)
        .unwrap();
    match session.step {
        SetupStep::Form { fields, .. } => {
            assert_eq!(fields.len(), 1);
            assert_eq!(fields[0].name, "Bridge address");
        }
        other => panic!("expected a Form asking for the bridge's address, got {other:?}"),
    }
}

#[test]
fn an_address_moves_to_a_button_press_prompt() {
    let mut rt = rt_with_leap_driver();
    let session = rt
        .setup_start_with("lutron.caseta.leap_bridge", serde_json::Value::Null)
        .unwrap();
    let session = rt
        .setup_advance(
            session,
            &common::args(&[("Bridge address", "10.0.0.5".into())]),
        )
        .unwrap();
    match session.step {
        SetupStep::Instruct { body, .. } => {
            assert!(body.to_lowercase().contains("button"), "{body}");
        }
        other => panic!("expected an Instruct to press the bridge's button, got {other:?}"),
    }
}

#[test]
fn a_single_mdns_candidate_skips_the_form() {
    let mut rt = rt_with_leap_driver();
    // Seeded exactly the way `setup_start`'s real mDNS scan would seed it — a deterministic
    // stand-in for whatever happens to answer on the LAN running this test.
    let seed = serde_json::json!({
        "mdns_candidates": [{ "name": "Lutron Status._lutron._tcp.local.", "address": "10.0.0.102" }]
    });
    let session = rt
        .setup_start_with("lutron.caseta.leap_bridge", seed)
        .unwrap();
    match session.step {
        SetupStep::Instruct { .. } => {}
        other => panic!("a lone mDNS candidate should skip straight to pairing, got {other:?}"),
    }
    assert_eq!(
        session.state.get("address").and_then(|v| v.as_str()),
        Some("10.0.0.102")
    );
}

#[test]
fn a_dimmer_cannot_be_set_up_on_its_own() {
    let mut rt = rt_with_leap_driver();
    // A dimmer lives behind a bridge and is only ever found by browsing one — starting its
    // own flow directly must not pretend to find hardware that was never looked for.
    let session = rt.setup_start("lutron.caseta.leap_dimmer").unwrap();
    match session.step {
        SetupStep::Done { devices } => assert!(devices.is_empty()),
        other => panic!("expected an empty Done, got {other:?}"),
    }
}
