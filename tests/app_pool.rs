//! A rack of streamers, shared by every room — and a room that asks for Netflix, not for a box.
//!
//! ```text
//!   Apple TV 1 ─┐
//!   Apple TV 2 ─┼─▶ [Matrix] ─┬──▶ Den TV
//!   Apple TV 3 ─┘             └──▶ Snug TV
//! ```
//!
//! Two things are being checked, and they are the two halves of the same idea. That the room
//! offers **one** Netflix rather than one per box, under a name that is nobody's dialect. And
//! that asking for it twice from two rooms lands on two different players, instead of the second
//! request taking the television away from the first.

use driver_sdk::proxy::ProxyRegistry;
use junod::driver::manifest::{LocalId, Manifest};
use junod::driver::{Args, DriverModule, HostCall, Instance};
use junod::house::project::{RoomId, SignalLink};
use junod::runtime::Runtime;
use parking_lot::Mutex;
use serde_json::json;
use std::sync::Arc;

#[derive(Clone)]
struct Spy {
    who: String,
    seen: Arc<Mutex<Vec<(String, String, Args)>>>,
}

impl DriverModule for Spy {
    fn on_command(
        &self,
        _inst: &mut Instance,
        proxy: LocalId,
        cmd: &str,
        args: &Args,
    ) -> Vec<HostCall> {
        self.seen
            .lock()
            .push((self.who.clone(), cmd.to_string(), args.clone()));
        match cmd {
            "on" | "off" => {
                let mut a = Args::new();
                a.insert("on".into(), json!(cmd == "on"));
                vec![HostCall::notify(proxy, "power_changed", a)]
            }
            // Deliberately no echo for `set_input`: a matrix answers `route_changed` and a
            // television answers `input_changed`, and one spy standing in for both would have to
            // know which it is. Nothing here reads the echo — the tests watch what was *asked*.
            _ => Vec::new(),
        }
    }

    /// A report arriving from the device. `deliver` hands it to the driver rather than writing
    /// it straight to state — a real driver decodes a frame here — so a stand-in has to pass it
    /// back out for it to land.
    fn on_event(
        &self,
        _inst: &mut Instance,
        _proxy: LocalId,
        note: &str,
        args: &Args,
    ) -> Vec<HostCall> {
        vec![HostCall::notify(1, note, args.clone())]
    }
}

/// A streamer: one HDMI out, launches apps, deep links.
const PLAYER: &str = r#"
[driver]
id = "test.player"
name = "Streamer"
version = "1.0.0"
runtime = "wasm"

[[proxy]]
id = 1
type = "media_player"
primary = true
capabilities = { has_apps = true, has_deep_link = true, is_video_source = true, is_audio_source = true }

[[connection]]
id = 1
proxy = 1
dir = "provider"
class = "HDMI"
name = "HDMI Out"
"#;

/// Three in, two out. The rack.
const MATRIX: &str = r#"
[driver]
id = "test.matrix"
name = "Matrix"
version = "1.0.0"
runtime = "wasm"

[[proxy]]
id = 1
type = "av_switch"
primary = true
capabilities = { video_consumer_count = 3, video_provider_count = 2 }

[[connection]]
id = 1
proxy = 1
dir = "consumer"
class = "HDMI"
name = "In 1"

[[connection]]
id = 2
proxy = 1
dir = "consumer"
class = "HDMI"
name = "In 2"

[[connection]]
id = 3
proxy = 1
dir = "consumer"
class = "HDMI"
name = "In 3"

[[connection]]
id = 10
proxy = 1
dir = "provider"
class = "HDMI"
name = "Out 1"

[[connection]]
id = 11
proxy = 1
dir = "provider"
class = "HDMI"
name = "Out 2"
"#;

const TV: &str = r#"
[driver]
id = "test.tv"
name = "TV"
version = "1.0.0"
runtime = "wasm"

[[proxy]]
id = 1
type = "tv"
primary = true
capabilities = { has_discrete_power = true, has_discrete_input = true, has_volume = true }

[[connection]]
id = 1
proxy = 1
dir = "consumer"
class = "HDMI"
name = "HDMI 1"
"#;

struct House {
    rt: Runtime,
    den: RoomId,
    snug: RoomId,
    players: Vec<u32>,
    seen: Arc<Mutex<Vec<(String, String, Args)>>>,
}

/// Three streamers in a rack, a matrix, and two rooms with a television each. Not one player is
/// bound to a room — which is exactly how a rack is installed, and exactly the arrangement that
/// used to leave a room with nothing it could play.
fn house() -> House {
    rack_of(3)
}

