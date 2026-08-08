//! What actually goes on the wire when a driver's reply asks for more.
//!
//! A driver answering `http_response` with another request is the normal shape of every
//! two-step protocol — a Roku returning an app list you then fetch icons for, a receiver
//! echoing status you follow up on. What matters is that asking once results in one request.

use driver_sdk::proxy::ProxyRegistry;
use junod::driver::manifest::{LocalId, Manifest};
use junod::driver::{Args, DriverModule, HostCall, Instance};
use junod::runtime::Runtime;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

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
    /// Asks for the follow-up exactly once. A driver that chained forever would be bounded by
    /// the engine's own round limit, and this test would be measuring that limit instead of
    /// what it means to ask for one thing.
    asked: std::sync::atomic::AtomicBool,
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
        if self.asked.swap(true, std::sync::atomic::Ordering::SeqCst) {
            return Vec::new();
        }
        vec![HostCall::Http(junod::driver::host::HttpRequest {
            method: "GET".into(),
            url: format!("http://127.0.0.1:{}/second", self.port),
            headers: Vec::new(),
            body: None,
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
                    log.lock().unwrap().push(path.to_string());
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
            asked: std::sync::atomic::AtomicBool::new(false),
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
    let asked = seen.lock().unwrap().clone();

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
                asked: std::sync::atomic::AtomicBool::new(true), // no follow-ups; one request each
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
        let held = rt.lock().unwrap();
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
