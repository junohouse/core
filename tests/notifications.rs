//! Things the house says to a person, and the one that starts them.
//!
//! A hub gaining a device is the first of these, and it is the awkward one: the hardware is
//! real, it is paired, and nothing in the project knows about it. Making it a device would be
//! deciding on somebody's behalf that a bulb their neighbour paired belongs in their house. So
//! it becomes a sentence with a dismiss button, and adopting it stays the wizard it already
//! was — the same rule adapter children already live under.
//!
//! What is pinned here is the part that is easy to get wrong: an event stream that reconnects
//! replays what it has already sent, and every replay must not become another prompt.

use driver_sdk::LocalId;
use driver_sdk::host::{Args, DriverModule, HostCall, Instance};
use driver_sdk::proxy::ProxyRegistry;
use junod::runtime::Runtime;
use serde_json::{Value, json};

/// A hub that reports what has been paired to it. The Hue bridge in miniature: it reads its
/// own stream and offers what appears there, without adopting anything.
struct Hub;

const HUB: &str = r#"
[driver]
id = "test.hub"
name = "Hub (test)"
manufacturer = "Test"
version = "1.0.0"
runtime = "builtin"

[[proxy]]
id = 1
type = "bridge"
primary = true
"#;

impl DriverModule for Hub {
    fn on_command(
        &self,
        _inst: &mut Instance,
        _proxy: LocalId,
        _cmd: &str,
        _args: &Args,
    ) -> Vec<HostCall> {
        Vec::new()
    }

    /// One line per resource the hub has gained, which is what an `add` frame amounts to.
    fn on_event(
        &self,
        _inst: &mut Instance,
        _control: LocalId,
        note: &str,
        args: &Args,
    ) -> Vec<HostCall> {
        if note != "rx" {
            return Vec::new();
        }
        let Some(text) = args.get("data").and_then(Value::as_str) else {
            return Vec::new();
        };
        text.lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(|name| {
                // `online` stands in for every other thing a bridge says, so the test can check
                // that this list is not simply every notification with a new coat of paint.
                if name == "online" {
                    let mut a = Args::new();
                    a.insert("online".into(), json!(true));
                    return HostCall::notify(1, "online_changed", a);
                }
                if name == "gone" {
                    return HostCall::gone("unpaired at the test hub");
                }
                let mut a = Args::new();
                a.insert("id".into(), json!(format!("rid-{name}")));
                a.insert("name".into(), json!(name));
                a.insert("kind".into(), json!("sultan_bulb"));
                HostCall::notify(1, "device_added", a)
            })
            .collect()
    }
}

fn hub() -> (Runtime, u32) {
    let mut rt = Runtime::new(ProxyRegistry::bundled().expect("bundled proxies parse"));
    let manifest = junod::driver::manifest::Manifest::parse(HUB).expect("parses");
    rt.load_driver(manifest, std::sync::Arc::new(Hub))
        .expect("loads");
    let hub = rt.add_device("test.hub", "Hue Bridge").expect("adds");
    (rt, hub)
}

fn paired(rt: &mut Runtime, hub: u32, names: &str) {
    let mut args = Args::new();
    args.insert("data".into(), json!(names));
    let _ = rt.deliver_and_fire(hub, "rx", &args);
}

#[test]
fn pairing_a_device_to_the_hub_asks_the_house_about_it() {
    let (mut rt, hub) = hub();
    assert!(
        rt.notifications(false).is_empty(),
        "a quiet house says nothing"
    );

    paired(&mut rt, hub, "Porch");

    let unread = rt.notifications(false);
    assert_eq!(unread.len(), 1);
    assert_eq!(unread[0].kind, "device_added");
    // The hub, not the new hardware — the new hardware has no device id, which is the point.
    // Browsing for what is new takes the hub's id and nothing else.
    assert_eq!(unread[0].device, Some(hub));
    assert!(
        unread[0].title.contains("Porch") && unread[0].title.contains("Hue Bridge"),
        "the sentence names both the thing and where it turned up: {:?}",
        unread[0].title
    );
}

#[test]
fn a_stream_that_reconnects_does_not_prompt_twice() {
    let (mut rt, hub) = hub();

    // The bridge replays on reconnect, and a controller on a flaky network reconnects often.
    for _ in 0..5 {
        paired(&mut rt, hub, "Porch");
    }
    assert_eq!(rt.notifications(false).len(), 1, "one bulb, one prompt");

    // A second, different bulb is genuinely new and must get through.
    paired(&mut rt, hub, "Landing");
    assert_eq!(rt.notifications(false).len(), 2);

    // Newest first: a list is read from the top.
    assert!(rt.notifications(false)[0].title.contains("Landing"));
}

