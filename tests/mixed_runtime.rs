//! A package whose drivers do not all share a runtime.
//!
//! The case is one product reachable two ways: an Apple TV is a native plugin over its Companion
//! link and a `commands.toml` of IR codes over an emitter. One catalog entry, one certification.
//!
//! `Package::read` handing each driver its own payload is covered in the SDK. What is covered
//! here is the other half — that the *loader* builds each driver from the runtime its own
//! manifest declares, rather than from the lead's.

use driver_sdk::proxy::ProxyRegistry;
use junod::runtime::Runtime;
use std::io::Write;

fn archive_of(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    let mut zip = zip::ZipWriter::new(&mut out);
    for (name, bytes) in files {
        zip.start_file(*name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap();
    out.into_inner()
}

fn manifest(id: &str, runtime: &str, primary: bool) -> String {
    format!(
        r#"
[driver]
id = "{id}"
name = "Test {id}"
manufacturer = "Test"
version = "1.0.0"
runtime = "{runtime}"
primary = {primary}

[[proxy]]
id = 1
type = "media_player"
primary = true
name = "Player"
capabilities = {{ has_transport = true }}
"#
    )
}

fn write_package(dir: &std::path::Path, name: &str, files: &[(&str, &[u8])]) -> std::path::PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, archive_of(files)).unwrap();
    path
}

/// Whether a driver id ended up registered.
fn loaded(rt: &Runtime, id: &str) -> bool {
    rt.available_drivers().iter().any(|d| d.driver_id == id)
}

fn runtime(dir: &std::path::Path) -> Runtime {
    let mut rt = Runtime::new(ProxyRegistry::bundled().unwrap());
    rt.set_plugin_dir(dir.join("plugins"));
    rt
}

/// Two declarative drivers in one package still both load. The regression guard: the loop that
/// now reads each manifest's runtime must not have broken the ordinary case, where they agree.
#[test]
fn two_drivers_of_the_same_runtime_both_load() {
    let tmp = std::env::temp_dir().join(format!("juno-mixed-{}", std::process::id()));
    std::fs::create_dir_all(&tmp).unwrap();

    let pkg = write_package(
        &tmp,
        "same.junodrv",
        &[
            (
                "manifests/thing.toml",
                manifest("thing", "declarative", true).as_bytes(),
            ),
            (
                "manifests/thing.two.toml",
                manifest("thing.two", "declarative", false).as_bytes(),
            ),
            (
                "commands.toml",
                b"command.play = { proxy = 1, invoke = \"play\" }",
            ),
        ],
    );

    let mut rt = runtime(&tmp);
    rt.install_package(&pkg, "test").expect("installs");

    assert!(loaded(&rt, "thing"), "the lead should load");
    assert!(loaded(&rt, "thing.two"), "the sibling should load too");
    let _ = std::fs::remove_dir_all(&tmp);
}

/// The one that proves the dispatch is per manifest.
///
/// The lead is declarative and the sibling says `native`. There is no plugin in the archive, so
/// the sibling cannot load — and the error has to name *it*. Before this change the lead's
/// runtime decided for the package, so the sibling would have been handed the lead's
/// `commands.toml` and parsed as a declarative driver: no error at all, and a driver in the
/// catalog that does nothing it claims to.
#[test]
fn a_sibling_is_built_from_its_own_runtime_not_the_leads() {
    let tmp = std::env::temp_dir().join(format!("juno-mixed2-{}", std::process::id()));
    std::fs::create_dir_all(&tmp).unwrap();

    let pkg = write_package(
        &tmp,
        "mixed.junodrv",
        &[
            (
                "manifests/thing.toml",
                manifest("thing", "declarative", true).as_bytes(),
            ),
            (
                "manifests/thing.native.toml",
                manifest("thing.native", "native", false).as_bytes(),
            ),
            (
                "commands.toml",
                b"command.play = { proxy = 1, invoke = \"play\" }",
            ),
            // A plugin for this machine, so `Package::read` gets past its platform check. It is
            // not a loadable library, which is the point: the failure has to come from the
            // sibling being treated as native.
            (
                &driver_sdk::package::platform_payload(),
                b"not a real shared library",
            ),
        ],
    );

    let mut rt = runtime(&tmp);
    let err = rt
        .install_package(&pkg, "test")
        .expect_err("a native driver with a bogus plugin must not load");
    let msg = format!("{err:#}");

    assert!(
        !loaded(&rt, "thing.native"),
        "the native sibling must not have been loaded as a declarative one"
    );
    assert!(
        msg.to_lowercase().contains("thing.native")
            || msg.to_lowercase().contains("library")
            || msg.to_lowercase().contains("dlopen"),
        "the failure should be about loading the sibling's plugin: {msg}"
    );
    let _ = std::fs::remove_dir_all(&tmp);
}
