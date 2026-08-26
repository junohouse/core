//! What actually goes on the wire when a driver's reply asks for more.
//!
//! A driver answering `http_response` with another request is the normal shape of every
//! two-step protocol — a Roku returning an app list you then fetch icons for, a receiver
//! echoing status you follow up on. What matters is that asking once results in one request.

use driver_sdk::proxy::ProxyRegistry;
use junod::driver::manifest::{LocalId, Manifest};
use junod::driver::{Args, DriverModule, HostCall, Instance};
use junod::runtime::Runtime;
use parking_lot::Mutex;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Arc;

const CHAINER: &str = r#"
[driver]
id = "test.chainer"
name = "Chainer"
version = "1.0.0"
runtime = "builtin"

[[proxy]]
id = 1
type = "light"
primary = true
"#;

/// Asks for `/first` when told to turn on, and for `/second` when the answer arrives. Nothing
/// exotic: this is what a two-step device driver looks like.
struct Chainer {
    port: u16,
    /// How many follow-ups it will ask for before going quiet. One, for the test about what it
    /// means to ask for one thing — which would otherwise be measuring the engine's round limit
    /// instead. `usize::MAX` is a driver stuck in a loop, which is the other test.
    most: usize,
    asked: std::sync::atomic::AtomicUsize,
}

impl DriverModule for Chainer {
    fn on_command(
        &self,
        _inst: &mut Instance,
        _proxy: LocalId,
        _cmd: &str,
        _args: &Args,
    ) -> Vec<HostCall> {
        vec![HostCall::Http(junod::driver::host::HttpRequest {
            method: "GET".into(),
            url: format!("http://127.0.0.1:{}/first", self.port),
            headers: Vec::new(),
            body: None,
            ..Default::default()
        })]
    }

    fn on_event(
        &self,
        _inst: &mut Instance,
        _control: LocalId,
        note: &str,
        _args: &Args,
    ) -> Vec<HostCall> {
        if note != "http_response" {
            return Vec::new();
        }
        if self.asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst) >= self.most {
            return Vec::new();
        }
        vec![HostCall::Http(junod::driver::host::HttpRequest {
            method: "GET".into(),
            url: format!("http://127.0.0.1:{}/second", self.port),
            headers: Vec::new(),
            body: None,
            ..Default::default()
        })]
    }
}

/// Counts what it is asked for, answering everything with an empty JSON body.
fn counting_server() -> (u16, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a free port");
    let port = listener.local_addr().unwrap().port();
    let seen: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&seen);

    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut sock) = stream else { continue };
            let log = Arc::clone(&log);
            std::thread::spawn(move || {
                let mut buf = [0u8; 1024];
                let Ok(n) = sock.read(&mut buf) else { return };
                let head = String::from_utf8_lossy(&buf[..n]);
                if let Some(path) = head.split_whitespace().nth(1) {
                    log.lock().push(path.to_string());
                }
                let body = "{}";
                let _ = sock.write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
                         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                    .as_bytes(),
                );
            });
        }
    });
    (port, seen)
}

#[test]
fn a_reply_that_asks_for_more_asks_once() {
    let (port, seen) = counting_server();

    let mut rt = Runtime::new(ProxyRegistry::bundled().unwrap());
    rt.load_driver(
        Manifest::parse(CHAINER).unwrap(),
        Arc::new(Chainer {
            port,
            most: 1,
            asked: std::sync::atomic::AtomicUsize::new(0),
        }),
    )
    .unwrap();
    let device = rt.add_device("test.chainer", "Chainer").unwrap();
    let binding = rt.project.binding_of(device, 1).unwrap();

    rt.command(binding, "on", &Args::new()).expect("dispatched");

    // Through the real pump, locks and all, because what is under test is what reaches a
    // socket rather than what a function returns.
    let rt = Mutex::new(rt);
    let io = Mutex::new(junod::transport::Io::new());
    junod::transport::pump(&rt, &io);

    // Give the server threads a moment to record everything that reached them.
    std::thread::sleep(std::time::Duration::from_millis(300));
    let asked = seen.lock().clone();

    let firsts = asked.iter().filter(|p| p.as_str() == "/first").count();
    let seconds = asked.iter().filter(|p| p.as_str() == "/second").count();

    assert_eq!(firsts, 1, "the command's own request, once: {asked:?}");
    assert_eq!(
        seconds, 1,
        "the driver asked for one follow-up, so one must go on the wire — more means the same \
         event is executed both from the returned list and from the outbox it was also put \
         in: {asked:?}"
    );
}

