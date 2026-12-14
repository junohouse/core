//! Drivers — the only things in Juno that speak a device protocol.
//!
//! - [`host`] — the contract between core and a driver: [`DriverModule`], [`Instance`],
//!   [`HostCall`]. It lives in `driver-sdk`, which is public and depends on nothing of
//!   ours, so writing a driver needs no access to this repository. Re-exported here because
//!   core is on the other side of the same contract.
//! - [`declarative`] — a driver that is a `commands.toml` and no code at all.
//! - [`dummy`] — a contract-generated simulator for every proxy, persistent copies of configured
//!   devices, and the behavior behind isolated whole-house Testing Mode.
//! - [`lint`] — whether a driver declared itself *sensibly*, as opposed to validly. Checked at
//!   install, because a light that forgot to say it dims produces a missing slider three layers
//!   away from the cause, and the installer is the only person who can fix it.
//!
//! - [`wasm`] — the same driver, sandboxed. What a package from outside our own CI is loaded
//!   as, because a native plugin has the controller's privileges and this does not.
//!
//! A Python runtime plugs in behind the same [`DriverModule`] trait, so core has one dispatch
//! path rather than several.

pub mod adapter;
pub mod catalog;
pub mod declarative;
pub mod docker;
pub mod dummy;
pub mod github;
pub mod lint;
pub use driver_sdk::manifest;
pub use driver_sdk::package;
pub mod plugin;
pub mod wasm;

pub use driver_sdk::host;

pub use adapter::{Adapter, Adapters, Handles, Node, RemoteModule, Up};
pub use declarative::Declarative;
pub use host::{
    Args, BorrowedSceneSnapshot, BorrowedSceneStep, DeviceId, DriverModule, GroupDisposition,
    GroupMember, GroupMemberCalls, GroupOperation, GroupRequest, GroupResponse, HostCall, Instance,
    SceneAction, SceneAnimation, SceneEffect, SceneMember, SceneOperation, SceneOwnership,
    ScenePaletteColor, SceneRecall, SceneRequest, SceneResponse,
};
pub use package::{Available, Connection, Package};

/// A driver with no code behind it.
///
/// For a package whose behaviour is entirely a data table somebody else reads — a Zigbee
/// device, whose frames a coordinator decodes before core ever sees them. It answers a command
/// by saying so rather than by silence: a remote accepts none, and a consumer that sent one is
/// treating an input as the thing it was pointed at, which is worth seeing.
pub struct Inert;

impl driver_sdk::DriverModule for Inert {
    fn on_command(
        &self,
        _inst: &mut driver_sdk::Instance,
        _proxy: driver_sdk::LocalId,
        cmd: &str,
        _args: &driver_sdk::Args,
    ) -> Vec<driver_sdk::HostCall> {
        vec![driver_sdk::HostCall::warn(format!(
            "this driver is a decode table and runs no code; got `{cmd}`"
        ))]
    }
}
/// The origin of a driver that ships inside the controller's own image.
///
/// Not a label. `Runtime::remove_driver` refuses one, because a protocol stack is not an
/// optional extra and the Drivers page's Trash button is one click: a house lost Zigbee, Z-Wave
/// and every device behind them that way, and the only trace was seven fewer files in a
/// directory. There is also nothing to delete — the file is in the image, not in the house.
pub const BUNDLED_ORIGIN: &str = "bundled";

pub use plugin::Plugin;
pub use wasm::WasmDriver;
