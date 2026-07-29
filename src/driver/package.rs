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

/// A package that has been opened and checked, but whose code has not run yet.
#[derive(Debug, Clone)]
pub struct Package {
    pub manifest: Manifest,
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

        // The payload has to match what the manifest claims, or a `declarative` driver could
        // ship a binary and get it loaded.
        let wanted: &[&str] = match manifest.driver.runtime {
            RuntimeKind::Declarative => &["commands.toml"],
            RuntimeKind::Wasm => &["driver.wasm"],
            RuntimeKind::Python => &["driver.py"],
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
        // A native plugin is platform-specific, so its name is not fixed.
        if payload.is_empty() && manifest.driver.runtime == RuntimeKind::Wasm {
            let native: Option<String> = (0..zip.len()).find_map(|i| {
                let f = zip.by_index(i).ok()?;
                let n = f.name().to_string();
                (n.starts_with("driver.") && (n.ends_with(".dylib") || n.ends_with(".so")
                    || n.ends_with(".dll")))
                .then_some(n)
            });
            if let Some(n) = native {
                zip.by_name(&n)?.read_to_end(&mut payload)?;
                payload_name = n;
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
    /// How many devices currently use it.
    pub devices: usize,
    pub readme: Option<String>,
}