/// A device that answers slowly must cost its own room and nobody else's.
///
/// These are the properties the three-phase pump exists for, and neither is visible by reading
/// the code: what matters is whether the runtime lock is reachable while a socket is open, and
/// whether requests to different devices overlap. Both are measured against the clock.
mod freeze {
    use super::*;
    use std::time::{Duration, Instant};

    /// Accepts, then holds the connection open saying nothing, until the client's read timeout
    /// gives up. Exactly what an unplugged bridge on a live IP looks like.
    fn silent_server() -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a free port");
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let mut held = Vec::new();
            for stream in listener.incoming() {
                let Ok(mut sock) = stream else { continue };
                let mut buf = [0u8; 1024];
                let _ = sock.read(&mut buf);
                held.push(sock); // never answer, never close
            }
        });
        port
    }

    /// Answers after a delay, so overlapping requests are visible in the wall clock.
    fn slow_server(delay: Duration) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a free port");
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut sock) = stream else { continue };
                std::thread::spawn(move || {
                    let mut buf = [0u8; 1024];
                    let _ = sock.read(&mut buf);
                    std::thread::sleep(delay);
                    let _ = sock.write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
                          Content-Length: 2\r\nConnection: close\r\n\r\n{}",
                    );
                });
            }
        });
        port
    }

    fn house_pointing_at(port: u16, devices: usize) -> Runtime {
        let mut rt = Runtime::new(ProxyRegistry::bundled().unwrap());
        rt.load_driver(
            Manifest::parse(CHAINER).unwrap(),
            Arc::new(Chainer {
                port,
                most: 0, // no follow-ups; one request each
                asked: std::sync::atomic::AtomicUsize::new(0),
            }),
        )
        .unwrap();
        for n in 0..devices {
            let device = rt
                .add_device("test.chainer", &format!("Device {n}"))
                .unwrap();
            let binding = rt.project.binding_of(device, 1).unwrap();
            rt.command(binding, "on", &Args::new()).expect("dispatched");
        }
        rt
    }

    #[test]
    fn the_house_is_still_reachable_while_a_device_is_timing_out() {
        let rt = Arc::new(Mutex::new(house_pointing_at(silent_server(), 1)));
        let io = Arc::new(Mutex::new(junod::transport::Io::new()));

        let (bg_rt, bg_io) = (Arc::clone(&rt), Arc::clone(&io));
        // Deliberately not joined: it will sit on the read timeout for several seconds, and
        // the point of the test is that nothing else has to wait for it.
        std::thread::spawn(move || junod::transport::pump(&bg_rt, &bg_io));

        // Let it get past the take phase and on to the socket.
        std::thread::sleep(Duration::from_millis(250));

        let asked_at = Instant::now();
        let held = rt.lock();
        let waited = asked_at.elapsed();
        drop(held);

        assert!(
            waited < Duration::from_secs(1),
            "the runtime was held for {waited:?} while one device timed out — that is every \
             other room frozen too"
        );
    }

    #[test]
    fn requests_to_different_devices_overlap() {
        let delay = Duration::from_millis(400);
        let rt = Mutex::new(house_pointing_at(slow_server(delay), 4));
        let io = Mutex::new(junod::transport::Io::new());

        let started = Instant::now();
        junod::transport::pump(&rt, &io);
        let took = started.elapsed();

        assert!(
            took < delay * 3,
            "four devices at {delay:?} each took {took:?} — serial, so one slow device is \
             still paying for all of them"
        );
    }
}

