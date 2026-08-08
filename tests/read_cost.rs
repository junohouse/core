//! What a wall panel costs the house.
//!
//! Every poll of `/project` takes the runtime lock and renders the whole house to JSON. That
//! is derived state being recomputed on the data plane — the exact shape §0 says belongs on
//! the control plane — and it scales with panels × poll rate, not with anything happening.
//!
//! Measured against `/health`, which takes the same lock and renders nothing, so the
//! difference is the rendering rather than the plumbing.

use driver_sdk::proxy::ProxyRegistry;
use junod::api;
use parking_lot::Mutex;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::time::Instant;

fn start() -> u16 {
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let rt = junod::demo::house(ProxyRegistry::bundled().unwrap()).expect("a demo house");
    let rt = Arc::new(Mutex::new(rt));
    std::thread::spawn(move || {
        let _ = api::serve_with(rt, &format!("127.0.0.1:{port}"), None);
    });
    for _ in 0..200 {
        if TcpStream::connect(("127.0.0.1", port)).is_ok() {
            return port;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("core never came up");
}

fn get(port: u16, path: &str) -> usize {
    let mut sock = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    write!(
        sock,
        "GET {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let mut body = String::new();
    sock.read_to_string(&mut body).unwrap();
    body.len()
}

#[test]
fn what_a_poll_costs() {
    let port = start();
    const N: u32 = 60;

    // Warm both paths so neither pays for a first-touch allocation.
    let bytes = get(port, "/project");
    get(port, "/health");

    let t = Instant::now();
    for _ in 0..N {
        get(port, "/health");
    }
    let health = t.elapsed() / N;

    let t = Instant::now();
    for _ in 0..N {
        get(port, "/project");
    }
    let project = t.elapsed() / N;

    println!(
        "/health {health:?}   /project {project:?} ({bytes} bytes)   rendering ≈ {:?}",
        project.saturating_sub(health)
    );
    println!(
        "  twenty panels at 1 Hz would spend ≈ {:?} of every second rendering",
        (project.saturating_sub(health)) * 20
    );
}

/// The half that matters more than the speed: a cached answer that never changes is worse
/// than a slow one. These go through the socket, because what is under test is what a wall
/// panel would actually be shown.
mod freshness {
    use super::*;
    use serde_json::json;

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
        out
    }

    fn body_of(port: u16, path: &str) -> String {
        let mut sock = TcpStream::connect(("127.0.0.1", port)).expect("connect");
        write!(
            sock,
            "GET {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        let mut out = String::new();
        sock.read_to_string(&mut out).unwrap();
        out.split_once("\r\n\r\n")
            .map(|(_, b)| b.to_string())
            .unwrap_or(out)
    }

    #[test]
    fn turning_something_on_is_visible_on_the_next_poll() {
        let port = start();

        // Warm the cache, then find a light that is off.
        let before = body_of(port, "/project");
        assert!(before.contains("\"off\""), "something should start off");

        let said = post(
            port,
            "/call",
            &json!({
                "name": "room_command",
                "arguments": { "room": "Living Room", "command": "all_lights_on" },
                "room": "Living Room"
            })
            .to_string(),
        );
        assert!(
            !said.contains("\"error\""),
            "the command was refused, so this would be testing nothing: {said}"
        );

        // No sleep: a cached render must be dropped by the change itself, not time out.
        let after = body_of(port, "/project");
        assert_ne!(
            before, after,
            "the house changed and the view did not — a cache that outlives its answer is \
             worse than no cache"
        );
    }

    /// The property the cache exists for: cost stops scaling with how many people are looking.
    #[test]
    fn a_crowd_of_panels_costs_what_one_does() {
        let port = start();
        get(port, "/project");

        let one = {
            let t = Instant::now();
            for _ in 0..40 {
                get(port, "/project");
            }
            t.elapsed() / 40
        };
        let health = {
            let t = Instant::now();
            for _ in 0..40 {
                get(port, "/health");
            }
            t.elapsed() / 40
        };

        // Rendering the whole house should now cost about what rendering `{"ok":true}` does.
        assert!(
            one < health * 4,
            "a poll of /project cost {one:?} against {health:?} for /health — the render is \
             still being redone per asker"
        );
    }
}
