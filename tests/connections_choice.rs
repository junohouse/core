//! Which way in a device uses, and what a combo port is.
//!
//! Both are facts about a *unit* rather than about its driver: a Qolsys panel answers the
//! security protocol or the automation protocol depending on how a dealer configured it, and a
//! 3.5 mm jack is an emitter or a serial lead depending on what somebody plugged into it.
//! Nothing electrical decides either, so both are recorded rather than inferred.

use driver_sdk::proxy::ProxyRegistry;
use junod::runtime::Runtime;
use std::io::Write;

const PANEL: &str = r#"
[driver]
id = "test.panel"
name = "Panel"
version = "1.0.0"
runtime = "declarative"

[[proxy]]
id = 1
type = "security_partition"
primary = true

[[control]]
id = 1
kind = "tcp"
name = "Security protocol"
port = 12345

[[control]]
id = 2
kind = "mqtt"
name = "Automation protocol"
port = 8883
tls = true

[[property]]
name = "Address"
type = "string"
"#;

const RACK: &str = r#"
[driver]
id = "test.rack"
name = "Rack"
version = "1.0.0"
runtime = "declarative"

[[proxy]]
id = 1
type = "ir_out"
alternates = ["serial_port"]
name = "Port 1"

[[proxy]]
id = 2
type = "relay"
name = "Relay 1"
"#;

const PROJECTOR: &str = r#"
[driver]
id = "test.projector"
name = "Projector"
version = "1.0.0"
runtime = "declarative"

[[proxy]]
id = 1
type = "tv"
primary = true

[[control]]
id = 1
kind = "ir_out"
name = "IR Emitter"
"#;

/// A controller holding exactly these drivers, installed the way a real one is — packed into an
/// archive and read back, so each manifest goes through the same validation a shipped package
/// does rather than a shortcut this test invented.
fn rt_with(manifests: &[&str]) -> Runtime {
    // Unique per call, not per process: these tests run in parallel and staged into the same
    // filenames, so each was reading an archive another was still writing.
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "juno-conn-{}-{}",
        std::process::id(),
        N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let mut rt = Runtime::new(ProxyRegistry::bundled().expect("bundled proxies parse"));
    rt.set_plugin_dir(dir.join("plugins"));

    std::fs::create_dir_all(&dir).expect("staging");
    for (i, src) in manifests.iter().enumerate() {
        let path = dir.join(format!("fixture{i}.junodrv"));
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).expect("create"));
        for (name, bytes) in [
            ("manifest.toml", src.as_bytes()),
            ("commands.toml", b"# no commands; these fixtures are about wiring\n" as &[u8]),
        ] {
            zip.start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.finish().unwrap();
        rt.install_package(&path, "test")
            .expect("fixture driver installs");
    }
    rt
}

/// A driver offering two ways in is asked about; the answer is the device's, not the driver's.
#[test]
fn a_device_remembers_which_way_in_it_uses() {
    let mut rt = rt_with(&[PANEL]);
    let a = rt.add_device("test.panel", "Front panel").expect("adds");
    let b = rt.add_device("test.panel", "Guest panel").expect("adds");

    // Nobody has said yet, and there are two — so there is no answer to fall back on. That is
    // the honest result: guessing would dial one of two ports and be wrong half the time.
    assert!(rt.connection_of(a).is_none());

    rt.set_connection(a, 1).expect("the security protocol is one it declares");
    rt.set_connection(b, 2).expect("and the automation protocol is the other");

    assert_eq!(rt.connection_of(a).map(|c| c.port), Some(Some(12345)));
    assert_eq!(rt.connection_of(b).map(|c| c.port), Some(Some(8883)));

    // One driver, two panels, two different sockets — which is the whole point.
    assert_ne!(
        rt.connection_of(a).map(|c| c.id),
        rt.connection_of(b).map(|c| c.id)
    );

    // An id the driver does not declare is refused rather than stored: a device pointing at
    // nothing reads exactly like one that was never asked, and quietly dials nothing.
    assert!(rt.set_connection(a, 7).is_err());
    assert_eq!(rt.connection_of(a).map(|c| c.id), Some(1));
}