/// A driver that answers its own answers forever gets cut off — and the cut has to be *said*.
///
/// The bound itself was never in doubt; `MAX_ROUNDS` has always been there. What was wrong is
/// that reaching it looked, from every angle outside this function, exactly like finishing:
/// `pump` returned an empty problem list and the requests still queued were simply dropped. A
/// device that was never told anything, reported as success.
#[test]
fn a_driver_that_never_stops_is_cut_off_out_loud() {
    let (port, _seen) = counting_server();

    let mut rt = Runtime::new(ProxyRegistry::bundled().unwrap());
    rt.load_driver(
        Manifest::parse(CHAINER).unwrap(),
        Arc::new(Chainer {
            port,
            most: usize::MAX,
            asked: std::sync::atomic::AtomicUsize::new(0),
        }),
    )
    .unwrap();
    let device = rt.add_device("test.chainer", "Chainer").unwrap();
    let binding = rt.project.binding_of(device, 1).unwrap();
    rt.command(binding, "on", &Args::new()).expect("dispatched");

    let rt = Mutex::new(rt);
    let io = Mutex::new(junod::transport::Io::new());
    let problems = junod::transport::pump(&rt, &io);

    assert!(
        problems.iter().any(|p| p.what.contains("gave up after")),
        "the pump abandoned queued requests and said nothing about it: {problems:?}"
    );
    assert!(
        rt.lock().outbox_len() > 0,
        "this test is only meaningful if there was in fact work left over"
    );
}

/// A backlog is not a looping driver, and must not be reported as one.
///
/// `outbox_len() > 0` after `MAX_ROUNDS` is true for two quite different reasons: a driver
/// answering its own replies for ever, and an outbox that simply held more independent work
/// than four rounds could drain. The warning used to assert the first about both — driving one
/// binding with a few hundred rapid commands produced a screenful of lines blaming a driver
/// that had done nothing but answer once and stop.
///
/// The distinguishing fact is whether the *last* round's replies queued anything. Here they
/// cannot: `most: 0` means this driver follows up exactly never, so everything still queued at
/// the end was queued before the pump ever ran.
#[test]
fn a_backlog_is_reported_as_load_rather_than_as_a_looping_driver() {
    let (port, _seen) = counting_server();

    let mut rt = Runtime::new(ProxyRegistry::bundled().unwrap());
    rt.load_driver(
        Manifest::parse(CHAINER).unwrap(),
        Arc::new(Chainer {
            port,
            // Never follows up. Whatever is left over is the queue, not the driver.
            most: 0,
            asked: std::sync::atomic::AtomicUsize::new(0),
        }),
    )
    .unwrap();
    let device = rt.add_device("test.chainer", "Chainer").unwrap();
    let binding = rt.project.binding_of(device, 1).unwrap();
    // More commands than there are rounds to drain them, each queuing one request.
    for _ in 0..(MAX_ROUNDS_FOR_TEST + 3) {
        rt.command(binding, "on", &Args::new()).expect("dispatched");
    }

    let rt = Mutex::new(rt);
    let io = Mutex::new(junod::transport::Io::new());
    let problems = junod::transport::pump(&rt, &io);

    assert!(
        !problems.iter().any(|p| p.what.contains("answering its own replies")),
        "a plain backlog was blamed on the driver: {problems:?}"
    );
}

/// `MAX_ROUNDS` is private to the transport. Four here is the same four, and a change to one
/// without the other only makes this test queue more work than it needs to.
const MAX_ROUNDS_FOR_TEST: usize = 4;

/// A line about a device belongs to that device's driver.
///
/// Every transport failure used to be recorded with no device and no driver, with the id
/// printed into the sentence — "transport: device 61: TLS handshake failed". A number in a
/// string cannot be filtered on, so the Logs page filed all of them in a system pile and a
/// device's own Logs tab showed nothing about the one thing that had gone wrong with it.
#[test]
fn a_transport_problem_is_filed_under_the_device_s_driver() {
    junod::log::init();

    // A port with nothing behind it: the request fails, which is the problem being reported.
    let dead = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = dead.local_addr().unwrap().port();
    drop(dead);

    let mut rt = Runtime::new(ProxyRegistry::bundled().unwrap());
    rt.load_driver(
        Manifest::parse(CHAINER).unwrap(),
        Arc::new(Chainer {
            port,
            most: 0,
            asked: std::sync::atomic::AtomicUsize::new(0),
        }),
    )
    .unwrap();
    let device = rt.add_device("test.chainer", "Chainer").unwrap();
    let binding = rt.project.binding_of(device, 1).unwrap();
    rt.command(binding, "on", &Args::new()).expect("dispatched");

    let rt = Mutex::new(rt);
    let io = Mutex::new(junod::transport::Io::new());
    let problems = junod::transport::pump(&rt, &io);

    let mine = problems
        .iter()
        .find(|p| p.device == Some(device))
        .unwrap_or_else(|| panic!("no problem carried the device it was about: {problems:?}"));
    assert!(
        !mine.what.contains(&format!("device {device}")),
        "the device travels beside the sentence, not inside it: {:?}",
        mine.what
    );

    // What the API does with it — see `report_transport`.
    rt.lock()
        .record_log(mine.device, "warn", format!("transport: {}", mine.what));

    let newest = junod::log::recent(1);
    assert_eq!(
        newest[0].driver.as_deref(),
        Some("test.chainer"),
        "a transport failure should name the driver it happened to: {newest:?}"
    );
    assert_eq!(newest[0].device, Some(device));
}

