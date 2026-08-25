//! History, and the provenance that makes it worth keeping.
//!
//! `history.db` had a schema, a writer and a retention policy, and nothing ever called any of
//! them — so every controller that had ever run had an empty one, and the feature built on top of
//! it ("I noticed you turn the lamp off when you watch TV") had nothing to notice.
//!
//! The part these tests are really about is `cause`. A house that cannot tell what a person did
//! from what a rule did will read its own rules back as evidence for writing them.

mod common;

use common::*;
use junod::house::automation::Automation;
use junod::house::store::Store;
use junod::runtime::{Cause, Journalled};
use serde_json::json;

/// Everything journalled, as `(binding, key, value, cause)` for terse assertions.
fn journal(rt: &mut junod::runtime::Runtime) -> Vec<(u32, String, serde_json::Value, Cause)> {
    rt.take_journal()
        .into_iter()
        .filter_map(|entry| match entry {
            Journalled::State {
                binding,
                key,
                value,
                cause,
                ..
            } => Some((binding, key, value, cause)),
            // This helper is about values over time; an event has none. `recorded_events` below
            // is the one that looks at those. A room's own row is keyed by a room rather than a
            // binding and does not fit this shape either.
            Journalled::Fired { .. }
            | Journalled::Failed { .. }
            | Journalled::Notification { .. }
            | Journalled::RoomState { .. } => None,
        })
        .collect()
}

#[test]
fn what_a_person_does_is_recorded_as_a_person_doing_it() {
    let mut hall = Hall::build(0);
    hall.rt.command(hall.lamp, "on", &empty()).unwrap();

    let entries = journal(&mut hall.rt);
    assert!(
        entries.iter().any(|(b, k, v, c)| *b == hall.lamp
            && k == "level"
            && *v == json!(100)
            && *c == Cause::PERSON),
        "the level a person set should be theirs: {entries:?}"
    );
}

#[test]
fn a_light_reports_a_level_and_core_derives_that_it_is_on() {
    // `light` has no `on` in its notifications — a light's on-ness is its level being above
    // zero, declared in the contract as `truthy_of = "level"`. Everything downstream wants the
    // boolean: a tile drawing a toggle, a rule triggering on it, the miner looking for a habit.
    let mut hall = Hall::build(0);

    hall.rt
        .command(hall.lamp, "set_level", &args(&[("level", json!(40))]))
        .unwrap();
    assert_eq!(state(&hall.rt, hall.lamp, "level"), json!(40));
    assert_eq!(state(&hall.rt, hall.lamp, "on"), json!(true));

    // Dimming further is not turning off, so `on` must not flap.
    let _ = journal(&mut hall.rt);
    hall.rt
        .command(hall.lamp, "set_level", &args(&[("level", json!(10))]))
        .unwrap();
    let entries = journal(&mut hall.rt);
    assert!(
        !entries.iter().any(|(_, k, _, _)| k == "on"),
        "`on` was already true and should not have been rewritten: {entries:?}"
    );

    hall.rt.command(hall.lamp, "off", &empty()).unwrap();
    assert_eq!(state(&hall.rt, hall.lamp, "on"), json!(false));
}

#[test]
fn what_a_sensor_reports_is_the_houses_own_news() {
    let mut hall = Hall::build(0);
    hall.report(true);

    let entries = journal(&mut hall.rt);
    assert_eq!(
        entries
            .iter()
            .find(|(b, k, _, _)| *b == hall.sensor && k == "detected")
            .map(|(_, _, v, c)| (v.clone(), *c)),
        Some((json!(true), Cause::Device)),
        "a sensor tripping is the device speaking: {entries:?}"
    );
}

