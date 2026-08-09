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

/// The driver stopped carrying a crypto stack and started asking core for one, so what used to
/// be its own four lines is now a contract between two repositories — the kind of seam that
/// looks fine because the flow still reaches the right screen while the thing being handed over
/// is empty. `SetupStep::MakeIdentity` is `Fetch`'s shape: the driver never sees a step it did
/// not ask for, and the installer never sees this one at all.
///
/// So this asserts the payload, not the screen: after the button-press prompt the flow is
/// holding a real private key and a real signing request, both of which the bridge is about to
/// be shown. Break `make_identity` and the two tests either side of this one fail too, but they
/// fail on the step — this one names what actually went missing.
#[test]
fn the_controller_hands_the_driver_a_real_pairing_identity() {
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

    let pem = |key: &str| {
        session
            .state
            .get(key)
            .and_then(|v| v.as_str())
            .unwrap_or_else(|| panic!("the flow is holding no `{key}`: {}", session.state))
            .to_string()
    };
    let (key_pem, csr_pem) = (pem("key_pem"), pem("csr_pem"));

    assert!(
        key_pem.starts_with("-----BEGIN PRIVATE KEY-----")
            && key_pem.trim_end().ends_with("-----END PRIVATE KEY-----"),
        "not a PEM private key: {}",
        &key_pem[..key_pem.len().min(60)]
    );
    assert!(
        csr_pem.starts_with("-----BEGIN CERTIFICATE REQUEST-----")
            && csr_pem
                .trim_end()
                .ends_with("-----END CERTIFICATE REQUEST-----"),
        "not a PEM signing request: {}",
        &csr_pem[..csr_pem.len().min(60)]
    );

    // A constant baked into either side would satisfy everything above. Two flows must not
    // hand out the same key — the certificate is this installation's identity to the bridge.
    let second = rt
        .setup_start_with("lutron.caseta.leap_bridge", serde_json::Value::Null)
        .unwrap();
    let second = rt
        .setup_advance(
            second,
            &common::args(&[("Bridge address", "10.0.0.5".into())]),
        )
        .unwrap();
    assert_ne!(
        second.state.get("key_pem").and_then(|v| v.as_str()),
        Some(key_pem.as_str()),
        "two installations were given the same private key"
    );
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
        SetupStep::Done { devices, .. } => assert!(devices.is_empty()),
        other => panic!("expected an empty Done, got {other:?}"),
    }
}