fn rack_of(streamers: u32) -> House {
    let mut rt = Runtime::new(ProxyRegistry::bundled().unwrap());
    let seen: Arc<Mutex<Vec<(String, String, Args)>>> = Arc::default();
    let spy = |who: &str| {
        Arc::new(Spy {
            who: who.to_string(),
            seen: Arc::clone(&seen),
        })
    };

    for (src, who) in [(PLAYER, "player"), (MATRIX, "matrix"), (TV, "tv")] {
        rt.load_driver(Manifest::parse(src).unwrap(), spy(who))
            .unwrap();
    }

    let matrix = rt.add_device("test.matrix", "Rack Matrix").unwrap();
    let mut players = Vec::new();
    for i in 1..=streamers {
        let d = rt
            .add_device("test.player", &format!("Apple TV {i}"))
            .unwrap();
        rt.project.link_signal(SignalLink {
            from_device: d,
            from_connection: 1,
            to_device: matrix,
            to_connection: i,
        });
        players.push(rt.project.binding_of(d, 1).unwrap());
    }

    let room = |rt: &mut Runtime, key: &str, title: &str, out: u32| {
        let tv = rt.add_device("test.tv", &format!("{title} TV")).unwrap();
        rt.project.link_signal(SignalLink {
            from_device: matrix,
            from_connection: out,
            to_device: tv,
            to_connection: 1,
        });
        let id = rt.project.add_room(key, title);
        let b = rt.project.binding_of(tv, 1).unwrap();
        rt.project.assign(id, b);
        if let Some(r) = rt.project.rooms.iter_mut().find(|r| r.id == id) {
            // Both sinks are the television. Watching implies hearing, so `select_source` solves
            // audio too — a room with no audio sink reports that as a problem on every launch,
            // which would drown out the one these tests are looking for.
            r.video_sink = Some(b);
            r.audio_sink = Some(b);
        }
        id
    };
    let den = room(&mut rt, "den", "Den", 10);
    let snug = room(&mut rt, "snug", "Snug", 11);

    House {
        rt,
        den,
        snug,
        players,
        seen,
    }
}

/// Each box's own spelling of the app list. Deliberately three different ones for the same two
/// services, which is what the real world hands you.
fn report_apps(h: &mut House, player: usize, apps: &[&str]) {
    let device = h.rt.project.binding(h.players[player]).unwrap().device;
    h.rt.deliver(
        device,
        "apps_changed",
        &[("apps".to_string(), json!(apps))].into_iter().collect(),
    )
    .unwrap();
}

/// A room with no player bound to it still has a pool, because the wiring says so.
#[test]
fn the_pool_is_what_can_reach_the_room_not_what_is_bound_to_it() {
    let h = house();
    let pool = h.rt.room_players(h.den);

    assert_eq!(pool.len(), 3, "all three rack players reach the Den");
    assert!(
        pool.iter().all(|p| !p.here),
        "none of them is bound to the room — they are in a rack"
    );
    assert!(pool.iter().all(|p| !p.busy), "nothing is playing yet");
    // Stable order, so a rail of channel artwork does not reshuffle between polls.
    let again = h.rt.room_players(h.den);
    assert_eq!(
        pool.iter().map(|p| p.binding).collect::<Vec<_>>(),
        again.iter().map(|p| p.binding).collect::<Vec<_>>()
    );
}

/// Three boxes, three spellings, one Netflix.
#[test]
fn one_app_per_service_not_one_per_box() {
    let mut h = house();
    report_apps(&mut h, 0, &["Netflix", "Amazon Instant Video"]);
    report_apps(&mut h, 1, &["netflix", "Prime Video"]);
    report_apps(&mut h, 2, &["Netflix", "amazon prime"]);

    let apps = h.rt.room_apps(h.den);
    let names: Vec<&str> = apps.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(
        names,
        ["Netflix", "Prime Video"],
        "three boxes' spellings should collapse to two services, under the catalog's names"
    );

    let netflix = &apps[0];
    assert_eq!(netflix.on.len(), 3, "every box can play it");
    assert_eq!(netflix.slug.as_deref(), Some("netflix"));
    assert!(netflix.available);

    // The artwork index is per player, not shared: `Prime Video` is entry 1 on each of these.
    let prime = &apps[1];
    assert!(prime.on.iter().all(|o| o.index == 1));
    assert_eq!(prime.on.len(), 3);
}

/// An app the catalog has never seen keeps the device's own name rather than vanishing, and is
/// still merged with the same app on another box.
#[test]
fn an_uncatalogd_app_is_still_offered_and_still_merged() {
    let mut h = house();
    report_apps(&mut h, 0, &["Church Of The Sofa"]);
    report_apps(&mut h, 1, &["church of the sofa"]);

    let apps = h.rt.room_apps(h.den);
    assert_eq!(apps.len(), 1, "the two spellings are one app: {apps:?}");
    assert_eq!(apps[0].name, "Church Of The Sofa");
    assert_eq!(apps[0].slug, None, "the catalog has never heard of it");
    assert_eq!(apps[0].on.len(), 2);
}

