//! MQTT, against a socket.
//!
//! The codec has unit tests beside it; this is the other half — that a driver's `Subscribe` and
//! `Publish` reach a broker as real packets, that what the broker pushes comes back as
//! `on_event(0, "mqtt")` with its topic, and that a dropped connection is redialled with the
//! subscriptions replayed.
//!
//! A fake broker rather than a real one, because what is under test is our side. It speaks the
//! minimum: CONNACK, SUBACK, and whatever it is told to publish.

use driver_sdk::proxy::ProxyRegistry;
use junod::driver::manifest::Manifest;
use junod::driver::{Args, DriverModule, HostCall, Instance};
use junod::runtime::Runtime;
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

const MANIFEST: &str = r#"
[driver]
id = "test.mqtt"
name = "MQTT Thing"
manufacturer = "Test"
version = "1.0.0"
runtime = "builtin"

[[proxy]]
id = 1
type = "bridge"
primary = true

[[control]]
id = 1
kind = "mqtt"
name = "Test broker"
port = 0

[[property]]
name = "Address"
type = "string"
"#;

/// Subscribes when bound, and remembers every message it is given.
#[derive(Default)]
struct Listener {
    heard: Arc<Mutex<Vec<(String, String)>>>,
}

impl DriverModule for Listener {
    fn on_bind(&self, _inst: &mut Instance) -> Vec<HostCall> {
        vec![
            HostCall::Subscribe {
                topic: "PanelEvent".into(),
            },
            HostCall::Publish {
                topic: "mastermeid".into(),
                payload: r#"{"eventName":"pairing_request"}"#.into(),
            },
        ]
    }

    fn on_command(&self, _i: &mut Instance, _p: u32, _c: &str, _a: &Args) -> Vec<HostCall> {
        Vec::new()
    }

    fn on_event(&self, _i: &mut Instance, control: u32, note: &str, args: &Args) -> Vec<HostCall> {
        if control == 0 && note == "mqtt" {
            self.heard.lock().push((
                args.get("topic")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .into(),
                args.get("data")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .into(),
            ));
        }
        Vec::new()
    }
}

/// Read one whole MQTT packet: the fixed header, its variable-length length, then the body.
fn read_packet(socket: &mut std::net::TcpStream) -> Option<(u8, Vec<u8>)> {
    let mut first = [0u8; 1];
    socket.read_exact(&mut first).ok()?;
    let mut length = 0usize;
    let mut multiplier = 1usize;
    loop {
        let mut byte = [0u8; 1];
        socket.read_exact(&mut byte).ok()?;
        length += (byte[0] & 0x7f) as usize * multiplier;
        if byte[0] & 0x80 == 0 {
            break;
        }
        multiplier *= 128;
    }
    let mut body = vec![0u8; length];
    socket.read_exact(&mut body).ok()?;
    Some((first[0] >> 4, body))
}

fn publish(topic: &str, payload: &str) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(&(topic.len() as u16).to_be_bytes());
    body.extend_from_slice(topic.as_bytes());
    body.extend_from_slice(payload.as_bytes());
    let mut out = vec![3 << 4];
    // Every payload here is far under 128 bytes, so one length byte is the whole encoding.
    out.push(body.len() as u8);
    out.extend(body);
    out
}

