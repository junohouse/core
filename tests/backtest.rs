//! Replaying a routine against history, and what proposing one costs.
//!
//! The backtester exists because "the pattern held" and "living with the rule would have been
//! fine" are different claims, and only the second one is what a household is actually agreeing
//! to. These tests are mostly about the gap between them.

mod common;

use common::*;
use junod::house::backtest;
use junod::house::insight;
use junod::house::store::{Intent, Store};
use junod::runtime::{Cause, Journalled, Surface};
use serde_json::json;

/// Monday 5 January 2026, midnight UTC.
// Local midnight, not UTC midnight. `backtest` asks whether a routine fired in the small hours
// using the *house's* clock, so a fixture anchored to UTC puts its 02:00 events at 21:00 local
// and the check it exists to make never triggers. +5h is EST, which is what this January date is.
const MONDAY: i64 = 1_767_571_200 + 5 * 3600;

fn now_after(days: i64) -> i64 {
    MONDAY + days * 86_400 + 23 * 3600
}

fn state(binding: u32, key: &str, value: serde_json::Value, cause: Cause) -> Journalled {
    Journalled::State {
        binding,
        key: key.into(),
        value,
        cause,
        by: Default::default(),
    }
}

/// A month of evenings: the hall trips, somebody switches the light on, the hall empties, and the
/// light goes off `gap` seconds later.
fn evenings(store: &Store, hall: &Hall, days: i64, gap: i64) {
    for day in 0..days {
        let evening = MONDAY + day * 86_400 + 19 * 3600;
        for (at, entry) in [
            (
                evening,
                state(hall.sensor, "detected", json!(true), Cause::Device),
            ),
            (
                evening + 10,
                state(hall.lamp, "on", json!(true), Cause::Person(Surface::Voice)),
            ),
            (
                evening + 300,
                state(hall.sensor, "detected", json!(false), Cause::Device),
            ),
            (
                evening + 300 + gap,
                state(hall.lamp, "on", json!(false), Cause::Person(Surface::Voice)),
            ),
        ] {
            store.record_at(at, &[entry]).unwrap();
        }
    }
}

fn off_when_empty(hall: &Hall, wait: u32) -> junod::house::automation::Automation {
    serde_json::from_value(json!({
        "name": "Hall light off when empty",
        "trigger": [{ "kind": "state_for", "binding": hall.sensor, "key": "detected",
                      "to": false, "for_seconds": wait }],
        "action": [{ "kind": "device", "binding": hall.lamp, "command": "off" }],
    }))
    .unwrap()
}

#[test]
fn a_routine_is_replayed_against_what_the_house_actually_did() {
    let hall = Hall::build(0);
    let store = Store::memory().unwrap();
    evenings(&store, &hall, 20, 600);
    let now = now_after(20);

    let result = backtest::run(&hall.rt, &store, &off_when_empty(&hall, 600), MONDAY, now).unwrap();
    // Twenty quiet halls, each followed by ten minutes of quiet, so twenty firings.
    assert_eq!(result.fired, 20, "{}", result.summary);
    assert_eq!(result.days, 20);
    assert!(result.summary.contains("20 times"), "{}", result.summary);
}

#[test]
fn a_wait_the_house_kept_interrupting_would_not_have_fired() {
    // The cancellable-timer semantics, replayed. If the hall goes quiet and then busy again before
    // the wait is up, that firing never happens — and a backtester that ignored this would
    // overstate every "off when the room empties" routine there is.
    let hall = Hall::build(0);
    let store = Store::memory().unwrap();
    for day in 0..20 {
        let evening = MONDAY + day * 86_400 + 19 * 3600;
        store
            .record_at(
                evening,
                &[state(hall.sensor, "detected", json!(false), Cause::Device)],
            )
            .unwrap();
        // Somebody walks back through two minutes later, every single evening.
        store
            .record_at(
                evening + 120,
                &[state(hall.sensor, "detected", json!(true), Cause::Device)],
            )
            .unwrap();
    }

    let result = backtest::run(
        &hall.rt,
        &store,
        &off_when_empty(&hall, 600),
        MONDAY,
        now_after(20),
    )
    .unwrap();
    assert_eq!(
        result.fired, 0,
        "the wait was reset every time: {}",
        result.summary
    );
    assert_eq!(result.plausible(), Some("it would never have fired"));
}

