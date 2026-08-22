//! The drivers that ship inside core.
//!
//! Everything else core drives arrives as a `.junodrv` — built by CI from its own repo, versioned
//! and installed. These do not, and the bar for being here is narrow: a driver belongs in this
//! directory when core cannot do its job without it.
//!
//! - [`group`] — a light group has no hardware at all. It exists because core fans a command out
//!   to members, and a device with no driver behind it has no contract.
//! - [`cec`] — the line from a screen to the television it is plugged into. Behind the navigator
//!   rather than part of it: it is neither the screen nor the set, and filed as either one it
//!   made that one read wrong.
//! - [`navigator`] — a screen is placed, not driven. It finds core and draws the house by itself;
//!   what it cannot know is *which room it is in*, and putting a device in a room is how that is
//!   said everywhere else in Juno. Built in because a fresh house should not have to download a
//!   driver before it can assign the screen already showing on the television.
//! - [`service`] — Spotify Connect and AirPlay, as things a house *has*. There is nothing behind
//!   one: a service is the name of a protocol an output has to speak, and the daemon that speaks
//!   it runs on the box the speakers are wired to. Built in for the same reason a shelf is —
//!   configuration wearing a device's clothes, with nothing of anybody else's to certify.
//! - [`voice`] — the voice path is core's own: core is what tells a speaker where to send its
//!   audio. A house cannot be set up by talking to it if the driver that adopts the microphone has
//!   to be downloaded first, and certifying a driver against a protocol core itself defines is a
//!   circle.
//!
//! Being built in costs something, and it is worth naming: these ship on core's release cycle
//! rather than their own, so a fix here waits for a core release. That is the wrong trade for
//! anything that talks to somebody else's hardware over somebody else's protocol — which is why
//! Hue, Roku and the rest are packages, and why this list should stay short.
//!
//! They are otherwise ordinary. `runtime = "builtin"` in the manifest, the same `DriverModule`
//! trait a plugin implements, the same contract validation, and the same discovery: a manifest
//! here declaring `mdns` is scanned for exactly as a package's would be.

pub mod cec;
pub mod group;
pub mod navigator;
pub mod service;
pub mod voice;

/// Load every built-in, before the house is read back.
///
/// Order does not matter, but *timing* does: `restore` refuses a project whose drivers are
/// missing, and a saved house names these, so they have to be in place first.
pub fn load_all(rt: &mut crate::runtime::Runtime) -> Result<(), String> {
    group::load(rt)?;
    cec::load(rt)?;
    navigator::load(rt)?;
    service::load(rt)?;
    voice::load(rt)?;
    Ok(())
}
