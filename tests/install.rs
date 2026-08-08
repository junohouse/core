//! Installing a driver must not stop the house.
//!
//! A registry fetch crosses the internet, and the download agent is patient by design — sixty
//! seconds for headers, five minutes for a body, because a package comes over somebody's home
//! broadband. Holding the runtime for that is every room dark until it finishes.
//!
//! Its own test binary because it points `JUNO_REGISTRY` at a server that never answers, and
//! that is process-global.

use driver_sdk::proxy::ProxyRegistry;
use junod::api;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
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

#[test]
fn the_house_answers_while_a_driver_is_being_fetched() {
    let registry = silent_registry();
    // SAFETY: single-threaded here, before the server starts, and this binary runs one test.
    unsafe { std::env::set_var("JUNO_REGISTRY", format!("http://127.0.0.1:{registry}")) };

    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let rt = Arc::new(Mutex::new(
        junod::demo::house(ProxyRegistry::bundled().unwrap()).expect("a demo house"),
    ));
    let serving = Arc::clone(&rt);
    std::thread::spawn(move || {
        let _ = api::serve_with(serving, &format!("127.0.0.1:{port}"), None);
    });
    for _ in 0..200 {
        if TcpStream::connect(("127.0.0.1", port)).is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }

    // Ask for a driver. The registry will never answer, so this request is going to sit there.
    std::thread::spawn(move || {
        let mut sock = TcpStream::connect(("127.0.0.1", port)).expect("connect");
        let body = r#"{"driver_id":"roku.tv","channel":"stable"}"#;
        let _ = write!(
            sock,
            "POST /discover/install HTTP/1.1\r\nHost: x\r\nContent-Type: application/json\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let mut out = String::new();
        let _ = sock.read_to_string(&mut out);
    });

    // Let it get past the routing and on to the socket.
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
}
