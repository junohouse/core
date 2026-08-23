//! Which build actually runs, when a directory has more than one.
//!
//! A package is saved under the release's own asset name, so every update lands as a new file
//! beside the last. Nothing removed the old one, and the loader ordered them by name — and a
//! name is not a version: `vizio-1.0.0-beta.6` sorts *after* `beta.11`. A house updated twice
//! ran the oldest build it had ever downloaded, and every symptom of that reads as a fix that
//! did not work.

use driver_sdk::proxy::ProxyRegistry;
use junod::runtime::Runtime;

/// Pack a one-driver `.junodrv` whose manifest says `name`, so which build loaded is visible.
fn package(dir: &std::path::Path, file: &str, name: &str) -> std::path::PathBuf {
    package_named(dir, file, "test.tv", name)
}

fn package_named(dir: &std::path::Path, file: &str, id: &str, name: &str) -> std::path::PathBuf {
    let manifest = format!(
        r#"
[driver]
id = "{id}"
name = "{name}"
version = "1.0.0"
runtime = "wasm"

[[proxy]]
id = 1
type = "tv"
primary = true
"#
    );
    let path = dir.join(file);
    let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).expect("create"));
    let opts: zip::write::FileOptions<()> = zip::write::FileOptions::default();
    zip.start_file("manifest.toml", opts).expect("entry");
    std::io::Write::write_all(&mut zip, manifest.as_bytes()).expect("write");
    // The smallest module the loader will accept: the ABI version and the three entry points
    // it looks for. It is never called — this test is about which file wins, not what it does.
    let wasm = wat::parse_str(
        r#"(module
  (memory (export "memory") 1)
  (func (export "juno_abi_version") (result i32) (i32.const 1))
  (func (export "juno_alloc") (param i32) (result i32) (i32.const 1024))
  (func (export "juno_free") (param i32) (param i32))
  (func (export "juno_call") (param i32) (param i32) (param i32) (result i32) (i32.const 0))
)"#,
    )
    .expect("fixture assembles");
    zip.start_file("driver.wasm", opts).expect("entry");
    std::io::Write::write_all(&mut zip, &wasm).expect("write");
    zip.finish().expect("finish");
    path
}

/// Naming order and age disagree here, which is the whole point: `beta.6` sorts last.
#[test]
fn the_newest_build_wins_however_the_files_are_named() {
    let dir = std::env::temp_dir().join(format!("juno-superseded-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a directory to work in");

    // Written in the order they would have been downloaded: the old build first. Its name
    // sorts *after* the new one's, which is the trap — beta.6 against beta.11.
    package(&dir, "tv-1.0.0-beta.6.junodrv", "Old Build");
    package(&dir, "tv-1.0.0-beta.11.junodrv", "New Build");

    let mut rt = Runtime::new(ProxyRegistry::bundled().expect("bundled proxies parse"));
    let (loaded, failed) = rt.install_dir(&dir, "package");
    assert!(failed.is_empty(), "{failed:?} (loaded {loaded:?})");
    let ran = rt
        .manifest_of_driver("test.tv")
        .expect("loaded")
        .driver
        .name
        .clone();
    let _ = std::fs::remove_dir_all(&dir);

    assert_eq!(
        ran, "New Build",
        "ran the oldest build it had ever downloaded"
    );
}

/// The other half: an update takes the build it replaces off the disk, so the directory stops
/// growing a copy per update and there is nothing left to load in the wrong order.
#[test]
fn installing_a_build_retires_the_one_it_replaces() {
    let dir = std::env::temp_dir().join(format!("juno-retire-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a directory to work in");

    let old = package(&dir, "tv-1.0.0-beta.6.junodrv", "Old Build");
    let new = package(&dir, "tv-1.0.0-beta.11.junodrv", "New Build");
    // Somebody else's driver, sitting in the same directory. Not ours to delete.
    let other = package_named(&dir, "other-1.0.0.junodrv", "other.tv", "Another Driver");

    let mut rt = Runtime::new(ProxyRegistry::bundled().expect("bundled proxies parse"));
    rt.install_dir(&dir, "package");
    rt.retire_superseded(&new, &["test.tv".to_string()]);

    let (gone, kept, untouched) = (old.exists(), new.exists(), other.exists());
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        !gone,
        "the build it replaced is still on disk and will load again at restart"
    );
    assert!(kept, "deleted the one just installed");
    assert!(
        untouched,
        "deleted a package for a driver it knows nothing about"
    );
}
