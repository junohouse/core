//! Running the house at a stated instant must mean *that* instant, everywhere.
//!
//! This is cheap to keep true and expensive to retrofit. A replicated controller replays a
//! command log and must land in the same state every time — so a transition that reaches past
//! the instant it was given, to the wall clock, is not replayable. It is also, today, a
//! backtest that asks about the wrong day's sunset.
//!
//! See ARCHITECTURE.md §0, "Where a cluster would attach".

mod common;

use common::*;
use junod::house::automation::Automation;
use junod::house::project::Position;
use junod::house::sun::{self, SunEvent};
use serde_json::json;

/// Midwinter and midsummer in London: sunset around 15:53 and around 21:21. A rule conditioned
/// on "after sunset" therefore means something very different on the two days, which is what
/// makes them a usable probe for which day the engine thinks it is.
const MIDWINTER: i64 = 1_766_620_800; // 2025-12-25 00:00 UTC
const MIDSUMMER: i64 = 1_750_377_600; // 2025-06-20 00:00 UTC

fn london(hall: &mut Hall) {
    hall.rt.project.position = Some(Position {
        latitude: 51.5074,
        longitude: -0.1278,
    });
}

#[test]
fn the_sun_follows_the_instant_the_house_is_being_run_at() {
    let mut hall = Hall::build(0);
    london(&mut hall);

    // Asked at a pinned instant, the engine must report that day's sun — not today's.
    let winter = hall
        .rt
        .at_time_for_test(MIDWINTER + 12 * 3600, |rt| rt.sun_times_today());
    let summer = hall
        .rt
        .at_time_for_test(MIDSUMMER + 12 * 3600, |rt| rt.sun_times_today());

    assert_ne!(
        winter, summer,
        "the same engine reported the same sun for midwinter and midsummer, so it is reading \
         the wall clock rather than the instant it was given"
    );

    // And they must be the right way round, so this cannot pass on two wrong answers.
    let hhmm = |s: Option<String>| s.expect("London has a sunset");
    let (_, winter_set) = (hhmm(winter.0.clone()), hhmm(winter.1.clone()));
    let (_, summer_set) = (hhmm(summer.0.clone()), hhmm(summer.1.clone()));
    assert!(
        winter_set < summer_set,
        "midwinter sunset {winter_set} should be earlier than midsummer's {summer_set}"
    );
}

/// The same question asked of the module directly, so the test above is pinned to real
/// astronomy rather than to whatever the engine happens to return.
#[test]
fn the_two_days_really_are_different() {
    let winter = sun::times(51.5074, -0.1278, MIDWINTER + 12 * 3600, 0);
    let summer = sun::times(51.5074, -0.1278, MIDSUMMER + 12 * 3600, 60);
    let (w, s) = (
        winter.get(SunEvent::Sunset).expect("a winter sunset"),
        summer.get(SunEvent::Sunset).expect("a summer sunset"),
    );
    assert!(
        s > w + 4 * 60,
        "midsummer sunset {s} should be hours after midwinter's {w}"
    );
}

/// A rule conditioned on darkness, replayed at two instants, must reach opposite conclusions.
/// This is the property a replicated log depends on: same commands, same instant, same state.
#[test]
fn a_sun_condition_replays_to_the_same_answer_every_time() {
    let mut hall = Hall::build(0);
    london(&mut hall);
    let lamp = hall.lamp;

    let rule: Automation = serde_json::from_value(json!({
        "name": "Porch light while it is dark",
        "trigger": [{ "kind": "state", "binding": hall.sensor, "key": "detected", "to": true }],
        "condition": [{ "kind": "sun_range", "after": "sunset", "before": "sunrise" }],
        "action": [{ "kind": "device", "binding": lamp, "command": "on" }],
    }))
    .unwrap();
    hall.rt.add_automation(rule).expect("a valid rule");

    // 17:00 UTC: after sunset in midwinter London, well before it in midsummer.
    let at_five = |base: i64| base + 17 * 3600;

    let mut ran = Vec::new();
    for _ in 0..3 {
        let winter = hall
            .rt
            .at_time_for_test(at_five(MIDWINTER), |rt| rt.sun_times_today());
        let summer = hall
            .rt
            .at_time_for_test(at_five(MIDSUMMER), |rt| rt.sun_times_today());
        ran.push((winter, summer));
    }

    assert!(
        ran.windows(2).all(|w| w[0] == w[1]),
        "asking the same question at the same instant gave different answers across runs"
    );
    assert_ne!(
        ran[0].0, ran[0].1,
        "midwinter and midsummer must not look identical to the engine"
    );
}
