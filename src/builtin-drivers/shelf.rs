//! App shelves — a built-in driver.
//!
//! A list of streaming apps somebody wants offered, with nothing behind it. It exists because of
//! what a television cannot say about itself.
//!
//! A Roku lists its own channels, so a room shows exactly those. A VIZIO will launch anything
//! SmartCast has and has no local endpoint that says what is *installed* — the list lives in
//! VIZIO's cloud — so the best core can do unaided is offer the whole column of apps a SmartCast
//! set is capable of opening. That is thirty-odd tiles on the television, most of which nobody in
//! the house has an account for. A shelf is the missing half: somebody says which services this
//! house actually watches, and every screen offers those instead.
//!
//! Nothing else changes. Pressing Netflix still goes to [`launch_app`] on the room, which still
//! picks a free player that can open it — the shelf says *what to offer*, never *what plays it*.
//! A shelved app that no player in a room can reach simply is not shown there, which is why this
//! is a shelf for the house rather than a menu per screen: the room already knows what it can do.
//!
//! [`launch_app`]: crate::house::room
//!
//! # Why it is a device
//!
//! Because everything else that somebody configures is one. A shelf gets a name, a settings page,
//! a place in the item list and a project that remembers it, for free and for no new concepts — and
//! a house can have a second one without anything being invented. The alternative, a field on
//! house settings, is one more screen to write and one more thing that is configured somewhere
//! else than the rest of the house.
//!
//! Built in rather than packaged for the reason the others here are: there is no hardware and no
//! protocol, so there is nothing to certify, and a fresh house should not download a driver to
//! type in the word Netflix.
//!
//! # Spelling
//!
//! Whatever is typed is matched through [`crate::house::apps`], so `prime`, `Amazon Prime` and
//! `Prime Video` are one service and a shelf does not have to guess which spelling a box uses.
//! Something the catalog has never heard of stays on the shelf and matches only a box that
//! reports that exact name — the honest outcome, and how a sideloaded player keeps working.

use crate::driver::{Args, DriverModule, HostCall, Instance};
use driver_sdk::{Candidate, LocalId, SetupStep, Value, json};

pub const DRIVER_ID: &str = "juno.apps.shelf";

/// One property rather than a list, because a manifest property is a string, a number or a
/// boolean and there is no list. Comma separated reads fine for the twelve or so entries anybody
/// wants, and [`Shelf::setup`] fills it from a picker so nobody has to type it in the first place.
pub const MANIFEST: &str = r#"
[driver]
id = "juno.apps.shelf"
name = "App Shelf"
manufacturer = "Juno"
version = "1.0.0"
runtime = "builtin"

[[proxy]]
id = 1
type = "app_shelf"
primary = true
name = "Shelf"

[[property]]
name = "Apps"
type = "string"
tooltip = "Services to offer, comma separated — Netflix, Max, YouTube. Spelling is matched through the app catalog, so `prime` and `Prime Video` are the same thing."
"#;

pub struct Shelf;