/// The whole point of a pool. Two rooms ask for the same thing and get two different boxes.
#[test]
fn two_rooms_asking_for_netflix_get_two_different_players() {
    let mut h = house();
    for i in 0..3 {
        report_apps(&mut h, i, &["Netflix"]);
    }
    let args = Args::from([("app".to_string(), json!("Netflix"))]);

    h.rt.room_command(h.den, "launch_app", &args)
        .expect("the Den plays it");
    h.rt.room_command(h.snug, "launch_app", &args)
        .expect("the Snug plays it too");

    let launched: Vec<String> = h
        .seen
        .lock()
        .iter()
        .filter(|(_, cmd, _)| cmd == "launch_app")
        .map(|(who, _, _)| who.clone())
        .collect();
    assert_eq!(launched.len(), 2, "one launch per room: {launched:?}");

    let den_source = h.rt.room_state(h.den).get("video_source").cloned();
    let snug_source = h.rt.room_state(h.snug).get("video_source").cloned();
    assert!(den_source.is_some(), "the Den was routed a player");
    assert_ne!(
        den_source, snug_source,
        "the second room must not be handed the box the first is watching"
    );

    // And the first room is still watching: the matrix was told to send it a different input,
    // not to move the one it already had.
    let pool = h.rt.room_players(h.snug);
    let busy: Vec<&str> = pool
        .iter()
        .filter(|p| p.busy)
        .map(|p| p.name.as_str())
        .collect();
    assert_eq!(busy.len(), 1, "exactly one player is spoken for: {busy:?}");
}

/// A box that never listed the app is not the one to send it to.
#[test]
fn a_player_that_has_the_app_beats_one_that_does_not() {
    let mut h = house();
    report_apps(&mut h, 0, &["Hulu"]);
    report_apps(&mut h, 1, &["Hulu"]);
    report_apps(&mut h, 2, &["Netflix"]);

    h.rt.room_command(
        h.den,
        "launch_app",
        &Args::from([("app".to_string(), json!("Netflix"))]),
    )
    .expect("the Den plays it");

    let source = h.rt.room_state(h.den).get("video_source").cloned();
    assert_eq!(
        source,
        Some(json!(h.players[2])),
        "the only box with Netflix on it should have been picked, not the first in the rack"
    );
}

/// A free player wins over a busy one even when the busy one is the only box known to have the
/// app, because a box that listed nothing has not said it *lacks* it.
///
/// Plenty of players cannot enumerate what they have installed, and treating silence as "does
/// not have it" would rule every one of them out of every pool. Interrupting another room is the
/// visible failure; guessing that the identical box beside it also has Netflix is not.
#[test]
fn silence_is_not_taken_as_missing_the_app() {
    let mut h = house();
    report_apps(&mut h, 0, &["Netflix"]);
    let args = Args::from([("app".to_string(), json!("Netflix"))]);

    h.rt.room_command(h.snug, "launch_app", &args).unwrap();
    h.rt.room_command(h.den, "launch_app", &args).unwrap();

    assert_ne!(
        h.rt.room_state(h.den).get("video_source"),
        Some(&json!(h.players[0])),
        "the Snug is watching that one; a silent box that is free is the better answer"
    );
}

/// When the pool is genuinely down to one and it is in use, it still plays — and says so,
/// because what just happened is visible in a room the person asking is not standing in.
#[test]
fn the_last_player_is_taken_but_not_quietly() {
    let mut h = rack_of(1);
    report_apps(&mut h, 0, &["Netflix"]);
    let args = Args::from([("app".to_string(), json!("Netflix"))]);

    h.rt.room_command(h.snug, "launch_app", &args).unwrap();
    let out =
        h.rt.room_command(h.den, "launch_app", &args)
            .expect("the Den still gets it");

    assert!(
        out.problems.iter().any(|p| p.contains("in use")),
        "taking somebody else's player has to be said out loud: {:?}",
        out.problems
    );
    assert!(
        out.steps.iter().any(|s| s.contains("Netflix")),
        "and it still played: {:?}",
        out.steps
    );
}

/// Routing happens before the launch, or the app opens on a box nothing is watching.
#[test]
fn a_rack_player_is_routed_to_the_room_before_it_is_asked_to_play() {
    let mut h = house();
    report_apps(&mut h, 0, &["Netflix"]);

    h.rt.room_command(
        h.den,
        "launch_app",
        &Args::from([("app".to_string(), json!("Netflix"))]),
    )
    .unwrap();

    let seen = h.seen.lock().clone();
    let matrix_at = seen
        .iter()
        .position(|(who, cmd, _)| who == "matrix" && cmd == "set_input")
        .expect("the matrix was switched");
    let launch_at = seen
        .iter()
        .position(|(_, cmd, _)| cmd == "launch_app")
        .expect("something was launched");
    assert!(
        matrix_at < launch_at,
        "the signal has to arrive before the app opens: {seen:?}"
    );
}

/// A player already feeding the room is not re-routed. Switching an input that is already on the
/// right one is a black screen on some matrices, and a wasted second on the rest.
#[test]
fn asking_twice_does_not_switch_the_matrix_again() {
    let mut h = house();
    report_apps(&mut h, 0, &["Netflix", "Hulu"]);

    let netflix = Args::from([("app".to_string(), json!("Netflix"))]);
    let hulu = Args::from([("app".to_string(), json!("Hulu"))]);
    h.rt.room_command(h.den, "launch_app", &netflix).unwrap();
    let before = h
        .seen
        .lock()
        .iter()
        .filter(|(who, cmd, _)| who == "matrix" && cmd == "set_input")
        .count();
    h.rt.room_command(h.den, "launch_app", &hulu).unwrap();
    let after = h
        .seen
        .lock()
        .iter()
        .filter(|(who, cmd, _)| who == "matrix" && cmd == "set_input")
        .count();

    assert_eq!(
        before, after,
        "the same player was already feeding the room; nothing needed switching"
    );
}

