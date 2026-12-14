//! A camera: where its picture is, who may fetch it, and what happens when somebody rings.
//!
//! What is pinned here is the part a passing type-check says nothing about: that the login
//! reaches the camera and reaches nothing else, and that a doorbell press arrives on somebody's
//! notification list with the picture from the moment it was pressed.

use driver_sdk::LocalId;
use driver_sdk::host::{Args, DriverModule, HostCall, Instance};
use driver_sdk::proxy::ProxyRegistry;
use junod::runtime::Runtime;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;

struct Doorbell;

const DOORBELL: &str = r#"
[driver]
id = "test.doorbell"
name = "Doorbell camera (test)"
manufacturer = "Test"
version = "1.0.0"
runtime = "builtin"

[[proxy]]
id = 1
type = "camera"
primary = true
capabilities = { has_doorbell = true, has_motion = true }
"#;

impl DriverModule for Doorbell {
    fn on_command(&self, _: &mut Instance, _: LocalId, _: &str, _: &Args) -> Vec<HostCall> {
        Vec::new()
    }

    /// `at <url>` says where the picture is; `ring` is the button.
    fn on_event(&self, _: &mut Instance, _: LocalId, note: &str, args: &Args) -> Vec<HostCall> {
        let text = args.get("data").and_then(Value::as_str).unwrap_or_default();
        if note != "rx" {
            return Vec::new();
        }
        if let Some(url) = text.strip_prefix("at ") {
            let mut a = Args::new();
            a.insert("snapshot".into(), json!(url));
            a.insert("stream".into(), json!("rtsp://127.0.0.1:554/live"));
            return vec![HostCall::notify(1, "addresses_changed", a)];
        }
        vec![HostCall::notify(1, "doorbell_pressed", Args::new())]
    }
}

fn say(rt: &mut Runtime, device: u32, text: &str) {
    let mut args = Args::new();
    args.insert("data".into(), json!(text));
    let _ = rt.deliver_and_fire(device, "rx", &args);
}

/// A camera that only answers a request carrying this login, and says what it was sent.
fn camera_wanting(login: &'static str) -> (String, std::sync::mpsc::Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/snap.jpg", listener.local_addr().unwrap());
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut head = String::new();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                head.push_str(&line);
            }
            let authorised = head
                .to_lowercase()
                .contains(&format!("authorization: basic {login}"));
            let _ = tx.send(head);
            let (status, body): (&str, &[u8]) = match authorised {
                true => ("200 OK", b"\xff\xd8jpeg\xff\xd9"),
                false => ("401 Unauthorized", b""),
            };
            let _ = write!(
                stream,
                "HTTP/1.1 {status}\r\ncontent-type: image/jpeg\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(body);
        }
    });
    (url, rx)
}

fn front_door() -> (Runtime, u32, u32) {
    let mut rt = Runtime::new(ProxyRegistry::bundled().expect("bundled proxies parse"));
    let manifest = junod::driver::manifest::Manifest::parse(DOORBELL).expect("parses");
    rt.load_driver(manifest, std::sync::Arc::new(Doorbell))
        .expect("loads");
    let device = rt.add_device("test.doorbell", "Front Door").expect("adds");
    rt.set_property(device, "Username", json!("viewer"));
    rt.set_property(device, "Password", json!("p@ss word"));
    let binding = rt.project.binding_of(device, 1).expect("a camera binding");
    (rt, device, binding)
}

#[test]
fn the_login_reaches_the_camera_and_nothing_else() {
    // base64("viewer:p@ss word")
    let (url, sent) = camera_wanting("dmlld2vyonbac3mgd29yza==");
    let (mut rt, device, binding) = front_door();
    say(&mut rt, device, &format!("at {url}"));

    let state = serde_json::to_string(rt.state_of(binding).unwrap()).unwrap();
    assert!(
        !state.contains("p@ss") && !state.contains("viewer"),
        "{state}"
    );
    assert!(
        !junod::api::ai::state_summary(&rt, binding).contains("http"),
        "the assistant is told about motion, not addresses"
    );

    let fetch = junod::house::camera::snapshot(&rt, binding).expect("a camera with a picture");
    let got = junod::house::camera::fetch(&fetch);
    let head = sent.recv().unwrap();
    let (mime, bytes) = got.unwrap_or_else(|e| panic!("{e}: {head}"));
    assert_eq!(mime, "image/jpeg");
    assert_eq!(&bytes[..2], b"\xff\xd8");
    assert!(head.starts_with("GET /snap.jpg"));
}

#[test]
fn ringing_raises_a_notification_with_the_picture_from_that_moment() {
    let (url, _sent) = camera_wanting("dmlld2vyonbac3mgd29yza==");
    let (mut rt, device, binding) = front_door();
    say(&mut rt, device, &format!("at {url}"));
    say(&mut rt, device, "ring");

    let unread = rt.notifications(false);
    assert_eq!(unread.len(), 1);
    assert_eq!(unread[0].kind, "doorbell");
    assert_eq!(unread[0].title, "Someone is at the Front Door");
    assert_eq!(unread[0].camera, Some(binding));
    let id = unread[0].id;
    assert_eq!(
        unread[0].image.as_deref(),
        Some(format!("/notifications/image?id={id}").as_str())
    );

    // Taken on its own thread so the house is not held while a recorder thinks about it.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while junod::house::camera::kept(id).is_none() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let (mime, _) = junod::house::camera::kept(id).expect("the picture from the ring was kept");
    assert_eq!(mime, "image/jpeg");

    // A second press while the first is unread is the same visitor, not a second prompt.
    say(&mut rt, device, "ring");
    assert_eq!(rt.notifications(false).len(), 1);
}

#[test]
fn a_screen_cannot_ask_a_camera_for_somebody_elses_url() {
    let (mut rt, device, binding) = front_door();
    // Only the device's own http:// address is ever fetched; anything else is no picture.
    say(&mut rt, device, "at file:///etc/passwd");
    assert!(junod::house::camera::snapshot(&rt, binding).is_none());
    assert!(junod::house::camera::snapshot(&rt, binding + 100).is_none());
}

#[test]
fn a_rule_that_names_the_camera_gets_its_picture_too() {
    // The same path as the doorbell: a notify action with `camera` keeps the still from the
    // moment it fired, and a client is pointed at the controller for it, not at the camera.
    let (url, _sent) = camera_wanting("dmlld2vyonbac3mgd29yza==");
    let (mut rt, device, binding) = front_door();
    say(&mut rt, device, &format!("at {url}"));
    let notice: junod::house::notice::Notice =
        serde_json::from_value(json!({ "title": "Somebody at the gate", "camera": binding }))
            .expect("a notice");
    let id = rt.raise_notice(&notice).id.expect("raised");
    let n = rt
        .notifications(false)
        .into_iter()
        .find(|n| n.id == id)
        .unwrap();
    assert_eq!(n.camera, Some(binding));
    assert_eq!(
        n.image.as_deref(),
        Some(format!("/notifications/image?id={id}").as_str())
    );
    assert!(
        !serde_json::to_string(&n).unwrap().contains("snap.jpg"),
        "no camera address"
    );

    // A camera that has not said where its picture is: the notice still goes, with no image.
    let (mut rt, _, binding) = front_door();
    let notice: junod::house::notice::Notice =
        serde_json::from_value(json!({ "title": "Somebody at the gate", "camera": binding }))
            .expect("a notice");
    let id = rt.raise_notice(&notice).id.expect("raised");
    let n = rt
        .notifications(false)
        .into_iter()
        .find(|n| n.id == id)
        .unwrap();
    assert_eq!((n.camera, n.image), (Some(binding), None));
}
