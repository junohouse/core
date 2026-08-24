//! Legacy media-service placeholder.
//!
//! Older projects may still contain this built-in driver, so it remains loadable for migration.
//! New services are configured through the Music Assistant driver: Music Assistant owns its
//! providers and Juno only publishes the project's `media_output` endpoints to it.

use crate::driver::{Args, DriverModule, HostCall, Instance};
use driver_sdk::{LocalId, SetupStep, Value, json};
use std::collections::BTreeMap;

pub const DRIVER_ID: &str = "juno.media.service";

pub const MANIFEST: &str = r#"
[driver]
id = "juno.media.service"
name = "Media Service"
manufacturer = "Juno"
version = "1.0.0"
runtime = "builtin"
# Core's own driver, and one whose ordinary operation is what somebody debugging it wants to
# see. Declared so it can be turned up from the Logs page — see `crate::log`.
log_level = "info"

[[proxy]]
id = 1
type = "media_service"
primary = true
name = "Service"

[[property]]
name = "Protocol"
type = "string"
tooltip = "Legacy service protocol. Configure providers in Music Assistant instead."

# What somebody sees in the Spotify or AirPlay menu on their phone.
#
# Blank on purpose, and blank is the answer that is right nearly always: an output with no name
# given uses the name of the room it is in, which is what somebody picking a speaker from a sofa
# is looking for. Filling this in gives every room in the house the same name, so it is for the
# one-room installation and nothing else.
[[property]]
name = "Name"
type = "string"
default = ""
tooltip = "Legacy advertised name. Configure providers in Music Assistant instead."
"#;

pub struct Service;

pub fn load(rt: &mut crate::runtime::Runtime) -> Result<(), String> {
    let manifest = crate::driver::manifest::Manifest::parse(MANIFEST)
        .map_err(|e| format!("{DRIVER_ID}: {e}"))?;
    rt.load_driver_from(manifest, std::sync::Arc::new(Service), "built-in", None)
        .map_err(|errs| format!("{DRIVER_ID}: {}", errs.join(", ")))?;
    Ok(())
}

/// The protocol word for a service device, normalised.
///
/// One place, because it is compared against what an output says it can host and a stray capital
/// would make a house with Spotify in it quietly have no Spotify anywhere.
pub fn protocol_of(properties: &BTreeMap<String, Value>) -> String {
    properties
        .get("Protocol")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_lowercase()
}

impl DriverModule for Service {
    fn discover(&self, _driver_id: &str, _state: &Value, _input: &Args) -> (SetupStep, Value) {
        (
            SetupStep::Failed {
                reason: "Spotify, AirPlay, and other providers are now configured in Music \
                         Assistant. Add the Music Assistant driver instead."
                    .into(),
            },
            Value::Null,
        )
    }

    /// Publish what this is, so anything reading state rather than properties agrees with it.
    ///
    /// `/device/property` re-binds after an edit, which is what makes changing the protocol here
    /// take effect — the same path [`super::shelf`] relies on, and the reason neither needs a
    /// poll or a save hook.
    fn on_bind(&self, inst: &mut Instance) -> Vec<HostCall> {
        let mut args = Args::new();
        args.insert("protocol".into(), json!(protocol_of(&inst.properties)));
        args.insert(
            "name".into(),
            json!(inst.property("Name").as_str().unwrap_or_default()),
        );
        vec![HostCall::notify(1, "service_changed", args)]
    }

    fn on_command(
        &self,
        _inst: &mut Instance,
        _proxy: LocalId,
        cmd: &str,
        _args: &Args,
    ) -> Vec<HostCall> {
        vec![HostCall::Log {
            level: "warn".into(),
            msg: format!(
                "legacy media service takes no commands; configure Music Assistant instead \
                 (received `{cmd}`)"
            ),
        }]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_manifest_is_a_manifest_core_accepts() {
        let reg = driver_sdk::proxy::ProxyRegistry::bundled().unwrap();
        let manifest = crate::driver::manifest::Manifest::parse(MANIFEST).unwrap();
        assert_eq!(manifest.validate(&reg), Vec::<String>::new());
    }

    #[test]
    fn legacy_service_setup_points_to_music_assistant() {
        let module = Service;
        let (step, _) = module.discover(DRIVER_ID, &json!({}), &Args::new());
        let SetupStep::Failed { reason } = step else {
            panic!("expected Failed, got {step:?}");
        };
        assert!(reason.contains("Music Assistant"));
    }

    #[test]
    fn the_protocol_is_read_the_same_way_however_it_was_typed() {
        // It is compared against what an output says it can host, so a stray capital would make a
        // house with Spotify in it quietly have Spotify nowhere.
        let props = BTreeMap::from([("Protocol".to_string(), json!(" Spotify "))]);
        assert_eq!(protocol_of(&props), "spotify");
        assert_eq!(protocol_of(&BTreeMap::new()), "");
    }
}
