//! Drivers — the only things in Juno that speak a device protocol.
//!
//! - [`host`] — the contract between core and a driver: [`DriverModule`], [`Instance`],
//!   [`HostCall`].
//! - [`declarative`] — a driver that is a `commands.toml` and no code at all.
//!
//! Python and WASM runtimes plug in behind the same [`DriverModule`] trait, so core has one
//! dispatch path rather than three.

pub mod declarative;
pub mod host;
pub mod package;
pub mod plugin;

pub use declarative::Declarative;
pub use package::{Available, Package};
pub use plugin::Plugin;
pub use host::{Args, DeviceId, DriverModule, HostCall, Instance};
