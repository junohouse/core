//! Pairing a device must not stop the house, or the person doing it.
//!
//! A pairing is a conversation with hardware: "press the link button", then poll until it has
//! been pressed. Control4 and Crestron both answer that the same way — a Crestron module raises
//! Busy and later Success on a signal; a Control4 authorise action returns at once and the
//! driver polls the bridge. Neither makes the program wait for somebody to walk across a room.
//!
//! So `/setup/start` answers with a job, and the turn runs behind it.

use driver_sdk::proxy::ProxyRegistry;
use junod::api;
use junod::driver::host::{HttpRequest, SetupStep};
use junod::driver::manifest::{LocalId, Manifest};
use junod::driver::{Args, DriverModule, Instance};
use parking_lot::Mutex;
use serde_json::Value;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

const BRIDGE: &str = r#"
[driver]
id = "test.slowbridge"
name = "Slow Bridge"
version = "1.0.0"
runtime = "builtin"

[[proxy]]
id = 1
type = "bridge"
primary = true

[discovery]
adopt_as = "test.slowchild"

# Declared with no default, so it is only ever answered by finishing setup. That is what makes
# it the test for whether one was.
[[property]]
name = "Bridge address"
type = "string"
required = true
tooltip = "IP or hostname of the bridge"

# The other kind of unanswered: a key whose default ships blank because there was none to ship.
# Present, so nothing is missing by absence, and `required` is the only thing that makes an
# empty string count as unset.
[[property]]
name = "Api key"
type = "password"
default = ""
required = true
tooltip = "From the vendor"

# Optional enhancements are not unfinished setup. Sonos can use a key for richer push events,
# but its local commands work without one; an absent optional value must not raise a warning.
[[property]]
name = "Enhanced API key"
type = "password"
required = false
tooltip = "Optional vendor features"
"#;

/// A bridge that has to be asked several times before it admits the button was pressed. Three
/// polls at half a second is a fast pairing by the standards of real hardware.
struct SlowBridge {
    port: u16,
    polls: AtomicUsize,
}

impl DriverModule for SlowBridge {
    fn on_command(
        &self,
        _inst: &mut Instance,
        _proxy: LocalId,
        _cmd: &str,
        _args: &Args,
    ) -> Vec<junod::driver::HostCall> {
        Vec::new()
    }

    fn discover(&self, _driver_id: &str, state: &Value, input: &Args) -> (SetupStep, Value) {
        self.setup(_driver_id, state, input)
    }

    fn setup(&self, _driver_id: &str, _state: &Value, _input: &Args) -> (SetupStep, Value) {
        if self.polls.fetch_add(1, Ordering::SeqCst) < 3 {
            return (
                SetupStep::Fetch {
                    request: HttpRequest {
                        method: "GET".into(),
                        url: format!("http://127.0.0.1:{}/link", self.port),
                        headers: Vec::new(),
                        body: None,
                        ..Default::default()
                    },
                    note: "waiting for the link button".into(),
                },
                Value::Null,
            );
        }
        (
            SetupStep::Instruct {
                title: "Paired".into(),
                body: String::new(),
                continue_label: "Continue".into(),
            },
            Value::Null,
        )
    }
}

/// Answers slowly, the way a bridge that is refusing you does.
fn slow_bridge_server() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a free port");
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut sock) = stream else { continue };
            std::thread::spawn(move || {
                let mut buf = [0u8; 1024];
                let _ = sock.read(&mut buf);
                std::thread::sleep(Duration::from_millis(500));
                let _ = sock.write_all(
                    b"HTTP/1.1 403 Forbidden\r\nContent-Type: application/json\r\n\
                      Content-Length: 2\r\nConnection: close\r\n\r\n{}",
                );
            });
        }
    });
    port
}

