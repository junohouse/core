//! "Play Severance in the den" — a room-level command that names a *title*, not just an app.
//!
//! The room command has always been able to say which app. Saying which title is new, and it
//! changes which box the room should pick: a player that ignores `content_id` opens the app on
//! its home screen and reports success, which reads as working right up until somebody looks at
//! the television. So these check the routing, not the plumbing.

use driver_sdk::proxy::ProxyRegistry;
use junod::driver::manifest::LocalId;
use junod::driver::{Args, DriverModule, HostCall, Instance};
use junod::house::project::RoomId;
use junod::runtime::Runtime;
use parking_lot::Mutex;
use serde_json::json;
use std::sync::Arc;

/// Records what each device was actually asked to do, tagged with which device it was.
#[derive(Clone)]
struct Spy {
    who: String,
    seen: Arc<Mutex<Vec<(String, String, Args)>>>,
}

impl DriverModule for Spy {
    fn on_command(
        &self,
        _inst: &mut Instance,
        _proxy: LocalId,
        cmd: &str,
        args: &Args,
    ) -> Vec<HostCall> {
        self.seen
            .lock()
            .push((self.who.clone(), cmd.to_string(), args.clone()));
        Vec::new()
    }
}

/// A box that launches apps and nothing more — a games console with Netflix on it.
const PLAIN: &str = r#"
[driver]
id = "test.plain"
name = "Plain Player"
version = "1.0.0"
runtime = "builtin"

[[proxy]]
id = 1
type = "media_player"
primary = true
capabilities = { has_apps = true }
"#;

/// A box that can open a particular title.
const DEEP: &str = r#"
[driver]
id = "test.deep"
name = "Deep Player"
version = "1.0.0"
runtime = "builtin"

[[proxy]]
id = 1
type = "media_player"
primary = true
capabilities = { has_apps = true, has_deep_link = true }
"#;

struct House {
    rt: Runtime,
    room: RoomId,
    seen: Arc<Mutex<Vec<(String, String, Args)>>>,
}

/// A room with the plain player bound **first**, so "the first one that can launch" would pick
/// the wrong box. Without that ordering the test passes for the wrong reason.
fn house() -> House {
    let mut rt = Runtime::new(ProxyRegistry::bundled().unwrap());
    let seen: Arc<Mutex<Vec<(String, String, Args)>>> = Arc::default();

    for (manifest, who) in [(PLAIN, "plain"), (DEEP, "deep")] {
        let m = toml::from_str(manifest).expect("manifest parses");
        let spy = Spy {
            who: who.to_string(),
            seen: Arc::clone(&seen),
        };
        rt.load_driver_from(m, Arc::new(spy), "test", None)
            .expect("driver loads");
    }

    let room = rt.project.add_room("den", "Den");
    for driver in ["test.plain", "test.deep"] {
        let d = rt.add_device(driver, driver).expect("device");
        let b = rt.project.bindings_of(d).next().unwrap().id;
        rt.project.assign(room, b);
    }
    House { rt, room, seen }
}

/// Naming a title routes to the box that can actually open one, not to whichever was bound first.
#[test]
fn a_title_goes_to_the_player_that_can_deep_link() {
    let mut h = house();
    let args = Args::from([
        ("app".to_string(), json!("Netflix")),
        ("content_id".to_string(), json!("80234304")),
        ("content_kind".to_string(), json!("series")),
    ]);

    h.rt.room_command(h.room, "launch_app", &args)
        .expect("the room launches it");

    let seen = h.seen.lock().clone();
    assert_eq!(
        seen.len(),
        1,
        "exactly one box should have been asked: {seen:?}"
    );
    assert_eq!(
        seen[0].0, "deep",
        "the plain player was bound first and must be skipped"
    );
    assert_eq!(seen[0].1, "launch_app");
    assert_eq!(seen[0].2.get("content_id"), Some(&json!("80234304")));
    assert_eq!(
        seen[0].2.get("content_kind"),
        Some(&json!("series")),
        "content_kind has to survive the room hop — Roku opens the wrong thing without it"
    );
}

/// Without a title there is nothing to prefer, so the old rule stands: first one that can.
///
/// Worth pinning. Making the deep-linker win unconditionally would quietly re-point every
/// existing "watch Netflix in here" at a different box the day one is added to the room.
#[test]
fn without_a_title_the_first_player_still_wins() {
    let mut h = house();
    let args = Args::from([("app".to_string(), json!("Netflix"))]);

    h.rt.room_command(h.room, "launch_app", &args)
        .expect("the room launches it");

    let seen = h.seen.lock().clone();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].0, "plain");
    assert!(
        seen[0].2.get("content_id").is_none(),
        "nothing should invent a content id"
    );
}

/// A room where nothing can deep link still plays the app, rather than refusing.
///
/// The alternative — erroring because no box can honour the title — would turn "play Severance"
/// into nothing at all on a house full of hardware that can at least open Netflix. The driver is
/// the one that knows whether the link landed, and it is the one that says so.
#[test]
fn a_title_falls_back_to_a_player_that_cannot_deep_link() {
    let mut rt = Runtime::new(ProxyRegistry::bundled().unwrap());
    let seen: Arc<Mutex<Vec<(String, String, Args)>>> = Arc::default();
    let m = toml::from_str(PLAIN).expect("manifest parses");
    rt.load_driver_from(
        m,
        Arc::new(Spy {
            who: "plain".into(),
            seen: Arc::clone(&seen),
        }),
        "test",
        None,
    )
    .expect("driver loads");

    let room = rt.project.add_room("den", "Den");
    let d = rt.add_device("test.plain", "Console").expect("device");
    let b = rt.project.bindings_of(d).next().unwrap().id;
    rt.project.assign(room, b);

    let args = Args::from([
        ("app".to_string(), json!("Netflix")),
        ("content_id".to_string(), json!("80234304")),
    ]);
    let out = rt
        .room_command(room, "launch_app", &args)
        .expect("still launches the app");

    let seen = seen.lock().clone();
    assert_eq!(
        seen.len(),
        1,
        "the only player should still have been asked"
    );
    assert_eq!(seen[0].0, "plain");
    // Passed on regardless: a driver that cannot use it ignores it, and one that can is the
    // only thing that knows whether it worked.
    assert_eq!(seen[0].2.get("content_id"), Some(&json!("80234304")));
    assert!(
        !out.steps.is_empty(),
        "the outcome should still describe what it did"
    );
}
