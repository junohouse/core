//! Driver manifests: what a package declares, and what core refuses to install.

use junod::driver::manifest::ControlKind;
use junod::driver::manifest::Manifest;
use junod::proxy::ProxyRegistry;

fn registry() -> ProxyRegistry {
    ProxyRegistry::bundled().unwrap()
}

const FIREPLACE: &str = r#"
[driver]
id = "generic.fireplace.relay"
name = "Fireplace (relay)"
version = "1.0.0"
runtime = "declarative"

[[proxy]]
id = 1
type = "switch"

[[control]]
id = 1
kind = "relay"
name = "Fireplace valve"
required = true
"#;

#[test]
fn a_real_manifest_validates() {
    let m = Manifest::parse(FIREPLACE).unwrap();
    assert!(m.validate(&registry()).is_empty());
    assert_eq!(m.primary_proxy(), Some(1));
    assert_eq!(m.control.len(), 1);
    assert_eq!(m.control[0].kind.provider_proxy(), "relay");
}

#[test]
fn control_kinds_map_to_provider_proxies_that_exist() {
    let reg = registry();
    for kind in [
        ControlKind::Relay,
        ControlKind::Contact,
        ControlKind::IrOut,
        ControlKind::Serial,
    ] {
        assert!(
            reg.get(kind.provider_proxy()).is_some(),
            "{kind:?} maps to `{}`, which is not a shipped proxy",
            kind.provider_proxy()
        );
    }
}

#[test]
fn manifest_errors_are_collected_not_short_circuited() {
    let m = Manifest::parse(
        r#"
[driver]
id = "bad"
name = "Bad"
version = "0.1.0"
runtime = "wasm"

[[proxy]]
id = 1
type = "light"
capabilities = { dimmer = true, wobbly = true }

[[proxy]]
id = 1
type = "nonexistent"

[[connection]]
id = 9
proxy = 77
dir = "consumer"
class = "HDMI"
name = "In"

[[control]]
id = 3
kind = "relay"
name = "A"
proxy = 88
"#,
    )
    .unwrap();
    let errs = m.validate(&registry());
    // duplicate proxy id, unknown capability, unknown type, bad connection proxy,
    // bad control proxy.
    assert_eq!(errs.len(), 5, "{errs:#?}");
}

#[test]
fn resolution_narrows_to_declared_capabilities() {
    let m = Manifest::parse(
        r#"
[driver]
id = "x.dimmer"
name = "Dimmer"
version = "1.0.0"
runtime = "wasm"

[[proxy]]
id = 1
type = "light"
capabilities = { dimmer = true }
"#,
    )
    .unwrap();
    let resolved = m.resolve_all(&registry()).unwrap();
    let light = &resolved[&1];
    assert!(light.supports("set_level"));
    assert!(!light.supports("set_color"), "colour was never declared");
}

#[test]
fn a_multi_port_provider_declares_one_proxy_per_port() {
    // The rule that lets an automation trigger on relay 6 alone.
    let mut src = String::from(
        "[driver]\nid = \"acme.relay8\"\nname = \"Relay Board\"\nversion = \"1.0.0\"\n\
         runtime = \"wasm\"\n",
    );
    for i in 1..=8 {
        src.push_str(&format!("\n[[proxy]]\nid = {i}\ntype = \"relay\"\n"));
    }
    let m = Manifest::parse(&src).unwrap();
    assert!(m.validate(&registry()).is_empty());
    assert_eq!(m.proxy.len(), 8);
}

#[test]
fn unknown_manifest_fields_are_rejected_rather_than_ignored() {
    // A typo'd key must not be silently dropped — that is a driver that half works.
    let bad = Manifest::parse(
        r#"
[driver]
id = "x"
name = "X"
version = "1.0.0"
runtime = "wasm"
runtimee = "wasm"
"#,
    );
    assert!(bad.is_err());
}
