//! `.junodrv` packages — a driver as one file you can hand someone.
//!
//! ```text
//! manifest.toml      required — identity, proxies, capabilities, properties, discovery
//! driver.dylib       } exactly one payload, matching manifest.runtime
//! driver.wasm        }
//! commands.toml      }
//! docs/README.md     shown in the driver pane
//! icons/             128 / 256 / 512 png
//! ```
//!
//! It is a zip. Core opens it, validates the manifest against the proxy contracts *before*
//! loading any code, and only then hands the payload to a runtime.

use crate::manifest::{Manifest, Runtime as RuntimeKind};
use crate::proxy::ProxyRegistry;
use anyhow::{Context, Result, bail};
use std::io::Read;
use std::path::{Path, PathBuf};

/// What a loadable plugin is called here.
fn native_extension() -> &'static str {
    if cfg!(target_os = "macos") {
        ".dylib"
    } else if cfg!(target_os = "windows") {
        ".dll"
    } else {
        ".so"
    }
}

/// A package that has been opened and checked, but whose code has not run yet.
///
/// A package may declare more than one driver: `manifest.toml` for the one it leads with,
/// plus `manifests/*.toml`. A Hue package ships the bridge and the bulb together because
/// neither is useful alone, and shipping them apart means a version skew nobody can see.
#[derive(Debug, Clone)]
pub struct Package {
    pub manifest: Manifest,
    /// Additional drivers in the same package, sharing the one payload.
    pub extra: Vec<Manifest>,
    /// The payload file's name inside the archive, and its bytes.
    pub payload_name: String,
    pub payload: Vec<u8>,
    pub readme: Option<String>,
    /// Where the archive came from, when it was a file.
    pub source: Option<PathBuf>,
}

impl Package {
    /// Read and validate a `.junodrv`.
    ///
    /// Validation happens before anything is loaded, so a package with a typo'd capability is
    /// rejected without its code ever running.
    pub fn open(path: &Path, proxies: &ProxyRegistry) -> Result<Package> {
        let file = std::fs::File::open(path)
            .with_context(|| format!("opening {}", path.display()))?;
        let mut pkg = Package::read(file, proxies)
            .with_context(|| format!("reading {}", path.display()))?;
        pkg.source = Some(path.to_path_buf());
        Ok(pkg)
    }

    pub fn read<R: Read + std::io::Seek>(reader: R, proxies: &ProxyRegistry) -> Result<Package> {
        let mut zip = zip::ZipArchive::new(reader).context("not a valid .junodrv archive")?;

        let mut manifest_src = String::new();
        zip.by_name("manifest.toml")
            .context("the archive has no manifest.toml")?
            .read_to_string(&mut manifest_src)?;
        let manifest = Manifest::parse(&manifest_src).context("manifest.toml is malformed")?;

        let errs = manifest.validate(proxies);
        if !errs.is_empty() {
            bail!(
                "{} is not a valid driver:\n  {}",
                manifest.driver.id,
                errs.join("\n  ")
            );
        }

        let extra_names: Vec<String> = (0..zip.len())
            .filter_map(|i| {
                let name = zip.by_index(i).ok()?.name().to_string();
                (name.starts_with("manifests/") && name.ends_with(".toml")).then_some(name)
            })
            .collect();
        let mut extra = Vec::new();
        for name in extra_names {
            let mut src = String::new();
            zip.by_name(&name)?.read_to_string(&mut src)?;
            let m = Manifest::parse(&src).with_context(|| format!("{name} is malformed"))?;
            let errs = m.validate(proxies);
            if !errs.is_empty() {
                bail!("{} is not a valid driver:\n  {}", m.driver.id, errs.join("\n  "));
            }
            extra.push(m);
        }

        // The payload has to match what the manifest claims, or a `declarative` driver could
        // ship a binary and get it loaded.
        let wanted: &[&str] = match manifest.driver.runtime {
            RuntimeKind::Declarative => &["commands.toml"],
            RuntimeKind::Wasm => &["driver.wasm"],
            RuntimeKind::Python => &["driver.py"],
            // A native driver is compiled into core. There is nothing to ship, and a package
            // claiming to be one is asking for code core will never load from it.
            RuntimeKind::Native => {
                bail!(
                    "{} declares `runtime = \"native\"`, which is core's own — \
                     a package cannot carry one",
                    manifest.driver.id
                );
            }
        };

        let mut payload_name = String::new();
        let mut payload = Vec::new();
        for name in wanted {
            if let Ok(mut f) = zip.by_name(name) {
                payload_name = (*name).to_string();
                f.read_to_end(&mut payload)?;
                break;
            }
        }
        // A native plugin is platform-specific. A package may carry several — one per
        // platform — so take the one this machine can actually load rather than the first
        // one in the archive, which is how a macOS build ends up being handed to Linux.
        if payload.is_empty() && manifest.driver.runtime == RuntimeKind::Wasm {
            let ours = native_extension();
            let names: Vec<String> = (0..zip.len())
                .filter_map(|i| {
                    let n = zip.by_index(i).ok()?.name().to_string();
                    n.starts_with("driver.").then_some(n)
                })
                .collect();

            let native = names.iter().find(|n| n.ends_with(ours));
            match native {
                Some(n) => {
                    let n = n.clone();
                    zip.by_name(&n)?.read_to_end(&mut payload)?;
                    payload_name = n;
                }
                None => {
                    let others: Vec<&str> = names
                        .iter()
                        .filter(|n| {
                            n.ends_with(".dylib") || n.ends_with(".so") || n.ends_with(".dll")
                        })
                        .map(String::as_str)
                        .collect();
                    if !others.is_empty() {
                        bail!(
                            "{} was built for another platform: the package has {} but this \
                             machine needs a `{ours}`",
                            manifest.driver.id,
                            others.join(", ")
                        );
                    }
                }
            }
        }
        if payload.is_empty() {
            bail!(
                "{} declares runtime `{:?}` but the archive has no {}",
                manifest.driver.id,
                manifest.driver.runtime,
                wanted.join(" or ")
            );
        }

        let mut readme = String::new();
        if let Ok(mut f) = zip.by_name("docs/README.md") {
            let _ = f.read_to_string(&mut readme);
        }

        Ok(Package {
            manifest,
            extra,
            payload_name,
            payload,
            readme: (!readme.is_empty()).then_some(readme),
            source: None,
        })
    }

