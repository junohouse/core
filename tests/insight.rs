//! The miner: reading history back as rules the household already follows by hand.
//!
//! Every test here lays down a synthetic month of a plausible house and asks what comes out. The
//! interesting assertions are the *negative* ones — a random history must produce nothing, and a
//! pattern the controller itself caused must produce nothing — because a detector that finds
//! something in noise will find something in every house, and the first false suggestion spends
//! all the trust the feature had.

mod common;

use common::*;
use junod::house::insight::{self, Status};
use junod::house::project::Position;
use junod::house::store::Store;
use junod::runtime::{Cause, Journalled};
use serde_json::json;

/// Midnight UTC on Monday 5 January 2026, so weekday arithmetic in the tests is legible.
// Local midnight, not UTC midnight. Everything here is about what hour of the *house's* day a
// thing happened at, and a fixture anchored to UTC puts its "7am" at 2am local — so the tests
// asserted the developer's timezone rather than the mining. +5h is EST, which is what this
// January date is.
const MONDAY: i64 = 1_767_571_200 + 5 * 3600;

/// The day of the week a timestamp falls on, `0` Sunday to `6` Saturday — the same convention
/// the automation format uses. Worked out the same way the engine does rather than assumed, since
/// assuming is how this test first went wrong.
fn weekday(unix: i64) -> i64 {
    (unix.div_euclid(86_400) + 4).rem_euclid(7)
}

fn person(binding: u32, key: &str, value: serde_json::Value) -> Journalled {
    Journalled::State {
        binding,
        key: key.into(),
        value,
        cause: Cause::PERSON,
        by: Default::default(),
    }
}

fn device(binding: u32, key: &str, value: serde_json::Value) -> Journalled {
    Journalled::State {
        binding,
        key: key.into(),
        value,
        cause: Cause::Device,
        by: Default::default(),
    }
}

fn rule(binding: u32, key: &str, value: serde_json::Value, id: u32) -> Journalled {
    Journalled::State {
        binding,
        key: key.into(),
        value,
        cause: Cause::Automation(id),
        by: Default::default(),
    }
}

/// Evenings of somebody walking into the hall, turning the light on, and turning it off `gap`
/// seconds after the room goes quiet.
fn a_month_of_evenings(store: &Store, hall: &Hall, days: i64, gap: i64) {
    for day in 0..days {
        let evening = MONDAY + day * 86_400 + 19 * 3600;
        store
            .record_at(evening, &[device(hall.sensor, "detected", json!(true))])
            .unwrap();
        // Ten seconds later, a hand on the switch.
        store
            .record_at(evening + 10, &[person(hall.lamp, "level", json!(100))])
            .unwrap();
        store
            .record_at(evening + 10, &[person(hall.lamp, "on", json!(true))])
            .unwrap();
        // The room empties.
        store
            .record_at(
                evening + 300,
                &[device(hall.sensor, "detected", json!(false))],
            )
            .unwrap();
        // And the light goes off a while after that.
        store
            .record_at(evening + 300 + gap, &[person(hall.lamp, "level", json!(0))])
            .unwrap();
        store
            .record_at(
                evening + 300 + gap,
                &[person(hall.lamp, "on", json!(false))],
            )
            .unwrap();
    }
}

/// "Now", far enough after the synthetic month that all of it is inside the window.
fn now_after(days: i64) -> i64 {
    MONDAY + days * 86_400 + 23 * 3600
}

/// Mine, and approve everything, then return what is offerable.
///
/// For the tests about what the *household* decides. Nothing reaches a household unreviewed, so a
/// test about accepting or dismissing has to get past the review gate first — and doing that here
/// keeps those tests about the thing they are actually testing.
fn mine_and_approve(
    hall: &Hall,
    store: &Store,
    now: i64,
) -> Vec<junod::house::insight::Suggestion> {
    insight::mine_and_save(&hall.rt, store, now).unwrap();
    for waiting in insight::awaiting_review(&hall.rt, store).unwrap() {
        insight::record_review(
            &hall.rt,
            store,
            waiting.id,
            &serde_json::from_value(json!({
                "verdict": "approve",
                "notes": "sensible enough",
                "spoken": "Shall I take care of that for you?",
            }))
            .unwrap(),
        )
        .unwrap();
    }
    insight::pending(&hall.rt, store, now).unwrap()
}

