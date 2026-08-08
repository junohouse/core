//! Telling the house something about itself.
//!
//! Every other way the assistant can add to this house is structured, and structure is what lets
//! core check it: a routine is a trigger and an action against real bindings, so it can be
//! compiled, measured against history and replayed before anybody is asked. A note is prose, and
//! there is no arithmetic that confirms "the hall is a through-route".
//!
//! Which makes this the one channel where behaviour could arrive without being measured. Prose in a
//! room card *is* behaviour — a model reading "always turn the hall light off at midnight" will act
//! on it — and it would have gone round the measurement, the backtest and the household's consent
//! all at once. So the interesting tests here are the refusals, and the most interesting is the one
//! that catches a routine wearing a note's clothes.

mod common;

use driver_sdk::proxy::ProxyRegistry;
use junod::house::memory;
use junod::house::store::Store;
use junod::runtime::Runtime;

const NOW: i64 = 1_767_571_200; // a Monday

fn house() -> (Runtime, Store) {
    use junod::driver::manifest::Manifest;
    let mut rt = Runtime::new(ProxyRegistry::bundled().expect("bundled proxies load"));
    rt.load_driver(
        Manifest::parse(common::Lamp::MANIFEST).unwrap(),
        std::sync::Arc::new(common::Lamp),
    )
    .expect("lamp loads");
    let device = rt.add_device("test.lamp", "Hall Light").expect("a lamp");
    let binding = rt.project.binding_of(device, 1).unwrap();
    let hall = rt.project.add_room("hall", "Hall");
    rt.project.assign(hall, binding);
    rt.project.add_room("kitchen", "Kitchen");
    (rt, Store::memory().expect("an in-memory store"))
}

fn proposal(room: &str, note: &str) -> memory::Proposal {
    memory::Proposal {
        room: room.into(),
        note: note.into(),
        because: "watching what happens here".into(),
    }
}

// ---------------------------------------------------------------------------------------
// The gate
// ---------------------------------------------------------------------------------------

#[test]
fn a_fact_about_a_room_is_written_down_and_not_believed_yet() {
    let (rt, store) = house();
    let note = memory::propose(
        &rt,
        &store,
        &proposal(
            "Hall",
            "This is the way through to the kitchen, so people cross it at night.",
        ),
        NOW,
    )
    .expect("a plain fact about a room");

    assert_eq!(
        note.review, "pending",
        "nothing is believed before it is reviewed"
    );
    assert_eq!(
        note.room, "hall",
        "stored against the room's stable key, not its title"
    );
    // And the room itself does not read it yet. That is the whole point of the gate: proposing is
    // not the same as being believed, and there is no path through `propose` that shortcuts it.
    assert!(
        rt.project
            .room(rt.project.rooms[0].id)
            .unwrap()
            .context
            .learned
            .is_empty(),
        "a pending note must not reach the room card"
    );
}

#[test]
fn a_routine_wearing_a_notes_clothes_is_refused() {
    // The check this module exists for. Each of these would, if written into a room card, change
    // what the house does — without a trigger, without evidence, without a backtest and without
    // anybody being asked. Every guarantee the routine path provides, bypassed by prose.
    let (rt, store) = house();
    for smuggled in [
        "Always turn the light off in here at midnight.",
        "Turn the lights on when somebody comes in.",
        "The light in here should go off when the room empties.",
        "Never leave the lights on overnight in this room.",
        "Keep this room at 19 degrees.",
        "Make sure the lights are dim after ten.",
    ] {
        let refused = memory::propose(&rt, &store, &proposal("Hall", smuggled), NOW)
            .expect_err(&format!("`{smuggled}` is an instruction, not a note"));
        assert_eq!(refused.because, "that is a routine, not a note");
        // And it is told where the request does belong, because a proposer that is only told "no"
        // will try again with the same shape.
        assert!(refused.detail.contains("propose"), "{}", refused.detail);
    }
}

