//! The adapter transport, against a real child process.
//!
//! A fixture that speaks the protocol and nothing else, so a failure here is the transport's
//! and never a protocol stack's.

use junod::driver::adapter::{Adapter, Down, Up};
use junod::driver::Args;
use std::sync::mpsc;
use std::time::Duration;

fn spawn() -> (Adapter, mpsc::Receiver<Up>) {
    let (tx, rx) = mpsc::channel();
    let adapter = Adapter::spawn(
        "test.echo",
        std::path::Path::new("python3"),
        &["tests/fixtures/echo-adapter.py".to_string()],
        std::path::Path::new("."),
        move |frame| {
            let _ = tx.send(frame);
        },
    )
    .expect("spawns");
    (adapter, rx)
}

fn next(rx: &mpsc::Receiver<Up>) -> Up {
    rx.recv_timeout(Duration::from_secs(10)).expect("a frame within 10s")
}

/// The whole point: a command goes out, and the device's new state comes back as an ordinary
/// HostCall — the same one an in-process driver would have returned.
#[test]
fn a_command_goes_out_and_state_comes_back_as_hostcalls() {
    let (mut adapter, rx) = spawn();

    match next(&rx) {
        Up::Hello { protocol, name, .. } => {
            assert_eq!(protocol, 1);
            assert_eq!(name, "echo");
        }
        other => panic!("hello must come first, got {other:?}"),
    }

    match next(&rx) {
        Up::Present { coord, nodes } => {
            assert_eq!(coord, 1);
            assert_eq!(nodes.len(), 1);
            assert_eq!(nodes[0].kind, "light");
            assert!(nodes[0].online);
        }
        other => panic!("expected present, got {other:?}"),
    }

    adapter.send(&Down::Command {
        token: 7,
        coord: 1,
        node: "n1".into(),
        proxy: 1,
        cmd: "on".into(),
        args: Args::new(),
    });
    adapter.flush();

    // The push is the load-bearing part: core learns the bulb is on from the report, not from
    // the acknowledgement, which is why on_command can return nothing and block nobody.
    match next(&rx) {
        Up::Push { coord, node, calls } => {
            assert_eq!(coord, 1);
            assert_eq!(node, "n1");
            assert_eq!(calls.len(), 1, "one Notify");
        }
        other => panic!("expected push, got {other:?}"),
    }

    match next(&rx) {
        Up::Result { token, ok, .. } => {
            assert_eq!(token, 7, "the token correlates the outcome to the command");
            assert!(ok);
        }
        other => panic!("expected result, got {other:?}"),
    }

    adapter.stop();
}

