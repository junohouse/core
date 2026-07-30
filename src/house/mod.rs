//! The house: what is installed, how it is wired, where it lives, and what it does on its own.
//!
//! Everything here is the *model*, not the machinery. A [`project::Project`] is a document —
//! pure data, no sockets, no drivers — which is what makes it something you can back up, diff,
//! and hand to another controller. [`store`] is the only part that touches a disk.
//!
//! - [`project`] — devices, wiring, and which room each is in
//! - [`room`] — the unit of intent: "watch the Roku" is a request to a room, not a device
//! - [`path`] — AV pathfinding, so nobody programs a button sequence by hand
//! - [`automation`] — rules, in one format three different authors can write
//! - [`bundle`] — a whole house as one file, credentials included
//! - [`store`] — persistence, three SQLite files, deliberately

pub mod automation;
pub mod bundle;
pub mod path;
pub mod project;
pub mod room;
pub mod store;
