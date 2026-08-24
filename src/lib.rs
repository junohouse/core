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
//!   DriverModule (declarative / native / wasm) ──────┘
//! ```
//!
//! # The five areas
//!
//! Device *classes* are not among them. A proxy contract is [`driver_sdk::proxy`]'s, along
//! with the reference generated from it — a driver author has to be able to read and check
//! against both, and this repository is private. Core is a consumer of those contracts like
//! anything else, so it imports them rather than re-exporting them under a name of its own.
//!
//! - [`driver`] — the things that speak a device protocol: the manifest that describes one,
//!   the package that ships it, the runtimes that load it, and the catalog it comes from.
//! - [`discovery`] — finding hardware on the network, and running each driver's own setup
//!   flow to adopt what it confirms.
//! - [`transport`] — the wire. Where an HTTP or TCP intention becomes packets, plus the
//!   protocols that are not HTTP: LEAP, HomeKit.
//! - [`house`] — the model of the home. Devices, wiring, rooms, AV routes, rules, and the
//!   persistence under all of it. Pure data; nothing here opens a socket.
//! - [`api`] — what is served: the HTTP API, the assistant's tool surface, and MCP. Data
//!   only — the web UIs are their own processes and reach this over HTTP like any client.
//!
//! [`runtime`] sits in the middle of all five and belongs to none of them: it is what turns a
//! command on a binding into whatever actually has to happen.
//!
//! # Two invariants hold it together
//!
//! 1. **Nothing outside [`driver`] speaks a device protocol.** Commands cross the proxy
//!    boundary or they do not happen.
//! 2. **A driver is loaded once, not once per device.** Per-device state lives in
//!    [`driver::Instance`].
//!
//! # Paths are not flattened
//!
//! There are deliberately no re-exports at the crate root. `driver::catalog::Index` and
//! `driver_sdk::proxy::registry::ProxyRegistry` say which registry they are; `Index` and
//! `ProxyRegistry` sitting side by side at the top did not, and the doc comments had to
//! disambiguate each other for it.

pub mod api;
// The directory is hyphenated to read as a name rather than as a Rust path — `builtin-drivers`
// is what it is, and the underscore in the module path is Rust's constraint, not the concept's.
#[path = "builtin-drivers/mod.rs"]
pub mod builtin_drivers;
pub mod demo;
// A developer's checkout, pulling and restarting itself from the configurator. Compiled only
// when `run.sh` finds a git repository with a remote that answers, so a controller in a house
// does not contain it at all — see `dev`.
#[cfg(feature = "devtools")]
pub mod dev;
pub mod discovery;
pub mod driver;
pub mod floorplan;
// Re-exported at the root because it was here first and is named in a few hundred places, in
// tests most of all. Moving the file is worth doing; making every caller say where it moved to
// is not.
pub use builtin_drivers::group;
pub mod house;
// Named `log` and not `logging` because that is what it is, and the `log` crate is not a
// dependency here — there is nothing for it to shadow.
pub mod log;
pub mod runtime;
pub mod site;
pub mod transport;
pub mod world;
