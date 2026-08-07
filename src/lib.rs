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
//! # The six areas
//!
//! - [`proxy`] — device *classes*. One contract per class, shared by every driver, and the
//!   docs generated from them.
//! - [`driver`] — the things that speak a device protocol: the manifest that describes one,
//!   the package that ships it, the runtimes that load it, and the catalog it comes from.
//! - [`discovery`] — finding hardware on the network, and running each driver's own setup
//!   flow to adopt what it confirms.
//! - [`transport`] — the wire. Where an HTTP or TCP intention becomes packets, plus the
//!   protocols that are not HTTP: LEAP, HomeKit.
//! - [`house`] — the model of the home. Devices, wiring, rooms, AV routes, rules, and the
//!   persistence under all of it. Pure data; nothing here opens a socket.
//! - [`api`] — what is served: the HTTP API, the assistant's tool surface, MCP, and the
//!   resident-facing dashboard.
//!
//! [`runtime`] sits in the middle of all six and belongs to none of them: it is what turns a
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
//! `proxy::registry::ProxyRegistry` say which registry they are; `Index` and `ProxyRegistry`
//! sitting side by side at the top did not, and the doc comments had to disambiguate each
//! other for it.

pub mod api;
pub mod demo;
pub mod discovery;
pub mod driver;
pub mod floorplan;
pub mod house;
pub mod proxy;
pub mod runtime;
pub mod transport;