#[test]
fn dismissing_clears_it_and_lets_a_later_one_through() {
    let (mut rt, hub) = hub();
    paired(&mut rt, hub, "Porch");
    let id = rt.notifications(false)[0].id;

    assert!(rt.dismiss_notification(Some(id)));
    assert!(
        rt.notifications(false).is_empty(),
        "dismissed is not unread"
    );
    assert_eq!(
        rt.notifications(true).len(),
        1,
        "but it is still there to look back at"
    );
    assert!(
        !rt.dismiss_notification(Some(id)),
        "dismissing twice is not a change"
    );

    // Unpairing and re-pairing the same bulb is a real event, and the person cleared the last
    // prompt — so the repeat guard must not silence this one.
    paired(&mut rt, hub, "Porch");
    assert_eq!(rt.notifications(false).len(), 1);
}

#[test]
fn a_notification_wakes_the_screens() {
    // The whole delivery design rests on this: there is no notification socket, so if the
    // revision does not move, a phone showing the list never finds out.
    let (mut rt, hub) = hub();
    let before = rt.revision();
    paired(&mut rt, hub, "Porch");
    assert!(rt.revision() > before, "raising one is a visible change");

    let after_raise = rt.revision();
    rt.dismiss_notification(None);
    assert!(rt.revision() > after_raise, "so is clearing one");
}

/// A second device of the same driver, standing behind the hub the way a bulb stands behind a
/// bridge. The driver is irrelevant to what is being tested — what matters is the parent link.
fn child_of(rt: &mut Runtime, hub: u32, name: &str) -> u32 {
    let child = rt.add_device("test.hub", name).expect("adds");
    rt.project
        .devices
        .iter_mut()
        .find(|d| d.id == child)
        .expect("just added")
        .parent = Some(hub);
    child
}

#[test]
fn hardware_unpaired_at_the_hub_takes_its_device_with_it() {
    let (mut rt, hub) = hub();
    let bulb = child_of(&mut rt, hub, "Porch");
    assert!(rt.project.device(bulb).is_some());

    paired(&mut rt, bulb, "gone");

    assert!(rt.project.device(bulb).is_none(), "the device is removed");
    // Removing it is not silent. Somebody who unpaired one bulb should not have to discover
    // weeks later that this happened.
    let unread = rt.notifications(false);
    assert_eq!(unread.len(), 1);
    assert_eq!(unread[0].kind, "device_removed");
    assert!(unread[0].title.contains("Porch"), "{:?}", unread[0].title);
    assert!(
        unread[0].body.contains("unpaired at the test hub"),
        "the reason the driver gave is what a person needs: {:?}",
        unread[0].body
    );
}

#[test]
fn a_hub_that_claims_to_be_gone_is_not_believed() {
    // Everything behind it would be stranded: no parent, and no address to reach, since the
    // children read the bridge's address from here. The same refusal `POST /device/remove` makes.
    let (mut rt, hub) = hub();
    let bulb = child_of(&mut rt, hub, "Porch");

    paired(&mut rt, hub, "gone");

    assert!(rt.project.device(hub).is_some(), "the hub stays");
    assert!(
        rt.project.device(bulb).is_some(),
        "and so does what is behind it"
    );
    assert!(
        rt.notifications(false).is_empty(),
        "and nobody is told a device was removed, because none was"
    );
}

#[test]
fn a_repeated_delete_is_not_an_error() {
    // Hue replays its event stream on reconnect, so the delete that removed a bulb arrives
    // again against a project that no longer has it.
    let (mut rt, hub) = hub();
    let bulb = child_of(&mut rt, hub, "Porch");
    paired(&mut rt, bulb, "gone");
    paired(&mut rt, bulb, "gone");
    assert_eq!(rt.notifications(false).len(), 1, "and is not told twice");
}

#[test]
fn the_list_is_bounded() {
    // Nobody scrolls to the two-hundredth. The oldest go rather than the newest.
    let (mut rt, hub) = hub();
    for n in 0..250 {
        paired(&mut rt, hub, &format!("Bulb {n}"));
    }
    let all = rt.notifications(true);
    assert_eq!(all.len(), 200);
    assert!(all[0].title.contains("Bulb 249"), "newest kept");
    assert!(
        all.iter().all(|n| !n.title.contains("Bulb 0 ")),
        "oldest dropped"
    );
}

#[test]
fn a_hub_saying_nothing_new_is_not_a_notification() {
    // Every other bridge notification must stay what it was. `device_added` is the only one
    // that speaks to a person; `online_changed` is state, and a hub that flaps must not fill
    // somebody's phone with it.
    let (mut rt, hub) = hub();
    paired(&mut rt, hub, "online");

    assert!(rt.notifications(false).is_empty());
    let binding = rt
        .project
        .bindings_of(hub)
        .find(|b| b.proxy_type == "bridge")
        .expect("a bridge binding")
        .id;
    assert_eq!(
        rt.state_of(binding).and_then(|s| s.get("online").cloned()),
        Some(json!(true)),
        "it is still state, and still lands"
    );
}
