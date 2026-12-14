//! Telling somebody something from a rule: a notification, and an announcement.
//!
//! The Control4 house this was written for has both — a push with a camera still when the back
//! garage is approached, and an announcement that chimes in two rooms and puts the same still on
//! every screen for thirty seconds. Here they are one action, and what is pinned is that each part
//! of it lands where it should: the list every client reads, the still, the chime on the outputs
//! somebody allowed, and the timeout.

use driver_sdk::proxy::ProxyRegistry;

use junod::house::automation::{Action, Automation, Trigger};
use junod::house::notice::Notice;
use junod::runtime::{Event, Runtime, Severity};
use serde_json::json;

struct House {
    rt: Runtime,
    living: u32,
    lanai: u32,
    bedroom: u32,
    camera: u32,
    living_audio: u32,
    bedroom_audio: u32,
}

/// Three rooms with a screen each. Living Room and Lanai allow announcements; the bedroom does not.
fn house() -> House {
    let mut rt = Runtime::new(ProxyRegistry::bundled().expect("bundled proxies load"));
    junod::demo::load(&mut rt).expect("virtual drivers load");

    let mut screen = |rt: &mut Runtime, key: &str, title: &str, ticked: bool| {
        let room = rt.project.add_room(key, title);
        let device = rt.add_device("juno.virtual.navigator", title).expect("screen");
        let nav = rt.project.binding_of(device, 1).expect("navigator");
        let audio = rt.project.binding_of(device, 2).expect("audio");
        rt.project.assign(room, nav);
        rt.project.assign(room, audio);
        if ticked {
            rt.project.bindings.iter_mut().find(|b| b.id == nav).unwrap().voice_out =
                Some(junod::house::project::OverMedia::Duck);
        }
        (room, audio)
    };
    let (living, living_audio) = screen(&mut rt, "living", "Living Room", true);
    let (lanai, _) = screen(&mut rt, "lanai", "Lanai", true);
    let (bedroom, bedroom_audio) = screen(&mut rt, "bedroom", "Bedroom", false);

    // Only the binding id matters here: a motion sensor has no picture, so the notice carries
    // `camera` and no `image`. The still itself (`/notifications/image?id=`) is exercised in
    // tests/camera.rs, against a stub camera that checks the login.
    let cam = rt.add_device("juno.virtual.motion", "Back Garage Camera").expect("camera");
    let camera = rt.project.bindings_of(cam).next().expect("binding").id;
    rt.bind_all().expect("binds");

    House { rt, living, lanai, bedroom, camera, living_audio, bedroom_audio }
}

fn back_garage(h: &House) -> Notice {
    Notice {
        title: "Back Garage Door".into(),
        body: "Someone is at the back garage".into(),
        severity: Severity::Alert,
        category: Some("garage".into()),
        camera: Some(h.camera),
        rooms: Some(vec![h.living, h.lanai]),
        chime: Some("http://juno.local/sounds/bell.mp3".into()),
        timeout_seconds: Some(30),
    }
}

fn played(events: &[Event], output: u32) -> bool {
    events.iter().any(|e| matches!(e, Event::State { binding, .. } if *binding == output))
}

#[test]
fn an_announcement_reaches_the_list_with_everything_a_screen_needs() {
    let mut h = house();
    let notice = back_garage(&h);
    let raised = h.rt.raise_notice(&notice);
    assert!(raised.problems.is_empty(), "{:?}", raised.problems);

    let n = h.rt.notifications(false).into_iter().next().expect("raised");
    assert_eq!(n.id, raised.id.unwrap());
    assert_eq!(n.title, "Back Garage Door");
    assert_eq!(n.body, "Someone is at the back garage");
    assert_eq!(n.severity, Severity::Alert);
    assert_eq!(n.category.as_deref(), Some("garage"));
    assert_eq!(n.camera, Some(h.camera));
    assert_eq!(n.rooms, Some(vec![h.living, h.lanai]));
    assert!(n.until.is_some(), "a timeout becomes a deadline");

    // The serialized shape is what the phone, the dashboard and the screens read.
    let wire = serde_json::to_value(&n).unwrap();
    assert_eq!(wire["severity"], "alert");
    assert_eq!(wire["rooms"], json!([h.living, h.lanai]));
}

#[test]
fn the_chime_plays_only_where_announcements_were_allowed() {
    let mut h = house();
    let notice = back_garage(&h);
    let raised = h.rt.raise_notice(&notice);
    assert!(played(&raised.events, h.living_audio), "Living Room is ticked and named");
    assert!(!played(&raised.events, h.bedroom_audio), "the bedroom was not named");

    // Every room, but the bedroom still never ticked announcements.
    let mut everywhere = notice.clone();
    everywhere.title = "Doorbell".into();
    everywhere.rooms = Some(vec![]);
    let raised = h.rt.raise_notice(&everywhere);
    assert!(played(&raised.events, h.living_audio));
    assert!(!played(&raised.events, h.bedroom_audio), "an unticked output stays quiet");
}

#[test]
fn an_unread_repeat_is_not_said_or_chimed_again() {
    let mut h = house();
    let notice = back_garage(&h);
    assert!(h.rt.raise_notice(&notice).id.is_some());
    let again = h.rt.raise_notice(&notice);
    assert!(again.id.is_none());
    assert!(again.events.is_empty(), "no second chime for the same unread news");
}

#[test]
fn an_unacknowledged_announcement_comes_down_after_its_timeout() {
    let mut h = house();
    let notice = back_garage(&h);
    let t0 = 1_800_000_000;
    h.rt.at_time_for_test(t0, |rt| rt.raise_notice(&notice));
    assert!(!h.rt.at_time_for_test(t0 + 29, |rt| rt.expire_notifications()));
    assert_eq!(h.rt.notifications(false).len(), 1);
    assert!(h.rt.at_time_for_test(t0 + 30, |rt| rt.expire_notifications()));
    assert!(h.rt.notifications(false).is_empty(), "expired is read");
}

#[test]
fn acknowledging_is_the_dismiss_that_already_exists() {
    let mut h = house();
    let id = h.rt.raise_notice(&back_garage(&h)).id.unwrap();
    assert!(h.rt.dismiss_notification(Some(id)));
    assert!(h.rt.notifications(false).is_empty());
}

#[test]
fn a_rule_can_say_it_and_a_bad_one_is_refused_when_written() {
    let mut h = house();
    let mut rule = Automation {
        id: 0,
        name: "Back garage visitor".into(),
        enabled: true,
        triggers: vec![Trigger::State { binding: h.camera, key: "detected".into(), to: Some(json!(true)), op: Default::default() }],
        conditions: vec![],
        actions: vec![Action::Notify(back_garage(&h))],
        created_by: "test".into(),
        runs: 0,
        last_run: None,
    };

    // The text format a person or the assistant writes round-trips.
    let text = rule.to_toml();
    assert!(text.contains("kind = \"notify\""), "{text}");
    assert_eq!(Automation::parse(&text).unwrap().actions, rule.actions);

    h.rt.add_automation(rule.clone()).expect("a good rule saves");
    let events = h.rt.simulate_report(h.camera, "detected", json!(true), None).expect("motion");
    h.rt.fire(&events);
    assert!(
        h.rt.notifications(false).iter().any(|n| n.title == "Back Garage Door"),
        "the rule said it"
    );

    let Action::Notify(n) = &mut rule.actions[0] else { unreachable!() };
    n.title = " ".into();
    n.chime = Some("bell.mp3".into());
    n.rooms = Some(vec![999]);
    let problems = h.rt.check_automation(&rule);
    assert_eq!(problems.len(), 3, "{problems:?}");
}