/// One connection needs no asking, and never did.
#[test]
fn one_way_in_needs_no_answer() {
    let mut rt = rt_with(&[PROJECTOR]);
    let d = rt.add_device("test.projector", "Cinema").expect("adds");
    // Never set, and still exact: a driver with one connection has nothing to choose between.
    assert_eq!(rt.connection_of(d).map(|c| c.name.as_str()), Some("IR Emitter"));
}

/// A combo port is what it declared or one of its alternates, and nothing else.
#[test]
fn a_combo_port_switches_only_within_its_own_set() {
    let mut rt = rt_with(&[RACK]);
    let rack = rt.add_device("test.rack", "Rack").expect("adds");
    let port = rt
        .project
        .bindings_of(rack)
        .find(|b| b.local == 1)
        .expect("the combo jack")
        .id;
    let relay = rt
        .project
        .bindings_of(rack)
        .find(|b| b.local == 2)
        .expect("the relay")
        .id;

    assert!(rt.set_binding_type(port, "serial_port").is_ok());
    assert_eq!(
        rt.project.binding(port).map(|b| b.proxy_type.as_str()),
        Some("serial_port")
    );
    assert!(rt.set_binding_type(port, "ir_out").is_ok(), "and back again");

    // A contract this jack never offered. Nothing physical stops it, which is exactly why the
    // manifest's set has to.
    assert!(rt.set_binding_type(port, "relay").is_err());
    // And a port that is only one thing has no set to switch inside.
    assert!(rt.set_binding_type(relay, "ir_out").is_err());
}

/// Switching a wired port is refused, and the refusal says what to unplug.
///
/// Cutting the cable instead would be a room whose television stops responding for no reason
/// anybody can see — the same destruction, done silently.
#[test]
fn a_wired_port_will_not_change_under_the_cable() {
    let mut rt = rt_with(&[RACK, PROJECTOR]);
    let rack = rt.add_device("test.rack", "Rack").expect("adds");
    let projector = rt.add_device("test.projector", "Cinema").expect("adds");
    let port = rt
        .project
        .bindings_of(rack)
        .find(|b| b.local == 1)
        .expect("the combo jack")
        .id;

    rt.wire(projector, 1, port).expect("the emitter patches to the jack");

    let err = rt
        .set_binding_type(port, "serial_port")
        .expect_err("a wired port does not change under the cable");
    assert!(err.contains("Cinema"), "it names the device: {err}");
    assert!(err.contains("IR Emitter"), "and the cable to unplug: {err}");
    assert_eq!(
        rt.project.binding(port).map(|b| b.proxy_type.as_str()),
        Some("ir_out"),
        "and nothing changed"
    );
}

const TAGGED: &str = r#"
[driver]
id = "test.tagged"
name = "Tagged"
version = "1.0.0"
runtime = "declarative"

[[proxy]]
id = 1
type = "bridge"
primary = true

[[control]]
id = 1
kind = "tcp"
name = "Security protocol"
port = 12345

[[control]]
id = 2
kind = "mqtt"
name = "Automation protocol"
port = 8883
tls = true

[[property]]
name = "Address"
type = "string"
required = true

[[property]]
name = "Token"
type = "password"
required = true
connection = 1

[[property]]
name = "Client certificate"
type = "password"
required = true
connection = 2
"#;

/// A field that belongs to the other way in is not shown, and not counted as unfinished.
///
/// Both halves matter. Five fields of which two are dead, with no way to tell which, is the
/// same bug as a slider that does nothing — and a panel flagged as needing a certificate it
/// will never present hangs a warning off the tree that nobody can ever clear.
#[test]
fn a_property_belongs_to_the_way_in_that_needs_it() {
    let mut rt = rt_with(&[TAGGED]);
    let d = rt.add_device("test.tagged", "Panel").expect("adds");
    let manifest = rt.manifest_of(d).expect("its manifest").clone();

    let names = |c: Option<u32>| {
        manifest
            .properties_for(c)
            .iter()
            .map(|p| p.name.as_str())
            .collect::<Vec<_>>()
    };

    // Untagged applies either way; each tagged one only to its own.
    assert_eq!(names(Some(1)), ["Address", "Token"]);
    assert_eq!(names(Some(2)), ["Address", "Client certificate"]);

    // Nobody has said yet, so nothing can be ruled out. That is the honest answer while the
    // question is open, and it is every device of every single-connection driver.
    assert_eq!(names(None), ["Address", "Token", "Client certificate"]);
}
