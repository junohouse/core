//! The adapter transport, against a real child process.
//!
//! A fixture that speaks the protocol and nothing else, so a failure here is the transport's
//! and never a protocol stack's.

use junod::driver::Args;
use junod::driver::adapter::{Adapter, Down, Up};
use std::sync::mpsc;
use std::time::Duration;

fn spawn() -> (Adapter, mpsc::Receiver<Up>) {
    let (tx, rx) = mpsc::channel();
    let adapter = Adapter::spawn(
        "test.echo",
        std::path::Path::new("python3"),
        &["tests/fixtures/echo-adapter.py".to_string()],
        std::path::Path::new("."),
        // State goes beside the house, not in the package tree — the package is replaced at
        // every start. A temp dir stands in for it here.
        &std::env::temp_dir().join("juno-test-adapter-state"),
        &std::env::temp_dir().join("juno-test-decoders"),
        move |frame| {
            let _ = tx.send(frame);
        },
    )
    .expect("spawns");
    (adapter, rx)
}

fn next(rx: &mpsc::Receiver<Up>) -> Up {
    rx.recv_timeout(Duration::from_secs(10))
        .expect("a frame within 10s")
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
    assert_eq!(
        seen,
        vec![1, 2],
        "both coordinators answered, distinguishably"
    );

    adapter.stop();
}

// -- supervision -------------------------------------------------------------------------

use junod::driver::adapter::{Adapters, Node};
use junod::driver::manifest::AdapterDecl;

fn decl() -> AdapterDecl {
    AdapterDecl {
        exec: "python3".into(),
        args: vec!["tests/fixtures/echo-adapter.py".into()],
        single: false,
        docker: None,
        web_port: None,
    }
}

/// The activation rule, which is the whole security posture: nothing runs until a driver in the
/// project asks for it, and it stops when the last one goes.
#[test]
fn an_adapter_runs_only_while_something_wants_it() {
    let mut adapters = Adapters::new();
    let cwd = std::path::Path::new(".");
    let state = std::env::temp_dir().join("juno-test-adapter-state");

    assert!(
        adapters.get("juno.zigbee").is_none(),
        "nothing runs by default"
    );

    let decoders = std::env::temp_dir().join("juno-test-decoders");
    let handle = adapters.ensure("juno.zigbee", &decl(), cwd, &state, &decoders, |_| {});
    assert!(handle.is_some(), "wanted, so it starts");
    assert!(adapters.get("juno.zigbee").is_some());

    // Asking twice is not two processes.
    let again = adapters.ensure("juno.zigbee", &decl(), cwd, &state, &decoders, |_| {});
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
        single: false,
        docker: None,
        web_port: None,
    };

    assert!(
        adapters
            .ensure(
                "bad.driver",
                &missing,
                std::path::Path::new("."),
                &std::env::temp_dir().join("juno-test-adapter-state"),
                &std::env::temp_dir().join("juno-test-decoders"),
                |_| {},
            )
            .is_none()
    );
    // Immediately retried, and refused: the backoff is holding.
    assert!(
        adapters
            .ensure(
                "bad.driver",
                &missing,
                std::path::Path::new("."),
                &std::env::temp_dir().join("juno-test-adapter-state"),
                &std::env::temp_dir().join("juno-test-decoders"),
                |_| {},
            )
            .is_none()
    );
    assert!(adapters.get("bad.driver").is_none());
}

