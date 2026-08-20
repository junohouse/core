//! What goes when a driver goes.
//!
//! Removing one driver used to mean unloading exactly that one, which was wrong twice over: it
//! left the rest of its package loaded and its file on disk, so everything came back at the
//! next restart — and it left behind child drivers that can never be adopted again, because a
//! driver declaring `parent` needs one.

use driver_sdk::proxy::ProxyRegistry;
use junod::driver::manifest::Manifest;
use junod::driver::{Args, DriverModule, HostCall, Instance};
use junod::runtime::Runtime;
use std::sync::Arc;

struct Quiet;
impl DriverModule for Quiet {
    fn on_command(&self, _: &mut Instance, _: u32, _: &str, _: &Args) -> Vec<HostCall> {
        Vec::new()
    }
}

fn manifest(id: &str, ty: &str, parent: Option<&str>) -> Manifest {
    let parent = parent
        .map(|p| format!("parent = \"{p}\"\n"))
        .unwrap_or_default();
    Manifest::parse(&format!(
        r#"
[driver]
id = "{id}"
name = "{id}"
version = "1.0.0"
runtime = "wasm"
{parent}
[[proxy]]
id = 1
type = "{ty}"
primary = true
"#
    ))
    .expect("manifest parses")
}

/// One package, one file: a bridge, its lights, and a remote. All from `hue.junodrv`.
fn a_house() -> Runtime {
    let mut rt = Runtime::new(ProxyRegistry::bundled().expect("bundled proxies parse"));
    let package = Some(std::path::PathBuf::from("dist/hue.junodrv"));
    for (id, ty, parent) in [
        ("test.hue.bridge", "bridge", None),
        ("test.hue.light", "light", Some("test.hue.bridge")),
        ("test.hue.remote", "keypad", Some("test.hue.bridge")),
    ] {
        rt.load_driver_sourced(
            manifest(id, ty, parent),
            Arc::new(Quiet),
            "package",
            None,
            package.clone(),
        )
        .expect("loads");
    }
    rt
}

#[test]
fn removing_a_bridge_takes_what_lives_behind_it() {
    let rt = a_house();
    let mut going = rt.removal_set("test.hue.bridge");
    going.sort();
    assert_eq!(
        going,
        vec![
            "test.hue.bridge".to_string(),
            "test.hue.light".to_string(),
            "test.hue.remote".to_string(),
        ],
        "a light whose bridge driver has gone can never be adopted again",
    );
}

/// The other direction is not symmetrical, and must not be: a bridge stands on its own.
#[test]
fn removing_a_child_does_not_take_its_bridge() {
    let mut rt = Runtime::new(ProxyRegistry::bundled().expect("bundled proxies parse"));
    rt.load_driver_sourced(
        manifest("test.hue.bridge", "bridge", None),
        Arc::new(Quiet),
        "package",
        None,
        Some(std::path::PathBuf::from("dist/bridge.junodrv")),
    )
    .expect("loads");
    // A third party's bulb driver for somebody else's bridge — its own package, its own file.
    rt.load_driver_sourced(
        manifest("other.bulb", "light", Some("test.hue.bridge")),
        Arc::new(Quiet),
        "package",
        None,
        Some(std::path::PathBuf::from("dist/other.junodrv")),
    )
    .expect("loads");

    assert_eq!(rt.removal_set("other.bulb"), vec!["other.bulb".to_string()]);
    // And removing the bridge still reaches across the package boundary, because the reason is
    // the parent declaration rather than the file.
    let mut going = rt.removal_set("test.hue.bridge");
    going.sort();
    assert_eq!(
        going,
        vec!["other.bulb".to_string(), "test.hue.bridge".to_string()],
    );
}

/// Everything in the package is counted, not just the one named. Refusing on behalf of the
/// bridge alone would unload the driver for bulbs that are still in the project.
#[test]
fn a_device_anywhere_in_the_package_refuses_the_removal() {
    let mut rt = a_house();
    rt.add_device("test.hue.light", "Landing").expect("adds");

    let refused = rt
        .remove_driver("test.hue.bridge")
        .expect_err("a device still uses this package");
    assert!(refused.contains("test.hue.light"), "{refused}");
    assert!(
        rt.driver_loaded("test.hue.bridge"),
        "refused and unloaded it anyway",
    );
}

#[test]
fn with_nothing_using_it_the_whole_package_goes() {
    let mut rt = a_house();
    rt.remove_driver("test.hue.bridge").expect("removes");
    for id in ["test.hue.bridge", "test.hue.light", "test.hue.remote"] {
        assert!(!rt.driver_loaded(id), "`{id}` survived");
    }
}