/// A broker that accepts one client at a time and pushes `PanelEvent` once it has subscribed.
///
/// Returns its port, what it was told, and how many times it has been connected to.
fn broker() -> (u16, Arc<Mutex<Vec<(u8, Vec<u8>)>>>, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("binds");
    let port = listener.local_addr().unwrap().port();
    let seen: Arc<Mutex<Vec<(u8, Vec<u8>)>>> = Arc::new(Mutex::new(Vec::new()));
    let connects = Arc::new(AtomicUsize::new(0));

    let recorded = Arc::clone(&seen);
    let counted = Arc::clone(&connects);
    std::thread::spawn(move || {
        for socket in listener.incoming() {
            let Ok(mut socket) = socket else { continue };
            counted.fetch_add(1, Ordering::SeqCst);
            let recorded = Arc::clone(&recorded);
            std::thread::spawn(move || {
                while let Some((kind, body)) = read_packet(&mut socket) {
                    recorded.lock().push((kind, body));
                    match kind {
                        // CONNECT -> CONNACK, session-present 0, accepted.
                        1 => {
                            let _ = socket.write_all(&[2 << 4, 2, 0, 0]);
                        }
                        // SUBSCRIBE -> SUBACK, echoing the packet id, then something to hear.
                        8 => {
                            let id = &recorded.lock().last().unwrap().1[..2].to_vec();
                            let _ = socket.write_all(&[9 << 4, 3, id[0], id[1], 0]);
                            let _ =
                                socket.write_all(&publish("PanelEvent", r#"{"event":"ARMING"}"#));
                        }
                        _ => {}
                    }
                }
            });
        }
    });
    (port, seen, connects)
}

fn setup(port: u16, heard: Arc<Mutex<Vec<(String, String)>>>) -> Runtime {
    let mut rt = Runtime::new(ProxyRegistry::bundled().unwrap());
    let manifest = Manifest::parse(&MANIFEST.replace("port = 0", &format!("port = {port}")))
        .expect("manifest parses");
    rt.load_driver(manifest, Arc::new(Listener { heard }))
        .expect("loads");
    let device = rt.add_device("test.mqtt", "Panel").expect("adds");
    rt.set_property(device, "Address", json!("127.0.0.1"));
    rt.set_property(device, "Client id", json!("juno-test"));
    rt.bind_device(device).expect("binds");
    rt
}

/// Give the pump and the broker's threads a moment; MQTT is not request/response.
fn settle(rt: &Mutex<Runtime>, io: &Mutex<junod::transport::Io>, mut done: impl FnMut() -> bool) {
    for _ in 0..100 {
        junod::transport::pump(rt, io);
        junod::transport::listen(rt, io);
        if done() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(30));
    }
}

#[test]
fn a_driver_subscribes_publishes_and_hears_what_arrives() {
    let (port, seen, _connects) = broker();
    let heard: Arc<Mutex<Vec<(String, String)>>> = Arc::new(Mutex::new(Vec::new()));
    let rt = Mutex::new(setup(port, Arc::clone(&heard)));
    let io = Mutex::new(junod::transport::Io::new());

    settle(&rt, &io, || !heard.lock().is_empty());

    let got = heard.lock().clone();
    assert_eq!(
        got.first().map(|(t, d)| (t.as_str(), d.as_str())),
        Some(("PanelEvent", r#"{"event":"ARMING"}"#)),
        "a message should reach the driver with the topic it arrived on, got {got:?}"
    );

    let packets = seen.lock().clone();
    let kinds: Vec<u8> = packets.iter().map(|(k, _)| *k).collect();
    assert!(
        kinds.contains(&1),
        "the broker should have seen a CONNECT: {kinds:?}"
    );
    assert!(kinds.contains(&8), "and a SUBSCRIBE: {kinds:?}");
    assert!(
        kinds.contains(&3),
        "and the driver's own publish: {kinds:?}"
    );

    // The client id is a property because a broker disconnects whoever already holds the one you
    // claim — a driver emulating a particular device has to be able to say which.
    let connect = packets
        .iter()
        .find(|(k, _)| *k == 1)
        .map(|(_, b)| b.clone())
        .unwrap();
    assert!(
        String::from_utf8_lossy(&connect).contains("juno-test"),
        "the CONNECT should carry the client id from the device's properties"
    );
}

/// The failure that looks like a quiet house: the panel restarts, the socket goes, and nothing
/// reconnects — so the controller sits there connected to nothing, reporting no fault.
#[test]
fn a_dropped_connection_is_redialled_and_re_subscribed() {
    let (port, seen, connects) = broker();
    let heard: Arc<Mutex<Vec<(String, String)>>> = Arc::new(Mutex::new(Vec::new()));
    let rt = Mutex::new(setup(port, Arc::clone(&heard)));
    let io = Mutex::new(junod::transport::Io::new());

    settle(&rt, &io, || !heard.lock().is_empty());
    assert_eq!(connects.load(Ordering::SeqCst), 1);
    heard.lock().clear();

    // The broker goes away and comes back — which from this side is just a socket that closed.
    io.lock().drop_mqtt_for_test();

    settle(&rt, &io, || !heard.lock().is_empty());
    assert!(
        connects.load(Ordering::SeqCst) >= 2,
        "a dropped MQTT connection should be dialled again"
    );
    assert!(
        !heard.lock().is_empty(),
        "and the subscription replayed, or the house goes silent with nothing reporting a fault"
    );
    let subscribes = seen.lock().iter().filter(|(k, _)| *k == 8).count();
    assert!(
        subscribes >= 2,
        "the topics should be asked for again, saw {subscribes}"
    );
}
