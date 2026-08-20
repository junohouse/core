//! Everything that changes the house, as data.
//!
//! # Why data and not a closure
//!
//! The obvious way to give the house a single owner is a channel of closures: send
//! `|rt| rt.command(..)`, the owner runs it, nobody holds a lock. That version was considered
//! and is not this, for two reasons.
//!
//! **It enforces nothing.** A closure is code, and code can open a socket. Running it on the
//! owning thread blocks that thread exactly as holding the lock blocked every other caller —
//! the hazard moves, it does not go away. A command is *data*: there is no body to put a
//! network call inside, so the thing §0's first invariant forbids becomes unsayable rather
//! than discouraged.
//!
//! **It cannot be replicated.** A second controller has to receive what happened, and a boxed
//! closure does not cross a wire. An actor whose input is an ordered stream of *serializable*
//! commands, applied by deterministic transitions, is the definition of a replicated state
//! machine — which is why this type exists before there is a second box to run one on, and why
//! `tests/determinism.rs` came first. See ARCHITECTURE.md §0d.
//!
//! # What is here and what is not
//!
//! The **data plane**: what a keypad, a rule, the assistant or a device report does at
//! runtime. That is the stream a replica would replay, and it is the hot path.
//!
//! Not the control plane. Adding a device, drawing a floorplan, editing a rule — those are
//! programming changes, they go through checked methods that validate before they mutate, and
//! a replica catching up wants the resulting project rather than the keystrokes that made it.
//!
//! # The clock arrives with the command
//!
//! `at` is carried, never read from the wall inside `apply`. Replaying a command has to reach
//! the same state as running it did, and a transition that consults the clock cannot — which
//! is the whole of `tests/determinism.rs`, and why `Runtime::now` is injectable.

use crate::driver::{Args, DeviceId};
use crate::house::project::{BindingId, RoomId};
use crate::house::room::Outcome;
use crate::runtime::{Cause, Runtime};
use serde::{Deserialize, Serialize};

/// One thing that happened to the house.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum Command {
    /// A command on one binding — a keypad press, a rule's action, a tool call.
    Device {
        binding: BindingId,
        command: String,
        #[serde(default)]
        args: Args,
    },
    /// A command on a room, which fans out to whatever is in it.
    Room {
        room: RoomId,
        command: String,
        #[serde(default)]
        args: Args,
    },
    /// A device said something: a state change, a button, a poll's answer. The largest share
    /// of the stream in a running house, and the only one nobody asked for.
    Report {
        device: DeviceId,
        note: String,
        #[serde(default)]
        args: Args,
    },
}

/// A command, with everything `apply` needs that is not the command itself.
///
/// Who caused it, because history is worth nothing without it — the miner reads a rule's own
/// doing back as evidence for the rule if it cannot tell them apart. And when, because a
/// transition may not ask the wall.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Issued {
    pub command: Command,
    pub cause: Cause,
    /// Unix seconds. Carried so that replaying reaches the same state as running did.
    pub at: i64,
}

impl Issued {
    pub fn new(command: Command, cause: Cause, at: i64) -> Issued {
        Issued { command, cause, at }
    }

