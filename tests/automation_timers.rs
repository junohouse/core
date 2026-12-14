//! Rules that wait: "off ten minutes after the room empties", and the sun.
//!
//! Before `StateFor` existed this could not be written by anyone — not the assistant, not the
//! UI, not a person with a text editor. Leaving a room is not an event a sensor sends: it reports
//! movement, then reports nothing, and the difference between stepping out of the beam and going
//! to work is entirely how long the nothing lasts.
//!
//! The cancellation is the interesting half. A timer that fires ten minutes after the *first*
//! clear, regardless of what happened since, would turn the lights off on somebody who is still
//! standing there.

mod common;

use common::*;
use junod::house::automation::Automation;
use junod::house::project::Position;
use junod::house::sun::SunEvent;
use serde_json::{Value, json};

/// The canonical pair of rules: on with movement, off once the room has been quiet a while.
fn hall_with_occupancy_rules(wait: u32) -> Hall {
    let mut hall = Hall::build(0);
    let on: Automation = serde_json::from_value(json!({
        "name": "Hall light on with movement",
        "trigger": [{ "kind": "state", "binding": hall.sensor, "key": "detected", "to": true }],
        "action": [{ "kind": "device", "binding": hall.lamp, "command": "on" }],
    }))
    .unwrap();
    let off: Automation = serde_json::from_value(json!({
        "name": "Hall light off when empty",
        "trigger": [{
            "kind": "state_for",
            "binding": hall.sensor,
            "key": "detected",
            "to": false,
            "for_seconds": wait,
        }],
        "action": [{ "kind": "device", "binding": hall.lamp, "command": "off" }],
    }))
    .unwrap();
    hall.rt.add_automation(on).expect("the on rule is valid");
    hall.rt.add_automation(off).expect("the off rule is valid");
    hall
}

#[test]
fn the_light_goes_off_once_the_room_has_been_empty_long_enough() {
    let mut hall = hall_with_occupancy_rules(600);
    let start = junod::house::automation::unix_now();

    hall.report(true);
    assert_eq!(state(&hall.rt, hall.lamp, "on"), json!(true));

    // The room goes quiet. Nothing happens yet — that is the whole point of the wait.
    hall.report(false);
    hall.rt.tick_timers_at(start + 599);
    assert_eq!(
        state(&hall.rt, hall.lamp, "on"),
        json!(true),
        "a second early is still early"
    );

    let fired = hall.rt.tick_timers_at(start + 600);
    assert_eq!(state(&hall.rt, hall.lamp, "on"), json!(false));
    assert_eq!(fired.len(), 1, "one rule ran: {fired:?}");
    assert_eq!(fired[0].name, "Hall light off when empty");
}

#[test]
fn testing_mode_runs_real_automations_but_restores_state_and_run_counts() {
    let mut hall = hall_with_occupancy_rules(600);
    hall.rt.set_testing_mode(true);

    let events = hall
        .rt
        .simulate_report(hall.sensor, "detected", json!(true), None)
        .expect("the simulated sensor report is valid");
    let fired = hall.rt.fire(&events);
    assert_eq!(fired.len(), 1, "the real rule runs: {fired:?}");
    assert_eq!(state(&hall.rt, hall.lamp, "on"), json!(true));
    assert_eq!(
        hall.rt
            .automations()
            .iter()
            .find(|rule| rule.name.contains("on with movement"))
            .unwrap()
            .runs,
        1
    );

    hall.rt.set_testing_mode(false);
    assert_eq!(state(&hall.rt, hall.sensor, "detected"), Value::Null);
    assert_eq!(state(&hall.rt, hall.lamp, "on"), Value::Null);
    assert_eq!(
        hall.rt
            .automations()
            .iter()
            .find(|rule| rule.name.contains("on with movement"))
            .unwrap()
            .runs,
        0,
        "a test run is not a real automation run"
    );
}

