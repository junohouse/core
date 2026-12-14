//! A fade longer than the light can do on its own.
//!
//! A wake-up that brings the bedroom up over an hour, a sunrise over two. Most dimmers take a fade
//! time and run it themselves, which is the best possible ramp — smooth, and nothing on the
//! network until it is over — but every one has a ceiling, and the contract says what it is:
//! `ramp_rate_max_ms`. Hue's is 109 minutes, Caseta's an hour, a Z-Wave dimmer's often far less.
//! Past it the driver can only clamp, and a three-hour sunrise silently becomes a short one.
//!
//! So a `set_level` asking for more than the light can do is split here into legs the light
//! *can* do, each a hardware fade to the next point on the line. The light still does the
//! smoothing; core only hands it the next leg when the last one is over. Nothing about the command
//! changes for whoever sent it — a rule, a scene, the assistant all just ask for `ramp_ms`.
//!
//! # Touching the light ends it
//!
//! A ramp is a slow intention, and somebody reaching for the switch halfway through has changed
//! their mind. Any other command to the light ends the ramp, and so does a level reported from
//! outside the leg in flight: somebody at the wall dimmer, an app. Otherwise the next leg would
//! put back what they just changed, which is the one thing a light must never do to a person.

use crate::driver::Args;
use crate::house::project::BindingId;
use crate::runtime::{Cause, Event, Runtime};
use serde_json::{Value, json};

/// A level reported this close to the leg in flight is the leg, not a person. Dimmers report
/// whole percents and round differently; two either side absorbs that without mistaking a real
/// touch, which moves the level further than this.
const SLACK: i64 = 2;

/// One fade in progress.
///
/// ponytail: held in memory only, so a controller restarting mid-fade leaves the light at its
/// last leg. Persist beside `ScheduledActions` if a restart during a wake-up turns out to matter.
#[derive(Debug, Clone)]
pub struct Ramp {
    pub binding: BindingId,
    from: u8,
    to: u8,
    /// Unix milliseconds.
    start: i64,
    leg_ms: i64,
    legs: u32,
    /// The leg in flight, from 1.
    leg: u32,
    /// Who asked, so every leg is theirs in history rather than nobody's.
    cause: Cause,
}

impl Ramp {
    fn level_at(&self, leg: u32) -> u8 {
        let (from, to) = (i64::from(self.from), i64::from(self.to));
        (from + (to - from) * i64::from(leg) / i64::from(self.legs)) as u8
    }

    /// Whether a reported level could have come from the leg in flight.
    fn explains(&self, level: i64) -> bool {
        let (a, b) = (i64::from(self.level_at(self.leg - 1)), i64::from(self.level_at(self.leg)));
        (a.min(b) - SLACK..=a.max(b) + SLACK).contains(&level)
    }
}

impl Runtime {
    /// If this is a fade the light cannot do alone, start one here and say so. Called from the
    /// command gate after validation, so only a `ramp_ms` the contract allowed reaches it.
    pub(crate) fn begin_long_ramp(
        &mut self,
        binding: BindingId,
        cmd: &str,
        args: &Args,
        events: &mut Vec<Event>,
    ) -> Option<Result<(), crate::runtime::DispatchError>> {
        if cmd != "set_level" || self.ramping {
            return None;
        }
        let ramp_ms = args.get("ramp_ms").and_then(Value::as_u64)? as i64;
        let cap = self.contract_of(binding)?.cap("ramp_rate_max_ms").as_u64()? as i64;
        // Zero is "has not said", not "cannot fade": leave it to the driver as before.
        if cap == 0 || ramp_ms <= cap {
            return None;
        }
        let to = args.get("level").and_then(Value::as_u64)?.min(100) as u8;
        let from = self
            .state_of(binding)
            .and_then(|s| s.get("level"))
            .and_then(Value::as_u64)
            .unwrap_or(0)
            .min(100) as u8;
        let legs = (ramp_ms as u64).div_ceil(cap as u64) as u32;
        let ramp = Ramp {
            binding,
            from,
            to,
            start: self.now() * 1000,
            leg_ms: ramp_ms / i64::from(legs),
            legs,
            leg: 1,
            cause: self.cause,
        };
        self.ramps.push(ramp.clone());
        Some(self.send_leg(&ramp, events))
    }

    /// Anything else telling this light what to do ends its ramp.
    pub(crate) fn interrupt_ramp(&mut self, binding: BindingId) {
        if !self.ramping {
            self.ramps.retain(|r| r.binding != binding);
        }
    }

    /// A level arrived. If it is not the leg in flight, somebody touched the light.
    pub(crate) fn ramp_heard(&mut self, binding: BindingId, key: &str, value: &Value) {
        if key != "level" || self.ramping {
            return;
        }
        let Some(level) = value.as_i64() else { return };
        self.ramps.retain(|r| r.binding != binding || r.explains(level));
    }

    /// Hand each ramp the leg it should be on now. Returns what the legs changed, for the caller
    /// to run rules on, the same as any other tick.
    ///
    /// The leg is worked out from the clock rather than counted up by one, so a controller that
    /// was busy for three minutes lands where the line says rather than trailing it for the rest
    /// of the fade.
    pub fn tick_ramps(&mut self) -> Vec<Event> {
        let now = self.now() * 1000;
        let mut events = Vec::new();
        // Finished: the last leg was handed out when it became due, and has had its time.
        self.ramps.retain(|r| now < r.start + r.leg_ms * i64::from(r.legs));
        let due: Vec<Ramp> = self
            .ramps
            .iter()
            .filter_map(|r| {
                let leg = (((now - r.start) / r.leg_ms) as u32 + 1).min(r.legs);
                (leg > r.leg).then(|| Ramp { leg, ..r.clone() })
            })
            .collect();
        for ramp in due {
            self.ramps.retain(|r| r.binding != ramp.binding);
            self.ramps.push(ramp.clone());
            if let Err(e) = self.send_leg(&ramp, &mut events) {
                // A light that has gone away mid-fade: stop, and say so once.
                self.ramps.retain(|r| r.binding != ramp.binding);
                tracing::warn!("ramp on {} stopped: {e}", ramp.binding);
            }
        }
        events
    }

    fn send_leg(&mut self, ramp: &Ramp, events: &mut Vec<Event>) -> Result<(), crate::runtime::DispatchError> {
        let mut args = Args::new();
        args.insert("level".into(), json!(ramp.level_at(ramp.leg)));
        args.insert("ramp_ms".into(), json!(ramp.leg_ms));
        self.ramping = true;
        let out = self.as_caused_by(ramp.cause, |rt| rt.command(ramp.binding, "set_level", &args));
        self.ramping = false;
        events.extend(out?);
        Ok(())
    }
}