    /// Carry it out.
    ///
    /// Everything this does is in memory: it decides what should happen and puts the wire work
    /// on the outbox for [`crate::transport::pump`] to perform with nothing held. That is not a
    /// convention here, it is the shape — there is nowhere in a `Command` to put a socket.
    ///
    /// The answer is a room's [`Outcome`] whatever the command was. A device command and a
    /// report fill only `events`; a room command fans out to several devices and fills `steps`
    /// and `problems` too. One type rather than a union because `Outcome` already *is* the
    /// union — and because collapsing a room's per-device problems into a flat event list is
    /// how a caller comes to report success for a room where two of six devices refused.
    pub fn apply(self, rt: &mut Runtime) -> Result<Outcome, String> {
        let Issued { command, cause, at } = self;
        rt.at_time(at, |rt| {
            rt.as_caused_by(cause, |rt| match command {
                // `command_and_fire`, not `command`. A device command changed the house and
                // then did not run the rules that change should have set off: turning a lamp
                // on from the UI wrote `on = true` to state and to history, and a rule reading
                // "when this lamp comes on" never heard about it. Every door in — the
                // configurator, the assistant, a keypad — arrives here, so every one of them
                // was silently rule-less.
                //
                // Same reasoning as `Report` below for why the firing belongs *inside* the
                // transition rather than at the callers: a replica replaying this command runs
                // the same rules against the same state itself, so the rules must not also be
                // recorded as separate commands in the stream.
                Command::Device {
                    binding,
                    command,
                    args,
                } => rt
                    .command_and_fire(binding, &command, &args)
                    .map(|(events, fired)| Outcome {
                        events,
                        fired,
                        ..Outcome::default()
                    })
                    .map_err(|e| e.to_string()),
                // A room command fans out to several bindings and collects their events as it
                // goes; the rules run once, at the end, on everything it did. Firing per step
                // would run a rule against a room half-changed.
                Command::Room {
                    room,
                    command,
                    args,
                } => rt.room_command(room, &command, &args).map(|mut outcome| {
                    outcome.fired = rt.fire(&outcome.events);
                    outcome
                }),
                // The rules this wakes are *not* separately part of the stream, and must not
                // be: a replica replaying this report runs the same rules against the same
                // state and issues the same commands itself. Recording them too would apply
                // every automation twice. That is why `fire` stays inside the transition and
                // why `Runtime::command` remains reachable directly from the rule engine.
                Command::Report { device, note, args } => rt
                    .deliver_and_fire(device, &note, &args)
                    .map(|(events, fired)| Outcome {
                        events,
                        fired,
                        ..Outcome::default()
                    })
                    .map_err(|e| e.to_string()),
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::Surface;
    use serde_json::json;

    /// A command has to survive the wire, because the point of it being data is that a second
    /// controller receives it. Asserted through the serialized form rather than by cloning, so
    /// a field that stops being carried fails here.
    #[test]
    fn a_command_is_the_same_command_after_a_round_trip() {
        let issued = Issued::new(
            Command::Device {
                binding: 7,
                command: "set_level".into(),
                args: Args::from([("level".to_string(), json!(40))]),
            },
            Cause::Person(Surface::Voice),
            1_700_000_000,
        );

        let wire = serde_json::to_string(&issued).expect("a command serializes");
        let back: Issued = serde_json::from_str(&wire).expect("and comes back");

        assert_eq!(back.command, issued.command);
        assert_eq!(back.at, issued.at, "the clock has to travel with it");
        assert_eq!(
            back.cause, issued.cause,
            "whose doing it was has to travel with it — a replica that attributes a rule's \
             work to a person feeds the miner its own output as fresh evidence"
        );
        assert!(
            wire.contains("\"do\":\"device\"") && wire.contains("\"level\":40"),
            "{wire}"
        );
    }

    /// The property a replica depends on, and the reason this is data: the same commands, in
    /// the same order, at the same instants, reach the same house. If this ever fails, the
    /// cluster design fails with it — and it would fail silently, as a controller that
    /// disagrees with its own replica about whether a door is locked.
    #[test]
    fn replaying_a_stream_reaches_the_same_house() {
        use crate::house::project::Position;

        // Every command lands on a *different* binding, so each one leaves its own mark. An
        // earlier version drove one lamp through on / 40 / 85, where dropping the first
        // command still converged on the same answer — a replay test that cannot tell a
        // dropped command from a delivered one is not testing replay.
        let log = |rt: &mut Runtime, lamps: &[BindingId]| {
            lamps
                .iter()
                .enumerate()
                .map(|(n, lamp)| {
                    let issued = Issued::new(
                        Command::Device {
                            binding: *lamp,
                            command: "set_level".into(),
                            args: Args::from([(
                                "level".to_string(),
                                json!(20 + (n as u64 + 1) * 15),
                            )]),
                        },
                        if n % 2 == 0 {
                            Cause::Person(Surface::Voice)
                        } else {
                            Cause::Automation(1)
                        },
                        1_700_000_000 + n as i64 * 60,
                    );
                    issued
                        .clone()
                        .apply(rt)
                        .expect("every command in the stream is a valid one");
                    issued
                })
                .collect::<Vec<_>>()
        };

        // Two houses that started identical, given the same stream.
        let build = || {
            let mut rt = crate::demo::house(
                driver_sdk::proxy::ProxyRegistry::bundled().expect("contracts load"),
            )
            .expect("a demo house");
            rt.project.position = Some(Position {
                latitude: 51.5,
                longitude: -0.1,
            });
            rt
        };

        let (mut first, mut second) = (build(), build());
        let lamps: Vec<BindingId> = first
            .project
            .bindings
            .iter()
            .filter(|b| b.proxy_type == "light")
            .map(|b| b.id)
            .take(4)
            .collect();
        assert!(
            lamps.len() >= 3,
            "the demo house should have several lights"
        );

        let stream = log(&mut first, &lamps);
        for issued in stream {
            // Through the wire, not by cloning in memory: what a replica would actually get.
            let wire = serde_json::to_string(&issued).unwrap();
            let received: Issued = serde_json::from_str(&wire).unwrap();
            let _ = received.apply(&mut second);
        }

        assert_eq!(
            first.observable(),
            second.observable(),
            "the replica disagrees with the house it replayed"
        );

        // ...and the comparison has to be able to tell houses apart, or the assertion above is
        // worth nothing. A house that received none of the stream must not look the same.
        assert_ne!(
            first.observable(),
            build().observable(),
            "`observable` cannot see the difference the stream made, so it cannot see a \
             replica that got it wrong either"
        );
    }
}