#[test]
fn movement_before_the_wait_is_over_resets_it() {
    // The failure this design exists to prevent: somebody is still in the room at minute nine,
    // and the lights go out on them.
    let mut hall = hall_with_occupancy_rules(600);
    let start = junod::house::automation::unix_now();

    hall.report(true);
    hall.report(false);
    hall.rt.tick_timers_at(start + 540);
    assert_eq!(state(&hall.rt, hall.lamp, "on"), json!(true));

    // Movement again at minute nine.
    hall.report(true);
    assert_eq!(state(&hall.rt, hall.lamp, "on"), json!(true));

    // The original deadline passes and nothing happens, because it was disarmed.
    hall.rt.tick_timers_at(start + 601);
    assert_eq!(
        state(&hall.rt, hall.lamp, "on"),
        json!(true),
        "the wait should have been thrown away, not merely postponed"
    );

    // And the new wait, measured from the new quiet, does fire.
    hall.report(false);
    hall.rt.tick_timers_at(start + 601 + 600);
    assert_eq!(state(&hall.rt, hall.lamp, "on"), json!(false));
}

#[test]
fn re_entering_the_value_restarts_the_clock_rather_than_stacking_a_second_timer() {
    let mut hall = hall_with_occupancy_rules(600);
    let start = junod::house::automation::unix_now();

    hall.report(true);
    hall.report(false);
    hall.report(true);
    hall.report(false);
    // Two quiet periods, one rule. Firing it twice would turn the light off, back on by nobody,
    // and off again.
    assert_eq!(hall.rt.timers_armed(), 1, "{:?}", hall.rt.waiting());

    let fired = hall.rt.tick_timers_at(start + 1200);
    assert_eq!(fired.len(), 1);
}

#[test]
fn a_disabled_rule_stops_waiting() {
    let mut hall = hall_with_occupancy_rules(600);
    let start = junod::house::automation::unix_now();
    let off_rule = hall
        .rt
        .automations()
        .iter()
        .find(|a| a.name.contains("off"))
        .map(|a| a.id)
        .unwrap();

    hall.report(true);
    hall.report(false);
    assert_eq!(hall.rt.timers_armed(), 1);

    hall.rt.set_automation_enabled(off_rule, false);
    hall.rt.tick_timers_at(start + 600);
    assert_eq!(
        state(&hall.rt, hall.lamp, "on"),
        json!(true),
        "a rule turned off should not go on running once more"
    );
}

#[test]
fn a_removed_rule_stops_waiting() {
    let mut hall = hall_with_occupancy_rules(600);
    let start = junod::house::automation::unix_now();
    let off_rule = hall
        .rt
        .automations()
        .iter()
        .find(|a| a.name.contains("off"))
        .map(|a| a.id)
        .unwrap();

    hall.report(true);
    hall.report(false);
    hall.rt.remove_automation(off_rule);
    hall.rt.tick_timers_at(start + 600);
    assert_eq!(state(&hall.rt, hall.lamp, "on"), json!(true));
}

#[test]
fn a_wait_of_no_time_at_all_is_refused() {
    let hall = Hall::build(0);
    let rule: Automation = serde_json::from_value(json!({
        "name": "Instant",
        "trigger": [{
            "kind": "state_for",
            "binding": hall.sensor,
            "key": "detected",
            "to": false,
            "for_seconds": 0,
        }],
        "action": [{ "kind": "device", "binding": hall.lamp, "command": "off" }],
    }))
    .unwrap();
    let problems = hall.rt.check_automation(&rule);
    assert!(
        problems.iter().any(|p| p.contains("`state` trigger")),
        "it should say which trigger was meant: {problems:?}"
    );
}

