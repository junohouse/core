//! Juno automation core.
//!
//! # How the pieces fit
//!
//! ```text
//!   proxies/*.toml ──> ProxyRegistry ──┐
//!                                       ├──> Resolved (what THIS driver can do)
//!   manifest.toml  ──> Manifest ───────┘            │
//!                                                    │
//!   Project (rooms, devices, bindings, wiring) ──────┼──> Runtime ──> Event
//!                                                    │
//!   DriverModule (declarative / python / wasm) ──────┘
//! ```
//!
//! - [`proxy`] defines device *classes*. One contract per class, shared by every driver.
//! - [`manifest`] is what a driver package declares about itself.
//! - [`project`] is the installed system: devices, bindings, wiring, rooms. Pure data.
//! - [`floorplan`] is the other half of that document: the shape somebody drew, and where
//!   the rooms and devices sit inside it.
//! - [`driver`] is the host side of a driver, and the runtimes that implement it.
//! - [`runtime`] dispatches commands and routes control connections between drivers.
//! - [`ai`] is the assistant's tool surface — ~10 tools over the proxy contracts, and the
//!   room digests that keep a local model's context small.
//! - [`mcp`] serves that same surface as the Model Context Protocol, for clients that are
//!   not the `ai` repo.
//! - [`path`] solves AV routes: source to room, through whatever is in the way.
//! - [`discovery`] runs each driver's own setup flow and adopts what it confirms.
//! - [`io`] is the wire — where an HTTP or TCP intention becomes packets.
//! - [`automation`] is the rule engine — one format for the UI, the assistant, and a text
//!   editor.
//! - [`room`] is room-level control: watch, listen, off, volume — resolved through [`path`].
//! - [`demo`] is a house with no hardware behind it — virtual devices that answer through
//!   the real contracts, for drawing a plan or showing the thing before it is installed.
//! - [`store`] persists the project, state, and history — three SQLite files.
//! - [`registry`] is the driver *catalog* — distribution, provenance, updates. Distinct
//!   from [`proxy::ProxyRegistry`], which is device-class contracts.
//! - [`docgen`] renders the proxy contracts into the public docs.
//!
//! Two invariants hold everything together:
//!
//! 1. **Nothing outside [`driver`] speaks a device protocol.** Commands cross the proxy
//!    boundary or they do not happen.
//! 2. **A driver is loaded once, not once per device.** Per-device state lives in
//!    [`driver::Instance`].

pub mod ai;
pub mod api;
pub mod automation;
pub mod bundle;
pub mod dashboard;
pub mod demo;
pub mod discovery;
pub mod docgen;
pub mod driver;
pub mod floorplan;
pub mod hap;
pub mod houses;
pub mod io;
pub mod layout;
pub mod manifest;
pub mod mcp;
pub mod mdns;
pub mod path;
pub mod project;
pub mod proxy;
pub mod registry;
pub mod room;
pub mod runtime;
pub mod ssdp;
pub mod store;

pub use driver::{DriverModule, HostCall, Instance};
pub use floorplan::Floorplan;
pub use manifest::Manifest;
pub use project::Project;
pub use registry::Index;
pub use proxy::{Proxy, ProxyRegistry, Resolved};
pub use runtime::{Event, Runtime};
