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

    let mut io = junod::transport::Io::new();
    io.pump(&mut rt);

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