#[test]
fn a_routine_that_would_have_interrupted_the_television_says_so() {
    // The number that matters most, and the one no correlation can produce. A routine can clear
    // every threshold and still be something people would have resented six evenings running.
    let mut hall = Hall::build(0);
    let telly = hall.add_tv();
    let store = Store::memory().unwrap();

    for day in 0..20 {
        let evening = MONDAY + day * 86_400 + 20 * 3600;
        // The telly goes on and stays on.
        store
            .record_at(
                evening - 3600,
                &[state(telly, "on", json!(true), Cause::Person(Surface::Ui))],
            )
            .unwrap();
        store
            .record_at(
                evening,
                &[state(hall.sensor, "detected", json!(false), Cause::Device)],
            )
            .unwrap();
        store
            .record_at(
                evening + 3600,
                &[state(telly, "on", json!(false), Cause::Person(Surface::Ui))],
            )
            .unwrap();
    }

    let result = backtest::run(
        &hall.rt,
        &store,
        &off_when_empty(&hall, 600),
        MONDAY,
        now_after(20),
    )
    .unwrap();
    assert_eq!(result.fired, 20);
    assert_eq!(result.while_playing, 20, "every one landed mid-programme");
    assert_eq!(
        result.plausible(),
        Some("it would often have interrupted something playing"),
    );
}

#[test]
fn a_routine_that_would_have_fired_all_night_is_refused() {
    // A sensor on a through-route. The habit was real in the evenings; the *rule* fires every time
    // the corridor goes quiet, which is all night, and that is invisible to the correlation.
    let hall = Hall::build(0);
    let store = Store::memory().unwrap();
    for day in 0..20 {
        for hour in [1, 2, 3, 4] {
            let at = MONDAY + day * 86_400 + hour * 3600;
            store
                .record_at(
                    at,
                    &[state(hall.sensor, "detected", json!(false), Cause::Device)],
                )
                .unwrap();
            store
                .record_at(
                    at + 1200,
                    &[state(hall.sensor, "detected", json!(true), Cause::Device)],
                )
                .unwrap();
        }
    }

    let result = backtest::run(
        &hall.rt,
        &store,
        &off_when_empty(&hall, 600),
        MONDAY,
        now_after(20),
    )
    .unwrap();
    assert!(result.small_hours > 0, "{}", result.summary);
    assert_eq!(
        result.plausible(),
        Some("it would mostly have fired in the middle of the night"),
    );
}

#[test]
fn a_routine_that_would_have_changed_nothing_is_refused() {
    // The light was already off every time. A rule that agrees with the house is fine; a rule that
    // *only ever* agrees with it is a rule with no reason to exist.
    let hall = Hall::build(0);
    let store = Store::memory().unwrap();
    for day in 0..20 {
        let evening = MONDAY + day * 86_400 + 19 * 3600;
        store
            .record_at(
                evening - 60,
                &[state(
                    hall.lamp,
                    "on",
                    json!(false),
                    Cause::Person(Surface::Ui),
                )],
            )
            .unwrap();
        store
            .record_at(
                evening,
                &[state(hall.sensor, "detected", json!(false), Cause::Device)],
            )
            .unwrap();
        store
            .record_at(
                evening + 1200,
                &[state(hall.sensor, "detected", json!(true), Cause::Device)],
            )
            .unwrap();
    }

    let result = backtest::run(
        &hall.rt,
        &store,
        &off_when_empty(&hall, 600),
        MONDAY,
        now_after(20),
    )
    .unwrap();
    assert_eq!(result.fired, result.redundant, "{}", result.summary);
    assert_eq!(
        result.plausible(),
        Some("it would never have changed anything")
    );
}