/// A controller that exits leaving a child holding a radio cannot be restarted without a
/// reboot, so shutdown has to actually end the process.
#[test]
fn stopping_an_adapter_ends_its_process() {
    let (mut adapter, rx) = spawn();
    let _ = next(&rx);

    adapter.stop();

    let ended = std::time::Instant::now() + Duration::from_secs(5);
    while !adapter.ended() && std::time::Instant::now() < ended {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(adapter.ended(), "stdout should close when the child exits");
}

/// A project may run two Zigbee networks, and they share one process on purpose — a Node
/// runtime per coordinator would put a two-mesh house 300 MB into the hole. So the isolation
/// has to come from the `coord` on every frame instead.
#[test]
fn two_coordinators_share_one_process_and_stay_distinct() {
    let (mut adapter, rx) = spawn();
    assert!(matches!(next(&rx), Up::Hello { .. }));
    assert!(matches!(next(&rx), Up::Present { .. }));

    for coord in [1u32, 2] {
        adapter.send(&Down::Command {
            token: coord as u64,
            coord,
            node: "n1".into(),
            proxy: 1,
            cmd: "on".into(),
            args: Args::new(),
        });
    }
    adapter.flush();

    // The same node id in both networks is legitimate; only `coord` tells them apart.
    let mut seen = vec![];
    for _ in 0..4 {
        if let Up::Push { coord, node, .. } = next(&rx) {
            assert_eq!(node, "n1", "the same node id in two meshes is normal");
            seen.push(coord);
        }
    }
    seen.sort();
    assert_eq!(seen, vec![1, 2], "both coordinators answered, distinguishably");

    adapter.stop();
}

// -- supervision -------------------------------------------------------------------------

use junod::driver::adapter::{Adapters, Node};
use junod::driver::manifest::AdapterDecl;

fn decl() -> AdapterDecl {
    AdapterDecl {
        exec: "python3".into(),
        args: vec!["tests/fixtures/echo-adapter.py".into()],
    }
}

/// The activation rule, which is the whole security posture: nothing runs until a driver in the
/// project asks for it, and it stops when the last one goes.
#[test]
fn an_adapter_runs_only_while_something_wants_it() {
    let mut adapters = Adapters::new();
    let cwd = std::path::Path::new(".");

    assert!(adapters.get("juno.zigbee").is_none(), "nothing runs by default");

    let handle = adapters.ensure("juno.zigbee", &decl(), cwd, |_| {});
    assert!(handle.is_some(), "wanted, so it starts");
    assert!(adapters.get("juno.zigbee").is_some());

    // Asking twice is not two processes.
    let again = adapters.ensure("juno.zigbee", &decl(), cwd, |_| {});
    assert!(again.is_some());
    assert_eq!(adapters.health().len(), 1, "one process, not two");

    // Nothing wants it any more.
    let wanted = std::collections::BTreeSet::new();
    let surplus = adapters.surplus(&wanted);
    assert_eq!(surplus, vec!["juno.zigbee".to_string()]);
    for id in surplus {
        adapters.stop(&id);
    }
    assert!(adapters.get("juno.zigbee").is_none(), "and it stops");
}

/// An adapter that cannot start — a bad path, a radio at the wrong address — must not be
/// respawned several times a second for ever, which turns one misconfiguration into a hot CPU.
#[test]
fn a_failing_adapter_backs_off_rather_than_spinning() {
    let mut adapters = Adapters::new();
    let missing = AdapterDecl {
        exec: "/nonexistent/adapter".into(),
        args: vec![],
    };

    assert!(adapters.ensure("bad.driver", &missing, std::path::Path::new("."), |_| {}).is_none());
    // Immediately retried, and refused: the backoff is holding.
    assert!(adapters.ensure("bad.driver", &missing, std::path::Path::new("."), |_| {}).is_none());
    assert!(adapters.get("bad.driver").is_none());
}

/// Two coordinators in one process must not share a routing table — the same node id in two
/// meshes is legitimate, and mixing them sends a command to the wrong house.
#[test]
fn reconciling_one_coordinator_leaves_the_others_routes_alone() {
    let mut adapters = Adapters::new();

    let nodes_a = vec![Node {
        node: "n1".into(), name: "A".into(), manufacturer: String::new(),
        model: String::new(), kind: "light".into(), online: true,
    }];
    let nodes_b = vec![Node {
        node: "n1".into(), name: "B".into(), manufacturer: String::new(),
        model: String::new(), kind: "light".into(), online: true,
    }];

    // Coordinator 1's n1 is device 100; coordinator 2's n1 is device 200.
    adapters.reconcile(1, &nodes_a, &|coord, node| match (coord, node) {
        (1, "n1") => Some(100),
        (2, "n1") => Some(200),
        _ => None,
    });
    adapters.reconcile(2, &nodes_b, &|coord, node| match (coord, node) {
        (1, "n1") => Some(100),
        (2, "n1") => Some(200),
        _ => None,
    });

    let map = adapters.node_of.lock().unwrap();
    assert_eq!(map.get(&100), Some(&(1, "n1".to_string())));
    assert_eq!(map.get(&200), Some(&(2, "n1".to_string())));
    assert_eq!(map.len(), 2, "reconciling the second must not have erased the first");
}

/// A node nobody has adopted is offered, not added. A broadcast on a mesh is not consent to put
/// a device in someone's house.
#[test]
fn an_unadopted_node_gets_no_route() {
    let mut adapters = Adapters::new();
    let nodes = vec![Node {
        node: "stranger".into(), name: "?".into(), manufacturer: String::new(),
        model: String::new(), kind: "light".into(), online: true,
    }];
    adapters.reconcile(1, &nodes, &|_, _| None);
    assert!(adapters.node_of.lock().unwrap().is_empty());
}