#[test]
fn a_month_of_switching_the_hall_light_becomes_two_rules() {
    let hall = Hall::build(0);
    let store = Store::memory().unwrap();
    a_month_of_evenings(&store, &hall, 20, 520);

    let mined = insight::mine(&hall.rt, &store, now_after(20)).unwrap();
    let kinds: Vec<&str> = mined.suggestions.iter().map(|s| s.kind).collect();
    assert!(
        kinds.contains(&"sensor_to_load"),
        "the on half should be found: {kinds:?}"
    );
    assert!(
        kinds.contains(&"load_off_when_empty"),
        "and the off half: {kinds:?}"
    );

    // The off rule is the one worth having, because nobody knows what the delay should be.
    let off = mined
        .suggestions
        .iter()
        .find(|s| s.kind == "load_off_when_empty")
        .unwrap();
    let summary = junod::api::ai::describe(&hall.rt, &off.draft);
    assert_eq!(
        summary,
        "When Hall Sensor has detected no one for 10 minutes and Hall Light is on, \
         Hall Light off",
        "the observed gap was 8m40s, rounded to the ten minutes a person would have chosen"
    );
    assert!(
        off.evidence.contains("10 minutes"),
        "the evidence has to be sayable: {}",
        off.evidence
    );
    assert!(off.days >= 7, "spread across days, not one busy evening");
}

#[test]
fn the_delay_comes_from_what_people_actually_did() {
    // The whole argument for mining this rather than offering a template. Two houses, same
    // devices, different habits — and the rule that comes out is different.
    for (gap, expected) in [
        (130, "2 minutes"),
        (520, "10 minutes"),
        (1700, "30 minutes"),
    ] {
        let hall = Hall::build(0);
        let store = Store::memory().unwrap();
        a_month_of_evenings(&store, &hall, 20, gap);

        let mined = insight::mine(&hall.rt, &store, now_after(20)).unwrap();
        let off = mined
            .suggestions
            .iter()
            .find(|s| s.kind == "load_off_when_empty")
            .unwrap_or_else(|| panic!("no off rule for a {gap}s habit"));
        let summary = junod::api::ai::describe(&hall.rt, &off.draft);
        assert!(
            summary.contains(expected),
            "a {gap}s habit should read as {expected}: {summary}"
        );
    }
}

#[test]
fn a_rules_own_work_is_not_a_reason_to_write_that_rule() {
    // The single most important negative. Once a suggestion is accepted the rule starts
    // producing the very pattern that suggested it; if that counts as evidence, the miner
    // confirms its own output and proposes the same rule forever.
    let hall = Hall::build(0);
    let store = Store::memory().unwrap();
    for day in 0..20 {
        let evening = MONDAY + day * 86_400 + 19 * 3600;
        store
            .record_at(evening, &[device(hall.sensor, "detected", json!(true))])
            .unwrap();
        // The light goes on — but a rule did it, not a person.
        store
            .record_at(evening + 1, &[rule(hall.lamp, "on", json!(true), 1)])
            .unwrap();
        store
            .record_at(
                evening + 300,
                &[device(hall.sensor, "detected", json!(false))],
            )
            .unwrap();
        store
            .record_at(evening + 800, &[rule(hall.lamp, "on", json!(false), 2)])
            .unwrap();
    }

    let mined = insight::mine(&hall.rt, &store, now_after(20)).unwrap();
    assert!(
        mined.suggestions.is_empty(),
        "nothing here was anybody's habit: {:?}",
        mined.suggestions.iter().map(|s| s.kind).collect::<Vec<_>>()
    );
    // And it did look — a detector that examined nothing is a different failure.
    assert!(mined.considered > 0);
}

#[test]
fn five_times_in_one_evening_is_not_a_habit() {
    let hall = Hall::build(0);
    let store = Store::memory().unwrap();
    let evening = MONDAY + 19 * 3600;
    for i in 0..10 {
        let at = evening + i * 120;
        store
            .record_at(at, &[device(hall.sensor, "detected", json!(true))])
            .unwrap();
        store
            .record_at(at + 5, &[person(hall.lamp, "on", json!(true))])
            .unwrap();
        store
            .record_at(at + 60, &[device(hall.sensor, "detected", json!(false))])
            .unwrap();
        store
            .record_at(at + 90, &[person(hall.lamp, "on", json!(false))])
            .unwrap();
    }

    let mined = insight::mine(&hall.rt, &store, now_after(1)).unwrap();
    assert!(
        mined.suggestions.is_empty(),
        "one fidgety evening is one evening: {:?}",
        mined.suggestions.iter().map(|s| s.kind).collect::<Vec<_>>()
    );
}

#[test]
fn a_habit_that_only_half_holds_is_not_offered() {
    // The sensor trips every evening; the light is only switched on about half the time. That is
    // a thing that sometimes happens, and automating it would be wrong every other day.
    let hall = Hall::build(0);
    let store = Store::memory().unwrap();
    for day in 0..20 {
        let evening = MONDAY + day * 86_400 + 19 * 3600;
        store
            .record_at(evening, &[device(hall.sensor, "detected", json!(true))])
            .unwrap();
        if day % 2 == 0 {
            store
                .record_at(evening + 10, &[person(hall.lamp, "on", json!(true))])
                .unwrap();
        }
        store
            .record_at(
                evening + 300,
                &[device(hall.sensor, "detected", json!(false))],
            )
            .unwrap();
    }

    let mined = insight::mine(&hall.rt, &store, now_after(20)).unwrap();
    assert!(
        !mined.suggestions.iter().any(|s| s.kind == "sensor_to_load"),
        "half the time is not a habit"
    );
}

