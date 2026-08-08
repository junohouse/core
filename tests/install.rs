//! Installing a driver must not stop the house, or the person who asked.
//!
//! A registry fetch crosses the internet, and the download agent is patient by design — sixty
//! seconds for headers, five minutes for a body, because a package comes over somebody's home
//! broadband.
//!
//! Two separate things follow, and only the first is about locks. Holding the runtime for that
//! long is every room dark until it finishes. But *answering* for that long is a configurator
//! showing a spinner, a phone deciding the network is broken, and a retry starting a second
//! download into the same directory. So the request starts a job and answers with its id —
//! see `api::job`.
//!
//! Its own test binary because it points `JUNO_REGISTRY` at a server that never answers, and
//! that is process-global.

use driver_sdk::proxy::ProxyRegistry;
use junod::api;
use parking_lot::Mutex;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Accepts and then says nothing, the way a registry behind a stalled CDN does.
fn silent_registry() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a free port");
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let mut held = Vec::new();
        for stream in listener.incoming() {
            let Ok(mut sock) = stream else { continue };
            let mut buf = [0u8; 1024];
            let _ = sock.read(&mut buf);
            held.push(sock); // never answer
        }
    });
    port
}

fn serve() -> u16 {
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let rt = Arc::new(Mutex::new(
        junod::demo::house(ProxyRegistry::bundled().unwrap()).expect("a demo house"),
    ));
    std::thread::spawn(move || {
        let _ = api::serve_with(rt, &format!("127.0.0.1:{port}"), None);
    });
    for _ in 0..200 {
        if TcpStream::connect(("127.0.0.1", port)).is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    port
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
fn the_house_answers_while_a_driver_is_being_fetched() {
    let registry = silent_registry();
    // SAFETY: set before any server starts. Both tests here point at the same silent registry,
    // so they cannot disagree about it.
    unsafe { std::env::set_var("JUNO_REGISTRY", format!("http://127.0.0.1:{registry}")) };
    let port = serve();

    // Ask for a driver. The registry will never answer — but the *request* must, and quickly.
    let asked_for_install = Instant::now();
    let answer = post(
        port,
        "/discover/install",
        r#"{"driver_id":"roku.tv","channel":"stable"}"#,
    );
    let answered_in = asked_for_install.elapsed();

    assert!(
        answered_in < Duration::from_secs(2),
        "the install request took {answered_in:?} to answer — the person who asked is looking \
         at a spinner, and their retry is a second download into the same directory"
    );
    assert!(
        answer.contains("\"job\""),
        "an install should hand back something to watch: {answer}"
    );

    // Let the job get on to the socket it will never be answered on.
    std::thread::sleep(Duration::from_millis(500));

    // Meanwhile somebody presses a keypad. This is the whole test.
    let asked = Instant::now();
    let mut sock = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    write!(
        sock,
        "GET /health HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    sock.set_read_timeout(Some(Duration::from_secs(3))).ok();
    let mut answer = String::new();
    let _ = sock.read_to_string(&mut answer);
    let waited = asked.elapsed();

    assert!(
        answer.contains("\"ok\":true"),
        "the house stopped answering while a driver was downloading: {answer:?}"
    );
    assert!(
        waited < Duration::from_secs(1),
        "the house took {waited:?} to answer while a driver was downloading — every room is \
         waiting on somebody else's CDN"
    );

    // And the job is visibly still going, with something to show a person.
    let jobs = get(port, "/jobs");
    assert!(
        jobs.contains("\"running\"") && jobs.contains("roku.tv"),
        "a download in flight should be visible and say what it is doing: {jobs}"
    );
}

/// The case that turns a spinner into a corrupted install: somebody gave up waiting and
/// pressed the button again.
#[test]
fn asking_twice_does_not_start_a_second_download() {
    let registry = silent_registry();
    unsafe { std::env::set_var("JUNO_REGISTRY", format!("http://127.0.0.1:{registry}")) };
    let port = serve();

    let body = r#"{"driver_id":"roku.tv","channel":"stable"}"#;
    let first = post(port, "/discover/install", body);
    std::thread::sleep(Duration::from_millis(200));
    let again = post(port, "/discover/install", body);

    let id_of = |answer: &str| {
        answer
            .split("\"job\":\"")
            .nth(1)
            .and_then(|rest| rest.split('"').next())
            .map(str::to_string)
            .unwrap_or_else(|| panic!("no job id in {answer}"))
    };
    assert_eq!(
        id_of(&first),
        id_of(&again),
        "the second ask started its own download of the same package into the same directory"
    );
}