#[test]
fn a_condition_is_evaluated_against_the_state_at_the_time() {
    // Not against state now, which would be an entirely different question and a much easier one.
    let hall = Hall::build(0);
    let store = Store::memory().unwrap();
    // The light goes off twenty minutes after the hall empties, and the routine waits ten — so at
    // the moment the routine would fire, the light is still on. (Making those the same number puts
    // the firing and the switch-off in the same second, and the condition reads the switch-off.)
    evenings(&store, &hall, 20, 1200);

    let mut with_condition = off_when_empty(&hall, 600);
    with_condition.conditions = serde_json::from_value(json!([
        { "kind": "state", "binding": hall.lamp, "key": "on", "value": true }
    ]))
    .unwrap();

    let result = backtest::run(&hall.rt, &store, &with_condition, MONDAY, now_after(20)).unwrap();
    // The light was on at each of those moments, because somebody had switched it on when they
    // came in — so the condition held and the count is unchanged.
    assert_eq!(result.fired, 20, "{}", result.summary);

    // Invert it, and none of them survive.
    let mut inverted = off_when_empty(&hall, 600);
    inverted.conditions = serde_json::from_value(json!([
        { "kind": "state", "binding": hall.lamp, "key": "on", "value": false }
    ]))
    .unwrap();
    assert_eq!(
        backtest::run(&hall.rt, &store, &inverted, MONDAY, now_after(20))
            .unwrap()
            .fired,
        0
    );
}

#[test]
fn a_scheduled_routine_is_replayed_over_the_days_it_would_have_run() {
    let hall = Hall::build(0);
    let store = Store::memory().unwrap();
    // Some history, so the window has an age.
    evenings(&store, &hall, 20, 600);

    let weekday_only: junod::house::automation::Automation = serde_json::from_value(json!({
        "name": "Morning lamp",
        "trigger": [{ "kind": "time", "at": "07:00", "days": [1, 2, 3, 4, 5] }],
        "action": [{ "kind": "device", "binding": hall.lamp, "command": "on" }],
    }))
    .unwrap();

    let result = backtest::run(&hall.rt, &store, &weekday_only, MONDAY, now_after(20)).unwrap();
    // Twenty-one days from a Monday holds fifteen weekdays.
    assert!(
        (14..=16).contains(&result.fired),
        "{} — {}",
        result.fired,
        result.summary
    );
    assert_eq!(
        result.small_hours, 0,
        "seven in the morning is not the small hours"
    );
}

#[test]
fn a_routine_that_feeds_back_into_itself_is_flagged() {
    // Replay is not simulation: the actions' consequences are not modelled, so a routine whose
    // action changes what its own trigger reads has counts that are an upper bound. Said out loud
    // rather than quietly wrong.
    let hall = Hall::build(0);
    let store = Store::memory().unwrap();
    evenings(&store, &hall, 20, 600);

    let feedback: junod::house::automation::Automation = serde_json::from_value(json!({
        "name": "Odd one",
        "trigger": [{ "kind": "state", "binding": hall.lamp, "key": "on", "to": true }],
        "action": [{ "kind": "device", "binding": hall.lamp, "command": "off" }],
    }))
    .unwrap();
    assert!(
        backtest::run(&hall.rt, &store, &feedback, MONDAY, now_after(20))
            .unwrap()
            .self_affecting
    );
    assert!(
        !backtest::run(
            &hall.rt,
            &store,
            &off_when_empty(&hall, 600),
            MONDAY,
            now_after(20)
        )
        .unwrap()
        .self_affecting
    );
}

#[test]
fn three_days_of_history_is_not_a_verdict() {
    let hall = Hall::build(0);
    let store = Store::memory().unwrap();
    evenings(&store, &hall, 3, 600);

    let result = backtest::run(
        &hall.rt,
        &store,
        &off_when_empty(&hall, 600),
        MONDAY,
        now_after(3),
    )
    .unwrap();
    assert_eq!(
        result.plausible(),
        Some("not enough history to say what this would have done"),
    );
}

// ---------------------------------------------------------------------------------------
// Proposals
// ---------------------------------------------------------------------------------------

/// A proposal in the shape a model posts.
fn proposal(when: &str, then: &str, within: i64) -> insight::Proposal {
    serde_json::from_value(json!({
        "because": "they seem to go together",
        "routine": {
            "name": "Hall light with movement",
            "when_device": when,
            "when_key": "detected",
            "when_becomes": true,
            "then": [{ "device": then, "command": "on" }],
        },
        "claim": {
            "when_device": when,
            "when_key": "detected",
            "when_becomes": true,
            "then_device": then,
            "then_key": "on",
            "then_becomes": true,
            "within_seconds": within,
        },
    }))
    .unwrap()
}