/// The shelf, in order, with the blanks dropped. Order is kept because it is the whole point: a
/// shelf is what somebody wants offered *first*.
pub fn parse(apps: &str) -> Vec<String> {
    apps.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

impl DriverModule for Shelf {
    /// Publish the list. `/device/property` re-binds after an edit, so this is also what makes a
    /// change take effect — there is no other path, and no polling.
    fn on_bind(&self, inst: &mut Instance) -> Vec<HostCall> {
        let apps = parse(
            inst.properties
                .get("Apps")
                .and_then(Value::as_str)
                .unwrap_or_default(),
        );
        let mut args = Args::new();
        args.insert("apps".into(), json!(apps));
        vec![HostCall::notify(1, "apps_changed", args)]
    }

    fn on_command(
        &self,
        _inst: &mut Instance,
        _proxy: LocalId,
        _cmd: &str,
        _args: &Args,
    ) -> Vec<HostCall> {
        // A shelf takes no commands and the contract declares none. Silence rather than a panic,
        // for the same reason a group is silent here.
        Vec::new()
    }

    /// Pick from the catalog rather than type. The list offered is the copy compiled in rather
    /// than a fetched one — a picker a day out of date is not worth a network call somebody waits
    /// on, and anything missing from it can still be typed into the property afterwards.
    ///
    /// `discover` rather than `setup`, even though there is nothing on the network to find: the
    /// first step of a flow is always asked for as a discovery and every step after it as a
    /// setup, and `setup` defaults to this. A driver that put its opening screen in `setup` is
    /// asked for a discovery, answers "nothing found", and its flow ends before it starts.
    fn discover(&self, _driver_id: &str, state: &Value, input: &Args) -> (SetupStep, Value) {
        match state
            .get("phase")
            .and_then(Value::as_str)
            .unwrap_or("start")
        {
            "start" => (
                SetupStep::Choose {
                    title: "Which apps does this house watch?".into(),
                    body: "These are offered on every screen, in the order picked. A television \
                           that lists its own apps is still believed over this; the shelf is what \
                           a set like a VIZIO — which can open anything and cannot say what it \
                           has — gets offered instead of its whole platform."
                        .into(),
                    options: crate::house::apps::Catalog::bundled()
                        .iter()
                        .map(|app| Candidate {
                            label: app.name.clone(),
                            kind: "App".into(),
                            driver_id: DRIVER_ID.to_string(),
                            ..Default::default()
                        })
                        .collect(),
                    multiple: true,
                },
                json!({ "phase": "chosen" }),
            ),

            // One device, not one per app. The picker's rows are services; what is adopted is the
            // shelf they were put on.
            "chosen" => {
                let picked: Vec<Candidate> = input
                    .get("chosen")
                    .and_then(|c| serde_json::from_value(c.clone()).ok())
                    .unwrap_or_default();
                let apps = picked
                    .iter()
                    .map(|c| c.label.clone())
                    .collect::<Vec<_>>()
                    .join(", ");
                (
                    SetupStep::done(vec![Candidate {
                        label: "App Shelf".into(),
                        kind: "App Shelf".into(),
                        driver_id: DRIVER_ID.to_string(),
                        properties: [("Apps".to_string(), json!(apps))].into_iter().collect(),
                        verified: "nothing to check — a shelf is a list, not a device".into(),
                        ..Default::default()
                    }]),
                    Value::Null,
                )
            }

            other => (
                SetupStep::Failed {
                    reason: format!("unknown setup phase `{other}`"),
                },
                Value::Null,
            ),
        }
    }
}

pub fn load(rt: &mut crate::runtime::Runtime) -> Result<(), String> {
    let manifest = crate::driver::manifest::Manifest::parse(MANIFEST)
        .map_err(|e| format!("{DRIVER_ID}: {e}"))?;
    rt.load_driver_from(manifest, std::sync::Arc::new(Shelf), "built-in", None)
        .map_err(|errs| format!("{DRIVER_ID}: {}", errs.join(", ")))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shelf_is_read_in_order_with_the_blanks_dropped() {
        assert_eq!(
            parse(" Netflix, Max ,, YouTube "),
            ["Netflix", "Max", "YouTube"]
        );
        assert!(parse("  ,  ").is_empty());
    }

    #[test]
    fn binding_publishes_the_shelf() {
        let mut inst = Instance {
            device: 1,
            properties: [("Apps".to_string(), json!("Netflix, Max"))]
                .into_iter()
                .collect(),
            scratch: Default::default(),
        };
        let calls = Shelf.on_bind(&mut inst);
        let [HostCall::Notify { name, args, .. }] = &calls[..] else {
            panic!("expected one notification, got {calls:?}");
        };
        assert_eq!(name, "apps_changed");
        assert_eq!(args.get("apps"), Some(&json!(["Netflix", "Max"])));
    }
}