fn serve() -> (u16, Arc<Mutex<junod::runtime::Runtime>>) {
    let bridge = slow_bridge_server();
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let mut rt = junod::runtime::Runtime::new(ProxyRegistry::bundled().unwrap());
    rt.load_driver(
        Manifest::parse(BRIDGE).unwrap(),
        Arc::new(SlowBridge {
            port: bridge,
            polls: AtomicUsize::new(0),
        }),
    )
    .unwrap();
    let rt = Arc::new(Mutex::new(rt));
    let serving = Arc::clone(&rt);
    std::thread::spawn(move || {
        let _ = api::serve_with(serving, &format!("127.0.0.1:{port}"), None);
    });
    for _ in 0..200 {
        if TcpStream::connect(("127.0.0.1", port)).is_ok() {
            return (port, rt);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("core never came up");
}

fn body_of(raw: String) -> String {
    raw.split_once("\r\n\r\n")
        .map(|(_, b)| b.to_string())
        .unwrap_or(raw)
}

fn post(port: u16, path: &str, body: &str) -> String {
    let mut sock = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    write!(
        sock,
        "POST {path} HTTP/1.1\r\nHost: x\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut out = String::new();
    sock.read_to_string(&mut out).unwrap();
    body_of(out)
}

fn get(port: u16, path: &str) -> String {
    let mut sock = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    write!(
        sock,
        "GET {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let mut out = String::new();
    sock.read_to_string(&mut out).unwrap();
    body_of(out)
}

#[test]
fn pairing_answers_at_once_and_leaves_the_house_running() {
    let (port, rt) = serve();

    let asked = Instant::now();
    let answer = post(port, "/setup/start", r#"{"driver_id":"test.slowbridge"}"#);
    let answered_in = asked.elapsed();

    assert!(
        answer.contains("\"job\""),
        "pairing should hand back something to watch: {answer}"
    );
    assert!(
        answered_in < Duration::from_millis(600),
        "the pairing request took {answered_in:?} to answer — the installer is watching a \
         spinner while a bridge is polled"
    );

    // Mid-conversation, the house is not held.
    std::thread::sleep(Duration::from_millis(300));
    let free = Instant::now();
    let held = rt.lock();
    let waited = free.elapsed();
    drop(held);
    assert!(
        waited < Duration::from_millis(200),
        "the runtime was held for {waited:?} while a device was being paired"
    );
    assert!(
        get(port, "/health").contains("\"ok\":true"),
        "the API stopped answering during a pairing"
    );

    // And it says what it is doing, in the driver's own words.
    let jobs = get(port, "/jobs");
    assert!(
        jobs.contains("link button") || jobs.contains("talking to the device"),
        "a pairing in flight should say what it is waiting for: {jobs}"
    );
}

/// The conversation still finishes, and comes back with the session for the next turn — the
/// speed is worth nothing if the pairing no longer works.
#[test]
fn the_conversation_still_reaches_the_person() {
    let (port, _rt) = serve();
    let started = post(port, "/setup/start", r#"{"driver_id":"test.slowbridge"}"#);
    let id = started
        .split("\"job\":\"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .unwrap_or_else(|| panic!("no job id in {started}"))
        .to_string();

    for _ in 0..200 {
        let job: Value = serde_json::from_str(&get(port, &format!("/job?id={id}"))).unwrap();
        if job["state"] == "done" {
            let step = &job["detail"]["step"];
            assert_eq!(
                step["step"], "instruct",
                "the flow should have run its polls and reached the person: {job}"
            );
            assert_eq!(step["title"], "Paired");
            return;
        }
        assert_ne!(job["state"], "failed", "the pairing failed: {job}");
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("the pairing never reached a person");
}

/// Skipping setup adds the device, and the project says out loud that it is not finished.
///
/// The two halves are one feature. Adding a device whose address nobody typed is only safe
/// because the project admits it afterwards — without the second half, skipping is a quiet way
/// to end up with a device that looks installed and answers nothing.
#[test]
fn a_skipped_device_is_added_and_marked_unfinished() {
    let (port, _rt) = serve();
    post(port, "/room", r#"{"title":"Study"}"#);

    // What Skip sends: the driver, the room, and a candidate with nothing on it, because
    // nothing was looked for.
    let adopted = post(
        port,
        "/setup/adopt",
        r#"{"driver_id":"test.slowbridge","room":"Study",
            "devices":[{"label":"Slow Bridge","driver_id":"test.slowbridge"}]}"#,
    );
    assert!(
        adopted.contains("\"ok\":true"),
        "skipping setup should still add the device: {adopted}"
    );
    let adopted_json: Value = serde_json::from_str(&adopted).expect("adopt response is JSON");
    assert_eq!(
        adopted_json["browse"], adopted_json["added"][0]["device"],
        "an invisible bridge continues into browsing the devices that led to it"
    );

    let project: Value = serde_json::from_str(&get(port, "/project")).unwrap();
    let device = project["devices"]
        .as_array()
        .and_then(|d| d.first())
        .unwrap_or_else(|| panic!("the skipped device is not in the project: {project}"));
    // Both kinds of unanswered. `Bridge address` has no value at all; `Api key` has one and it
    // is empty, which only counts because the property says it is required — a driver ships
    // before its vendor account exists, and a blank key that reads as "set up" leaves somebody
    // looking at a device that never connects and never says why.
    assert_eq!(
        device["missing"],
        serde_json::json!(["Bridge address", "Api key"]),
        "only required blank fields should be named: {device}"
    );

    // And answering it clears the mark — otherwise the warning is permanent, and a warning
    // every device carries forever is one nobody reads.
    let filled = post(
        port,
        "/device/property",
        &format!(
            r#"{{"device":{},"name":"Bridge address","value":"10.0.0.7"}}"#,
            device["id"]
        ),
    );
    assert!(
        !filled.contains("\"error\""),
        "setting the property failed: {filled}"
    );

    // One down, and the required-but-blank one still outstanding — otherwise answering the
    // easy field would declare the device finished while the key it cannot work without is
    // still empty.
    let project: Value = serde_json::from_str(&get(port, "/project")).unwrap();
    assert_eq!(
        project["devices"][0]["missing"],
        serde_json::json!(["Api key"]),
        "the blank required key should still be outstanding: {project}"
    );

    let filled = post(
        port,
        "/device/property",
        &format!(
            r#"{{"device":{},"name":"Api key","value":"k-123"}}"#,
            device["id"]
        ),
    );
    assert!(
        !filled.contains("\"error\""),
        "setting the key failed: {filled}"
    );

    let project: Value = serde_json::from_str(&get(port, "/project")).unwrap();
    assert_eq!(
        project["devices"][0]["missing"],
        serde_json::json!([]),
        "filling both in should finish the device: {project}"
    );
}

const TWO_WAYS: &str = r#"
[driver]
id = "test.twoways"
name = "Two Ways In"
version = "1.0.0"
runtime = "builtin"

[[proxy]]
id = 1
type = "bridge"
primary = true

[[control]]
id = 1
kind = "tcp"
name = "Security protocol"
port = 12345

[[control]]
id = 2
kind = "mqtt"
name = "Pairing protocol"
port = 8883
"#;

/// Reports which way in it was told to use, because that is the whole test.
struct TwoWays;

impl DriverModule for TwoWays {
    fn on_command(
        &self,
        _inst: &mut Instance,
        _proxy: LocalId,
        _cmd: &str,
        _args: &Args,
    ) -> Vec<junod::driver::HostCall> {
        Vec::new()
    }

    fn discover(&self, driver_id: &str, state: &Value, input: &Args) -> (SetupStep, Value) {
        self.setup(driver_id, state, input)
    }

    fn setup(&self, _driver_id: &str, state: &Value, _input: &Args) -> (SetupStep, Value) {
        let chose = state.get("connection").and_then(Value::as_u64);
        (
            SetupStep::Instruct {
                title: match chose {
                    Some(c) => format!("connection {c}"),
                    None => "nothing was chosen".into(),
                },
                body: String::new(),
                continue_label: "Continue".into(),
            },
            Value::Null,
        )
    }
}

/// Browsing an existing device is the same conversation as pairing it was.
///
/// The answer is not asked for a second time — nobody is choosing anything, the device has been
/// reached one particular way for weeks — so it comes off the device. Without that, a Qolsys
/// panel paired as a touchscreen was browsed over the security protocol, and the flow went
/// looking for an SDDP announcement to list the devices behind a bridge already in the project.
#[test]
fn browsing_uses_the_connection_the_device_was_set_up_on() {
    let (port, rt) = serve();
    let device = {
        let mut held = rt.lock();
        held.load_driver(Manifest::parse(TWO_WAYS).unwrap(), Arc::new(TwoWays))
            .unwrap();
        let device = held.add_device("test.twoways", "Panel").unwrap();
        held.set_connection(device, 2).unwrap();
        device
    };

    let started = post(port, "/setup/start", &format!(r#"{{"device":{device}}}"#));
    let id = started
        .split("\"job\":\"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .unwrap_or_else(|| panic!("no job id in {started}"))
        .to_string();

    for _ in 0..200 {
        let job: Value = serde_json::from_str(&get(port, &format!("/job?id={id}"))).unwrap();
        if job["state"] == "done" {
            assert_eq!(
                job["detail"]["step"]["title"], "connection 2",
                "browsing should open on the connection the device is reached over: {job}"
            );
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("the flow never finished");
}

/// Which way in the installer chose reaches the driver even when the opening scan found nothing.
///
/// A driver that announces nothing seeds `Null`, and the answer used to be dropped on the floor
/// there — so a Qolsys panel being added as an IQ Remote, which announces nothing precisely
/// because it is the one that dials us, ran the security protocol's flow instead and reported
/// that no panel was advertising over SDDP.
#[test]
fn the_chosen_connection_survives_an_empty_scan() {
    let (port, rt) = serve();
    rt.lock()
        .load_driver(Manifest::parse(TWO_WAYS).unwrap(), Arc::new(TwoWays))
        .unwrap();

    let started = post(
        port,
        "/setup/start",
        r#"{"driver_id":"test.twoways","connection":2}"#,
    );
    let id = started
        .split("\"job\":\"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .unwrap_or_else(|| panic!("no job id in {started}"))
        .to_string();

    for _ in 0..200 {
        let job: Value = serde_json::from_str(&get(port, &format!("/job?id={id}"))).unwrap();
        if job["state"] == "done" {
            assert_eq!(
                job["detail"]["step"]["title"], "connection 2",
                "the flow should have opened on the connection that was chosen: {job}"
            );
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("the flow never finished");
}

/// Two controllers on a LAN must not claim one mDNS host record.
///
/// The instance name is conflict-resolved by the responder; the host record is not. When both
/// were `juno-core.local.`, the second controller's SRV pointed at the first controller's
/// address — so a phone that picked it reached nothing, or reached a different house.
#[test]
fn every_controller_publishes_its_own_host_record() {
    let one = junod::discovery::host_record(7420);
    let other = junod::discovery::host_record(7471);
    assert_ne!(one, other, "two controllers on one box collided: {one}");
    assert!(one.ends_with(".local."), "not an mDNS name: {one}");
    // Letters, digits, hyphens and the trailing dot. A label with an apostrophe or a space in it
    // is one a responder will refuse, and the machine this was written on is called "Joey's".
    assert!(
        one.trim_end_matches(".local.")
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'),
        "not a usable label: {one}"
    );
}
