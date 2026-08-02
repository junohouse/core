//! When the house may speak up unprompted.
//!
//! Almost every test here is a test that it **stays quiet**, which is the right ratio. An
//! assistant that volunteers a question while somebody is cooking, halfway through a film, or at
//! two in the morning is an assistant people unplug — and the cost of never speaking is one
//! feature nobody uses, against the cost of speaking badly, which is the whole product.

mod common;

use common::*;
use junod::house::moment::OFFER_COOLOFF_SECONDS;
use junod::house::project::Position;
use serde_json::json;

/// Local midnight on Monday 5 January 2026 — not UTC midnight.
///
/// Everything in this file is about what hour of the *house's* day it is, whether 02:30 is the
/// middle of the night. Anchored to UTC, "02:30" lands at 21:30 local and the checks these tests
/// exist to make never fire. +5h is EST, which is what this January date is.
const MIDNIGHT: i64 = 1_767_571_200 + 5 * 3600;

/// 18:00 local — an ordinary evening, well inside the speaking window.
const EVENING: i64 = MIDNIGHT + 18 * 3600;

/// A hall with a lamp and a sensor, positioned in London so the solar checks have something to
/// work with, and with the room's own devices in it.
fn house() -> Hall {
    let mut hall = Hall::build(0);
    hall.rt.project.position = Some(Position {
        latitude: 51.5074,
        longitude: -0.1278,
    });
    hall
}

/// Somebody comes home: the house has been empty a good while, then the sensor trips.
fn comes_home(hall: &mut Hall, at: i64) {
    hall.rt.at_time_for_test(at - 3600, |rt| {
        // Present, then gone — which is what makes the return an *arrival* rather than just
        // somebody walking about.
        let _ = rt;
    });
    hall.report_at(true, at - 3600);
    hall.report_at(false, at - 3000);
    hall.report_at(true, at);
}

#[test]
fn nobody_home_is_nobody_to_talk_to() {
    let hall = house();
    let moment = hall.rt.moment_at(EVENING, 0);
    assert!(!moment.good);
    assert!(moment.why.contains("nobody is about"), "{}", moment.why);
    assert_eq!(moment.room, None);
}

#[test]
fn somebody_who_has_just_walked_in_is_left_alone() {
    // They are still holding the shopping. Two minutes is not much of a wait and it is the
    // difference between a question and an ambush.
    let mut hall = house();
    comes_home(&mut hall, EVENING);

    let moment = hall.rt.moment_at(EVENING + 30, 0);
    assert!(!moment.good);
    assert!(moment.why.contains("only just walked in"), "{}", moment.why);
}

#[test]
fn a_few_minutes_after_getting_home_is_the_moment() {
    let mut hall = house();
    comes_home(&mut hall, EVENING);

    let moment = hall.rt.moment_at(EVENING + 5 * 60, 0);
    assert!(moment.good, "{}", moment.why);
    assert_eq!(moment.kind, "arrival");
    assert_eq!(moment.room_title.as_deref(), Some("Hall"));
}

#[test]
fn somebody_mid_task_is_not_interrupted() {
    // They just asked for something. Whatever they are doing, they did not ask for a conversation
    // about next month's lighting.
    let mut hall = house();
    comes_home(&mut hall, EVENING);
    assert!(hall.rt.moment_at(EVENING + 5 * 60, 0).good);

    hall.rt.command(hall.lamp, "on", &empty()).unwrap();
    let moment = hall.rt.moment_at(EVENING + 5 * 60, 0);
    assert!(!moment.good);
    assert!(moment.why.contains("middle of something"), "{}", moment.why);
}

#[test]
fn a_rule_firing_is_not_somebody_being_busy() {
    // The distinction the provenance work bought. A light coming on by itself is the house doing
    // something, not a person doing something, and it must not count as "they are busy".
    let mut hall = house();
    let rule: junod::house::automation::Automation = serde_json::from_value(json!({
        "name": "Hall light with movement",
        "trigger": [{ "kind": "state", "binding": hall.sensor, "key": "detected", "to": true }],
        "action": [{ "kind": "device", "binding": hall.lamp, "command": "on" }],
    }))
    .unwrap();
    hall.rt.add_automation(rule).unwrap();

    comes_home(&mut hall, EVENING);
    // The arrival fired the rule and turned the light on — by the rule, not by anybody.
    assert_eq!(state(&hall.rt, hall.lamp, "on"), json!(true));

    let moment = hall.rt.moment_at(EVENING + 5 * 60, 0);
    assert!(
        moment.good,
        "a rule's own doing must not read as a person: {}",
        moment.why
    );
}