/// A driver that asked for a platform is handed the string that platform uses.
///
/// The other half of the catalog. Merging names lets a room offer one Netflix; this is what lets
/// a box that cannot list its own apps actually open one — and it means a wrong channel number is
/// a pull request against junohouse/apps rather than a driver rebuild in every house.
#[test]
fn a_driver_that_names_its_platform_is_handed_the_launch_string() {
    const ROKU_ISH: &str = r#"
[driver]
id = "test.rokuish"
name = "Boxish"
version = "1.0.0"
runtime = "wasm"
app_platform = "roku"

[[proxy]]
id = 1
type = "media_player"
primary = true
capabilities = { has_apps = true, has_app_launcher = true, is_video_source = true }

[[proxy]]
id = 2
type = "tv"
name = "Screen"
"#;
    let mut rt = Runtime::new(ProxyRegistry::bundled().unwrap());
    let seen: Arc<Mutex<Vec<(String, String, Args)>>> = Arc::default();
    rt.load_driver(
        Manifest::parse(ROKU_ISH).unwrap(),
        Arc::new(Spy {
            who: "boxish".into(),
            seen: Arc::clone(&seen),
        }),
    )
    .unwrap();

    let room = rt.project.add_room("den", "Den");
    let d = rt.add_device("test.rokuish", "Boxish").unwrap();
    let b = rt.project.binding_of(d, 1).unwrap();
    let screen = rt.project.binding_of(d, 2).unwrap();
    rt.project.assign(room, b);
    rt.project.assign(room, screen);
    rt.infer_room_endpoints(room);

    // Asked for under a spelling that is not the catalog's own name, and not this platform's.
    rt.room_command(
        room,
        "launch_app",
        &Args::from([("app".to_string(), json!("amazon instant video"))]),
    )
    .unwrap();

    let call = seen
        .lock()
        .iter()
        .find(|(_, command, _)| command == "launch_app")
        .cloned()
        .expect("something was launched");
    assert_eq!(call.1, "launch_app");
    assert_eq!(
        call.2.get("launch_id"),
        Some(&json!("13")),
        "an old Fire TV's spelling still has to resolve to Roku's channel number: {:?}",
        call.2
    );
    assert_eq!(
        call.2.get("app"),
        Some(&json!("amazon instant video")),
        "the name asked for is passed through untouched — the driver matches it against its own \
         list, and rewriting it here would break a box whose spelling is the odd one out"
    );
}

/// A driver that named no platform gets nothing extra, and a caller's own id is left alone.
#[test]
fn nothing_is_added_where_it_was_not_asked_for() {
    let mut h = rack_of(1);
    report_apps(&mut h, 0, &["Netflix"]);

    h.rt.room_command(
        h.den,
        "launch_app",
        &Args::from([("app".to_string(), json!("Netflix"))]),
    )
    .unwrap();

    let launched = h
        .seen
        .lock()
        .iter()
        .find(|(_, cmd, _)| cmd == "launch_app")
        .cloned()
        .expect("something was launched");
    assert!(
        launched.2.get("launch_id").is_none(),
        "this driver declared no app_platform, so there is no column to read: {:?}",
        launched.2
    );
}