#[test]
fn noise_produces_nothing() {
    // A house where things happen at unrelated times. Any detector loose enough to find a
    // pattern here will find one in every house, and the first false suggestion spends all the
    // credit the feature had.
    let hall = Hall::build(0);
    let store = Store::memory().unwrap();
    // A cheap deterministic scatter — no rng dependency, and the same "randomness" every run.
    let mut seed: i64 = 12345;
    let mut next = move || {
        seed = (seed * 1_103_515_245 + 12345).rem_euclid(1 << 31);
        seed
    };
    for day in 0..30 {
        for _ in 0..6 {
            let at = MONDAY + day * 86_400 + next().rem_euclid(86_400);
            store
                .record_at(at, &[device(hall.sensor, "detected", json!(true))])
                .unwrap();
            let at = MONDAY + day * 86_400 + next().rem_euclid(86_400);
            store
                .record_at(at, &[person(hall.lamp, "on", json!(true))])
                .unwrap();
            let at = MONDAY + day * 86_400 + next().rem_euclid(86_400);
            store
                .record_at(at, &[person(hall.lamp, "on", json!(false))])
                .unwrap();
        }
    }

    let mined = insight::mine(&hall.rt, &store, now_after(30)).unwrap();
    assert!(
        mined.suggestions.is_empty(),
        "found a pattern in noise: {:?}",
        mined
            .suggestions
            .iter()
            .map(|s| (s.kind, s.evidence.clone()))
            .collect::<Vec<_>>()
    );
}

#[test]
fn a_weekday_habit_is_offered_as_a_weekday_rule() {
    // Somebody turns the hall light on at about a quarter past seven every working morning and
    // never at the weekend. Fitting one mean across all seven days would describe neither.
    let hall = Hall::build(0);
    let store = Store::memory().unwrap();
    for day in 0..28 {
        let at = MONDAY + day * 86_400 + 7 * 3600 + 15 * 60 + (day % 5) * 60;
        if matches!(weekday(at), 0 | 6) {
            continue;
        }
        store
            .record_at(at, &[person(hall.lamp, "on", json!(true))])
            .unwrap();
    }

    let mined = insight::mine(&hall.rt, &store, now_after(28)).unwrap();
    let habit = mined
        .suggestions
        .iter()
        .find(|s| s.kind == "time_of_day")
        .expect("a morning habit");
    let summary = junod::api::ai::describe(&hall.rt, &habit.draft);
    assert!(
        summary.contains("Mon/Tue/Wed/Thu/Fri"),
        "it should be a weekday rule, not an every-day one: {summary}"
    );
    assert!(
        summary.contains("07:1"),
        "at about a quarter past seven: {summary}"
    );
}

#[test]
fn a_habit_that_tracks_the_sun_is_offered_as_a_sun_rule() {
    // The discriminator that makes this worth doing. The porch light goes on at dusk, so its
    // clock time wanders by two hours across the window — a fixed time would be wrong for most
    // of the year, and a sunset-relative rule is right all of it.
    let mut hall = Hall::build(0);
    hall.rt.project.position = Some(Position {
        latitude: 51.5074,
        longitude: -0.1278,
    });
    let store = Store::memory().unwrap();

    // Late January into March, when London's sunset moves fastest.
    let start = 1_769_904_000; // 2026-02-01
    for day in 0..40 {
        let at = start + day * 86_400;
        let sunset = junod::house::sun::times(51.5074, -0.1278, at, 0)
            .sunset
            .expect("London has a sunset in February");
        // Ten minutes after sunset, give or take a couple.
        let minute = sunset as i64 + 10 + (day % 3) - 1;
        store
            .record_at(at + minute * 60, &[person(hall.lamp, "on", json!(true))])
            .unwrap();
    }

    let mined = insight::mine(&hall.rt, &store, start + 40 * 86_400).unwrap();
    let habit = mined
        .suggestions
        .iter()
        .find(|s| s.kind == "time_of_day")
        .expect("a dusk habit");
    let summary = junod::api::ai::describe(&hall.rt, &habit.draft);
    assert!(
        summary.contains("sunset"),
        "a habit that follows the sun should be a sun rule: {summary}"
    );
}

#[test]
fn a_habit_at_a_fixed_hour_stays_on_the_clock() {
    // The other side of the same decision. "At seven" is easier to read than "82 minutes after
    // sunrise" and must not be given up for a rounding difference.
    let hall = Hall::build(0);
    let store = Store::memory().unwrap();
    for day in 0..28 {
        let at = MONDAY + day * 86_400 + 7 * 3600;
        store
            .record_at(at, &[person(hall.lamp, "on", json!(true))])
            .unwrap();
    }
    let mined = insight::mine(&hall.rt, &store, now_after(28)).unwrap();
    let habit = mined
        .suggestions
        .iter()
        .find(|s| s.kind == "time_of_day")
        .expect("a morning habit");
    let summary = junod::api::ai::describe(&hall.rt, &habit.draft);
    assert!(summary.contains("07:00"), "{summary}");
    assert!(!summary.contains("sunrise"), "{summary}");
}