#[test]
fn a_sensor_that_never_reports_its_clear_is_cleared_by_core() {
    // Half the occupancy sensors on the market report detection and nothing else. The capability
    // saying so was in the contract from the start and read by nothing, which left every rule
    // built on one of them a one-way rule.
    let mut hall = Hall::build(120);
    let start = junod::house::automation::unix_now();

    hall.report(true);
    assert_eq!(state(&hall.rt, hall.sensor, "detected"), json!(true));

    hall.rt.tick_timers_at(start + 119);
    assert_eq!(state(&hall.rt, hall.sensor, "detected"), json!(true));

    hall.rt.tick_timers_at(start + 120);
    assert_eq!(
        state(&hall.rt, hall.sensor, "detected"),
        json!(false),
        "core writes the clear the sensor never sent"
    );
}

#[test]
fn a_self_clearing_sensor_and_a_waiting_rule_work_together() {
    // The two halves compose: the sensor is cleared by core after two minutes, and the rule
    // waits five more from that point.
    let mut hall = Hall::build(120);
    let off: Automation = serde_json::from_value(json!({
        "name": "Hall light off when empty",
        "trigger": [{
            "kind": "state_for",
            "binding": hall.sensor,
            "key": "detected",
            "to": false,
            "for_seconds": 300,
        }],
        "action": [{ "kind": "device", "binding": hall.lamp, "command": "off" }],
    }))
    .unwrap();
    hall.rt.add_automation(off).unwrap();
    let start = junod::house::automation::unix_now();

    hall.rt.command(hall.lamp, "on", &empty()).unwrap();
    hall.report(true);

    // Two minutes on, core clears the sensor, which arms the rule's five-minute wait.
    hall.rt.tick_timers_at(start + 120);
    assert_eq!(state(&hall.rt, hall.lamp, "on"), json!(true));

    hall.rt.tick_timers_at(start + 419);
    assert_eq!(state(&hall.rt, hall.lamp, "on"), json!(true));
    hall.rt.tick_timers_at(start + 420);
    assert_eq!(state(&hall.rt, hall.lamp, "on"), json!(false));
}

#[test]
fn a_sensor_that_reports_its_own_clear_is_left_alone() {
    let mut hall = Hall::build(0);
    let start = junod::house::automation::unix_now();
    hall.report(true);
    // No auto-clear declared, so nothing is armed and it stays detected until the device says
    // otherwise. Inventing a clear here would be core making up a reading.
    hall.rt.tick_timers_at(start + 100_000);
    assert_eq!(state(&hall.rt, hall.sensor, "detected"), json!(true));
}

// -- the sun ------------------------------------------------------------------------------

#[test]
fn a_rule_about_the_sun_needs_to_know_where_the_house_is() {
    let mut hall = Hall::build(0);
    let rule: Automation = serde_json::from_value(json!({
        "name": "Porch at dusk",
        "trigger": [{ "kind": "sun", "event": "sunset" }],
        "action": [{ "kind": "device", "binding": hall.lamp, "command": "on" }],
    }))
    .unwrap();

    let problems = hall.rt.check_automation(&rule);
    assert!(
        problems.iter().any(|p| p.contains("location")),
        "it should say what is missing rather than firing at midnight: {problems:?}"
    );

    hall.rt.project.position = Some(Position {
        latitude: 51.5074,
        longitude: -0.1278,
    });
    assert!(hall.rt.check_automation(&rule).is_empty());
}