#[test]
fn a_description_that_merely_contains_a_modal_word_is_still_refused() {
    // Deliberately strict. "The blinds should be closed by six" reads like an observation and is a
    // rule; distinguishing the two reliably is not something a word list can do, and the safe
    // direction is to refuse and let the reviewer see a proper routine proposal instead.
    let (rt, store) = house();
    let refused = memory::propose(
        &rt,
        &store,
        &proposal(
            "Hall",
            "The blinds in here should be closed by six in winter.",
        ),
        NOW,
    )
    .expect_err("a modal is an instruction in disguise");
    assert_eq!(refused.because, "that is a routine, not a note");
}

#[test]
fn a_note_naming_a_device_is_refused() {
    // Two reasons, and the second is the one that matters: the device list is already in the room
    // card with its live state, so prose about a named device is either a duplicate or an
    // instruction with the verb taken out — and it goes stale silently when the device is renamed.
    let (rt, store) = house();
    let refused = memory::propose(
        &rt,
        &store,
        &proposal("Hall", "The Hall Light is the only one in this room."),
        NOW,
    )
    .expect_err("naming a device");
    assert_eq!(refused.because, "a note should not name a device");
    assert!(refused.detail.contains("Hall Light"), "{}", refused.detail);
}

#[test]
fn a_note_about_a_room_this_house_does_not_have_is_refused() {
    // Strictly, like a device name in a routine proposal. Generous matching is right for a person
    // speaking and wrong for a machine filing something: a note about the conservatory landing on
    // the hall would be worse than no note at all.
    let (rt, store) = house();
    let refused = memory::propose(
        &rt,
        &store,
        &proposal(
            "Conservatory",
            "Gets very hot in the afternoon because of the glass.",
        ),
        NOW,
    )
    .expect_err("no such room");
    assert_eq!(refused.because, "that is not a room in this house");
}

#[test]
fn something_too_short_or_too_long_is_refused() {
    let (rt, store) = house();
    assert_eq!(
        memory::propose(&rt, &store, &proposal("Hall", "Dark."), NOW)
            .expect_err("too short")
            .because,
        "that is too short to be worth remembering"
    );

    let essay = "a".repeat(memory::MAX_LENGTH + 1);
    let refused =
        memory::propose(&rt, &store, &proposal("Hall", &essay), NOW).expect_err("too long");
    assert_eq!(refused.because, "that is too long for a room note");
    // The reason names the real cost: this is read on every turn about the room, so a paragraph
    // makes the room card worse rather than better.
    assert!(refused.detail.contains("every turn"), "{}", refused.detail);
}

#[test]
fn the_same_thought_twice_is_recognised_rather_than_accumulated() {
    let (rt, store) = house();
    let text = "People cross this room on the way to the kitchen at night.";
    memory::propose(&rt, &store, &proposal("Hall", text), NOW).expect("first time");

    // Reworded punctuation and capitals, same thought.
    let again = memory::propose(
        &rt,
        &store,
        &proposal(
            "Hall",
            "people cross this room on the way to the kitchen at night",
        ),
        NOW + 86_400,
    )
    .expect_err("the same note twice");
    assert_eq!(again.because, "the house already knows that");
    assert_eq!(store.notes(None).unwrap().len(), 1);
}

#[test]
fn a_room_can_only_know_so_much() {
    // Notes accumulate silently and are read on every turn. Without a cap an assistant will keep
    // finding true, unhelpful things to say until the room card is mostly prose.
    let (rt, store) = house();
    for i in 0..memory::MAX_PER_ROOM {
        memory::propose(
            &rt,
            &store,
            &proposal(
                "Hall",
                &format!("Something true about this room, number {i} of many."),
            ),
            NOW,
        )
        .unwrap_or_else(|e| panic!("note {i} refused: {e:?}"));
    }
    let refused = memory::propose(
        &rt,
        &store,
        &proposal("Hall", "One more genuinely true thing about this room."),
        NOW,
    )
    .expect_err("over the cap");
    assert_eq!(refused.because, "this room already knows enough");
}