#[test]
fn things_in_different_rooms_are_never_paired() {
    // The defense against spurious correlation, and the reason it is topology rather than a
    // p-value: a light and a sensor that happen to move together but are in different rooms are
    // a coincidence, and no statistical test can tell that from a habit.
    let mut hall = Hall::build(0);
    // A second lamp, in its own room, switched at exactly the same moments.
    let elsewhere = hall.rt.add_device("test.lamp", "Study Light").unwrap();
    let study_lamp = hall.rt.project.binding_of(elsewhere, 1).unwrap();
    let study = hall.rt.project.add_room("study", "Study");
    hall.rt.project.assign(study, study_lamp);

    let store = Store::memory().unwrap();
    for day in 0..20 {
        let evening = MONDAY + day * 86_400 + 19 * 3600;
        store
            .record_at(evening, &[device(hall.sensor, "detected", json!(true))])
            .unwrap();
        store
            .record_at(evening + 10, &[person(study_lamp, "on", json!(true))])
            .unwrap();
    }

    let mined = insight::mine(&hall.rt, &store, now_after(20)).unwrap();
    assert!(
        mined.suggestions.is_empty(),
        "the study light is not the hall sensor's business: {:?}",
        mined.suggestions.iter().map(|s| s.kind).collect::<Vec<_>>()
    );
}

#[test]
fn a_dismissed_suggestion_is_never_offered_again() {
    // The property that decides whether this feature is welcome or a nuisance.
    let hall = Hall::build(0);
    let store = Store::memory().unwrap();
    a_month_of_evenings(&store, &hall, 20, 520);
    let now = now_after(20);

    let first = mine_and_approve(&hall, &store, now);
    assert!(!first.is_empty());
    let dismissed = first[0].id;
    store
        .set_suggestion_status(dismissed, Status::Dismissed.tag(), 0)
        .unwrap();

    // Mining again finds the same pattern — the history has not changed — and must recognize it.
    let second = insight::mine_and_save(&hall.rt, &store, now).unwrap();
    assert!(
        !second.iter().any(|s| s.id == dismissed),
        "it was turned down once: {:?}",
        second
            .iter()
            .map(|s| (s.id, s.evidence.clone()))
            .collect::<Vec<_>>()
    );
}

#[test]
fn a_snoozed_suggestion_comes_back_later_and_not_before() {
    let hall = Hall::build(0);
    let store = Store::memory().unwrap();
    a_month_of_evenings(&store, &hall, 20, 520);
    let now = now_after(20);

    let first = mine_and_approve(&hall, &store, now);
    let snoozed = first[0].id;
    store
        .set_suggestion_status(snoozed, Status::Snoozed.tag(), now + 7 * 86_400)
        .unwrap();

    let soon = insight::pending(&hall.rt, &store, now + 86_400).unwrap();
    assert!(!soon.iter().any(|s| s.id == snoozed), "not yet");

    let later = insight::pending(&hall.rt, &store, now + 8 * 86_400).unwrap();
    assert!(later.iter().any(|s| s.id == snoozed), "ask again now");
}

#[test]
fn an_accepted_suggestion_is_not_offered_again_either() {
    let hall = Hall::build(0);
    let store = Store::memory().unwrap();
    a_month_of_evenings(&store, &hall, 20, 520);
    let now = now_after(20);

    let first = mine_and_approve(&hall, &store, now);
    let accepted = first[0].id;
    store
        .set_suggestion_status(accepted, Status::Accepted.tag(), 0)
        .unwrap();

    let again = insight::mine_and_save(&hall.rt, &store, now).unwrap();
    assert!(!again.iter().any(|s| s.id == accepted));
}

#[test]
fn re_mining_refreshes_the_evidence_without_asking_again() {
    // Next week's median is a minute different, so the *rule* differs slightly. That has to read
    // as the same suggestion with fresher evidence rather than as a new one.
    let hall = Hall::build(0);
    let store = Store::memory().unwrap();
    a_month_of_evenings(&store, &hall, 20, 520);
    let now = now_after(20);

    let first = mine_and_approve(&hall, &store, now);
    let ids: Vec<i64> = first.iter().map(|s| s.id).collect();

    // A few more evenings, at a slightly different gap.
    a_month_of_evenings(&store, &hall, 4, 700);
    let second = mine_and_approve(&hall, &store, now);
    let ids_again: Vec<i64> = second.iter().map(|s| s.id).collect();
    assert_eq!(ids, ids_again, "same suggestions, not new rows");
}

