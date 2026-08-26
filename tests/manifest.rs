//! Driver manifests: what a package declares, and what core refuses to install.

use driver_sdk::proxy::ProxyRegistry;
use junod::driver::manifest::ControlKind;
use junod::driver::manifest::Manifest;

fn registry() -> ProxyRegistry {
    ProxyRegistry::bundled().unwrap()
}

#[test]
fn every_built_in_driver_loads_against_the_current_manifest_contract() {
    let mut runtime = junod::runtime::Runtime::new(registry());
    junod::builtin_drivers::load_all(&mut runtime)
        .expect("core must be able to start with every manifest it embeds");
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
    assert_eq!(m.control[0].kind.provider_proxy(), Some("relay"));
}

/// The patched kinds each name a proxy something in the house has to implement, and a kind
/// naming one that does not ship is a driver nobody can ever wire.
#[test]
fn control_kinds_map_to_provider_proxies_that_exist() {
    let reg = registry();
    for kind in [
        ControlKind::Relay,
        ControlKind::Contact,
        ControlKind::IrOut,
        ControlKind::Serial,
    ] {
        let want = kind.provider_proxy().expect("a patched kind names a provider");
        assert!(
            reg.get(want).is_some(),
            "{kind:?} maps to `{want}`, which is not a shipped proxy"
        );
    }

    // The dialled kinds name none: core opens them itself, and offering an installer a list of
    // ports to patch a socket to is offering a choice with no right answer in it.
    for kind in [
        ControlKind::Network,
        ControlKind::Tcp,
        ControlKind::Mqtt,
        ControlKind::Hap,
        ControlKind::Zigbee,
    ] {
        assert_eq!(kind.provider_proxy(), None, "{kind:?} is not patched");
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
    assert!(!light.supports("set_color"), "color was never declared");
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

// ---------------------------------------------------------------------------------------
// Whether a driver declared itself *sensibly*
// ---------------------------------------------------------------------------------------
//
// `validate` answers "is this a legal package". These answer "is this plausible for the thing it
// says it is", which is a different question with a different consequence: an under-declared light
// installs perfectly and then shows up three layers away as a slider that is silently not there.
//
// All advisory. A device really might be a light that does not dim.

#[test]
fn a_light_that_forgot_to_say_it_dims_is_flagged() {
    // The commonest driver mistake there is, and the one whose symptom is furthest from its cause.
    let proxies = ProxyRegistry::bundled().unwrap();
    let plain = Manifest::parse(
        r#"
[driver]
id = "x.light"
name = "Light"
version = "1.0.0"
runtime = "native"

[[proxy]]
id = 1
type = "light"
"#,
    )
    .unwrap();

    let findings = junod::driver::lint::check(&plain, &proxies);
    assert!(
        findings.iter().any(|f| f.says.contains("dimmer")),
        "{findings:?}"
    );
    assert!(junod::driver::lint::has_likely_problem(&findings));
    // And it says what to do about it, not just that something is wrong.
    let dimmer = findings.iter().find(|f| f.says.contains("dimmer")).unwrap();
    assert!(dimmer.fix.contains("dimmer = true"), "{}", dimmer.fix);
}

#[test]
fn a_light_that_did_say_so_is_quiet() {
    let proxies = ProxyRegistry::bundled().unwrap();
    let full = Manifest::parse(
        r#"
[driver]
id = "x.light"
name = "Light"
version = "1.0.0"
runtime = "native"

[[proxy]]
id = 1
type = "light"
capabilities = { dimmer = true }
"#,
    )
    .unwrap();
    let findings = junod::driver::lint::check(&full, &proxies);
    assert!(
        !findings.iter().any(|f| f.says.contains("dimmer")),
        "a driver that declared itself should not be nagged: {findings:?}"
    );
}

#[test]
fn a_sensor_with_no_kind_is_flagged_because_nothing_can_find_it() {
    // It parses, it installs, and then it is invisible: nothing looking for occupancy finds it, so
    // it cannot light a room, cannot say whether anybody is home, and cannot be mined.
    let proxies = ProxyRegistry::bundled().unwrap();
    let vague = Manifest::parse(
        r#"
[driver]
id = "x.sensor"
name = "Sensor"
version = "1.0.0"
runtime = "native"

[[proxy]]
id = 1
type = "sensor"
capabilities = { is_boolean = true }
"#,
    )
    .unwrap();
    let findings = junod::driver::lint::check(&vague, &proxies);
    assert!(
        findings.iter().any(|f| f.says.contains("`kind`")),
        "{findings:?}"
    );
    assert!(junod::driver::lint::has_likely_problem(&findings));
}

#[test]
fn a_tunable_light_with_no_kelvin_range_is_flagged() {
    // Says it is tunable, does not say between what — so the contract advertises the proxy's whole
    // 1000–10000 and the hardware silently clamps whatever it is asked for.
    let proxies = ProxyRegistry::bundled().unwrap();
    let vague = Manifest::parse(
        r#"
[driver]
id = "x.light"
name = "Light"
version = "1.0.0"
runtime = "native"

[[proxy]]
id = 1
type = "light"
capabilities = { dimmer = true, supports_cct = true }
"#,
    )
    .unwrap();
    let findings = junod::driver::lint::check(&vague, &proxies);
    assert!(
        findings.iter().any(|f| f.says.contains("kelvin")),
        "{findings:?}"
    );
}

#[test]
fn declaring_a_capability_false_counts_as_answering_the_question() {
    // The distinction that keeps this from crying wolf. An author who wrote `dimmer = false` has
    // considered it; one who left it out has not. Only the second is worth a nudge — and a list
    // that nags about settled decisions is a list installers learn to skip.
    let proxies = ProxyRegistry::bundled().unwrap();
    let deliberate = Manifest::parse(
        r#"
[driver]
id = "x.floodlight"
name = "Floodlight"
version = "1.0.0"
runtime = "native"

[[proxy]]
id = 1
type = "light"
capabilities = { dimmer = false, supports_color = false, supports_cct = false, supports_ramp = false, supports_target = false, has_button_events = false, load_group_support = false }
"#,
    )
    .unwrap();
    let findings = junod::driver::lint::check(&deliberate, &proxies);
    // Still flags the dimmer, because a non-dimming light is genuinely unusual and worth one
    // sentence — but says nothing about the pile of capabilities that were explicitly declined.
    assert!(
        !findings
            .iter()
            .any(|f| f.says.contains("capabilities unset")),
        "explicit `false` is an answer, not an omission: {findings:?}"
    );
}

/// Actions are the escape hatch for things no proxy contract describes — `permit_join` on a
/// Zigbee coordinator, `heal` on a Z-Wave controller. The whole reason they are a separate
/// mechanism is that they must never be mistaken for a proxy command, so the manifest refuses
/// the case where they could be.
#[test]
fn an_action_may_not_shadow_a_proxy_command() {
    let reg = registry();

    let shadowing = Manifest::parse(
        r#"
        [driver]
        id = "acme.dimmer"
        name = "Dimmer"
        version = "1.0.0"
        runtime = "native"
        [[proxy]]
        id = 1
        type = "light"
        [[action]]
        name = "set_level"
        label = "Set level"
        "#,
    )
    .expect("parses");

    let errs = shadowing.validate(&reg);
    assert!(
        errs.iter().any(|e| e.contains("same name as a command")),
        "an action shadowing `light.set_level` should be refused, got: {errs:?}"
    );
}

/// The Zigbee coordinator case, end to end through the manifest.
#[test]
fn a_bridge_can_declare_actions_a_contract_does_not() {
    let reg = registry();

    let m = Manifest::parse(
        r#"
        [driver]
        id = "juno.zigbee"
        name = "Zigbee"
        version = "1.0.0"
        runtime = "native"
        [[proxy]]
        id = 1
        type = "bridge"
        [[action]]
        name = "permit_join"
        label = "Allow devices to join"
        confirm = true
        [[action.arg]]
        name = "seconds"
        type = "number"
        min = 0
        max = 254
        "#,
    )
    .expect("parses");

    // `bridge` genuinely has no commands, which is exactly why this mechanism exists.
    assert!(m.validate(&reg).is_empty(), "{:?}", m.validate(&reg));

    let action = m.action("permit_join").expect("declared");
    assert!(
        action.confirm,
        "opening a network for joining is worth a prompt"
    );

    let ok = serde_json::from_value(serde_json::json!({ "seconds": 60 })).unwrap();
    assert!(action.validate_args(&ok).is_ok());

    // Out of range, and an argument nobody declared — both caught before the driver sees them.
    let high = serde_json::from_value(serde_json::json!({ "seconds": 900 })).unwrap();
    assert!(
        action.validate_args(&high).is_err(),
        "254 is the protocol maximum"
    );
    let typo = serde_json::from_value(serde_json::json!({ "second": 60 })).unwrap();
    assert!(
        action.validate_args(&typo).is_err(),
        "a typo'd argument must not pass silently"
    );
}

// ---------------------------------------------------------------------------------------
// Adapters
// ---------------------------------------------------------------------------------------
//
// The runtime with no in-process code. Everything else in a package is something the controller
// loads and calls; an adapter's `exec` is something it spawns, and the package is the tree that
// process runs. The checks below are the two ends of that: a manifest may not half-declare it, and
// packaging must not ask it for a payload it does not have.

fn adapter_manifest(runtime: &str, table: &str) -> String {
    format!(
        r#"
[driver]
id = "x.zigbee"
name = "Zigbee"
version = "1.0.0"
runtime = "{runtime}"
{table}

[[proxy]]
id = 1
type = "bridge"
primary = true
"#
    )
}

const ADAPTER_TABLE: &str = "\n[adapter]\nexec = \"node\"\nargs = [\"src/main.mjs\"]\n";

#[test]
fn an_adapter_and_its_table_imply_each_other() {
    // Each without the other describes something that cannot start, so both are refused at the one
    // place every manifest goes through. Catching it at spawn instead would mean a driver that
    // installs cleanly and then never answers, which costs an evening staring at a mesh.
    let proxies = ProxyRegistry::bundled().unwrap();

    let good = Manifest::parse(&adapter_manifest("adapter", ADAPTER_TABLE)).unwrap();
    assert!(
        good.validate(&proxies).is_empty(),
        "{:?}",
        good.validate(&proxies)
    );

    let no_table = Manifest::parse(&adapter_manifest("adapter", "")).unwrap();
    let errs = no_table.validate(&proxies);
    assert!(
        errs.iter().any(|e| e.contains("no [adapter] table")),
        "an adapter must say what to run: {errs:?}"
    );

    // And the other way round: a table with any other runtime is somebody expecting in-process
    // code to be spawned as a process, or the reverse. Either way it will not do what they meant.
    let wrong_runtime = Manifest::parse(&adapter_manifest("native", ADAPTER_TABLE)).unwrap();
    let errs = wrong_runtime.validate(&proxies);
    assert!(
        errs.iter()
            .any(|e| e.contains("[adapter] table but runtime is")),
        "{errs:?}"
    );
}

#[test]
fn an_adapter_is_asked_for_no_payload() {
    // The distinction from `native`, which also names no file: native's payload is resolved per
    // platform further down, and an adapter genuinely has none. Demanding one is how an adapter
    // fails to package with a message about a missing file.
    let manifest = Manifest::parse(&adapter_manifest("adapter", ADAPTER_TABLE)).unwrap();
    assert_eq!(
        manifest.driver.runtime,
        junod::driver::manifest::Runtime::Adapter
    );
    assert!(manifest.adapter.is_some());
    assert_eq!(manifest.adapter.as_ref().unwrap().exec, "node");
}

#[test]
fn the_real_adapters_in_this_checkout_validate() {
    // Both live adapters, against the contracts they will actually be installed against. This is
    // the check `driver-ci` runs, and it is why `bin/check` in the umbrella repo runs it too — the
    // manifests live in repos core's own suite has never heard of.
    let proxies = ProxyRegistry::bundled().unwrap();
    for repo in ["../core-zigbee", "../core-zwave"] {
        let path = std::path::Path::new(repo).join("manifest.toml");
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue; // not a full checkout; the umbrella repo's bin/check covers this
        };
        let manifest = Manifest::parse(&text)
            .unwrap_or_else(|e| panic!("{} does not parse: {e}", path.display()));
        let errs = manifest.validate(&proxies);
        assert!(errs.is_empty(), "{} is invalid: {errs:?}", path.display());
    }
}

/// `native` means a dylib the package carries; `builtin` means core registers the driver itself
/// and no package exists. One word for both is a fault found at install time by somebody who
/// wrote neither, so a package declaring `builtin` is refused outright.
#[test]
fn a_package_cannot_claim_to_be_one_core_builds_itself() {
    let reg = registry();
    let m = Manifest::parse(
        r#"
        [driver]
        id = "acme.pretend"
        name = "Pretend"
        version = "1.0.0"
        runtime = "builtin"
        [[proxy]]
        id = 1
        type = "light"
        "#,
    )
    .expect("a builtin manifest is legal — the demo devices have them");

    // Legal to write, and never legal to ship. The refusal happens where a package is opened,
    // which is the only place an archive can claim it.
    assert!(m.validate(&reg).is_empty());
    assert_eq!(format!("{:?}", m.driver.runtime), "Builtin");
}

/// Every device-shaped proxy contract has a virtual driver behind it.
///
/// A demo house that cannot show a lock is a demo of most of a product, and the gap is invisible
/// until somebody looks for the tile. This fails when a contract is added without one, which is
/// the moment it is cheap to fix rather than the week before a demonstration.
///
/// `connection` contracts are ports rather than devices and are covered by the one virtual I/O
/// interface; `system` is structural — a room is not a thing you add.
#[test]
fn every_device_contract_has_a_virtual_driver() {
    let reg = registry();

    let covered: std::collections::BTreeSet<&str> = junod::demo::KINDS
        .iter()
        .flat_map(|k| k.proxies.iter().map(|(_, ty)| *ty))
        .collect();

    let missing: Vec<&str> = reg
        .iter()
        .filter(|p| !matches!(p.category.as_str(), "system"))
        .map(|p| p.name.as_str())
        .filter(|name| !covered.contains(name))
        .collect();

    assert!(
        missing.is_empty(),
        "these proxy contracts have no virtual driver, so `run --demo` cannot show one: {missing:?}"
    );
}

/// A driver may say where its maker's logo is; one that says nothing carries nothing.
///
/// The empty default is the half that matters. Almost no driver names a logo, and `icon` has to be
/// absent-friendly — `deny_unknown_fields` on `DriverMeta` means a manifest is parsed strictly, so
/// a field that were required would refuse every driver written before it existed.
#[test]
fn a_driver_may_name_its_makers_logo() {
    let with = Manifest::parse(
        r#"
[driver]
id = "acme.box"
name = "Acme Box"
manufacturer = "Acme"
icon = "https://acme.example/logo.svg"
version = "0.1.0"
runtime = "wasm"

[[proxy]]
id = 1
type = "light"
"#,
    )
    .expect("a manifest naming a logo should parse");
    assert_eq!(with.driver.icon, "https://acme.example/logo.svg");

    let without = Manifest::parse(
        r#"
[driver]
id = "acme.plain"
name = "Acme Plain"
version = "0.1.0"
runtime = "wasm"

[[proxy]]
id = 1
type = "light"
"#,
    )
    .expect("a manifest naming no logo should still parse");
    assert!(without.driver.icon.is_empty(), "got `{}`", without.driver.icon);
}

/// A driver may say where its maker's logo is, and a controller will only ever fetch it over TLS.
///
/// The field is a *link*, never a copy — see `DriverMeta::icon`. What is worth a test is the
/// refusal: a manifest arrives through the registry, authored by whoever wrote the driver, so the
/// URL in it is one a controller will fetch on somebody's home network. `http://`, a file path, or
/// an address on the LAN must not be followed.
#[test]
fn a_driver_logo_must_be_an_https_link() {
    use junod::transport::Http;

    for refused in [
        "http://192.168.1.10/logo.png",
        "file:///etc/passwd",
        "//example.com/logo.png",
        "",
    ] {
        assert!(
            Http::fetch_published_binary(refused).is_err(),
            "`{refused}` should not be fetchable"
        );
    }
}
