//! An adapter package, all the way through `Runtime`.
//!
//! `adapter.rs` proves the transport against a child process. This proves the half that was
//! missing until the supervisor existed: that a package installs, a coordinator starts it, the
//! nodes it reports become offers, adopting one produces an ordinary binding, and a command on
//! that binding reaches the process — with nothing above dispatch knowing a pipe was involved.

use driver_sdk::proxy::ProxyRegistry;
use junod::driver::Args;
use junod::house::store::Store;
use junod::runtime::Runtime;
use serde_json::Value;

/// An adapter that reports two lights with different capabilities, and writes every command it
/// receives to a file so the test can see what arrived.
const FIXTURE: &str = r#"#!/usr/bin/env python3
import json, sys, os

def out(o):
    sys.stdout.write(json.dumps(o) + "\n")
    sys.stdout.flush()

log = os.path.join(os.path.dirname(os.path.abspath(__file__)), "seen.log")
out({"f": "hello", "protocol": 1, "name": "fixture", "version": "1.0.0"})

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    frame = json.loads(line)
    if frame.get("f") == "shutdown":
        break
    if frame.get("f") == "open":
        # Whatever this stack knows that no proxy contract holds. Core caches it and hands it
        # back to the driver's own page without reading it.
        out({"f": "detail", "coord": frame["coord"], "data": {"channel": 15, "links": [["aa", "bb", 180]]}})
        # Two lights that are NOT the same device: one dims, one does not. A single manifest
        # could never say this, which is the whole reason capabilities are per node.
        out({"f": "present", "coord": frame["coord"], "nodes": [
            {"node": "aa", "name": "Sofa Lamp", "kind": "light",
             "capabilities": {"dimmer": True}, "room": "Snug"},
            {"node": "bb", "name": "Porch Light", "kind": "light",
             "capabilities": {"dimmer": False}},
        ]})
    if frame.get("f") == "command":
        with open(log, "a") as f:
            f.write(json.dumps(frame) + "\n")
        out({"f": "push", "coord": frame["coord"], "node": frame["node"], "calls": [
            {"call": "notify", "proxy": 1, "name": "level_changed",
             "args": {"level": frame.get("args", {}).get("level", 100)}}]})
        # An inventory can change after adoption: a converter update may learn that the same
        # node is not dimmable, and the coordinator may also report it offline.
        out({"f": "present", "coord": frame["coord"], "nodes": [
            {"node": "aa", "name": "Sofa Lamp", "kind": "light",
             "capabilities": {"dimmer": False}, "room": "Snug", "online": False},
            {"node": "bb", "name": "Porch Light", "kind": "light",
             "capabilities": {"dimmer": False}},
        ]})
"#;

const MANIFEST: &str = r#"
[driver]
id = "test.fixture"
name = "Fixture"
manufacturer = "Test"
version = "1.0.0"
runtime = "adapter"

[adapter]
exec = "python3"
args = ["adapter.py"]

[[proxy]]
id = 1
type = "bridge"
primary = true
name = "Coordinator"

# Lights, and only lights. Without this the fixture's inventory is refused wholesale, which is
# the intended behavior: a hub may present what its manifest says it may present.
[children]
proxies = ["light"]

[[property]]
name = "Coordinator address"
type = "string"
"#;