#[test]
fn a_dark_window_holds_at_night_and_not_at_noon() {
    // Not testable through `holds`, which reads the real clock — so this checks the arithmetic
    // the condition is built on, at a known place and date.
    // Days from the epoch to a civil date, so the dates in this test are readable rather
    // than guessed. Howard Hinnant's algorithm, short enough to inline.
    fn utc(year: i64, month: i64, day: i64) -> i64 {
        let (y, m) = if month <= 2 {
            (year - 1, month + 9)
        } else {
            (year, month - 3)
        };
        let era = y.div_euclid(400);
        let yoe = y - era * 400;
        let doy = (153 * m + 2) / 5 + day - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        (era * 146_097 + doe - 719_468) * 86_400
    }
    let midsummer = utc(2026, 6, 21);
    // BST in June, GMT in December — the offset the house would be running on, since these are
    // compared against the wall clock a person would type into a rule.
    let london = junod::house::sun::times(51.5074, -0.1278, midsummer, 60);
    let sunset = london.sunset.expect("London has a sunset in June");
    let sunrise = london.sunrise.expect("and a sunrise");

    // Late June in London: light before five, dark after nine.
    assert!(sunrise < 5 * 60, "sunrise at {sunrise}");
    assert!(sunset > 21 * 60, "sunset at {sunset}");

    // And the same place in December is the other way about, which is the whole reason a rule
    // written against the clock in June is wrong by Christmas.
    let midwinter = utc(2026, 12, 21);
    let december = junod::house::sun::times(51.5074, -0.1278, midwinter, 0);
    assert!(december.sunset.unwrap() < 16 * 60 + 30);
    assert!(sunset - december.sunset.unwrap() > 4 * 60);
}

#[test]
fn a_sun_trigger_reads_as_a_sentence() {
    let mut hall = Hall::build(0);
    hall.rt.project.position = Some(Position {
        latitude: 51.5074,
        longitude: -0.1278,
    });
    let rule: Automation = serde_json::from_value(json!({
        "name": "Porch before dusk",
        "trigger": [{ "kind": "sun", "event": "sunset", "offset": -30 }],
        "action": [{ "kind": "device", "binding": hall.lamp, "command": "on" }],
    }))
    .unwrap();
    let id = hall.rt.add_automation(rule).unwrap();

    let summary = junod::api::ai::describe(&hall.rt, hall.rt.automation(id).unwrap());
    assert_eq!(
        summary, "When it is half an hour before sunset, Hall Light on",
        "a person has to be able to read this back: {summary}"
    );
}

#[test]
fn a_waiting_rule_reads_as_a_sentence_too() {
    // A suggestion is accepted or refused on this one line, so it has to say the whole rule —
    // including the condition, which used to be left out entirely.
    let hall = hall_with_occupancy_rules(600);
    let off = hall
        .rt
        .automations()
        .iter()
        .find(|a| a.name.contains("off"))
        .unwrap();
    let summary = junod::api::ai::describe(&hall.rt, off);
    assert_eq!(
        summary,
        "When Hall Sensor has detected no one for 10 minutes, Hall Light off"
    );
}

#[test]
fn a_conditioned_rule_says_so() {
    let mut hall = Hall::build(0);
    hall.rt.project.position = Some(Position {
        latitude: 51.5074,
        longitude: -0.1278,
    });
    let rule: Automation = serde_json::from_value(json!({
        "name": "Hall light with movement, after dark",
        "trigger": [{ "kind": "state", "binding": hall.sensor, "key": "detected", "to": true }],
        "condition": [{ "kind": "sun_range", "after": "sunset", "before": "sunrise" }],
        "action": [{ "kind": "device", "binding": hall.lamp, "command": "on" }],
    }))
    .unwrap();
    let id = hall.rt.add_automation(rule).unwrap();
    let summary = junod::api::ai::describe(&hall.rt, hall.rt.automation(id).unwrap());
    assert_eq!(
        summary,
        "When Hall Sensor detects someone and it is dark, Hall Light on"
    );
}

