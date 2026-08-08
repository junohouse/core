//! Telling a screen that something happened, without it having to ask.
//!
//! Polling a rendered view is cheap now, but a wall panel should show a light coming on faster
//! than somebody can look up at it, and a poll interval is a latency floor you cannot get under
//! without paying for it constantly. `/events` is the other half: the screen is told, and
//! re-reads a view that costs almost nothing.
//!
//! What matters here is latency and liveness, so these are measured against the clock.

use driver_sdk::proxy::ProxyRegistry;
use junod::api;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn start() -> (u16, Arc<Mutex<junod::runtime::Runtime>>) {
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let rt = junod::demo::house(ProxyRegistry::bundled().unwrap()).expect("a demo house");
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

/// Opens the stream and returns a reader positioned after the headers.
fn subscribe(port: u16) -> BufReader<TcpStream> {
    let sock = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    let mut writer = sock.try_clone().unwrap();
    write!(
        writer,
        "GET /events HTTP/1.1\r\nHost: x\r\nAccept: text/event-stream\r\n\r\n"
    )
    .unwrap();
    let mut reader = BufReader::new(sock);
    let mut line = String::new();
    loop {
        line.clear();
        reader.read_line(&mut line).expect("headers");
        if line == "\r\n" {
            return reader;
        }
        assert!(!line.is_empty(), "the stream closed before it opened");
    }
}

/// Next `data:` line, or `None` if nothing arrives in time.
fn next_event(reader: &mut BufReader<TcpStream>, within: Duration) -> Option<String> {
    reader
        .get_ref()
        .set_read_timeout(Some(within))
        .expect("timeout");
    let mut line = String::new();
    loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) | Err(_) => return None,
            Ok(_) => {
                if let Some(rest) = line.strip_prefix("data: ") {
                    return Some(rest.trim().to_string());
                }
            }
        }
    }
}

#[test]
fn a_screen_is_told_where_the_house_is_the_moment_it_connects() {
    let (port, _rt) = start();
    let mut events = subscribe(port);
    let first = next_event(&mut events, Duration::from_secs(2))
        .expect("a newly connected screen must be told the current revision, not left waiting");
    assert!(
        first.contains("\"revision\""),
        "expected a revision, got {first}"
    );
}

#[test]
fn a_change_reaches_a_screen_without_it_asking() {
    let (port, rt) = start();
    let mut events = subscribe(port);
    next_event(&mut events, Duration::from_secs(2)).expect("the opening revision");

    // Something happens in the house, by a route that is not this connection.
    let binding = rt.lock().unwrap().project.bindings.first().unwrap().id;
    let changed_at = Instant::now();
    rt.lock()
        .unwrap()
        .command(binding, "on", &Default::default())
        .expect("a light turns on");

    let told = next_event(&mut events, Duration::from_secs(2))
        .expect("the change never reached the screen");
    let latency = changed_at.elapsed();

    assert!(told.contains("\"revision\""), "expected a revision: {told}");
    assert!(
        latency < Duration::from_millis(400),
        "a screen heard about it {latency:?} later — a person would see the delay"
    );
}

#[test]
fn a_quiet_house_says_nothing() {
    let (port, _rt) = start();
    let mut events = subscribe(port);
    next_event(&mut events, Duration::from_secs(2)).expect("the opening revision");

    // No change, so no `data:` line — a stream that chattered would defeat the point of not
    // polling, and would wake a phone's radio for nothing.
    assert!(
        next_event(&mut events, Duration::from_millis(600)).is_none(),
        "the stream sent an event with nothing to report"
    );
}

#[test]
fn the_house_is_not_held_hostage_by_a_listening_screen() {
    let (port, rt) = start();
    let _events = subscribe(port);
    std::thread::sleep(Duration::from_millis(150));

    // A held stream reads a counter, briefly. It must not be sitting on the runtime.
    let asked = Instant::now();
    let held = rt.lock().unwrap();
    let waited = asked.elapsed();
    drop(held);
    assert!(
        waited < Duration::from_millis(100),
        "an open stream held the runtime for {waited:?}"
    );

    // And the ordinary API still answers while it is open.
    let mut sock = TcpStream::connect(("127.0.0.1", port)).unwrap();
    write!(
        sock,
        "GET /health HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let mut out = String::new();
    sock.read_to_string(&mut out).unwrap();
    assert!(
        out.contains("\"ok\":true"),
        "the API stopped answering: {out}"
    );
}
