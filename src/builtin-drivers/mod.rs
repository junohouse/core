//! The drivers that ship inside core.
//!
//! Everything else core drives arrives as a `.junodrv` — built by CI from its own repo, versioned
//! and installed. These do not, and the bar for being here is narrow: a driver belongs in this
//! directory when core cannot do its job without it.
//!
//! - [`group`] — a light group has no hardware at all. It exists because core fans a command out
//!   to members, and a device with no driver behind it has no contract.
//! - [`input`] — a games console has no protocol and no address, and a room still has to be able
//!   to be switched to it. The same shape as `group` from the other end: a device with no
//!   hardware behind it, so that everything *not* in the control system is still something the
//!   pathfinder can route through and a screen can draw.
//! - [`navigator`] — a screen is placed, not driven. It finds core and draws the house by itself;
//!   what it cannot know is *which room it is in*, and putting a device in a room is how that is
//!   said everywhere else in Juno. Built in because a fresh house should not have to download a
//!   driver before it can assign the screen already showing on the television.
//! - [`voice`] — the voice path is core's own: core is what tells a speaker where to send its
//!   audio. A house cannot be set up by talking to it if the driver that adopts the microphone has
//!   to be downloaded first, and certifying a driver against a protocol core itself defines is a
//!   circle.
//!
//! Nothing here is kept for compatibility. A `juno.media.service` shell lived in this directory
//! so that projects naming it would still load; it did nothing, could not be added, and every
//! reader had to work out that it was dead before ignoring it. A driver that exists only to be
//! loadable is a driver nobody can delete later, because by then no one can tell whether some
//! house still names it. Load refuses a project whose drivers are missing, and says which — that
//! is the honest failure, and it is one somebody can act on.
//!
//! Being built in costs something, and it is worth naming: these ship on core's release cycle
//! rather than their own, so a fix here waits for a core release. That is the wrong trade for
//! anything that talks to somebody else's hardware over somebody else's protocol — which is why
//! Hue, Roku and the rest are packages, and why this list should stay short.
//!
//! They are otherwise ordinary, and laid out to say so. One directory per driver, holding a
//! `manifest.toml` and the code behind it — the same shape a driver repo has, and the same file
//! `junod validate` takes from one. The manifests used to be raw strings in the middle of the
//! Rust, which made core's own drivers the only ones in Juno whose contract could not be read,
//! diffed or validated without compiling something. They are still compiled in, by `include_str!`
//! rather than by being typed into the source.
//!
//! Everything else is a package's too: `runtime = "builtin"` in the manifest, the same
//! `DriverModule` trait a plugin implements, the same contract validation, and the same
//! discovery — a manifest here declaring `mdns` is scanned for exactly as a package's would be.

pub mod garage;
pub mod group;
pub mod input;
pub mod navigator;
pub mod voice;

/// Load every built-in, before the house is read back.
///
/// Order does not matter, but *timing* does: `restore` refuses a project whose drivers are
/// missing, and a saved house names these, so they have to be in place first.
pub fn load_all(rt: &mut crate::runtime::Runtime) -> Result<(), String> {
    garage::load(rt)?;
    group::load(rt)?;
    input::load(rt)?;
    navigator::load(rt)?;
    voice::load(rt)?;
    Ok(())
}
