//! Lights controlled together.
//!
//! Three cans over an island are one light to everybody who lives there and three devices to
//! the bridge. A group closes that gap without inventing a sixth kind of thing: it is a
//! **device**, presenting an ordinary `light` binding, whose members are the devices that name
//! it in [`Device::group`](crate::house::project::Device::group).
//!
//! Being an ordinary binding is the whole return on the design. The dashboard draws it with
//! the tile it already has, the AI addresses it with the ~10 tools it already has, and an
//! automation acts on it the way it acts on anything else — none of them learning what a group
//! is. `ARCHITECTURE.md` §1 says five things exist and nothing else does; this is a Driver and
//! a Binding, which is two of them.
//!
//! # Where the fan-out lives
//!
//! In [`Runtime::dispatch`](crate::runtime::Runtime), not here. A driver cannot command another
//! binding — `HostCall` offers `Invoke`, `Tx`, `Http`, `Notify`, `SetState` and `Log`, and every
//! one of them acts on the driver's *own* device. That is not an oversight to work around: a
//! driver reaching sideways into the project is exactly what the proxy boundary exists to stop.
//! So the module below does nothing at all, and core recognizes a group binding and issues the
//! members' commands itself, through the same door everything else uses.
//!
//! # What a group can do
//!
//! The intersection of what its members can do, computed by [`intersect`] and stored per
//! binding, the way an adapter node's contract already is. Three dimmers give a group
//! `set_level`; add one plain switch and `set_level` stops existing rather than working on
//! two-thirds of the group. That is the `requires` rule from §1 applied to a device whose
//! capabilities are not known until the installer says who is in it — a command a device cannot
//! honour does not exist, and a group is no exception.

use crate::driver::{Args, DriverModule, HostCall, Instance};
use driver_sdk::LocalId;
use driver_sdk::proxy::Resolved;
use serde_json::Value;

/// The driver every group device runs. One driver, many groups — the same rule as any other
/// driver, and the reason a house with nine groups loads one of these.
pub const DRIVER_ID: &str = "juno.group.light";

/// Declared wide on purpose. What a *particular* group can do is narrowed to its members by
/// [`intersect`]; this is only the ceiling, and a ceiling below the members' abilities would
/// make a group of three dimmers undimmable.
pub const MANIFEST: &str = include_str!("manifest.toml");

/// Does nothing, and is meant to.
///
/// A group has no hardware and no protocol. Core never asks this module to do anything —
/// `dispatch` recognizes the group first and commands the members — but a device has to have a
/// driver behind it to have a contract at all, so this is what stands there.
pub struct Group;

impl DriverModule for Group {
    fn on_command(
        &self,
        _inst: &mut Instance,
        _proxy: LocalId,
        _cmd: &str,
        _args: &Args,
    ) -> Vec<HostCall> {
        // Reaching here would mean dispatch stopped recognizing groups. Silence rather than a
        // panic: a light that does nothing is a bug report, a controller that falls over is an
        // evening without lights.
        Vec::new()
    }
}

/// Register the group driver. Unconditional, unlike the virtual drivers: a group is a thing a
/// real house has, not a thing a demo pretends to have, and a saved project naming a driver
/// that was not loaded is refused at restore.
pub fn load(rt: &mut crate::runtime::Runtime) -> Result<(), String> {
    let manifest = crate::driver::manifest::Manifest::parse(MANIFEST)
        .map_err(|e| format!("{DRIVER_ID}: {e}"))?;
    rt.load_driver_from(manifest, std::sync::Arc::new(Group), "built-in", None)
        .map_err(|errs| format!("{DRIVER_ID}: {}", errs.join(", ")))?;
    Ok(())
}

/// What a group of these members can do.
///
/// Commands and notifications are kept only where **every** member has them, in the order the
/// first member states, so the surface is stable rather than shuffling as members are added.
/// A capability survives only where every member agrees on its value — two bulbs whose
/// `cct_min` differs have no shared minimum worth claiming, and claiming one anyway is how a
/// group ends up asking for a color temperature half of it cannot reach.
///
/// An empty group can do nothing, which is the honest answer: there is nothing behind it yet.
pub fn intersect(proxy_type: &str, members: &[&Resolved]) -> Resolved {
    let Some((first, rest)) = members.split_first() else {
        return Resolved {
            proxy_type: proxy_type.to_string(),
            caps: Default::default(),
            commands: Vec::new(),
            notifications: Vec::new(),
            state: Vec::new(),
        };
    };

    let keep = |all: &Vec<String>, pick: fn(&Resolved) -> &Vec<String>| -> Vec<String> {
        all.iter()
            .filter(|name| rest.iter().all(|m| pick(m).contains(name)))
            .cloned()
            .collect()
    };

    Resolved {
        proxy_type: proxy_type.to_string(),
        caps: first
            .caps
            .iter()
            .filter(|(k, v)| rest.iter().all(|m| m.caps.get(*k) == Some(*v)))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect::<std::collections::BTreeMap<String, Value>>(),
        commands: keep(&first.commands, |m| &m.commands),
        notifications: keep(&first.notifications, |m| &m.notifications),
        // A value the group reports is one every member has. Two bulbs where only one can be
        // muted have no shared `mute` worth claiming — the same rule as the capabilities and
        // the commands above.
        state: keep(&first.state, |m| &m.state),
    }
}