#[test]
fn nothing_is_said_over_the_top_of_a_film() {
    let mut hall = house();
    let telly = hall.add_tv();
    comes_home(&mut hall, EVENING);
    assert!(hall.rt.moment_at(EVENING + 5 * 60, 0).good);

    // Switched on a while ago, so "they are busy" has lapsed and the only thing left standing
    // between the house and speaking is the film itself.
    hall.rt.at_time_for_test(EVENING + 60, |rt| {
        rt.command(telly, "on", &empty()).unwrap();
    });
    let moment = hall.rt.moment_at(EVENING + 10 * 60, 0);
    assert!(!moment.good);
    assert!(moment.why.contains("playing"), "{}", moment.why);

    // And once it goes off, the room is available again.
    hall.rt.at_time_for_test(EVENING + 11 * 60, |rt| {
        rt.command(telly, "off", &empty()).unwrap();
    });
    assert!(hall.rt.moment_at(EVENING + 13 * 60, 0).good);
}

#[test]
fn the_middle_of_the_night_is_never_a_moment() {
    let mut hall = house();
    comes_home(&mut hall, EVENING);

    // 02:30, somebody up and about. Present, settled, not busy — and still not a moment.
    let small_hours = MIDNIGHT + 2 * 3600 + 30 * 60;
    let mut night = house();
    night.report_at(true, small_hours - 3600);
    night.report_at(false, small_hours - 3000);
    night.report_at(true, small_hours - 600);
    let moment = night.rt.moment_at(small_hours, 0);
    assert!(!moment.good);
    assert!(
        moment.why.contains("too early or too late"),
        "{}",
        moment.why
    );

    // And late evening is out too — a question at half eleven is a question nobody wanted.
    let late = MIDNIGHT + 23 * 3600;
    assert!(!hall.rt.moment_at(late, 0).good);
}

#[test]
fn nothing_is_asked_twice_in_a_day() {
    let mut hall = house();
    comes_home(&mut hall, EVENING);
    let good = EVENING + 5 * 60;
    assert!(hall.rt.moment_at(good, 0).good);

    // Something was put to them an hour ago.
    let moment = hall.rt.moment_at(good, good - 3600);
    assert!(!moment.good);
    assert!(moment.why.contains("already"), "{}", moment.why);

    // Tomorrow is fine.
    assert!(
        hall.rt
            .moment_at(good + OFFER_COOLOFF_SECONDS + 60, good)
            .good
    );
}

#[test]
fn somebody_settled_without_an_arrival_is_still_a_moment() {
    // The "or some other opportune time" half. Nobody has come home — they have simply been in
    // the room a while, quietly, which is as good an opening as an arrival.
    let mut hall = house();
    hall.report_at(true, EVENING - 10 * 60);

    assert!(
        !hall.rt.moment_at(EVENING - 9 * 60, 0).good,
        "one minute in is not settled"
    );
    let moment = hall.rt.moment_at(EVENING, 0);
    assert!(moment.good, "{}", moment.why);
    assert_eq!(moment.kind, "settled");
}

#[test]
fn stepping_out_and_back_is_not_coming_home() {
    // Twenty minutes of emptiness is the bar. Putting the bins out should not produce the
    // "welcome home" moment, or the house is opening conversations all afternoon.
    let mut hall = house();
    hall.report_at(true, EVENING - 20 * 60);
    hall.report_at(false, EVENING - 5 * 60);
    hall.report_at(true, EVENING);

    let moment = hall.rt.moment_at(EVENING + 3 * 60, 0);
    // Not an arrival. It may still be a settled moment later, but not this one.
    assert_ne!(moment.kind, "arrival", "{}", moment.why);
}

#[test]
fn a_door_contact_says_nothing_about_whether_anybody_is_home() {
    // Only sensors that report *people* count. A door contact, a water leak, a temperature
    // reading — none of them mean somebody is standing there.
    let mut hall = Hall::build(0);
    let contact = hall.add_contact_sensor();
    hall.rt
        .deliver_and_fire(contact, "motion", &args(&[("detected", json!(true))]))
        .unwrap();

    let moment = hall.rt.moment_at(EVENING, 0);
    assert!(!moment.good);
    assert!(moment.why.contains("nobody is about"), "{}", moment.why);
}
