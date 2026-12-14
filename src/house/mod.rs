//! The house: what is installed, how it is wired, where it lives, and what it does on its own.
//!
//! Everything here is the *model*, not the machinery. A [`project::Project`] is a document —
//! pure data, no sockets, no drivers — which is what makes it something you can back up, diff,
//! and hand to another controller. [`store`] is the only part that touches a disk.
//!
//! - [`project`] — devices, wiring, and which room each is in
//! - [`room`] — the unit of intent: "watch the Roku" is a request to a room, not a device
//! - [`path`] — AV pathfinding, so nobody programs a button sequence by hand
//! - [`apps`] — which box's "Prime Video" is the same service as which, and how each opens it
//! - [`media`] — what is playing where, and how four rooms come to be playing it together
//! - [`automation`] — rules, in one format three different authors can write
//! - [`backtest`] — what a routine would have done, replayed against history
//! - [`insight`] — reading history back as rules the household already follows by hand
//! - [`memory`] — telling the house something about itself, and why prose needs a gate
//! - [`moment`] — when it is a good time to say something unprompted
//! - [`clock`] — what time it is where the house is, DST and all
//! - [`sun`] — where the sun is, for the rules and habits that turn out to be about dusk
//! - [`bundle`] — a whole house as one file, credentials included
//! - [`store`] — persistence, three SQLite files, deliberately

pub mod apps;
pub mod automation;
pub mod backtest;
pub mod bundle;
pub mod camera;
pub mod clock;
pub mod command;
pub mod context_graph;
pub mod conversation;
pub mod insight;
pub mod learned_intent;
pub mod media;
pub mod memory;
pub mod moment;
pub mod notice;
pub mod path;
pub mod program;
pub mod ramp;
pub mod project;
pub mod room;
pub mod scene;
pub mod scheduled;
pub mod store;
pub mod sun;
pub mod working_memory;