/// A request that fails at the transport reaches the driver, rather than only the log.
///
/// This used to be a silent hole. A connection reset, a refused port, a lost route: the driver
/// was told nothing at all, so anything tracking a request in flight went on waiting for a
/// reply that would never arrive. `tapo`'s KLAP session is the case that showed it — a reset
/// left the session marked live and the command stranded until the next poll happened to clear
/// it, which is why a dimmer that failed came back exactly one poll interval later and never
/// sooner.
///
/// `SetupStep::Fetch` already worked this way ("a failed request is data, not a crash"); the
/// runtime path simply never agreed with it.
#[test]
fn a_request_that_could_not_be_made_is_reported_to_the_driver() {
    /// Answers its command with a request to a port nothing is listening on, and records what
    /// it is told about the attempt.
    struct Doomed {
        port: u16,
        heard: Arc<Mutex<Vec<(u64, String)>>>,
    }

    impl DriverModule for Doomed {
        fn on_command(
            &self,
            _inst: &mut Instance,
            _proxy: LocalId,
            _cmd: &str,
            _args: &Args,
        ) -> Vec<HostCall> {
            vec![HostCall::Http(junod::driver::host::HttpRequest {
                method: "GET".into(),
                url: format!("http://127.0.0.1:{}/gone", self.port),
                headers: Vec::new(),
                body: None,
                ..Default::default()
            })]
        }

        fn on_event(
            &self,
            _inst: &mut Instance,
            _control: LocalId,
            note: &str,
            args: &Args,
        ) -> Vec<HostCall> {
            if note == "http_response" {
                self.heard.lock().push((
                    args.get("status").and_then(|v| v.as_u64()).unwrap_or(999),
                    args.get("url")
                        .and_then(|v| v.as_str())
                        .unwrap_or_default()
                        .to_string(),
                ));
            }
            Vec::new()
        }
    }

    // A port that was bound and then released, so connecting to it is refused rather than
    // hanging on a firewall somewhere.
    let dead = TcpListener::bind("127.0.0.1:0").expect("a free port");
    let port = dead.local_addr().unwrap().port();
    drop(dead);

    let heard: Arc<Mutex<Vec<(u64, String)>>> = Arc::new(Mutex::new(Vec::new()));
    let mut rt = Runtime::new(ProxyRegistry::bundled().unwrap());
    rt.load_driver(
        Manifest::parse(CHAINER).unwrap(),
        Arc::new(Doomed {
            port,
            heard: Arc::clone(&heard),
        }),
    )
    .unwrap();
    let device = rt.add_device("test.chainer", "Chainer").unwrap();
    let binding = rt.project.binding_of(device, 1).unwrap();
    rt.command(binding, "on", &Args::new()).expect("dispatched");

    let rt = Mutex::new(rt);
    let io = Mutex::new(junod::transport::Io::new());
    let problems = junod::transport::pump(&rt, &io);

    let told = heard.lock().clone();
    assert_eq!(told.len(), 1, "the driver has to be told exactly once: {told:?}");
    assert_eq!(told[0].0, 0, "status 0 is `it never got there`, not an answer");
    assert!(told[0].1.ends_with("/gone"), "and which request it was: {:?}", told[0].1);

    // Still a problem in the log — being told is in addition to that, not instead of it.
    assert_eq!(problems.len(), 1, "{problems:?}");
    // And the address appears once. It used to be named by every layer that touched the error
    // on the way up, so one failure read as the same URL three times over.
    let complaint = format!("{:?}", problems[0]);
    assert_eq!(
        complaint.matches(&format!("127.0.0.1:{port}")).count(),
        1,
        "the address should be named once: {complaint}"
    );
}