#[test]
fn what_a_rule_does_is_recorded_as_the_rules_doing() {
    // The one that matters. Without it the first accepted suggestion produces the pattern that
    // suggested it, the miner reads that back as fresh evidence, and it proposes the rule again
    // forever.
    let mut hall = Hall::build(0);
    let rule: Automation = serde_json::from_value(json!({
        "name": "Light the hall",
        "trigger": [{ "kind": "state", "binding": hall.sensor, "key": "detected", "to": true }],
        "action": [{ "kind": "device", "binding": hall.lamp, "command": "on" }],
    }))
    .unwrap();
    let id = hall.rt.add_automation(rule).expect("a valid rule");

    let _ = journal(&mut hall.rt);
    hall.report(true);

    let entries = journal(&mut hall.rt);
    let lamp = entries
        .iter()
        .find(|(b, k, _, _)| *b == hall.lamp && k == "level");
    assert_eq!(
        lamp.map(|(_, _, _, c)| *c),
        Some(Cause::Automation(id)),
        "the light going on was the rule's doing, not anybody's: {entries:?}"
    );
    // And the sensor report that set it off is still the device's.
    assert!(
        entries
            .iter()
            .any(|(b, _, _, c)| *b == hall.sensor && *c == Cause::Device)
    );
}

#[test]
fn a_rule_firing_is_written_down_as_well_as_what_it_changed() {
    let mut hall = Hall::build(0);
    let rule: Automation = serde_json::from_value(json!({
        "name": "Light the hall",
        "trigger": [{ "kind": "state", "binding": hall.sensor, "key": "detected", "to": true }],
        "action": [{ "kind": "device", "binding": hall.lamp, "command": "on" }],
    }))
    .unwrap();
    let id = hall.rt.add_automation(rule).unwrap();
    hall.report(true);

    let fired: Vec<_> = hall
        .rt
        .take_journal()
        .into_iter()
        .filter_map(|e| match e {
            Journalled::Fired { automation, name } => Some((automation, name)),
            _ => None,
        })
        .collect();
    assert_eq!(fired, vec![(id, "Light the hall".to_string())]);
}

#[test]
fn an_unchanged_value_is_not_a_change() {
    let mut hall = Hall::build(0);
    hall.rt.command(hall.lamp, "on", &empty()).unwrap();
    let _ = journal(&mut hall.rt);

    // Already on. A real light does not re-report, and history should not either — a table full
    // of repeats makes every count in it a lie.
    hall.rt.command(hall.lamp, "on", &empty()).unwrap();
    assert!(journal(&mut hall.rt).is_empty());
}

#[test]
fn the_store_writes_what_the_runtime_journalled() {
    let mut hall = Hall::build(0);
    let store = Store::memory().unwrap();

    hall.rt.command(hall.lamp, "on", &empty()).unwrap();
    let entries = hall.rt.take_journal();
    let written = store.record(&entries).unwrap();
    assert!(written > 0);

    // And it comes back out as the miner will ask for it: a person's doing, in a window.
    let now = junod::house::automation::unix_now();
    let by_person = store
        .reached_by_person(hall.lamp, "on", &json!(true), now - 60)
        .unwrap();
    assert_eq!(by_person.len(), 1);
}

#[test]
fn a_rules_own_output_is_not_evidence() {
    // The query the whole miner rests on. `reached_by_person` must not see what a rule did, and
    // `reached` must not either — only `undo_rate` ever looks at a rule's own changes.
    let store = Store::memory().unwrap();
    let now = junod::house::automation::unix_now();
    store
        .record_at(
            now - 100,
            &[
                Journalled::State {
                    binding: 7,
                    key: "on".into(),
                    value: json!(true),
                    cause: Cause::Automation(3),
                    by: Default::default(),
                },
                Journalled::State {
                    binding: 7,
                    key: "on".into(),
                    value: json!(true),
                    cause: Cause::PERSON,
                    by: Default::default(),
                },
            ],
        )
        .unwrap();

    assert_eq!(
        store
            .reached_by_person(7, "on", &json!(true), now - 200)
            .unwrap()
            .len(),
        1,
        "only the person's"
    );
    assert_eq!(
        store
            .reached(7, "on", &json!(true), now - 200)
            .unwrap()
            .len(),
        1,
        "a rule's own change is excluded here too"
    );
}