    /// Write a `.junodrv` from a directory containing `manifest.toml` and a payload.
    pub fn build(dir: &Path, out: &Path) -> Result<PathBuf> {
        use std::io::Write;
        use zip::write::SimpleFileOptions;

        let manifest_src = std::fs::read_to_string(dir.join("manifest.toml"))
            .with_context(|| format!("{}/manifest.toml", dir.display()))?;
        let manifest = Manifest::parse(&manifest_src)?;

        std::fs::create_dir_all(out)?;
        let path = out.join(format!(
            "{}-{}.junodrv",
            manifest.driver.id, manifest.driver.version
        ));
        let file = std::fs::File::create(&path)?;
        let mut zip = zip::ZipWriter::new(file);
        let opts = SimpleFileOptions::default();

        zip.start_file("manifest.toml", opts)?;
        zip.write_all(manifest_src.as_bytes())?;

        // Additional drivers that ship with this one.
        let extra_dir = dir.join("manifests");
        if extra_dir.is_dir() {
            for entry in std::fs::read_dir(&extra_dir)?.filter_map(std::result::Result::ok) {
                let path = entry.path();
                if path.extension().is_some_and(|x| x == "toml") {
                    let name = path.file_name().unwrap().to_string_lossy().to_string();
                    zip.start_file(format!("manifests/{name}"), opts)?;
                    zip.write_all(&std::fs::read(&path)?)?;
                }
            }
        }

        let mut wrote_payload = false;
        for candidate in ["commands.toml", "driver.wasm", "driver.py"] {
            let p = dir.join(candidate);
            if p.exists() {
                zip.start_file(candidate, opts)?;
                zip.write_all(&std::fs::read(&p)?)?;
                wrote_payload = true;
            }
        }
        // A compiled plugin, wherever the build put it.
        for entry in std::fs::read_dir(dir)?.filter_map(std::result::Result::ok) {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with("driver.")
                && (name.ends_with(".dylib") || name.ends_with(".so") || name.ends_with(".dll"))
            {
                zip.start_file(&name, opts)?;
                zip.write_all(&std::fs::read(entry.path())?)?;
                wrote_payload = true;
            }
        }
        if !wrote_payload {
            bail!("{} has no payload to package", dir.display());
        }

        let readme = dir.join("README.md");
        if readme.exists() {
            zip.start_file("docs/README.md", opts)?;
            zip.write_all(&std::fs::read(readme)?)?;
        }

        zip.finish()?;
        Ok(path)
    }
}

/// A driver core knows about, whether or not any device uses it. This is the "available
/// drivers" list the configurator picks from when adding a device.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Available {
    pub driver_id: String,
    pub name: String,
    pub manufacturer: String,
    pub version: String,
    pub runtime: String,
    /// Device classes this driver provides.
    pub proxies: Vec<String>,
    /// `built-in`, `package`, or `sideloaded`.
    pub origin: String,
    /// Driver id of the bridge this driver's devices live behind, if any.
    pub parent: Option<String>,
    /// How many devices currently use it.
    pub devices: usize,
    pub readme: Option<String>,
}
