//! A whole house in one file — rooms, devices, wiring, rules, and the credentials that make
//! any of it work.
//!
//! # What this is for
//!
//! Three things, and they are the same thing: a backup taken before touching a working system,
//! a way to move a project onto replacement hardware, and a way to build a project on a bench
//! and commission it on site.
//!
//! # Why the secrets are in it
//!
//! A device's properties are where a driver keeps what it was *issued*: a Hue application key,
//! a Caséta client certificate, a HomeKit long-term key. Those are not recoverable by re-running
//! a wizard. HomeKit allows exactly one controller, so an accessory whose key is lost still
//! believes it is paired and the only way back is a factory reset of the accessory — with the
//! ladder, in the loft. An export without them would look complete and be worthless in the one
//! situation anybody exports for.
//!
//! So the file holds live credentials, and is exactly as sensitive as the controller itself.
//!
//! # What is deliberately *not* in it
//!
//! The driver binaries. A package is compiled for one platform — the `.dylib` that runs on a
//! laptop is not the `.so` that runs on the controller — so embedding them would produce a file
//! that only restores onto the machine it came from, which is the opposite of the point.
//! Drivers are named by id and version instead, and an import says plainly which ones are
//! missing rather than quietly dropping the devices that need them.

use crate::driver::{Args, DeviceId};
use crate::house::automation::Automation;
use crate::house::project::{BindingId, Project};
use crate::runtime::Runtime;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// Bumped when a change would make an older controller misread a newer file. Adding a field
/// that older code can ignore does not need it; changing what an existing field *means* does.
pub const FORMAT: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Bundle {
    /// Format version. Checked before anything is touched.
    pub juno: u32,
    #[serde(default)]
    pub exported_at: i64,
    /// Free text, for whoever opens the file in six months.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,

    pub project: Project,
    #[serde(default)]
    pub automations: Vec<Automation>,
    /// What each binding last reported. Not configuration, but restoring it means an imported
    /// project reads correctly before the devices have been polled once.
    #[serde(default)]
    pub state: BTreeMap<BindingId, Args>,
    /// Per-device driver storage. This is the half of the credentials that does not live in
    /// properties, and it is why an export without it is not a backup.
    #[serde(default)]
    pub scratch: BTreeMap<DeviceId, BTreeMap<String, Value>>,
    /// What has to be installed for the project to work, so an import can say what is missing.
    #[serde(default)]
    pub drivers: Vec<DriverRef>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DriverRef {
    pub driver_id: String,
    #[serde(default)]
    pub version: String,
}

#[derive(Debug)]
pub enum ImportError {
    /// Written by a newer Juno than this one.
    Format {
        found: u32,
        understood: u32,
    },
    Malformed(String),
}

impl std::fmt::Display for ImportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ImportError::Format { found, understood } => write!(
                f,
                "this file is Juno project format {found}; this controller understands \
                 {understood}. Update the controller, or export again from the older one."
            ),
            ImportError::Malformed(why) => write!(f, "not a Juno project file: {why}"),
        }
    }
}

impl std::error::Error for ImportError {}

impl Bundle {
    /// Parse and check the format before any of it is believed.
    pub fn parse(bytes: &[u8]) -> Result<Self, ImportError> {
        // The version is read on its own first. Deserializing straight into `Bundle` would
        // fail on a future file with a confusing message about some unrelated field, when the
        // honest answer is that this controller is too old to read it.
        let raw: Value =
            serde_json::from_slice(bytes).map_err(|e| ImportError::Malformed(e.to_string()))?;
        let found = raw
            .get("juno")
            .and_then(Value::as_u64)
            .ok_or_else(|| ImportError::Malformed("no `juno` format version".into()))?
            as u32;
        if found > FORMAT {
            return Err(ImportError::Format {
                found,
                understood: FORMAT,
            });
        }
        serde_json::from_value(raw).map_err(|e| ImportError::Malformed(e.to_string()))
    }
}

impl Runtime {
    /// Everything worth keeping, in one document.
    pub fn export(&self) -> Bundle {
        let scratch = self
            .project
            .devices
            .iter()
            .map(|d| d.id)
            .filter_map(|id| {
                let inst = self.instance(id)?;
                (!inst.scratch.is_empty()).then(|| (id, inst.scratch.clone()))
            })
            .collect();

        // Only the drivers this project actually uses. Listing everything installed would make
        // an import complain about drivers no device needs.
        let mut used: Vec<&str> = self
            .project
            .devices
            .iter()
            .map(|d| d.driver_id.as_str())
            .collect();
        used.sort_unstable();
        used.dedup();

        Bundle {
            juno: FORMAT,
            exported_at: now(),
            note: String::new(),
            project: self.project.clone(),
            automations: self.automations().to_vec(),
            state: self.all_state().clone(),
            scratch,
            drivers: used
                .into_iter()
                .map(|id| DriverRef {
                    driver_id: id.to_string(),
                    version: self
                        .manifest_of_driver(id)
                        .map(|m| m.driver.version.clone())
                        .unwrap_or_default(),
                })
                .collect(),
        }
    }