#[test]
fn a_rule_that_is_always_undone_says_so() {
    // The cheapest quality signal there is: the rule acts, and somebody immediately puts it
    // back. Five firings, five reversals, and it should be reported as worth turning off.
    let store = Store::memory().unwrap();
    let now = junod::house::automation::unix_now();
    for day in 0..5 {
        let at = now - day * 86_400;
        store
            .record_at(
                at,
                &[Journalled::Fired {
                    automation: 9,
                    name: "Bad idea".into(),
                }],
            )
            .unwrap();
        store
            .record_at(
                at,
                &[Journalled::State {
                    binding: 4,
                    key: "on".into(),
                    value: json!(true),
                    cause: Cause::Automation(9),
                    by: Default::default(),
                }],
            )
            .unwrap();
        // Reversed ten seconds later, by hand.
        store
            .record_at(
                at + 10,
                &[Journalled::State {
                    binding: 4,
                    key: "on".into(),
                    value: json!(false),
                    cause: Cause::PERSON,
                    by: Default::default(),
                }],
            )
            .unwrap();
    }

    let (fired, undone) = store.undo_rate(9, 30).unwrap();
    assert_eq!((fired, undone), (5, 5));

    // An hour later is not undoing it — that is just the evening going on.
    store
        .record_at(
            now,
            &[Journalled::Fired {
                automation: 10,
                name: "Fine".into(),
            }],
        )
        .unwrap();
    store
        .record_at(
            now,
            &[Journalled::State {
                binding: 5,
                key: "on".into(),
                value: json!(true),
                cause: Cause::Automation(10),
                by: Default::default(),
            }],
        )
        .unwrap();
    store
        .record_at(
            now + 3600,
            &[Journalled::State {
                binding: 5,
                key: "on".into(),
                value: json!(false),
                cause: Cause::PERSON,
                by: Default::default(),
            }],
        )
        .unwrap();
    assert_eq!(store.undo_rate(10, 30).unwrap(), (1, 0));
}

#[test]
fn pruning_drops_the_old_and_keeps_the_new() {
    let store = Store::memory().unwrap();
    let now = junod::house::automation::unix_now();
    let entry = |value| {
        vec![Journalled::State {
            binding: 1,
            key: "on".into(),
            value,
            cause: Cause::PERSON,
            by: Default::default(),
        }]
    };
    store
        .record_at(now - 200 * 86_400, &entry(json!(true)))
        .unwrap();
    store.record_at(now, &entry(json!(false))).unwrap();

    assert_eq!(store.prune(90).unwrap(), 1);
    assert_eq!(store.event_count().unwrap(), 1);
}

#[test]
fn a_file_written_by_the_previous_schema_still_opens() {
    // Schema 1 had `events` without `cause` or `actor`. The migration adds them; the rows
    // already there keep a NULL cause, and the miner treats an unattributed change as one it
    // cannot use rather than guessing it was a person.
    let dir = std::env::temp_dir().join(format!("juno-schema-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    {
        let old = rusqlite::Connection::open(dir.join("history.db")).unwrap();
        old.execute_batch(
            "CREATE TABLE events (id INTEGER PRIMARY KEY AUTOINCREMENT, at INTEGER NOT NULL,
                 binding INTEGER, kind TEXT NOT NULL, key TEXT, value TEXT);
             INSERT INTO events (at, binding, kind, key, value)
             VALUES (1000, 4, 'state', 'on', 'true');",
        )
        .unwrap();
        let config = rusqlite::Connection::open(dir.join("config.db")).unwrap();
        config
            .execute_batch(
                "CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
                 INSERT INTO meta (key, value) VALUES ('schema', '1');",
            )
            .unwrap();
    }

    let store = Store::open(&dir).expect("an older project opens");
    assert_eq!(store.event_count().unwrap(), 1, "the old row survived");
    // And it is not readable as anybody's doing.
    assert!(store.reached(4, "on", &json!(true), 0).unwrap().is_empty());

    let _ = std::fs::remove_dir_all(&dir);
}