#[test]
fn a_threshold_trigger_fires_on_the_comparison_not_the_exact_value() {
    // "When it goes above 24" was unsayable: a trigger could only match one exact value, so a
    // thermostat rule had to be written as a trigger on any change plus a condition doing the
    // real work — and then it fired on every reading.
    let mut hall = Hall::build(0);
    let rule: Automation = serde_json::from_value(json!({
        "name": "Bright enough",
        "trigger": [{
            "kind": "state", "binding": hall.lamp, "key": "level",
            "to": 50, "op": "gt",
        }],
        "action": [{ "kind": "device", "binding": hall.lamp, "command": "set_level", "args": { "level": 50 } }],
    }))
    .unwrap();
    hall.rt.add_automation(rule).unwrap();

    // 40 is not above 50, so nothing happens.
    let (_, fired) = hall
        .rt
        .command_and_fire(hall.lamp, "set_level", &args(&[("level", json!(40))]))
        .unwrap();
    assert!(fired.is_empty(), "{fired:?}");
    assert_eq!(state(&hall.rt, hall.lamp, "level"), json!(40));

    // 80 is, and the rule pulls it back to 50.
    let (_, fired) = hall
        .rt
        .command_and_fire(hall.lamp, "set_level", &args(&[("level", json!(80))]))
        .unwrap();
    assert_eq!(fired.len(), 1);
    assert_eq!(state(&hall.rt, hall.lamp, "level"), json!(50));
}

#[test]
fn an_old_rule_still_means_what_it_meant() {
    // `op` was added to `state` triggers with a default, and rules already on disk have no such
    // field. One format, and a file written last month has to keep working.
    let rule: Automation = toml::from_str(
        r#"
name = "Motion light"
enabled = true

[[trigger]]
kind = "state"
binding = 18
key = "detected"
to = true

[[action]]
kind = "device"
binding = 22
command = "on"
"#,
    )
    .expect("the format from the module's own doc comment still parses");
    assert_eq!(rule.triggers.len(), 1);

    // And it round-trips without growing an `op` nobody wrote.
    let written = rule.to_toml();
    assert!(!written.contains("op ="), "{written}");
}

#[test]
fn the_sun_event_names_are_the_ones_people_write() {
    let sunset: SunEvent = serde_json::from_str("\"sunset\"").unwrap();
    assert_eq!(sunset, SunEvent::Sunset);
    let sunrise: SunEvent = serde_json::from_str("\"sunrise\"").unwrap();
    assert_eq!(sunrise, SunEvent::Sunrise);
}

/// "Two hours before sunrise" fires at that minute and no other. The wording test above shows an
/// offset is accepted; this shows it is honoured, at the house's own clock — run it under a few
/// `TZ`s, since the minute it means is local.
#[test]
fn a_sun_offset_fires_at_the_offset_minute() {
    let mut hall = Hall::build(0);
    // Tampa — the house this was checked for.
    let (lat, lon) = (27.95, -82.46);
    hall.rt.project.position = Some(Position { latitude: lat, longitude: lon });
    let rule: Automation = serde_json::from_value(json!({
        "name": "Before dawn",
        "trigger": [{ "kind": "sun", "event": "sunrise", "offset": -120 }],
        "action": [{ "kind": "device", "binding": hall.lamp, "command": "on" }],
    }))
    .unwrap();
    hall.rt.add_automation(rule).expect("an offset of two hours is fine");

    // A local midnight, then the minute that should fire, from the same sunrise the engine uses.
    let day = 1_797_000_000 - 1_797_000_000 % 86_400;
    let midnight = (day..day + 86_400)
        .step_by(60)
        .find(|t| junod::house::clock::minute_of_day(*t) == 0)
        .expect("a local midnight");
    let sunrise = junod::house::sun::times(lat, lon, midnight, junod::house::clock::offset_minutes(midnight))
        .sunrise
        .expect("Tampa has a sunrise");
    let due = midnight + i64::from(sunrise - 120) * 60;

    let ran = |rt: &mut junod::runtime::Runtime, at: i64| !rt.at_time_for_test(at, |rt| rt.tick_schedules()).is_empty();
    ran(&mut hall.rt, due - 120); // the first tick only sets the clock
    assert!(!ran(&mut hall.rt, due - 60), "not a minute early");
    assert!(ran(&mut hall.rt, due), "on the minute");
    assert!(!ran(&mut hall.rt, due + 120 * 60), "and not at sunrise itself");
    assert_eq!(state(&hall.rt, hall.lamp, "on"), json!(true));
}