#[test]
fn a_suggestion_naming_a_device_that_has_gone_is_forgotten() {
    let mut hall = Hall::build(0);
    let store = Store::memory().unwrap();
    a_month_of_evenings(&store, &hall, 20, 520);
    let now = now_after(20);

    let saved = mine_and_approve(&hall, &store, now);
    assert!(!saved.is_empty());

    // The lamp is taken off the wall.
    let lamp_device = hall.rt.project.binding(hall.lamp).unwrap().device;
    hall.rt.forget_device(lamp_device);

    let pending = insight::pending(&hall.rt, &store, now).unwrap();
    assert!(
        pending.is_empty(),
        "asking about a rule that could no longer be built is worse than not asking"
    );
    // And the rows are gone rather than lingering as dismissals nobody can act on.
    assert!(store.suggestions().unwrap().is_empty());
}

#[test]
fn every_suggestion_would_actually_install() {
    // The boundary rule the rest of the system follows: a candidate core would refuse is dropped
    // at mine time, not offered and then rejected on accept.
    let mut hall = Hall::build(0);
    let store = Store::memory().unwrap();
    a_month_of_evenings(&store, &hall, 20, 520);

    let mined = insight::mine(&hall.rt, &store, now_after(20)).unwrap();
    assert!(!mined.suggestions.is_empty());
    for s in &mined.suggestions {
        let problems = hall.rt.check_automation(&s.draft);
        assert!(problems.is_empty(), "{}: {problems:?}", s.kind);
        // And it really does go in.
        hall.rt
            .add_automation(s.draft.clone())
            .unwrap_or_else(|e| panic!("{}: {e:?}", s.kind));
    }
}

#[test]
fn the_on_rule_does_not_fight_somebody_who_dimmed_the_light() {
    // The condition that a person writing this rule by hand would forget: without it, somebody
    // sets the lamp to 20%, the sensor trips again, and it jumps back to full.
    let hall = Hall::build(0);
    let store = Store::memory().unwrap();
    a_month_of_evenings(&store, &hall, 20, 520);

    let mined = insight::mine(&hall.rt, &store, now_after(20)).unwrap();
    let on = mined
        .suggestions
        .iter()
        .find(|s| s.kind == "sensor_to_load")
        .expect("the on rule");
    let summary = junod::api::ai::describe(&hall.rt, &on.draft);
    assert!(
        summary.contains("is off"),
        "it should only act on a light that is off: {summary}"
    );
}

#[test]
fn occupancy_on_and_vacancy_off_are_complementary_not_conflicting() {
    let mut hall = Hall::build(0);
    let vacancy: junod::house::automation::Automation = serde_json::from_value(json!({
        "name": "Hall vacant",
        "trigger": [{ "kind": "state", "binding": hall.sensor,
            "key": "detected", "to": false }],
        "action": [{ "kind": "device", "binding": hall.lamp, "command": "off" }],
    }))
    .unwrap();
    hall.rt.add_automation(vacancy).unwrap();

    let occupied: junod::house::automation::Automation = serde_json::from_value(json!({
        "name": "Hall occupied",
        "trigger": [{ "kind": "state", "binding": hall.sensor,
            "key": "detected", "to": true }],
        "action": [{ "kind": "device", "binding": hall.lamp, "command": "on" }],
    }))
    .unwrap();
    assert!(
        insight::conflicts(&hall.rt, &occupied).is_empty(),
        "opposite sensor states are the intended on/off pair"
    );
}

#[test]
fn the_same_trigger_cannot_assign_two_different_light_levels() {
    let mut hall = Hall::build(0);
    let at_twenty: junod::house::automation::Automation = serde_json::from_value(json!({
        "name": "Hall low",
        "trigger": [{ "kind": "state", "binding": hall.sensor,
            "key": "detected", "to": true }],
        "action": [{ "kind": "device", "binding": hall.lamp,
            "command": "set_level", "args": { "level": 20 } }],
    }))
    .unwrap();
    hall.rt.add_automation(at_twenty).unwrap();

    let at_eighty: junod::house::automation::Automation = serde_json::from_value(json!({
        "name": "Hall bright",
        "trigger": [{ "kind": "state", "binding": hall.sensor,
            "key": "detected", "to": true }],
        "action": [{ "kind": "device", "binding": hall.lamp,
            "command": "set_level", "args": { "level": 80 } }],
    }))
    .unwrap();
    assert_eq!(insight::conflicts(&hall.rt, &at_eighty), vec!["Hall low"]);
}

#[test]
fn nothing_is_suggested_from_a_history_nobody_has_written_yet() {
    let hall = Hall::build(0);
    let store = Store::memory().unwrap();
    let mined = insight::mine(&hall.rt, &store, now_after(0)).unwrap();
    assert!(mined.suggestions.is_empty());
    assert_eq!(mined.events, 0);
    // And the caller can tell "nothing to suggest" from "not watched long enough", which is the
    // difference between a UI that explains itself and one that looks broken.
    assert_eq!(mined.observed_days, 0);
}