/// What a room resolved to, kept — see `Journalled::RoomState`.
///
/// The room's own state lived in memory and nowhere else, so "what was the living room watching"
/// had no answer at all: the field is wiped on restart, and the binding rows underneath it say a
/// receiver switched input without saying the room resolved to the Roku.
#[test]
fn what_a_room_ended_up_on_is_kept() {
    let dir = std::env::temp_dir().join(format!("juno-roomhist-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let store = Store::open(&dir).unwrap();

    store
        .record(&[
            Journalled::RoomState {
                room: 1,
                key: "video_source".into(),
                value: json!(7),
                cause: Cause::PERSON,
                by: Default::default(),
            },
            Journalled::State {
                binding: 4,
                key: "on".into(),
                value: json!(true),
                cause: Cause::PERSON,
                by: Default::default(),
            },
        ])
        .unwrap();

    // One feed, both kinds of row, newest first — a room resolving its source and the binding
    // that moved underneath it are one story, and reading them as two lists is how somebody
    // reconstructs the order by hand.
    let feed = store.house_history(10).unwrap();
    assert_eq!(feed.len(), 2, "both rows are in the house's history");

    let room_row = feed
        .iter()
        .find(|r| r.kind == "room")
        .expect("the room's own row is there");
    assert_eq!(room_row.room, Some(1));
    assert_eq!(room_row.value, Some(json!(7)));
    // A room row is about a room, so it names no binding — and the reverse for a state row.
    assert_eq!(room_row.binding, None, "a room row is not about a binding");
    let state_row = feed.iter().find(|r| r.kind == "state").unwrap();
    assert_eq!(state_row.binding, Some(4));
    assert_eq!(state_row.room, None, "a binding row is not about a room");

    // It is history like any other: the same retention window takes it away.
    assert_eq!(store.event_count().unwrap(), 2);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_room_told_to_do_what_it_is_already_doing_is_not_a_second_row() {
    let mut hall = Hall::build(0);
    hall.rt.set_room_state(hall.room, "on", json!(true));
    let first = hall.rt.take_journal().len();
    hall.rt.set_room_state(hall.room, "on", json!(true));
    let again = hall.rt.take_journal().len();

    assert!(first > 0, "the room coming on is worth a row");
    assert_eq!(
        again, 0,
        "saying it again is not a second thing happening, and would fill history with one answer"
    );
}

/// The plumbing this file writes to itself is not history. `volume_owner` names the binding a
/// level was sent to and `last_*` is a restore hint — neither is a fact anybody asks about later.
#[test]
fn a_rooms_own_bookkeeping_stays_out_of_history() {
    let mut hall = Hall::build(0);
    hall.rt.set_room_state(hall.room, "volume_owner", json!(4));
    hall.rt
        .set_room_state(hall.room, "last_video_source", json!(7));
    assert!(
        hall.rt.take_journal().is_empty(),
        "bookkeeping is not something the house did"
    );
}

/// Who did it, and from what, survives the fan-out and the round trip to disk.
///
/// The fan-out is the half worth testing. `attributed_to` is set once around a whole request and
/// every row a room command produces has to carry it — nine lights signed by one press. And the
/// restore matters as much as the set: a nested call that reset the attribution on the way out
/// would sign the first light and leave the rest anonymous, which reads on a screen as two
/// different people acting at the same instant.
#[test]
fn who_asked_and_from_what_rides_the_whole_request() {
    let mut hall = Hall::build(0);
    let store = Store::memory().unwrap();

    let by = junod::runtime::By {
        person: Some("Joey".into()),
        origin: Some("ios".into()),
    };
    hall.rt.attributed_to(by, |rt| {
        rt.command(hall.lamp, "on", &empty()).unwrap();
    });
    // Back to nobody afterwards, or every background report would be filed under whoever last
    // held a phone.
    hall.rt.command(hall.lamp, "off", &empty()).unwrap();

    let entries = hall.rt.take_journal();
    store.record(&entries).unwrap();

    let rows = store.house_history(50).unwrap();
    let signed: Vec<_> = rows
        .iter()
        .filter(|r| r.person.as_deref() == Some("Joey"))
        .collect();
    assert!(
        !signed.is_empty(),
        "the rows a named person caused should carry the name: {rows:?}"
    );
    assert!(
        signed.iter().all(|r| r.origin.as_deref() == Some("ios")),
        "and what they were holding: {signed:?}"
    );
    assert!(
        rows.iter().any(|r| r.person.is_none()),
        "and the command outside the attribution must stay unattributed: {rows:?}"
    );
}

/// An unattributed row stores NULL, not `''`.
///
/// Two values meaning "nobody said" is a filter that silently misses half the rows it is for.
#[test]
fn nobody_saying_is_one_value_not_two() {
    let store = Store::memory().unwrap();
    store
        .record(&[Journalled::State {
            binding: 4,
            key: "on".into(),
            value: json!(true),
            cause: Cause::PERSON,
            by: Default::default(),
        }])
        .unwrap();
    let rows = store.house_history(10).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].person, None);
    assert_eq!(rows[0].origin, None);
}