    /// Replace this controller's project with the one in the file.
    ///
    /// Everything already here is discarded — an import is a restore, not a merge. Merging two
    /// houses would have to guess whether two devices called "Kitchen Downlights" are one
    /// device or two, and guessing wrong silently wires a project to the wrong hardware.
    ///
    /// Returns what an installer needs to hear about: drivers the project needs that are not
    /// installed here. Those devices are kept, not dropped — installing the driver is what
    /// fixes them, and dropping them would lose the credentials this file exists to carry.
    pub fn import(&mut self, bundle: Bundle) -> Result<Vec<String>, ImportError> {
        if bundle.juno > FORMAT {
            return Err(ImportError::Format {
                found: bundle.juno,
                understood: FORMAT,
            });
        }
        Ok(self.replace_project(
            bundle.project,
            bundle.automations,
            bundle.state,
            bundle.scratch,
        ))
    }
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

// ---------------------------------------------------------------------------------------
// The archive — a project and the drivers it needs, in one file
// ---------------------------------------------------------------------------------------
//
// A `.junoproj` is a zip:
//
//   project.json           the bundle above, unchanged
//   drivers/*.junodrv      the packages the project's devices need
//
// A project on its own is a list of devices and the credentials to reach them. Restored onto
// a controller that does not have the drivers, it is a list of things nothing can talk to —
// and the registry's newest build is not always the build that was running. Carrying the
// packages makes a restore reproduce what was exported rather than what is current.
//
// Reading still accepts a bare `project.json`: every export before this was one, and refusing
// to read your own backups is not an upgrade.

/// The file name inside the archive, and the one the browser saves as.
pub const ARCHIVE_PROJECT: &str = "project.json";

impl Runtime {
    /// Everything worth keeping, plus the drivers to make sense of it.
    pub fn export_archive(&self) -> Result<Vec<u8>, ImportError> {
        use std::io::Write;
        use zip::write::SimpleFileOptions;

        let bundle = self.export();
        let json = serde_json::to_vec_pretty(&bundle)
            .map_err(|e| ImportError::Malformed(e.to_string()))?;

        let mut out = std::io::Cursor::new(Vec::new());
        let mut zip = zip::ZipWriter::new(&mut out);
        let opts = SimpleFileOptions::default();

        zip.start_file(ARCHIVE_PROJECT, opts)
            .and_then(|()| zip.write_all(&json).map_err(Into::into))
            .map_err(|e| ImportError::Malformed(e.to_string()))?;

        // Only the drivers this project actually uses. A controller's whole driver directory
        // is not what was asked for, and the difference is tens of megabytes.
        let wanted: std::collections::BTreeSet<&str> = bundle
            .project
            .devices
            .iter()
            .map(|d| d.driver_id.as_str())
            .collect();

        let mut written = std::collections::BTreeSet::new();
        for driver in self.drivers.values() {
            if !wanted.contains(driver.manifest.driver.id.as_str()) {
                continue;
            }
            // A package carrying several drivers is written once, not once per driver.
            let Some(source) = driver.source.as_ref() else {
                continue;
            };
            let name = source
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string();
            if !written.insert(name.clone()) {
                continue;
            }
            let Ok(bytes) = std::fs::read(source) else {
                // The package was moved or deleted since it was installed. The project is
                // still worth exporting; `import` will say which drivers are missing.
                continue;
            };
            zip.start_file(format!("drivers/{name}"), opts)
                .and_then(|()| zip.write_all(&bytes).map_err(Into::into))
                .map_err(|e| ImportError::Malformed(e.to_string()))?;
        }

        zip.finish()
            .map_err(|e| ImportError::Malformed(e.to_string()))?;
        Ok(out.into_inner())
    }

    /// Read either an archive or a bare `project.json`, install whatever drivers it carried,
    /// and restore the project.
    ///
    /// Drivers go in first. `import` refuses a project whose drivers are missing, and it is
    /// right to — so the packages have to be loaded before the house is read back.
    pub fn import_archive(
        &mut self,
        bytes: &[u8],
        into: &std::path::Path,
    ) -> Result<(Vec<String>, Vec<String>), ImportError> {
        // A zip starts `PK\x03\x04`. Anything else is the JSON this used to be.
        if !bytes.starts_with(b"PK\x03\x04") {
            let bundle = Bundle::parse(bytes)?;
            return self.import(bundle).map(|problems| (problems, Vec::new()));
        }

        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes))
            .map_err(|e| ImportError::Malformed(format!("not a project archive: {e}")))?;

        let names: Vec<String> = (0..zip.len())
            .filter_map(|i| zip.by_index(i).ok().map(|f| f.name().to_string()))
            .collect();

        let mut installed = Vec::new();
        for name in names.iter().filter(|n| n.ends_with(".junodrv")) {
            let mut bytes = Vec::new();
            {
                use std::io::Read;
                let mut f = zip
                    .by_name(name)
                    .map_err(|e| ImportError::Malformed(e.to_string()))?;
                f.read_to_end(&mut bytes)
                    .map_err(|e| ImportError::Malformed(e.to_string()))?;
            }
            // Written where the controller loads from, so a restore survives a restart rather
            // than working once and forgetting.
            let file = name.rsplit('/').next().unwrap_or(name);
            let path = into.join(file);
            if std::fs::create_dir_all(into).is_err() || std::fs::write(&path, &bytes).is_err() {
                continue;
            }
            match self.install_package(&path, "package") {
                Ok(id) => installed.push(id),
                Err(e) => {
                    let _ = std::fs::remove_file(&path);
                    installed.push(format!("{file}: failed — {e:#}"));
                }
            }
        }

        let mut json = Vec::new();
        {
            use std::io::Read;
            let mut f = zip
                .by_name(ARCHIVE_PROJECT)
                .map_err(|_| ImportError::Malformed(format!("archive has no {ARCHIVE_PROJECT}")))?;
            f.read_to_end(&mut json)
                .map_err(|e| ImportError::Malformed(e.to_string()))?;
        }
        let bundle = Bundle::parse(&json)?;
        self.import(bundle).map(|problems| (problems, installed))
    }
}