/// A set that can launch apps but cannot list them still fills a room's rail.
///
/// The VIZIO case. SmartCast takes `PUT /app/launch` all day and keeps its app list in VIZIO's
/// cloud, so the box will never answer `apps_changed`. Left to the device the room would show an
/// empty rail beside a television full of apps; the catalog knows what a set like this can run.
#[test]
fn a_set_that_cannot_list_its_apps_is_offered_the_catalogs() {
    const CANNOT_LIST: &str = r#"
[driver]
id = "test.mute"
name = "Silent Set"
version = "1.0.0"
runtime = "wasm"
app_platform = "vizio"

[[proxy]]
id = 1
type = "media_player"
primary = true
capabilities = { has_apps = true, has_app_launcher = true, is_video_source = true }

[[proxy]]
id = 2
type = "tv"
name = "Screen"
"#;
    let mut rt = Runtime::new(ProxyRegistry::bundled().unwrap());
    let seen: Arc<Mutex<Vec<(String, String, Args)>>> = Arc::default();
    rt.load_driver(
        Manifest::parse(CANNOT_LIST).unwrap(),
        Arc::new(Spy {
            who: "silent".into(),
            seen: Arc::clone(&seen),
        }),
    )
    .unwrap();

    let room = rt.project.add_room("den", "Den");
    let d = rt.add_device("test.mute", "Silent Set").unwrap();
    let b = rt.project.binding_of(d, 1).unwrap();
    let screen = rt.project.binding_of(d, 2).unwrap();
    rt.project.assign(room, b);
    rt.project.assign(room, screen);
    rt.infer_room_endpoints(room);

    let apps = rt.room_apps(room);
    let names: Vec<&str> = apps.iter().map(|a| a.name.as_str()).collect();
    assert!(
        names.contains(&"Netflix") && names.contains(&"Prime Video"),
        "the catalog's VIZIO column should have filled the rail: {names:?}"
    );
    assert!(
        !names.contains(&"BBC iPlayer"),
        "and only what that platform can actually run — nobody has a VIZIO id for iPlayer"
    );

    // And launching one sends the payload VIZIO's own file publishes, untouched.
    rt.room_command(
        room,
        "launch_app",
        &Args::from([("app".to_string(), json!("Netflix"))]),
    )
    .unwrap();
    let call = seen
        .lock()
        .iter()
        .find(|(_, command, _)| command == "launch_app")
        .cloned()
        .expect("something was launched");
    assert_eq!(
        call.2.get("launch_id"),
        Some(&json!(r#"{"NAME_SPACE":3,"APP_ID":"1","MESSAGE":null}"#)),
        "the payload is opaque and goes through whole — MESSAGE is load-bearing on some apps"
    );

    // The same answer wherever a channel is offered, not only in the room's rail. This is what
    // the assistant is told it may ask for and what the configurator's Channels block draws, and
    // reading the raw `apps` state key gave both of them an empty list for this set.
    let values: Vec<String> = junod::api::ai::params(&rt, b, "launch_app")
        .into_iter()
        .find(|p| p.name == "app")
        .expect("launch_app takes an app")
        .values;
    assert!(
        values.contains(&"Netflix".to_string()),
        "the catalog's column is what can be asked for here too: {values:?}"
    );

    // And still nothing it *said*. The distinction is what keeps a set with no artwork and no
    // list of its own out of the per-box browser — see `Runtime::playable_apps`.
    assert!(rt.reported_apps(b).is_empty());
    assert_eq!(
        rt.room_players(room).iter().find(|p| p.binding == b).map(|p| p.app_count),
        Some(0),
        "a box that will not say what it has is not offered an `All apps` screen",
    );
}

/// A smart television's own launcher is a source without a cable. The driver opts into that
/// exact exception and owns the action that makes the launcher visible; core only selects the
/// media-player binding and invokes the generic contract command.
#[test]
fn an_integrated_app_launcher_is_a_distinct_selectable_room_source() {
    const SMART_TV: &str = r#"
[driver]
id = "test.smart_tv"
name = "Smart TV"
version = "1.0.0"
runtime = "wasm"

[[proxy]]
id = 1
type = "media_player"
name = "Smart Apps Home"
capabilities = { has_apps = true, has_app_launcher = true, is_video_source = true, is_audio_source = true }

[[proxy]]
id = 2
type = "tv"
name = "Screen"
capabilities = { has_discrete_power = true }

[[proxy]]
id = 3
type = "navigator"
name = "Unconnected Navigator"
capabilities = { has_control = true, is_video_source = true }

[[connection]]
id = 1001
proxy = 2
dir = "consumer"
class = "HDMI"
name = "HDMI 1"
"#;

    let mut rt = Runtime::new(ProxyRegistry::bundled().unwrap());
    let seen: Arc<Mutex<Vec<(String, String, Args)>>> = Arc::default();
    rt.load_driver(
        Manifest::parse(SMART_TV).unwrap(),
        Arc::new(Spy {
            who: "smart tv".into(),
            seen: Arc::clone(&seen),
        }),
    )
    .unwrap();

    let room = rt.project.add_room("den", "Den");
    let device = rt.add_device("test.smart_tv", "Living Room TV").unwrap();
    let launcher = rt.project.binding_of(device, 1).unwrap();
    let screen = rt.project.binding_of(device, 2).unwrap();
    let navigator = rt.project.binding_of(device, 3).unwrap();
    rt.project.assign(room, launcher);
    rt.project.assign(room, screen);
    rt.project.assign(room, navigator);
    rt.infer_room_endpoints(room);

    let inputs = rt.room_inputs(room);
    assert_eq!(inputs.len(), 1);
    assert_eq!(inputs[0].binding, launcher);
    assert_eq!(inputs[0].name, "Smart Apps Home");
    assert_eq!(inputs[0].kind, "media_player");
    assert!(!inputs[0].current);
    assert!(!rt.video_source_connected(room, navigator));

    let outcome = rt
        .room_command(
            room,
            "watch",
            &Args::from([("source".to_string(), json!(launcher))]),
        )
        .expect("the integrated launcher needs no provider jack");
    assert!(outcome.problems.is_empty(), "{:?}", outcome.problems);
    assert!(
        seen.lock()
            .iter()
            .any(|(_, cmd, _)| cmd == "open_app_launcher")
    );
    assert_eq!(
        rt.room_state(room).get("video_source"),
        Some(&json!(launcher))
    );
    assert!(rt.room_inputs(room)[0].current);

    // With nowhere for a picture to end, none of the video surface is honest — not sources,
    // channels, navigation or transport. The audio player pool remains a separate concern.
    rt.project
        .rooms
        .iter_mut()
        .find(|candidate| candidate.id == room)
        .unwrap()
        .video_sink = None;
    assert!(rt.room_inputs(room).is_empty());
    assert!(rt.room_apps(room).is_empty());
}

/// Roku discovers its TV binding as a child after setup, rather than declaring player and screen
/// as two bindings on one device. Parent and child are still one physical product, so its Home
/// launcher gets the same internal-source exception as VIZIO's two bindings.
#[test]
fn a_presented_child_screen_and_its_parent_player_are_one_integrated_source() {
    const PLAYER: &str = r#"
[driver]
id = "test.roku_shape"
name = "Roku Shape"
version = "1.0.0"
runtime = "wasm"

[[proxy]]
id = 1
type = "media_player"
capabilities = { has_apps = true, has_app_launcher = true, is_video_source = true }
"#;
    const SCREEN: &str = r#"
[driver]
id = "test.roku_screen"
name = "Roku Screen"
version = "1.0.0"
runtime = "wasm"

[[proxy]]
id = 1
type = "tv"
"#;

    let mut rt = Runtime::new(ProxyRegistry::bundled().unwrap());
    let seen: Arc<Mutex<Vec<(String, String, Args)>>> = Arc::default();
    for (manifest, who) in [(PLAYER, "player"), (SCREEN, "screen")] {
        rt.load_driver(
            Manifest::parse(manifest).unwrap(),
            Arc::new(Spy {
                who: who.into(),
                seen: Arc::clone(&seen),
            }),
        )
        .unwrap();
    }
    let player = rt.add_device("test.roku_shape", "Roku TV").unwrap();
    let screen = rt.add_device("test.roku_screen", "Roku TV Screen").unwrap();
    rt.project
        .devices
        .iter_mut()
        .find(|device| device.id == screen)
        .unwrap()
        .parent = Some(player);
    let launcher = rt.project.binding_of(player, 1).unwrap();
    let display = rt.project.binding_of(screen, 1).unwrap();
    let room = rt.project.add_room("den", "Den");
    rt.project.assign(room, launcher);
    rt.project.assign(room, display);
    rt.infer_room_endpoints(room);

    assert!(rt.video_source_connected(room, launcher));
    assert_eq!(rt.room_inputs(room)[0].binding, launcher);
    let out = rt
        .room_command(
            room,
            "watch",
            &Args::from([("source".to_string(), json!(launcher))]),
        )
        .unwrap();
    assert!(out.problems.is_empty(), "{:?}", out.problems);
    assert!(
        seen.lock()
            .iter()
            .any(|(_, command, _)| command == "open_app_launcher")
    );
}

/// The same contract also covers a box in a rack: unlike an integrated set it must first prove
/// and switch a signal path, then its driver opens the launcher on the routed box.
#[test]
fn a_routable_app_launcher_opens_after_its_signal_path_is_selected() {
    const LAUNCHER: &str = r#"
[driver]
id = "test.launcher"
name = "TV Box"
version = "1.0.0"
runtime = "wasm"

[[proxy]]
id = 1
type = "media_player"
name = "TV Box Home"
capabilities = { has_apps = true, has_app_launcher = true, is_video_source = true, is_audio_source = true }

[[connection]]
id = 1
proxy = 1
dir = "provider"
class = "HDMI"
name = "HDMI Out"
"#;

    let mut rt = Runtime::new(ProxyRegistry::bundled().unwrap());
    let seen: Arc<Mutex<Vec<(String, String, Args)>>> = Arc::default();
    for (manifest, who) in [(LAUNCHER, "launcher"), (TV, "tv")] {
        rt.load_driver(
            Manifest::parse(manifest).unwrap(),
            Arc::new(Spy {
                who: who.into(),
                seen: Arc::clone(&seen),
            }),
        )
        .unwrap();
    }

    let player = rt.add_device("test.launcher", "Rack Box").unwrap();
    let television = rt.add_device("test.tv", "Den TV").unwrap();
    rt.project.link_signal(SignalLink {
        from_device: player,
        from_connection: 1,
        to_device: television,
        to_connection: 1,
    });
    let room = rt.project.add_room("den", "Den");
    let screen = rt.project.binding_of(television, 1).unwrap();
    rt.project.assign(room, screen);
    rt.infer_room_endpoints(room);

    let launcher = rt.project.binding_of(player, 1).unwrap();
    let outcome = rt
        .room_command(
            room,
            "watch",
            &Args::from([("source".to_string(), json!(launcher))]),
        )
        .unwrap();
    assert!(outcome.problems.is_empty(), "{:?}", outcome.problems);
    let commands: Vec<(String, String)> = seen
        .lock()
        .iter()
        .map(|(who, cmd, _)| (who.clone(), cmd.clone()))
        .collect();
    assert_eq!(
        commands,
        [
            ("tv".into(), "on".into()),
            ("tv".into(), "set_input".into()),
            ("launcher".into(), "open_app_launcher".into()),
        ]
    );
}

/// A room with a shelf shows its shelf.
///
/// The other half of the test above. The catalog knows a SmartCast set *can* open thirty-three
/// things; nobody has an account for thirty-three things. A shelf is somebody saying which ones
/// this room watches, and once there is one it is the menu — the long list a box can produce is
/// still there, per box, behind its own tile.
#[test]
fn a_room_with_a_shelf_shows_its_shelf() {
    let mut h = shelf_house();

    // Nothing shelved yet: everything the platform can open, which is the old behaviour and what
    // a room nobody has curated still gets.
    assert!(
        h.rt.room_apps(h.den).len() > 20,
        "an uncurated room offers the whole platform column"
    );

    h.rt.shelve("Max", &[h.den], true);
    h.rt.shelve("netflix", &[h.den], true);
    h.rt.shelve("BBC iPlayer", &[h.den], true);

    let names: Vec<String> = h.rt.room_apps(h.den).into_iter().map(|a| a.name).collect();
    assert_eq!(
        names,
        ["Max", "Netflix"],
        "shelf order, catalog spelling, and nothing a VIZIO cannot open — iPlayer has no VIZIO id"
    );

    // A box that lists its own apps does not widen the rail. What it has beyond the shelf is
    // reachable per box, and putting it back here is what the shelf exists to stop.
    h.rt.deliver(
        h.tv,
        "apps_changed",
        &[("apps".to_string(), json!(["Hulu", "Netflix"]))]
            .into_iter()
            .collect(),
    )
    .unwrap();
    let names: Vec<String> = h.rt.room_apps(h.den).into_iter().map(|a| a.name).collect();
    assert_eq!(
        names,
        ["Netflix"],
        "Max is gone because the television says it does not have it; Hulu is not on the shelf"
    );
}

/// Add everywhere, then take it off the one room that should not have it.
#[test]
fn a_shelf_edit_can_be_house_wide_and_then_local() {
    let mut h = shelf_house();
    let kitchen = h.rt.project.add_room("kitchen", "Kitchen");
    let rooms = vec![h.den, kitchen];

    // Neither room has a shelf, so adding makes them — otherwise "everywhere" would skip exactly
    // the rooms nobody has curated.
    let changed = h.rt.shelve("netflix", &rooms, true);
    assert_eq!(changed, ["Den", "Kitchen"]);
    assert_eq!(h.rt.shelved_apps(h.den), Some(vec!["Netflix".to_string()]));
    assert_eq!(
        h.rt.shelved_apps(kitchen),
        Some(vec!["Netflix".to_string()])
    );

    // Twice is not two entries, and the catalog's spelling is what lands on the shelf.
    h.rt.shelve("NETFLIX", &rooms, true);
    assert_eq!(h.rt.shelved_apps(h.den), Some(vec!["Netflix".to_string()]));

    let changed = h.rt.shelve("Netflix", &[kitchen], false);
    assert_eq!(changed, ["Kitchen"]);
    assert_eq!(h.rt.shelved_apps(kitchen), Some(Vec::new()));
    assert_eq!(
        h.rt.shelved_apps(h.den),
        Some(vec!["Netflix".to_string()]),
        "taking it off one room leaves the others alone"
    );

    // An emptied shelf is not the same as no shelf: it offers nothing, rather than falling back
    // to everything the room's players could do.
    assert!(h.rt.room_apps(kitchen).is_empty());

    // And removing from a room that never had a shelf does not give it one, which would turn its
    // whole rail off as a side effect of tidying somewhere else.
    let hall = h.rt.project.add_room("hall", "Hall");
    assert!(h.rt.shelve("Netflix", &[hall], false).is_empty());
    assert_eq!(h.rt.shelved_apps(hall), None);
}

/// A den with one television that can launch apps and cannot list them — the VIZIO shape.
struct ShelfHouse {
    rt: Runtime,
    den: RoomId,
    tv: u32,
}

fn shelf_house() -> ShelfHouse {
    const CANNOT_LIST: &str = r#"
[driver]
id = "test.mute2"
name = "Silent Set"
version = "1.0.0"
runtime = "wasm"
app_platform = "vizio"

[[proxy]]
id = 1
type = "media_player"
primary = true
capabilities = { has_apps = true, has_app_launcher = true, is_video_source = true }

[[proxy]]
id = 2
type = "tv"
name = "Screen"
"#;
    let mut rt = Runtime::new(ProxyRegistry::bundled().unwrap());
    rt.load_driver(
        Manifest::parse(CANNOT_LIST).unwrap(),
        Arc::new(Spy {
            who: "silent".into(),
            seen: Arc::default(),
        }),
    )
    .unwrap();

    let den = rt.project.add_room("den", "Den");
    let tv = rt.add_device("test.mute2", "Silent Set").unwrap();
    let b = rt.project.binding_of(tv, 1).unwrap();
    let screen = rt.project.binding_of(tv, 2).unwrap();
    rt.project.assign(den, b);
    rt.project.assign(den, screen);
    rt.infer_room_endpoints(den);
    ShelfHouse { rt, den, tv }
}

/// A screen's CEC link stands down when the room's television can be asked as well as told.
///
/// CEC is a wire you shout down: it can put a set into standby and it cannot tell you whether
/// anything happened. A television with a driver that holds a conversation with it knows, so it
/// is the better control path — and nobody should have to work that out and turn a switch off.
#[test]
fn cec_stands_down_for_a_television_that_answers_back() {
    // Two televisions, identical contracts, differing only in how they are reached. That is the
    // whole of the rule: an emitter is one-way, a network link is not.
    const OVER_IP: &str = r#"
[driver]
id = "test.tv.ip"
name = "Networked TV"
version = "1.0.0"
runtime = "wasm"

[[proxy]]
id = 1
type = "tv"
primary = true

[[transport]]
kind = "network"
port = 80
"#;
    const OVER_IR: &str = r#"
[driver]
id = "test.tv.ir"
name = "Blasted TV"
version = "1.0.0"
runtime = "wasm"

[[proxy]]
id = 1
type = "tv"
primary = true
"#;
    // A third, reached over the set's own MQTT broker — a Hisense. Two-way in every sense that
    // matters and for a while it was offered CEC anyway, because the rule matched on
    // `kind == "network"` and this word is not that word. Nothing in core dispatches on `kind`,
    // so what counts is that a transport was declared at all.
    const OVER_MQTT: &str = r#"
[driver]
id = "test.tv.mqtt"
name = "Broker TV"
version = "1.0.0"
runtime = "wasm"

[[proxy]]
id = 1
type = "tv"
primary = true

[[transport]]
kind = "mqtt"
port = 36669
"#;

    let mut rt = Runtime::new(ProxyRegistry::bundled().unwrap());
    junod::builtin_drivers::navigator::load(&mut rt).unwrap();
    junod::builtin_drivers::cec::load(&mut rt).unwrap();
    for manifest in [OVER_IP, OVER_IR, OVER_MQTT] {
        rt.load_driver(
            Manifest::parse(manifest).unwrap(),
            Arc::new(Spy {
                who: "tv".into(),
                seen: Arc::default(),
            }),
        )
        .unwrap();
    }

    let den = rt.project.add_room("den", "Den");
    let screen = rt
        .add_device("juno.ui.navigator", "Navigator 45AA")
        .unwrap();
    let screen_binding = rt.project.binding_of(screen, 1).unwrap();
    rt.project.assign(den, screen_binding);

    // The link is made for the screen rather than added by hand — there is nothing to discover,
    // because a screen plugged into a television has one by construction.
    let link_device = rt
        .ensure_cec_link(screen)
        .expect("a screen with a CEC line gets a link");
    let link = rt
        .cec_link_of(screen)
        .expect("and it hangs under that screen");
    assert_eq!(
        rt.project.device(link_device).and_then(|d| d.parent),
        Some(screen)
    );
    assert!(rt.ensure_cec_link(screen).is_none(), "and only once");

    // A screen nobody has wired reaches nothing, whatever is in the room with it. Said out loud
    // rather than left looking ready, because the fix is a cable on the connections canvas and
    // nothing else would say so.
    let status = rt.cec_status(link).expect("a CEC link");
    assert!(!status.in_use);
    assert!(
        status.why.contains("not wired"),
        "an unwired link says why it cannot do anything: {}",
        status.why
    );
    assert_eq!(rt.cec_controller(den), None);

    // Plugged into a television reached only by an emitter. That set can be told and not asked,
    // which is the same thing CEC can do and no reason to prefer it — so the wire is the control
    // path.
    let blaster = rt.add_device("test.tv.ir", "Blasted TV").unwrap();
    let blaster_binding = rt.project.binding_of(blaster, 1).unwrap();
    rt.project.assign(den, blaster_binding);
    rt.project.link_signal(SignalLink {
        from_device: screen,
        from_connection: 1,
        to_device: blaster,
        to_connection: 1,
    });
    assert!(
        rt.cec_status(link).unwrap().in_use,
        "an IR-only set is not a control path CEC should defer to"
    );
    assert_eq!(rt.cec_controller(den), Some(link));

    // A second television in the room that answers for itself, and *not* on the end of this
    // screen's lead. It changes nothing: this link still drives the set it is plugged into.
    let smart = rt.add_device("test.tv.ip", "Networked TV").unwrap();
    let smart_binding = rt.project.binding_of(smart, 1).unwrap();
    rt.project.assign(den, smart_binding);
    assert!(
        rt.cec_status(link).unwrap().in_use,
        "a television somewhere else in the room is not the one this cable reaches"
    );

    // Move the lead onto the set that answers back, and the link stands down.
    rt.project.signal_links.retain(|l| l.from_device != screen);
    rt.project.link_signal(SignalLink {
        from_device: screen,
        from_connection: 1,
        to_device: smart,
        to_connection: 1,
    });
    let status = rt.cec_status(link).expect("a CEC link");
    assert!(!status.in_use);
    assert!(
        status.why.contains("Networked TV"),
        "the reason names the thing that took over, or it explains nothing: {}",
        status.why
    );
    assert_eq!(
        rt.cec_controller(den),
        None,
        "and nothing routes power through the wire any more"
    );

    // And the same for a set reached over MQTT rather than a line. This is the case the rule
    // used to get wrong: a Hisense holds a full conversation with the controller and was being
    // told to defer to a wire that cannot report anything back.
    let broker = rt.add_device("test.tv.mqtt", "Broker TV").unwrap();
    let broker_binding = rt.project.binding_of(broker, 1).unwrap();
    rt.project.assign(den, broker_binding);
    rt.project.signal_links.retain(|l| l.from_device != screen);
    rt.project.link_signal(SignalLink {
        from_device: screen,
        from_connection: 1,
        to_device: broker,
        to_connection: 1,
    });
    let status = rt.cec_status(link).expect("a CEC link");
    assert!(
        !status.in_use,
        "an MQTT television answers for itself as surely as one on a socket: {}",
        status.why
    );
    assert!(status.why.contains("Broker TV"), "{}", status.why);
    assert_eq!(rt.cec_controller(den), None);
}
