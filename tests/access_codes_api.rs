//! The People-page credential API never turns Core's database into a PIN-reading endpoint.

use driver_sdk::proxy::ProxyRegistry;
use junod::api;
use junod::house::store::Store;
use junod::runtime::Runtime;
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;

fn start(store: Arc<Mutex<Store>>) -> u16 {
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let rt = Arc::new(Mutex::new(Runtime::new(ProxyRegistry::bundled().unwrap())));
    std::thread::spawn(move || {
        let _ = api::serve_with(rt, &format!("127.0.0.1:{port}"), Some(store));
    });
    for _ in 0..100 {
        if TcpStream::connect(("127.0.0.1", port)).is_ok() {
            return port;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    panic!("core never listened on {port}");
}

fn request(port: u16, method: &str, path: &str, body: Value) -> Value {
    let payload = (method == "POST")
        .then(|| body.to_string())
        .unwrap_or_default();
    let mut socket = TcpStream::connect(("127.0.0.1", port)).unwrap();
    write!(
        socket,
        "{method} {path} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{payload}",
        payload.len()
    )
    .unwrap();
    let mut response = String::new();
    socket.read_to_string(&mut response).unwrap();
    let (_, body) = response.split_once("\r\n\r\n").unwrap();
    serde_json::from_str(body).unwrap()
}

#[test]
fn a_pin_is_write_only_and_a_generated_value_is_returned_once() {
    let store = Arc::new(Mutex::new(Store::memory().unwrap()));
    let person = junod::site::people::add(&store.lock(), "Sam", "", "owner").unwrap();
    let port = start(Arc::clone(&store));

    let manual = request(
        port,
        "POST",
        "/access-codes",
        json!({
            "person": person.id, "label": "Alarm", "code": "8472", "digits": 4,
            "kind": "permanent"
        }),
    );
    assert_eq!(manual["ok"], true, "{manual}");
    assert_eq!(manual["generated_code"], Value::Null);
    assert!(!manual.to_string().contains("8472"));

    let generated = request(
        port,
        "POST",
        "/access-codes",
        json!({
            "person": person.id, "label": "Guest", "code": "", "digits": 6,
            "kind": "temporary", "valid_until": junod::house::automation::unix_now() + 3600
        }),
    );
    let secret = generated["generated_code"].as_str().unwrap().to_string();
    assert_eq!(secret.len(), 6);

    let listed = request(port, "GET", "/access-codes", Value::Null);
    assert_eq!(listed["codes"].as_array().unwrap().len(), 2);
    assert!(!listed.to_string().contains("8472"));
    assert!(!listed.to_string().contains(&secret));
    assert!(
        listed["codes"]
            .as_array()
            .unwrap()
            .iter()
            .all(|code| code.get("code").is_none())
    );
}