#[test]
fn two_rooms_have_their_own_allowance() {
    // The cap is per room, so a house that has been observed a lot does not run out globally.
    let (rt, store) = house();
    for i in 0..memory::MAX_PER_ROOM {
        memory::propose(
            &rt,
            &store,
            &proposal("Hall", &format!("A true thing about the hall, number {i}.")),
            NOW,
        )
        .expect("hall note");
    }
    memory::propose(
        &rt,
        &store,
        &proposal(
            "Kitchen",
            "The window here faces west, so it stays bright until late.",
        ),
        NOW,
    )
    .expect("the kitchen has said nothing yet");
}

// ---------------------------------------------------------------------------------------
// The lifecycle
// ---------------------------------------------------------------------------------------

#[test]
fn an_approved_note_reaches_the_room_and_a_rejected_one_does_not() {
    let (mut rt, store) = house();
    let good = memory::propose(
        &rt,
        &store,
        &proposal(
            "Hall",
            "This is the way through to the kitchen from the stairs.",
        ),
        NOW,
    )
    .unwrap();
    let bad = memory::propose(
        &rt,
        &store,
        &proposal("Hall", "Nobody ever comes in here during the day at all."),
        NOW,
    )
    .unwrap();

    assert!(memory::approve(&mut rt, &store, good.id, "true of this house", NOW).unwrap());
    assert!(memory::reject(&mut rt, &store, bad.id, "the sensor says otherwise", NOW).unwrap());

    let hall = rt.project.rooms.iter().find(|r| r.key == "hall").unwrap();
    assert_eq!(hall.context.learned, vec![good.note.clone()]);
    // Kept apart from what an installer typed, so the two can always be told apart — and so
    // withdrawing a belief never disturbs what a person wrote.
    assert!(hall.context.notes.is_empty());
}

#[test]
fn a_belief_can_be_taken_back() {
    // A note that turns out to be wrong is wrong from now on. Leaving it in the room card while
    // recording that a reviewer rejected it would be the worst of both.
    let (mut rt, store) = house();
    let note = memory::propose(
        &rt,
        &store,
        &proposal("Hall", "This room is only ever used in the evenings."),
        NOW,
    )
    .unwrap();
    memory::approve(&mut rt, &store, note.id, "plausible", NOW).unwrap();
    assert_eq!(
        rt.project
            .rooms
            .iter()
            .find(|r| r.key == "hall")
            .unwrap()
            .context
            .learned
            .len(),
        1
    );

    memory::reject(
        &mut rt,
        &store,
        note.id,
        "turned out to be wrong",
        NOW + 86_400,
    )
    .unwrap();
    assert!(
        rt.project
            .rooms
            .iter()
            .find(|r| r.key == "hall")
            .unwrap()
            .context
            .learned
            .is_empty(),
        "rejecting a note has to withdraw it, not merely annotate it"
    );
}

#[test]
fn forgetting_a_note_clears_the_row_as_well_as_the_room() {
    // Unlike a dismissed suggestion, which has to be remembered so the household is not asked
    // twice. A wrong note is just wrong, and keeping the row would block a better-founded version
    // of the same thought later.
    let (mut rt, store) = house();
    let note = memory::propose(
        &rt,
        &store,
        &proposal(
            "Hall",
            "The light through here is quite poor in the morning.",
        ),
        NOW,
    )
    .unwrap();
    memory::approve(&mut rt, &store, note.id, "fine", NOW).unwrap();

    assert!(memory::forget(&mut rt, &store, note.id).unwrap());
    assert!(store.notes(None).unwrap().is_empty());
    assert!(
        rt.project
            .rooms
            .iter()
            .find(|r| r.key == "hall")
            .unwrap()
            .context
            .learned
            .is_empty()
    );

    // And now the same thought may be proposed again, which is the reason for deleting rather than
    // marking: a house that changes should be able to re-learn something it once got wrong.
    memory::propose(
        &rt,
        &store,
        &proposal(
            "Hall",
            "The light through here is quite poor in the morning.",
        ),
        NOW + 86_400,
    )
    .expect("a forgotten note is not a permanent veto");
}