/// Two coordinators in one process must not share a routing table — the same node id in two
/// meshes is legitimate, and mixing them sends a command to the wrong house.
#[test]
fn reconciling_one_coordinator_leaves_the_others_routes_alone() {
    let mut adapters = Adapters::new();

    let nodes_a = vec![Node {
        node: "n1".into(),
        name: "A".into(),
        manufacturer: String::new(),
        model: String::new(),
        kind: "light".into(),
        capabilities: Default::default(),
        online: true,
        ..Default::default()
    }];
    let nodes_b = vec![Node {
        node: "n1".into(),
        name: "B".into(),
        manufacturer: String::new(),
        model: String::new(),
        kind: "light".into(),
        capabilities: Default::default(),
        online: true,
        ..Default::default()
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

    let map = adapters.node_of.lock();
    assert_eq!(map.get(&100), Some(&(1, "n1".to_string())));
    assert_eq!(map.get(&200), Some(&(2, "n1".to_string())));
    assert_eq!(
        map.len(),
        2,
        "reconciling the second must not have erased the first"
    );
}

/// A node nobody has adopted is offered, not added. A broadcast on a mesh is not consent to put
/// a device in someone's house.
#[test]
fn an_unadopted_node_gets_no_route() {
    let mut adapters = Adapters::new();
    let nodes = vec![Node {
        node: "stranger".into(),
        name: "?".into(),
        manufacturer: String::new(),
        model: String::new(),
        kind: "light".into(),
        capabilities: Default::default(),
        online: true,
        ..Default::default()
    }];
    adapters.reconcile(1, &nodes, &|_, _| None);
    assert!(adapters.node_of.lock().is_empty());
}

/// The reason a Zigbee adapter is worth having at all: `zigbee-herdsman-converters` knows what
/// each model can do, and that knowledge has to survive the trip into Juno's semantic layer.
///
/// A mesh is not a fleet of one product. If two bulbs of different capability resolve to the
/// same contract, `set_cct` shows up in the UI and the automation editor for a bulb that cannot
/// do it, and the command is validated through to a driver that fails in silence.
#[test]
fn two_bulbs_of_different_capability_do_not_collapse_into_one_contract() {
    let present = r#"{"f":"present","coord":1,"nodes":[
        {"node":"0x0011","name":"Hall","kind":"light","model":"LED1836G9",
         "capabilities":{"dimmer":true,"supports_cct":true,"cct_min":2200,"cct_max":4000}},
        {"node":"0x0022","name":"Porch","kind":"light","model":"PlainWhite",
         "capabilities":{"dimmer":false}}
    ]}"#;

    let Up::Present { coord, nodes } = serde_json::from_str::<Up>(present).expect("parses") else {
        panic!("expected present");
    };
    assert_eq!(coord, 1);
    assert_eq!(nodes.len(), 2);

    let hall = &nodes[0];
    assert_eq!(
        hall.capabilities.get("supports_cct"),
        Some(&serde_json::json!(true))
    );
    assert_eq!(
        hall.capabilities.get("cct_min"),
        Some(&serde_json::json!(2200))
    );

    // The porch bulb says what it cannot do, which is an answer rather than an omission — the
    // distinction the proxy layer already draws for hand-written manifests.
    let porch = &nodes[1];
    assert_eq!(
        porch.capabilities.get("dimmer"),
        Some(&serde_json::json!(false))
    );
    assert_eq!(porch.capabilities.get("supports_cct"), None);

    assert_ne!(
        hall.capabilities, porch.capabilities,
        "same kind, different contracts"
    );
}

/// An adapter that says nothing about a node's capabilities gets the contract's own defaults,
/// rather than being refused. Plenty of devices are exactly what their class implies.
#[test]
fn a_node_without_capabilities_is_still_a_node() {
    let present = r#"{"f":"present","coord":1,"nodes":[
        {"node":"0x0033","name":"Switch","kind":"switch"}]}"#;
    let Up::Present { nodes, .. } = serde_json::from_str::<Up>(present).expect("parses") else {
        panic!("expected present");
    };
    assert!(nodes[0].capabilities.is_empty());
    assert!(nodes[0].online, "present unless it says otherwise");
}

/// The loop that makes a mesh restorable.
///
/// A Zigbee coordinator forming a network mints its own key. If that never reaches the project,
/// a restore onto a replacement radio rejoins nothing — every securely-joined device needs
/// pairing again, on foot, with the label in hand. `Open` hands an adapter what it was left
/// with; `Config` is how anything new gets back.
#[test]
fn an_adapter_can_hand_core_configuration_core_does_not_understand() {
    let frame = r#"{"f":"config","coord":7,"config":{
        "network_key":"0102030405060708090a0b0c0d0e0f10","pan_id":6754,
        "ext_pan_id":[221,221,221,221,221,221,221,221]}}"#;

    let Up::Config { coord, config } = serde_json::from_str::<Up>(frame).expect("parses") else {
        panic!("expected config");
    };
    assert_eq!(coord, 7);

    // Opaque on purpose. Core stores it under (driver, coordinator) and hands it straight back,
    // because the alternative is core learning a schema that changes whenever the adapter does.
    assert!(config.get("network_key").is_some());
    assert_eq!(config.get("pan_id").and_then(|v| v.as_u64()), Some(6754));

    // And it round-trips unchanged, which is the only property that matters here.
    let text = serde_json::to_string(&config).unwrap();
    let back: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(back, config);
}