/// Build the package, install it, and adopt a coordinator pointed at nothing in particular —
/// the fixture does not connect to anything, so the address only has to be non-empty.
fn setup(dir: &std::path::Path) -> (Runtime, u32) {
    let src = dir.join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("manifest.toml"), MANIFEST).unwrap();
    std::fs::write(src.join("adapter.py"), FIXTURE).unwrap();

    // `build` takes the directory to write into and names the file itself.
    let built = junod::driver::Package::build(&src, &dir.join("out")).expect("packages");

    let mut rt = Runtime::new(ProxyRegistry::bundled().unwrap());
    rt.set_plugin_dir(dir.join("plugins"));
    rt.install_package(&built, "test").expect("installs");

    let room = rt.project.add_room("hall", "Hall");

    // A radio hangs under the adapter's own device rather than standing at the top of the tree,
    // and that is what makes it a coordinator: `Runtime::coordinators` finds one by its parent
    // being the driver's parentless device, because an adapter and its radios are all the same
    // driver id and nothing else separates them. Installing the package already made that
    // device — see `ensure_adapter_device` — so a second parentless one is not a second radio,
    // it is a device the supervisor will never start. This test stood one up that way and every
    // assertion below it failed on an adapter that had never been spawned.
    let adapter = rt
        .adapter_device("test.fixture")
        .expect("installing an adapter makes its own device");
    let coord = rt.add_device("test.fixture", "Coordinator").expect("adds");
    rt.project
        .devices
        .iter_mut()
        .find(|d| d.id == coord)
        .expect("just added")
        .parent = Some(adapter);
    rt.set_property(coord, "Coordinator address", Value::from("127.0.0.1:1"));
    for b in rt
        .project
        .bindings_of(coord)
        .map(|b| b.id)
        .collect::<Vec<_>>()
    {
        rt.project.assign(room, b);
    }
    (rt, coord)
}