#[test]
fn a_proposal_whose_claim_holds_is_kept_with_cores_own_numbers() {
    let hall = Hall::build(0);
    let store = Store::memory().unwrap();
    evenings(&store, &hall, 20, 600);
    let now = now_after(20);

    let kept = insight::propose(
        &hall.rt,
        &store,
        &proposal("Hall Sensor", "Hall Light", 60),
        now,
    )
    .expect("the claim holds");
    assert_eq!(kept.kind, "proposed");
    assert_eq!(kept.support, 20, "measured, not asserted");
    // The evidence sentence is built from what core counted — a proposer cannot write this.
    assert!(kept.evidence.contains("20 of 20"), "{}", kept.evidence);
    // And it is waiting for review like anything else, not offerable yet.
    assert!(insight::pending(&hall.rt, &store, now).unwrap().is_empty());
    assert_eq!(insight::awaiting_review(&hall.rt, &store).unwrap().len(), 1);
}

#[test]
fn a_proposal_whose_claim_does_not_hold_is_refused() {
    // The load-bearing test. A model may propose anything; it may not assert that the household
    // did something they did not do, because the number is core's.
    let hall = Hall::build(0);
    let store = Store::memory().unwrap();
    // Sensor trips every evening. Nobody ever touches the light.
    for day in 0..20 {
        let at = MONDAY + day * 86_400 + 19 * 3600;
        store
            .record_at(
                at,
                &[state(hall.sensor, "detected", json!(true), Cause::Device)],
            )
            .unwrap();
    }

    let refused = insight::propose(
        &hall.rt,
        &store,
        &proposal("Hall Sensor", "Hall Light", 60),
        now_after(20),
    )
    .expect_err("nothing followed, so the claim is false");
    assert!(refused.because.contains("evidence"), "{}", refused.because);
    assert!(
        insight::awaiting_review(&hall.rt, &store)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_proposal_naming_a_device_that_does_not_exist_is_refused() {
    let hall = Hall::build(0);
    let store = Store::memory().unwrap();
    evenings(&store, &hall, 20, 600);

    let refused = insight::propose(
        &hall.rt,
        &store,
        &proposal("Hall Sensor", "Porch Light", 60),
        now_after(20),
    )
    .expect_err("there is no porch light");
    assert!(
        refused.because.contains("does not fit"),
        "{}",
        refused.because
    );
}

#[test]
fn a_proposal_the_household_already_turned_down_cannot_come_back() {
    // A model rediscovering a dismissed routine must not get it back in front of anybody. Same
    // fingerprint, same permanence — otherwise "never ask me again" lasts until the next pass.
    let hall = Hall::build(0);
    let store = Store::memory().unwrap();
    evenings(&store, &hall, 20, 600);
    let now = now_after(20);

    let first = insight::propose(
        &hall.rt,
        &store,
        &proposal("Hall Sensor", "Hall Light", 60),
        now,
    )
    .expect("kept once");
    store
        .set_suggestion_status(first.id, insight::Status::Dismissed.tag(), 0)
        .unwrap();

    let refused = insight::propose(
        &hall.rt,
        &store,
        &proposal("Hall Sensor", "Hall Light", 60),
        now,
    )
    .expect_err("it was turned down");
    assert!(
        refused.because.contains("suggested before"),
        "{}",
        refused.because
    );
}

#[test]
fn a_proposal_that_would_be_a_nuisance_to_live_with_is_refused() {
    // The claim holds perfectly and the routine is *still* wrong, because a correlation cannot see
    // what having the rule would have felt like. Every single one of those evenings, the household
    // was in front of the television — so the rule the numbers endorse is one that would have
    // interrupted them twenty times running.
    //
    // This is the case no detector can catch, and the reason the replay sits in the propose path
    // rather than only in the review pane.
    let mut hall = Hall::build(0);
    let telly = hall.add_tv();
    let store = Store::memory().unwrap();

    for day in 0..20 {
        let evening = MONDAY + day * 86_400 + 20 * 3600;
        store
            .record_at(
                evening - 1800,
                &[state(telly, "on", json!(true), Cause::Person(Surface::Ui))],
            )
            .unwrap();
        store
            .record_at(
                evening,
                &[state(hall.sensor, "detected", json!(true), Cause::Device)],
            )
            .unwrap();
        store
            .record_at(
                evening + 10,
                &[state(
                    hall.lamp,
                    "on",
                    json!(true),
                    Cause::Person(Surface::Voice),
                )],
            )
            .unwrap();
        store
            .record_at(
                evening + 3600,
                &[state(telly, "on", json!(false), Cause::Person(Surface::Ui))],
            )
            .unwrap();
        store
            .record_at(
                evening + 3660,
                &[state(
                    hall.lamp,
                    "on",
                    json!(false),
                    Cause::Person(Surface::Voice),
                )],
            )
            .unwrap();
    }

    let refused = insight::propose(
        &hall.rt,
        &store,
        &proposal("Hall Sensor", "Hall Light", 60),
        now_after(20),
    )
    .expect_err("the claim holds but living with it would not have been fine");
    assert!(
        refused.because.contains("replaying"),
        "{} / {}",
        refused.because,
        refused.detail
    );
    assert!(refused.detail.contains("interrupted"), "{}", refused.detail);
}

#[test]
fn a_claim_about_other_devices_cannot_be_attached_to_a_routine() {
    // The most dangerous shape of wrong there is, because every number on the screen would be
    // honest — a true claim about one pair of devices, presented as evidence for a rule about
    // another. Refused on identity, not on plausibility.
    let mut hall = Hall::build(0);
    let study_lamp = hall.add_second_lamp("Study Light");
    let store = Store::memory().unwrap();
    evenings(&store, &hall, 20, 1200);

    let mismatched: insight::Proposal = serde_json::from_value(json!({
        "because": "look at these numbers",
        "routine": {
            "name": "Study light with hall movement",
            "when_device": "Hall Sensor",
            "when_key": "detected",
            "when_becomes": true,
            // The routine acts on the study light...
            "then": [{ "device": "Study Light", "command": "on" }],
        },
        // ...but the evidence is about the hall light, and it is entirely true.
        "claim": {
            "when_device": "Hall Sensor",
            "when_key": "detected",
            "when_becomes": true,
            "then_device": "Hall Light",
            "then_key": "on",
            "then_becomes": true,
            "within_seconds": 60,
        },
    }))
    .unwrap();
    let _ = study_lamp;

    let refused = insight::propose(&hall.rt, &store, &mismatched, now_after(20))
        .expect_err("the evidence is about a different light");
    assert!(
        refused.because.contains("different devices"),
        "{}",
        refused.because
    );
}

// ---------------------------------------------------------------------------------------
// What was asked for
// ---------------------------------------------------------------------------------------

#[test]
fn a_request_that_failed_is_the_clearest_thing_a_household_ever_says() {
    // Under an effects-only history this left no trace at all: the request changed nothing, so
    // nothing was recorded. Eleven attempts at a light that does not exist is somebody telling the
    // house exactly what they want it to have.
    let store = Store::memory().unwrap();
    let now = junod::house::automation::unix_now();
    for i in 0..11 {
        store
            .record_intent_at(
                now - (i as i64) * 3600,
                &Intent {
                    surface: "voice".into(),
                    room: Some(1),
                    said: if i % 2 == 0 {
                        "turn on the porch light".into()
                    } else {
                        "porch light on".into()
                    },
                    tool: "device_command".into(),
                    target: "porch light".into(),
                    outcome: "not_found".into(),
                    detail: "nothing here matches `porch light`".into(),
                    ..Default::default()
                },
            )
            .unwrap();
    }
    // And one that worked, which must not show up as unmet.
    store
        .record_intent_at(
            now,
            &Intent {
                surface: "voice".into(),
                said: "turn on the hall light".into(),
                tool: "device_command".into(),
                target: "hall light".into(),
                outcome: "ok".into(),
                ..Default::default()
            },
        )
        .unwrap();

    let unmet = store.unmet_requests(now - 86_400, 10).unwrap();
    assert_eq!(unmet.len(), 1, "{unmet:?}");
    assert_eq!(unmet[0].target, "porch light");
    assert_eq!(unmet[0].times, 11);
    assert_eq!(
        unmet[0].phrasings, 2,
        "two ways of asking for the same thing"
    );

    let (total, refused) = store.intent_summary(now - 86_400).unwrap();
    assert_eq!((total, refused), (12, 11));
}

#[test]
fn how_somebody_asked_is_recorded_because_the_surfaces_are_not_equal_evidence() {
    // Somebody who *said* it chose it deliberately; somebody dragging a slider may be fiddling.
    // Mining that cannot tell them apart throws that difference away.
    let store = Store::memory().unwrap();
    let now = junod::house::automation::unix_now();
    store
        .record_at(
            now - 60,
            &[
                state(4, "on", json!(true), Cause::Person(Surface::Voice)),
                state(5, "on", json!(true), Cause::Person(Surface::Ui)),
                state(6, "on", json!(true), Cause::Person(Surface::Panel)),
            ],
        )
        .unwrap();

    // All three are a person, whichever surface they used.
    for binding in [4, 5, 6] {
        assert_eq!(
            store
                .reached_by_person(binding, "on", &json!(true), now - 120)
                .unwrap()
                .len(),
            1,
            "binding {binding} should count as a person"
        );
    }
}

// ---------------------------------------------------------------------------------------
// Risk
// ---------------------------------------------------------------------------------------

#[test]
fn a_lock_is_held_to_a_higher_standard_than_a_lamp() {
    // One flat threshold is calibrated to nothing. Being wrong about a lamp costs somebody reaching
    // for a switch; being wrong about a lock is a way into the house.
    let mut hall = Hall::build(0);
    let lock = hall.add_lock();

    let lamp_rule: junod::house::automation::Automation = serde_json::from_value(json!({
        "name": "lamp", "trigger": [{ "kind": "time", "at": "19:00" }],
        "action": [{ "kind": "device", "binding": hall.lamp, "command": "on" }],
    }))
    .unwrap();
    let lock_rule: junod::house::automation::Automation = serde_json::from_value(json!({
        "name": "lock", "trigger": [{ "kind": "time", "at": "23:00" }],
        "action": [{ "kind": "device", "binding": lock, "command": "lock" }],
    }))
    .unwrap();

    let lamp_floor = insight::risk_floor(&hall.rt, &lamp_rule);
    let lock_floor = insight::risk_floor(&hall.rt, &lock_rule);
    assert!(lamp_floor < lock_floor, "{lamp_floor} vs {lock_floor}");
    assert!(
        lock_floor >= 0.99,
        "a lock should be very nearly never wrong: {lock_floor}"
    );
}

/// A lamp in a *different* room, for the cross-room bar.
fn lamp_elsewhere(hall: &mut Hall, name: &str) -> u32 {
    let device = hall.rt.add_device("test.lamp", name).unwrap();
    let binding = hall.rt.project.binding_of(device, 1).unwrap();
    let elsewhere = hall.rt.project.add_room("landing", "Landing");
    hall.rt.project.assign(elsewhere, binding);
    binding
}

/// The sensor trips in the hall, and a light comes on in another room `hits` times out of `days`.
/// Evenings where movement in the hall is followed by a light going on in another room.
///
/// The light is put back off before the night is out, and that is not decoration: a compiled
/// routine carries a "only when it is off" guard, and the backtester reads the answer out of
/// history. A fixture that only ever switches a light *on* describes a house where it has been
/// on since the first evening, and the replay is right to say the rule would never have fired.
fn cross_room_evenings(store: &Store, hall: &Hall, other: u32, days: i64, hits: i64) {
    for day in 0..days {
        let evening = MONDAY + day * 86_400 + 19 * 3600;
        store
            .record_at(
                evening,
                &[state(hall.sensor, "detected", json!(true), Cause::Device)],
            )
            .unwrap();
        if day < hits {
            store
                .record_at(
                    evening + 20,
                    &[state(
                        other,
                        "on",
                        json!(true),
                        Cause::Person(Surface::Voice),
                    )],
                )
                .unwrap();
            store
                .record_at(
                    evening + 3600,
                    &[state(
                        other,
                        "on",
                        json!(false),
                        Cause::Person(Surface::Voice),
                    )],
                )
                .unwrap();
        }
    }
}

fn cross_room_proposal(when: &str, then: &str) -> insight::Proposal {
    serde_json::from_value(json!({
        "because": "movement in the hall is somebody coming up the stairs",
        "routine": {
            "name": "Landing light with hall movement",
            "when_device": when,
            "when_key": "detected",
            "when_becomes": true,
            "then": [{ "device": then, "command": "on" }],
        },
        "claim": {
            "when_device": when, "when_key": "detected", "when_becomes": true,
            "then_device": then, "then_key": "on", "then_becomes": true,
            "within_seconds": 120,
        },
    }))
    .unwrap()
}

#[test]
fn a_cross_room_proposal_is_held_to_a_higher_bar_than_a_same_room_one() {
    // Cross-room is where the genuinely anticipatory routines live — light the landing when the
    // hall stirs, warm the house before somebody gets home — and it is also where the coincidences
    // live. The same-room prior the detectors lean on is doing real work; a proposal that gives it
    // up has to pay for it in evidence.
    //
    // 16 of 20 is 80%: enough inside one room, not enough across two.
    let mut hall = Hall::build(0);
    let landing = lamp_elsewhere(&mut hall, "Landing Light");
    let store = Store::memory().unwrap();
    cross_room_evenings(&store, &hall, landing, 20, 16);
    let now = now_after(20);

    let refused = insight::propose(
        &hall.rt,
        &store,
        &cross_room_proposal("Hall Sensor", "Landing Light"),
        now,
    )
    .expect_err("80% is not enough across two rooms");
    assert_eq!(refused.because, "the evidence does not hold up");
    // And the refusal says the numbers, so a proposer can tell a near miss from a fantasy.
    assert!(refused.detail.contains("16 of 20"), "{}", refused.detail);
    assert!(
        refused.detail.contains("crosses rooms"),
        "{}",
        refused.detail
    );
}

#[test]
fn a_cross_room_proposal_that_clears_the_higher_bar_is_kept() {
    // The other half: the bar is higher, not closed. A routine that holds 19 evenings out of 20 is
    // exactly the kind of thing nobody would have written a detector for, and is the reason the
    // proposing path exists at all.
    let mut hall = Hall::build(0);
    let landing = lamp_elsewhere(&mut hall, "Landing Light");
    let store = Store::memory().unwrap();
    cross_room_evenings(&store, &hall, landing, 20, 19);
    let now = now_after(20);

    let kept = insight::propose(
        &hall.rt,
        &store,
        &cross_room_proposal("Hall Sensor", "Landing Light"),
        now,
    )
    .expect("95% across two rooms is evidence");
    assert_eq!(kept.support, 19, "core counted it; the proposer did not");
    assert!(kept.evidence.contains("19 of 20"), "{}", kept.evidence);
}

#[test]
fn the_same_evidence_inside_one_room_is_enough() {
    // The comparison that makes the previous test mean something: 16 of 20 is refused across rooms
    // and accepted within one. If this ever passes at the same threshold as the cross-room case,
    // the higher bar has quietly stopped existing.
    let hall = Hall::build(0);
    let store = Store::memory().unwrap();
    for day in 0..20 {
        let evening = MONDAY + day * 86_400 + 19 * 3600;
        store
            .record_at(
                evening,
                &[state(hall.sensor, "detected", json!(true), Cause::Device)],
            )
            .unwrap();
        if day < 16 {
            store
                .record_at(
                    evening + 20,
                    &[state(
                        hall.lamp,
                        "on",
                        json!(true),
                        Cause::Person(Surface::Voice),
                    )],
                )
                .unwrap();
            // And off again before the night is out. Without it the light is on from the first
            // evening onwards as far as history is concerned, and the routine's own "only when
            // it is off" guard means the replay correctly reports it would never have fired —
            // which is a fact about this fixture, not about the evidence being tested here.
            store
                .record_at(
                    evening + 3600,
                    &[state(
                        hall.lamp,
                        "on",
                        json!(false),
                        Cause::Person(Surface::Voice),
                    )],
                )
                .unwrap();
        }
    }
    let now = now_after(20);
    let kept = insight::propose(
        &hall.rt,
        &store,
        &proposal("Hall Sensor", "Hall Light", 120),
        now,
    )
    .expect("80% inside one room clears the floor");
    assert_eq!(kept.support, 16);
}
