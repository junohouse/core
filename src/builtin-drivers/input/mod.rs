//! Something plugged in that Juno cannot talk to — a built-in driver.
//!
//! A games console, a Blu-ray player, a laptop on the end of an HDMI lead. It has no protocol, no
//! address and no commands; what it has is a cable, and a house needs to be able to say where that
//! cable goes so a room can be switched to it.
//!
//! That is the whole job, and it is the same job [`super::group`] does from the other end: a
//! device with no hardware behind it, existing because core's own model needs a node there.
//! Without one, everything not in the control system is invisible to the pathfinder — a room with
//! a PlayStation on HDMI 3 has no way to be told to watch it, and the television's own input list
//! is the only place that fact lives.
//!
//! # It answers nothing
//!
//! There is no `on_command`, because the `input` contract has none. That is deliberate and it is
//! the reason this is not a `media_player` with its capabilities turned off: `play`, `pause` and
//! `stop` are ungated on that contract, so every console in the house would have offered a Play
//! button that reaches nothing. A control that lies about what it does is worse than no control.
//!
//! Switching *to* one of these still works, because switching is the television's job and the
//! pathfinder's — neither needs the source to cooperate.
//!
//! # What it does say
//!
//! `kind`, from the property somebody set: what is actually on the end of the cable. A screen
//! draws a games console differently from a turntable, and nobody wants to read the word "Input"
//! on a tile. Reported on every bind rather than stored once, so changing the property is enough
//! — swap the console for a laptop and the picture follows.

use crate::driver::{Args, DriverModule, HostCall, Instance};
use driver_sdk::{Candidate, Field, LocalId, SetupStep, Value, json};

pub const DRIVER_ID: &str = "juno.input";
pub const MANIFEST: &str = include_str!("manifest.toml");

/// The property an installer sets. Named as a question because that is what the row asks.
const WHAT: &str = "What is connected";

const INPUT: LocalId = 1;

pub struct Input;

/// What each choice is called on screen, and what to name the device that comes out of it.
///
/// The value is what goes in the property and reaches a screen as `kind`; the label is what the
/// person adding it reads. A house full of things called "Input" is the failure this avoids —
/// somebody adding a console and a Blu-ray player to one room needs to tell them apart in the
/// tree before they have renamed either.
const KINDS: &[(&str, &str)] = &[
    ("console", "Games console"),
    ("disc", "Blu-ray or DVD player"),
    ("computer", "Computer"),
    ("mac", "Mac"),
    ("streamer", "Streaming box"),
    ("chromecast", "Chromecast"),
    ("cable box", "Cable or satellite box"),
    ("camera", "Camera"),
    ("turntable", "Turntable"),
    ("hdmi", "Something else on HDMI"),
];

impl DriverModule for Input {
    /// One question, and it is the only thing anybody knows that core does not: what is on the
    /// end of the cable.
    ///
    /// There is nothing to discover — no protocol, no address, nothing answering — so this does
    /// not search and does not pretend to. The default `discover` returns `Done` with nothing,
    /// which is right for a driver whose hardware announces itself and wrong here: it left the
    /// wizard saying "the driver finished without offering anything to add" for a device that is
    /// always addable.
    fn discover(&self, _driver_id: &str, state: &Value, input: &Args) -> (SetupStep, Value) {
        if state.get("asked").and_then(Value::as_bool) != Some(true) {
            return (
                SetupStep::Form {
                    title: "What is plugged in?".into(),
                    body: "Something Juno cannot talk to — a games console, a disc player, a \
                           laptop on an HDMI lead. It has no controls; adding it is how the \
                           house can be switched to it, and how a screen knows what to draw."
                        .into(),
                    fields: vec![Field {
                        name: "kind".into(),
                        label: "What is connected".into(),
                        kind: "choice".into(),
                        help: "Decides the picture a screen draws for it.".into(),
                        default: Some(json!("console")),
                        options: KINDS.iter().map(|(value, _)| (*value).to_string()).collect(),
                        required: true,
                    }],
                },
                json!({ "asked": true }),
            );
        }

        let kind = input
            .get("kind")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|k| !k.is_empty())
            .unwrap_or("hdmi")
            .to_string();
        let label = KINDS
            .iter()
            .find(|(value, _)| *value == kind)
            .map(|(_, label)| (*label).to_string())
            // Anything typed in rather than picked is its own name. The list is the ones worth
            // a picture, not the ones allowed — see the manifest.
            .unwrap_or_else(|| kind.clone());

        (
            SetupStep::done(vec![Candidate {
                label,
                kind: kind.clone(),
                driver_id: DRIVER_ID.into(),
                properties: [(WHAT.to_string(), json!(kind))].into_iter().collect(),
                // Nothing was checked, because there is nothing that could be. Saying so beats
                // an empty string, which reads as a driver that forgot to fill it in.
                verified: "nothing to check — this is a cable, not a device that answers".into(),
                ..Default::default()
            }]),
            Value::Null,
        )
    }

    /// Nothing to command. The contract declares none, so nothing should ever arrive here — and
    /// saying so out loud beats returning an empty list, which reads as "did it" to a caller.
    fn on_command(
        &self,
        _inst: &mut Instance,
        _proxy: LocalId,
        cmd: &str,
        _args: &Args,
    ) -> Vec<HostCall> {
        vec![HostCall::warn(format!(
            "juno.input: nothing to send — this is a cable, not a device that listens (`{cmd}`)"
        ))]
    }

    /// What is on the end of the cable, and that it is there.
    ///
    /// `online` is true because the *binding* is: there is nothing to be unreachable. A source
    /// with no protocol cannot be asked whether it is switched on, and claiming to know would be
    /// the same lie as a Play button — so this says the input exists, not that the console is
    /// powered.
    fn on_bind(&self, inst: &mut Instance) -> Vec<HostCall> {
        let kind = inst
            .property(WHAT)
            .as_str()
            .map(str::trim)
            .filter(|k| !k.is_empty())
            .unwrap_or("hdmi")
            .to_string();

        let mut online = Args::new();
        online.insert("online".into(), json!(true));
        let mut what = Args::new();
        what.insert("kind".into(), json!(kind));
        vec![
            HostCall::notify(INPUT, "online_changed", online),
            HostCall::notify(INPUT, "kind_changed", what),
        ]
    }
}

pub fn load(rt: &mut crate::runtime::Runtime) -> Result<(), String> {
    let manifest = crate::driver::manifest::Manifest::parse(MANIFEST)
        .map_err(|e| format!("{DRIVER_ID}: {e}"))?;
    rt.load_driver_from(manifest, std::sync::Arc::new(Input), "built-in", None)
        .map_err(|errs| format!("{DRIVER_ID}: {}", errs.join(", ")))?;
    Ok(())
}