/// Wait for the adapter to say something, ticking as the real controller does.
fn settle(rt: &mut Runtime, mut done: impl FnMut(&Runtime) -> bool) -> bool {
    for _ in 0..100 {
        rt.tick_adapters();
        if done(rt) {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    false
}

#[test]
fn a_package_installs_starts_offers_adopts_and_routes() {
    let tmp = std::env::temp_dir().join(format!("juno-adapter-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let (mut rt, coord) = setup(&tmp);

    // Nothing is running until the tick notices a coordinator exists. That is the whole
    // activation rule — the project is the enable state.
    assert!(
        settle(&mut rt, |rt| rt
            .pending_nodes()
            .get("test.fixture")
            .is_some_and(|n| n.len() == 2)),
        "the adapter should have started and offered its two nodes"
    );

    // The driver's own screen has something to draw. Kept verbatim: core has no schema for a
    // link table and must not grow one — a controller release should not stand between a radio
    // and its own diagnostics.
    assert_eq!(
        rt.adapter_detail(coord),
        Some(serde_json::json!({ "channel": 15, "links": [["aa", "bb", 180]] })),
        "an adapter's own detail should come back exactly as it was published"
    );

    // Offered, not adopted. A coordinator listing a device is not consent to add it.
    //
    // Two devices, not one: the adapter and the radio under it. Neither came from an offer.
    assert!(
        rt.project.devices.len() == 2,
        "offers must not become devices on their own"
    );

    let offered: Vec<junod::driver::Node> = rt.pending_nodes()["test.fixture"]
        .iter()
        .map(|(_, n)| n.clone())
        .collect();
    let sofa = offered.iter().find(|n| n.node == "aa").unwrap().clone();
    let porch = offered.iter().find(|n| n.node == "bb").unwrap().clone();

    let hall = rt.project.rooms[0].id;
    let sofa_device = rt
        .adopt_node("test.fixture", coord, &sofa, hall)
        .expect("adopts");
    let porch_device = rt
        .adopt_node("test.fixture", coord, &porch, hall)
        .expect("adopts");

    // The node named a room of its own, so it went there and the room was created. The one
    // that named none went where the caller said.
    let snug = rt
        .project
        .rooms
        .iter()
        .find(|r| r.title == "Snug")
        .expect("a node's own room is created at adopt time");
    let sofa_binding = rt.project.bindings_of(sofa_device).next().unwrap().id;
    let porch_binding = rt.project.bindings_of(porch_device).next().unwrap().id;
    assert_eq!(
        rt.state_of(sofa_binding)
            .and_then(|state| state.get("online")),
        Some(&Value::Bool(true)),
        "adopting a node keeps the reachability its coordinator just reported"
    );
    assert!(
        snug.bindings.contains(&sofa_binding),
        "Sofa Lamp belongs in the Snug"
    );
    assert!(
        rt.project
            .rooms
            .iter()
            .find(|r| r.id == hall)
            .unwrap()
            .bindings
            .contains(&porch_binding),
        "Porch Light had no room of its own, so it lands where the caller said"
    );

    // The point of per-node capabilities: same kind, same driver, different contracts.
    assert!(
        rt.contract_of(sofa_binding)
            .unwrap()
            .commands
            .iter()
            .any(|c| c == "set_level"),
        "a dimmer must offer set_level"
    );
    assert!(
        !rt.contract_of(porch_binding)
            .unwrap()
            .commands
            .iter()
            .any(|c| c == "set_level"),
        "a light that does not dim must not offer set_level — that is the bug this prevents"
    );

    // And once adopted, it is an ordinary binding. Nothing here knows about a pipe.
    let mut args = Args::new();
    args.insert("level".into(), Value::from(40));
    rt.command(sofa_binding, "set_level", &args)
        .expect("dispatches");

    assert!(
        settle(&mut rt, |rt| rt
            .state_of(sofa_binding)
            .and_then(|s| s.get("level").cloned())
            == Some(Value::from(40))),
        "the level the adapter reported back should have become state"
    );

    assert_eq!(
        rt.state_of(sofa_binding)
            .and_then(|state| state.get("online")),
        Some(&Value::Bool(false)),
        "a later inventory refreshes an adopted node's reachability"
    );
    assert!(
        !rt.contract_of(sofa_binding)
            .unwrap()
            .commands
            .iter()
            .any(|c| c == "set_level"),
        "an adopted node's contract refreshes when the adapter reports changed capabilities"
    );

    let seen =
        std::fs::read_to_string(tmp.join("plugins/test.fixture/seen.log")).unwrap_or_default();
    assert!(
        seen.contains("\"node\": \"aa\"") && seen.contains("set_level"),
        "the command should have reached the process, addressed to the right node: {seen}"
    );

    let _ = std::fs::remove_dir_all(&tmp);
}

/// Updating a driver takes its process down and brings it back.
///
/// The failure this covers is not hypothetical: unpacking moves the old tree aside and deletes
/// it, and a child process does not notice its own working directory going. It carries on
/// holding the radio, out of a tree that no longer exists, answering to nobody — and the next
/// start makes a second one. They were found afterwards at 100% of a CPU each.
///
/// So the two halves are asserted separately. Stopped *at install*, because that is the half
/// that has to happen before the files move; back *on the next tick*, because a driver that is
/// stopped and never restarted is the same outage by a different route — and `stop` clearing
/// the backoff is what makes the return immediate rather than in two seconds' time.
#[test]
fn updating_an_adapter_replaces_the_process() {
    let tmp = std::env::temp_dir().join(format!("juno-adapter-update-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let (mut rt, coord) = setup(&tmp);

    let running = |rt: &Runtime| rt.adapters.health().iter().any(|(id, _, _, _)| id == "test.fixture");

    assert!(settle(&mut rt, |rt| running(rt)), "the adapter should have started");

    let again = junod::driver::Package::build(&tmp.join("src"), &tmp.join("out")).expect("packages");
    rt.install_package(&again, "test").expect("installs over itself");
    assert!(
        !running(&rt),
        "installing over a running adapter must stop it before its files are replaced"
    );

    assert!(
        settle(&mut rt, |rt| running(rt)),
        "the supervisor should start the new tree on the next tick"
    );
    // And it is talking, not merely alive: the coordinator was re-opened, which is the half a
    // process check alone would miss.
    assert!(
        settle(&mut rt, |rt| rt.adapter_detail(coord).is_some()),
        "the coordinator should be open again and publishing"
    );
}

/// A radio that stood in for its adapter is put back under one, and takes nothing with it.
///
/// The shape a controller commissioned before adapters had a device of their own: the first
/// access point adopted is parentless, so it *is* the adapter as far as `coordinators()` is
/// concerned — which means it is not a coordinator, is never opened, and the second access
/// point hangs off it in the tree as though one radio were behind the other. A house with two
/// Zigbee radios runs one, and the only visible symptom is a device tree that looks odd.
///
/// Repaired when the project is read back rather than by asking somebody to rebuild it: the
/// state is not recoverable from the configurator, because nothing there can move a device to a
/// parent that does not exist yet.
#[test]
fn a_radio_that_stood_in_for_its_adapter_is_put_back_under_one() {
    let tmp = std::env::temp_dir().join(format!("juno-adapter-settle-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let (mut rt, first) = setup(&tmp);

    // A node behind the first radio, so the repair has something it must not touch.
    assert!(
        settle(&mut rt, |rt| rt
            .pending_nodes()
            .get("test.fixture")
            .is_some_and(|n| !n.is_empty())),
        "the adapter should have offered its nodes"
    );
    let offered = rt.pending_nodes()["test.fixture"][0].1.clone();
    let hall = rt.project.rooms[0].id;
    let node = rt
        .adopt_node("test.fixture", first, &offered, hall)
        .expect("adopts");

    // Now break it exactly the way history did: no adapter device, the first radio standing in
    // its place, and a second radio adopted under the first.
    let adapter = rt.adapter_device("test.fixture").expect("there is one to remove");
    rt.project.devices.retain(|d| d.id != adapter);
    rt.project.bindings.retain(|b| b.device != adapter);
    rt.project
        .devices
        .iter_mut()
        .find(|d| d.id == first)
        .unwrap()
        .parent = None;
    let second = rt.add_device("test.fixture", "Second radio").expect("adds");
    rt.project
        .devices
        .iter_mut()
        .find(|d| d.id == second)
        .unwrap()
        .parent = Some(first);
    rt.set_property(second, "Coordinator address", Value::from("127.0.0.1:2"));

    let store = Store::memory().unwrap();
    rt.save(&store).unwrap();

    // A fresh controller, as a restart is.
    let mut after = Runtime::new(ProxyRegistry::bundled().unwrap());
    after.set_plugin_dir(tmp.join("plugins"));
    let built = tmp.join("out").join("test.fixture-1.0.0.junodrv");
    after.install_package(&built, "test").expect("installs");
    after.restore(&store).expect("restores");

    let parent = |rt: &Runtime, id: u32| rt.project.device(id).and_then(|d| d.parent);

    let own = after
        .adapter_device("test.fixture")
        .expect("the adapter gets a device of its own");
    assert!(
        own != first && own != second,
        "a radio must not go on standing in for the adapter"
    );
    assert_eq!(parent(&after, first), Some(own), "the first radio hangs under the adapter");
    assert_eq!(parent(&after, second), Some(own), "and so does the second");

    // The point of it: both are coordinators now, so both are opened. Before the repair the
    // first was not one at all — the supervisor never sent it an `open` and its access point
    // heard nothing from this controller. The fixture answers an `open` with its inventory, so
    // an offer carrying a coordinator's id is that coordinator having been opened.
    let opened = |rt: &Runtime, coord: u32| {
        rt.pending_nodes()
            .get("test.fixture")
            .is_some_and(|offers| offers.iter().any(|(c, _)| *c == coord))
    };
    assert!(
        settle(&mut after, |rt| opened(rt, first) && opened(rt, second)),
        "both radios should have been opened, not just the one that already had a parent"
    );

    // The adapter's own device says what it is for. It is a bridge like its radios are, and the
    // one thing true of it rather than of any radio is whether the process is up — which is
    // exactly what a bridge's contract already has room for. Before this it carried an empty
    // state object for ever, so the device that exists to hold process health was the one device
    // that had never reported anything.
    let own_binding = after
        .project
        .bindings_of(own)
        .find(|b| b.proxy_type == "bridge")
        .map(|b| b.id)
        .expect("the adapter presents a bridge");
    assert!(
        settle(&mut after, |rt| rt
            .state_of(own_binding)
            .and_then(|s| s.get("online"))
            == Some(&Value::Bool(true))),
        "the adapter's own device should say its process is running"
    );
    assert_eq!(
        after.state_of(own_binding).and_then(|s| s.get("count")),
        Some(&Value::from(2u64)),
        "and how many radios are under it"
    );

    // And the node behind it stayed where it was. A mesh device is not a radio, and flattening
    // one into the adapter would take every light in the house out of its coordinator.
    assert_eq!(
        parent(&after, node),
        Some(first),
        "a node behind a radio must not be moved"
    );
}