#[test]
fn a_rule_that_is_always_undone_is_reported_as_a_regret() {
    let mut hall = Hall::build(0);
    let store = Store::memory().unwrap();
    let rule: junod::house::automation::Automation = serde_json::from_value(json!({
        "name": "Hall light with movement",
        "trigger": [{ "kind": "state", "binding": hall.sensor, "key": "detected", "to": true }],
        "action": [{ "kind": "device", "binding": hall.lamp, "command": "on" }],
    }))
    .unwrap();
    let id = hall.rt.add_automation(rule).unwrap();

    for day in 0..8 {
        let at = MONDAY + day * 86_400 + 19 * 3600;
        store
            .record_at(
                at,
                &[Journalled::Fired {
                    automation: id,
                    name: "Hall light".into(),
                }],
            )
            .unwrap();
        store
            .record_at(at, &[rule_change(hall.lamp, id, true)])
            .unwrap();
        // Straight back off, by hand, every single time.
        store
            .record_at(at + 8, &[person(hall.lamp, "on", json!(false))])
            .unwrap();
    }

    let regrets = insight::regrets(&hall.rt, &store).unwrap();
    assert_eq!(regrets.len(), 1);
    assert_eq!(regrets[0].automation, id);
    assert_eq!((regrets[0].fired, regrets[0].undone), (8, 8));
    assert!(
        regrets[0].note.contains("turning off"),
        "{}",
        regrets[0].note
    );
}

#[test]
fn a_rule_people_are_happy_with_is_not_a_regret() {
    let mut hall = Hall::build(0);
    let store = Store::memory().unwrap();
    let rule: junod::house::automation::Automation = serde_json::from_value(json!({
        "name": "Hall light with movement",
        "trigger": [{ "kind": "state", "binding": hall.sensor, "key": "detected", "to": true }],
        "action": [{ "kind": "device", "binding": hall.lamp, "command": "on" }],
    }))
    .unwrap();
    let id = hall.rt.add_automation(rule).unwrap();

    for day in 0..8 {
        let at = MONDAY + day * 86_400 + 19 * 3600;
        store
            .record_at(
                at,
                &[Journalled::Fired {
                    automation: id,
                    name: "Hall light".into(),
                }],
            )
            .unwrap();
        store
            .record_at(at, &[rule_change(hall.lamp, id, true)])
            .unwrap();
        // Off again an hour later, which is the evening ending rather than anybody objecting.
        store
            .record_at(at + 3600, &[person(hall.lamp, "on", json!(false))])
            .unwrap();
    }

    assert!(insight::regrets(&hall.rt, &store).unwrap().is_empty());
}

fn rule_change(binding: u32, id: u32, on: bool) -> Journalled {
    Journalled::State {
        binding,
        key: "on".into(),
        value: json!(on),
        cause: Cause::Automation(id),
        by: Default::default(),
    }
}

// ---------------------------------------------------------------------------------------
// The review gate
// ---------------------------------------------------------------------------------------
//
// Nothing mined is put to the household until something has looked at it. These tests are about
// the gate itself, not about the reviewer's judgement — what matters here is that an unreviewed
// routine cannot reach anybody, that a rejection sticks, and that an amendment can only change
// what it is allowed to change.

use junod::house::insight::{Amendment, Review, Verdict};

/// The verdict a reviewer would post back.
fn verdict(kind: &str, spoken: &str) -> Verdict {
    serde_json::from_value(json!({
        "verdict": kind,
        "notes": "because of something about this house",
        "spoken": spoken,
    }))
    .unwrap()
}

#[test]
fn an_unreviewed_routine_is_never_offered() {
    let hall = Hall::build(0);
    let store = Store::memory().unwrap();
    a_month_of_evenings(&store, &hall, 20, 520);
    let now = now_after(20);

    // Mined and saved, but nothing has looked at it.
    let mined = insight::mine_and_save(&hall.rt, &store, now).unwrap();
    assert!(
        mined.is_empty(),
        "a freshly mined routine must not be offerable: {:?}",
        mined.iter().map(|s| s.evidence.clone()).collect::<Vec<_>>()
    );

    // It is waiting for a reviewer, though — otherwise it is simply lost.
    let waiting = insight::awaiting_review(&hall.rt, &store).unwrap();
    assert!(!waiting.is_empty(), "it should be queued for review");
    assert!(waiting.iter().all(|s| s.review == Review::Pending));
}

#[test]
fn an_approved_routine_becomes_offerable_and_carries_its_sentence() {
    let hall = Hall::build(0);
    let store = Store::memory().unwrap();
    a_month_of_evenings(&store, &hall, 20, 520);
    let now = now_after(20);
    insight::mine_and_save(&hall.rt, &store, now).unwrap();

    let waiting = insight::awaiting_review(&hall.rt, &store).unwrap();
    let id = waiting[0].id;
    let said = "You turn the hall light off about ten minutes after the hall goes quiet — want me to do that?";
    let review = insight::record_review(&hall.rt, &store, id, &verdict("approve", said)).unwrap();
    assert_eq!(review, Review::Approved);

    let offerable = insight::pending(&hall.rt, &store, now).unwrap();
    let offered = offerable
        .iter()
        .find(|s| s.id == id)
        .expect("an approved routine is offerable");
    // The sentence travels with it. By voice there is no UI to fall back on, so a routine
    // without one could be approved and then have nothing to say.
    assert_eq!(offered.to_say(), said);
    // And it is out of the review queue.
    assert!(
        !insight::awaiting_review(&hall.rt, &store)
            .unwrap()
            .iter()
            .any(|s| s.id == id)
    );
}