#[test]
fn a_note_whose_room_was_deleted_is_rejected_rather_than_applied() {
    let (mut rt, store) = house();
    let note = memory::propose(
        &rt,
        &store,
        &proposal(
            "Kitchen",
            "The window here faces west, so it stays bright until late.",
        ),
        NOW,
    )
    .unwrap();
    rt.project.rooms.retain(|r| r.key != "kitchen");

    assert!(!memory::approve(&mut rt, &store, note.id, "sure", NOW).unwrap());
    let stored = store.notes(None).unwrap();
    assert_eq!(stored[0].review, "rejected");
    // The reason is recorded, so somebody wondering where the note went can find out.
    assert!(
        stored[0].review_notes.contains("no longer exists"),
        "{:?}",
        stored[0]
    );
}

#[test]
fn what_is_waiting_for_review_carries_what_the_room_already_says() {
    // A reviewer's first question about a proposed note is whether it is new information. Without
    // the room's existing description alongside it, every restatement of what an installer typed on
    // day one looks like an insight.
    let (mut rt, store) = house();
    if let Some(hall) = rt.project.rooms.iter_mut().find(|r| r.key == "hall") {
        hall.context.description = "The hall, between the front door and the stairs.".into();
        hall.context.notes = vec!["No window in here.".into()];
    }
    memory::propose(
        &rt,
        &store,
        &proposal(
            "Hall",
            "People pass through on the way to the kitchen at night.",
        ),
        NOW,
    )
    .unwrap();

    let waiting = memory::awaiting_review(&rt, &store).unwrap();
    assert_eq!(waiting.len(), 1);
    assert_eq!(waiting[0]["room"], "Hall", "titled for a reader, not keyed");
    let known = &waiting[0]["already_known"];
    assert!(
        known["description"]
            .as_str()
            .unwrap()
            .contains("front door")
    );
    assert_eq!(known["notes"][0], "No window in here.");
    // And why the assistant thinks so, which is what a reviewer weighs. Never presented as fact.
    assert_eq!(waiting[0]["because"], "watching what happens here");
}

#[test]
fn approving_something_twice_does_not_say_it_twice() {
    let (mut rt, store) = house();
    let note = memory::propose(
        &rt,
        &store,
        &proposal(
            "Hall",
            "This is the way through to the kitchen from the stairs.",
        ),
        NOW,
    )
    .unwrap();
    memory::approve(&mut rt, &store, note.id, "yes", NOW).unwrap();
    memory::approve(&mut rt, &store, note.id, "yes again", NOW + 60).unwrap();
    assert_eq!(
        rt.project
            .rooms
            .iter()
            .find(|r| r.key == "hall")
            .unwrap()
            .context
            .learned
            .len(),
        1
    );
}

#[test]
fn a_review_verdict_on_a_note_that_does_not_exist_is_not_an_error() {
    let (mut rt, store) = house();
    assert!(!memory::approve(&mut rt, &store, 999, "", NOW).unwrap());
    assert!(!memory::reject(&mut rt, &store, 999, "", NOW).unwrap());
    assert!(!memory::forget(&mut rt, &store, 999).unwrap());
}

// ---------------------------------------------------------------------------------------
// The word list itself
// ---------------------------------------------------------------------------------------

#[test]
fn the_instruction_test_is_would_it_make_sense_with_please_in_front() {
    // The one-sentence rule the whole check is built on, stated as a test so it stays true.
    for description in [
        "The hall is a through-route between the front door and the kitchen.",
        "This room has no window, so it is dark at any hour.",
        "The person who sleeps in here works nights.",
        "It gets very warm in the afternoon because of the glass.",
        "Two people share this room.",
    ] {
        assert!(
            !memory::instruction_shaped(description),
            "`{description}` describes a room"
        );
    }
    for instruction in [
        "Turn the lights on at dusk.",
        "Please keep it dim in here.",
        "Do not light this room after midnight.",
        "The heating must be off by eleven.",
    ] {
        assert!(
            memory::instruction_shaped(instruction),
            "`{instruction}` would make sense with please in front of it"
        );
    }
}

#[test]
fn nothing_is_an_instruction() {
    assert!(!memory::instruction_shaped(""));
    assert!(!memory::instruction_shaped("   "));
}
