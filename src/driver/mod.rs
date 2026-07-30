//! Drivers — the only things in Juno that speak a device protocol.
//!
//! - [`host`] — the contract between core and a driver: [`DriverModule`], [`Instance`],
//!   [`HostCall`]. It lives in `driver-sdk`, which is public and depends on nothing of
//!   ours, so writing a driver needs no access to this repository. Re-exported here because
//!   core is on the other side of the same contract.
//! - [`declarative`] — a driver that is a `commands.toml` and no code at all.
//!
//! Python and WASM runtimes plug in behind the same [`DriverModule`] trait, so core has one
//! dispatch path rather than three.

pub mod catalog;
pub mod declarative;
pub mod manifest;
pub mod package;
pub mod plugin;

pub use driver_sdk::host;

pub use declarative::Declarative;
pub use host::{Args, DeviceId, DriverModule, HostCall, Instance};
pub use package::{Available, Package};
pub use plugin::Plugin;