#[test]
fn an_approval_without_a_sentence_is_refused() {
    // The voice path has no card and no buttons. An approved routine with nothing to say is a
    // routine that can never be offered, so it is refused at the point of approval rather than
    // discovered later by a silent speaker.
    let hall = Hall::build(0);
    let store = Store::memory().unwrap();
    a_month_of_evenings(&store, &hall, 20, 520);
    insight::mine_and_save(&hall.rt, &store, now_after(20)).unwrap();
    let id = insight::awaiting_review(&hall.rt, &store).unwrap()[0].id;

    let err = insight::record_review(&hall.rt, &store, id, &verdict("approve", "  "))
        .expect_err("an approval with no sentence is refused");
    assert!(err.contains("sentence"), "{err}");
}

#[test]
fn a_rejected_routine_is_never_offered_and_stays_rejected() {
    let hall = Hall::build(0);
    let store = Store::memory().unwrap();
    a_month_of_evenings(&store, &hall, 20, 520);
    let now = now_after(20);
    insight::mine_and_save(&hall.rt, &store, now).unwrap();
    let id = insight::awaiting_review(&hall.rt, &store).unwrap()[0].id;

    insight::record_review(&hall.rt, &store, id, &verdict("reject", "")).unwrap();
    assert!(
        !insight::pending(&hall.rt, &store, now)
            .unwrap()
            .iter()
            .any(|s| s.id == id)
    );

    // Re-mining finds the same pattern — the history has not changed — and must not put it back
    // in front of a reviewer or a household.
    insight::mine_and_save(&hall.rt, &store, now).unwrap();
    assert!(
        !insight::pending(&hall.rt, &store, now)
            .unwrap()
            .iter()
            .any(|s| s.id == id)
    );
    assert!(
        !insight::awaiting_review(&hall.rt, &store)
            .unwrap()
            .iter()
            .any(|s| s.id == id),
        "a rejected routine should not come back for another review"
    );
}

#[test]
fn a_held_routine_comes_back_for_another_look() {
    // "Plausible, not enough evidence yet" has to be re-judged once there is more, or a routine
    // parked for want of data stays parked forever.
    let hall = Hall::build(0);
    let store = Store::memory().unwrap();
    a_month_of_evenings(&store, &hall, 20, 520);
    let now = now_after(20);
    insight::mine_and_save(&hall.rt, &store, now).unwrap();
    let id = insight::awaiting_review(&hall.rt, &store).unwrap()[0].id;

    insight::record_review(&hall.rt, &store, id, &verdict("hold", "")).unwrap();
    assert!(
        !insight::pending(&hall.rt, &store, now)
            .unwrap()
            .iter()
            .any(|s| s.id == id)
    );
    assert!(
        insight::awaiting_review(&hall.rt, &store)
            .unwrap()
            .iter()
            .any(|s| s.id == id),
        "a held routine is looked at again"
    );
}

#[test]
fn an_amendment_changes_the_delay_and_the_change_is_what_gets_offered() {
    // The commonest amendment there is: the median gap is a fact about the past, and the reviewer
    // can see the room in question is a corridor where a shorter wait is kinder.
    let mut hall = Hall::build(0);
    // A darkness window needs somewhere to be dark. Without this the amendment is refused —
    // which is itself the right answer, and is `a_rule_about_the_sun_needs_to_know_where_the_house_is`.
    hall.rt.project.position = Some(Position {
        latitude: 51.5074,
        longitude: -0.1278,
    });
    let store = Store::memory().unwrap();
    a_month_of_evenings(&store, &hall, 20, 520);
    let now = now_after(20);
    insight::mine_and_save(&hall.rt, &store, now).unwrap();

    let waiting = insight::awaiting_review(&hall.rt, &store).unwrap();
    let target = waiting
        .iter()
        .find(|s| s.kind == "load_off_when_empty")
        .expect("the waiting routine");
    assert!(
        junod::api::ai::describe(&hall.rt, &target.draft).contains("10 minutes"),
        "mined at ten minutes to begin with"
    );

    let amended: Verdict = serde_json::from_value(json!({
        "verdict": "amend",
        "notes": "the hall is a through-route; three minutes is kinder",
        "spoken": "Shall I turn the hall light off a few minutes after the hall goes quiet?",
        "amend": { "for_seconds": 180, "only_when_dark": true },
    }))
    .unwrap();
    let review = insight::record_review(&hall.rt, &store, target.id, &amended).unwrap();
    assert_eq!(review, Review::Amended);

    let offered = insight::pending(&hall.rt, &store, now).unwrap();
    let offered = offered
        .iter()
        .find(|s| s.id == target.id)
        .expect("offerable");
    let summary = junod::api::ai::describe(&hall.rt, &offered.draft);
    assert!(
        summary.contains("3 minutes"),
        "the amendment took: {summary}"
    );
    assert!(
        summary.contains("dark"),
        "and the window with it: {summary}"
    );
}

