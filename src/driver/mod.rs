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
//! Python and WASM runtimes plug in behind the same [`DriverModule`] trait, so core has one
//! dispatch path rather than three.

pub mod adapter;
pub mod catalog;
pub mod declarative;
pub mod dummy;
pub mod lint;
pub use driver_sdk::manifest;
pub use driver_sdk::package;
pub mod plugin;

pub use driver_sdk::host;

pub use adapter::{Adapter, Adapters, Handles, Node, RemoteModule, Up};
pub use declarative::Declarative;
pub use host::{Args, DeviceId, DriverModule, HostCall, Instance};
pub use package::{Available, Package};
pub use plugin::Plugin;
