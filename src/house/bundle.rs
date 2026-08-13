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
//! So the file holds live credentials, persistent assistant memories, and the short conversation
//! excerpts attached to those memories as audit evidence. It is exactly as sensitive as the
//! controller itself.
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
//   underlay.png|.jpg      the scan somebody is tracing the plan over, if there is one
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

/// The most one driver package may unpack to. The same 128 MB the whole request is allowed by
/// `MAX_BODY`, which is the point: a zip entry is bounded by what it decompresses to, not by what it
/// weighs on the wire, and the two have no fixed ratio.
const MAX_PACKAGE: usize = 128 * 1024 * 1024;

/// The traced-over scan, if the controller is holding one. Named by extension rather than by a
/// manifest entry so that somebody who unzips a backup to see what is in it can open it.
fn underlay_name(mime: &str) -> &'static str {
    if mime == "image/jpeg" {
        "underlay.jpg"
    } else {
        "underlay.png"
    }
}

impl Runtime {
    /// Everything worth keeping, plus the drivers to make sense of it.
    ///
    /// `underlay` is handed in rather than read from here, because the picture lives in the store
    /// and a `Runtime` has never held one — see the field list on the struct. `None` for a
    /// controller with no store, which is a demo house and has nothing to lose.
    pub fn export_archive(
        &self,
        underlay: Option<(String, Vec<u8>)>,
    ) -> Result<Vec<u8>, ImportError> {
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

        // The plan carries where the scan sits and how faint it is drawn; without the bytes beside
        // it a restore comes back to a calibrated rectangle of nothing, which is a backup that
        // silently lost half of what somebody was in the middle of doing.
        if let Some((mime, bytes)) = underlay {
            zip.start_file(underlay_name(&mime), opts)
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
    ///
    /// `store` is here for one thing: the traced-over scan, which lives in a row of `config.db`
    /// rather than in the project document. Restoring it here rather than handing it back to the
    /// caller is what makes the archive with no picture in it *clear* the one this controller was
    /// holding — an import is a restore and not a merge, and a stale scan left under a freshly
    /// imported house is a drawing aid for a building that is no longer on screen.
    pub fn import_archive(
        &mut self,
        bytes: &[u8],
        into: &std::path::Path,
        store: Option<&crate::house::store::Store>,
    ) -> Result<(Vec<String>, Vec<String>), ImportError> {
        // A zip starts `PK\x03\x04`. Anything else is the JSON this used to be.
        if !bytes.starts_with(b"PK\x03\x04") {
            let bundle = Bundle::parse(bytes)?;
            let out = self.import(bundle)?;
            // A bare `project.json` cannot carry a picture, so restoring one means this controller
            // is now showing a different house — and the scan it was holding is a drafting aid for
            // a building that is no longer on screen, sitting under somebody else's walls.
            //
            // After the import and not before. `clear_underlay` is not undoable and nothing on the
            // drawing board offers to reverse it, so throwing the picture away on the way to a
            // refusal leaves a plan pointing at bytes that are gone — the house untouched, the scan
            // deleted, and a broken image where somebody was tracing.
            if let Some(store) = store {
                let _ = store.clear_underlay();
            }
            return Ok((out, Vec::new()));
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
                let f = zip
                    .by_name(name)
                    .map_err(|e| ImportError::Malformed(e.to_string()))?;
                // The same cap the whole request already has, applied to what comes *out* of the
                // zip. Deflate turns a megabyte of body into gigabytes of `Vec`, and a package this
                // size is not one anybody built — `Package::read` would refuse it a moment later
                // anyway, after the allocation that is the actual cost.
                f.take(MAX_PACKAGE as u64 + 1)
                    .read_to_end(&mut bytes)
                    .map_err(|e| ImportError::Malformed(e.to_string()))?;
            }
            if bytes.len() > MAX_PACKAGE {
                installed.push(format!(
                    "{name}: failed — larger than {MAX_PACKAGE} bytes unpacked"
                ));
                continue;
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

        // Read now, believed later. The picture is held in hand until the project has actually been
        // restored, because `save_underlay` overwrites in place and `clear_underlay` deletes, and
        // neither is undoable — an archive refused whole for a malformed `project.json` was still
        // replacing, or deleting, the scan somebody was in the middle of tracing over. The house was
        // untouched and the drawing was not, which is the one direction this file must never fail
        // in: nothing on the plan page offers to put a removed scan back.
        //
        // `take` and not a bare `read_to_end`: the entry is deflated, so a run of zeros costs about
        // a thousandth of its size in the zip. The POST route refuses nine megabytes with a
        // sentence; without the same cap here the same bytes arrive by archive instead, at an
        // endpoint with no auth and `Access-Control-Allow-Origin: *`, and stay in `config.db` being
        // served whole on every GET and re-zipped by every export.
        let mut picture = Vec::new();
        if store.is_some() {
            let found = names.iter().find(|n| {
                let n = n.rsplit('/').next().unwrap_or(n);
                n == "underlay.png" || n == "underlay.jpg"
            });
            if let Some(name) = found {
                use std::io::Read;
                let cap = crate::house::store::Store::MAX_UNDERLAY;
                if let Ok(f) = zip.by_name(name) {
                    let _ = f.take(cap as u64 + 1).read_to_end(&mut picture);
                }
                // Truncating an oversized picture would store half a decoded image as though it
                // were whole, so it is not a picture at all — and the archive is answered the way
                // an archive with no picture in it is.
                if picture.len() > cap {
                    picture.clear();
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
        let problems = self.import(bundle)?;

        // Only once the house it belongs to has landed. `save_underlay` sniffs these bytes exactly
        // as it sniffs an upload: an archive is a file somebody was handed, not a trusted channel,
        // and a zip carrying `underlay.png` full of `<svg onload=…>` is the same stored XSS by post.
        // Nothing usable in the file means this controller should not keep showing the last house's
        // scan — an import is a restore and not a merge — and a failed sniff lands there too, which
        // is the safe direction.
        if let Some(store) = store {
            if picture.is_empty() || store.save_underlay(&picture).is_err() {
                let _ = store.clear_underlay();
            }
        }
        Ok((problems, installed))
    }
}