#[test]
fn an_amendment_cannot_reach_the_devices() {
    // The property that keeps a confused reviewer harmless. The amendment type has no field for a
    // binding, a device or a command, so the worst it can do is get a *timing* wrong — and this
    // test is the statement of that, in the one place somebody would think to widen it.
    let deserialized: Result<Amendment, _> = serde_json::from_value(json!({
        "for_seconds": 300,
        "binding": 99,
        "command": "unlock",
        "device": "Front Door",
    }));
    let amendment = deserialized.expect("unknown fields are ignored, not accepted");

    let hall = Hall::build(0);
    let rule: junod::house::automation::Automation = serde_json::from_value(json!({
        "name": "Hall light off when empty",
        "trigger": [{ "kind": "state_for", "binding": hall.sensor, "key": "detected",
                      "to": false, "for_seconds": 600 }],
        "action": [{ "kind": "device", "binding": hall.lamp, "command": "off" }],
    }))
    .unwrap();

    let out = amendment.apply(&rule).expect("the timing change applies");
    // The wait moved; nothing else did.
    assert_eq!(
        serde_json::to_value(&out.actions).unwrap(),
        serde_json::to_value(&rule.actions).unwrap(),
        "an amendment must not be able to change what a routine does"
    );
    let summary = junod::api::ai::describe(&hall.rt, &out);
    assert!(summary.contains("5 minutes"), "{summary}");
    assert!(!summary.contains("unlock"), "{summary}");
}

#[test]
fn an_amendment_that_would_not_run_is_refused() {
    let hall = Hall::build(0);
    let store = Store::memory().unwrap();
    a_month_of_evenings(&store, &hall, 20, 520);
    insight::mine_and_save(&hall.rt, &store, now_after(20)).unwrap();
    let waiting = insight::awaiting_review(&hall.rt, &store).unwrap();
    let target = waiting
        .iter()
        .find(|s| s.kind == "load_off_when_empty")
        .unwrap();

    // Zero is a plain state trigger wearing a costume, and would arm a timer already due.
    let bad: Verdict = serde_json::from_value(json!({
        "verdict": "amend", "notes": "x", "spoken": "y",
        "amend": { "for_seconds": 0 },
    }))
    .unwrap();
    assert!(insight::record_review(&hall.rt, &store, target.id, &bad).is_err());

    // And a change that does not apply to this routine is refused rather than silently ignored.
    let wrong_kind: Verdict = serde_json::from_value(json!({
        "verdict": "amend", "notes": "x", "spoken": "y",
        "amend": { "at": "07:00" },
    }))
    .unwrap();
    let err = insight::record_review(&hall.rt, &store, target.id, &wrong_kind).unwrap_err();
    assert!(err.contains("clock"), "{err}");
}

#[test]
fn a_nonsense_verdict_is_refused() {
    let hall = Hall::build(0);
    let store = Store::memory().unwrap();
    a_month_of_evenings(&store, &hall, 20, 520);
    insight::mine_and_save(&hall.rt, &store, now_after(20)).unwrap();
    let id = insight::awaiting_review(&hall.rt, &store).unwrap()[0].id;

    let err = insight::record_review(&hall.rt, &store, id, &verdict("looks fine to me", "x"))
        .unwrap_err();
    assert!(err.contains("not a verdict"), "{err}");
}

#[test]
fn the_household_can_still_say_no_to_an_approved_routine() {
    // Two axes, not one: the reviewer decides whether to *ask*, and the household decides the
    // answer. An approved routine the household turns down stays turned down.
    let hall = Hall::build(0);
    let store = Store::memory().unwrap();
    a_month_of_evenings(&store, &hall, 20, 520);
    let now = now_after(20);
    insight::mine_and_save(&hall.rt, &store, now).unwrap();
    let id = insight::awaiting_review(&hall.rt, &store).unwrap()[0].id;
    insight::record_review(&hall.rt, &store, id, &verdict("approve", "Shall I?")).unwrap();
    assert!(
        insight::pending(&hall.rt, &store, now)
            .unwrap()
            .iter()
            .any(|s| s.id == id)
    );

    store
        .set_suggestion_status(id, Status::Dismissed.tag(), 0)
        .unwrap();
    assert!(
        !insight::pending(&hall.rt, &store, now)
            .unwrap()
            .iter()
            .any(|s| s.id == id)
    );
}
