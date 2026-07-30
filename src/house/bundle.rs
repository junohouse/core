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

use crate::house::automation::Automation;
use crate::driver::{Args, DeviceId};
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
    Format { found: u32, understood: u32 },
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
