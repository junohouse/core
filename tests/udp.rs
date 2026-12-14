//! UDP, against a socket.
//!
//! A `kind = "udp"` connection: a `Tx` goes out as one datagram to `Address:port`, the reply
//! comes back as `rx { data }`, and so does a datagram the device sends unasked — to the same
//! source port, since that is where it answers. A local echo stand-in plays the device.

use driver_sdk::proxy::ProxyRegistry;
use junod::driver::manifest::{LocalId, Manifest};
use junod::driver::{Args, DriverModule, HostCall, Instance};
use junod::runtime::Runtime;
use parking_lot::Mutex;
use serde_json::json;
use std::net::UdpSocket;
use std::sync::Arc;
use std::time::Duration;

const MANIFEST: &str = r#"
[driver]
id = "test.udp"
name = "UDP Amp"
manufacturer = "Test"
version = "1.0.0"
runtime = "builtin"

[[proxy]]
id = 1
type = "light"
primary = true

[[control]]
id = 1
kind = "udp"
name = "Control port"
port = 0

[[property]]
name = "Address"
type = "string"
"#;

/// Sends one command line when bound, and remembers every `rx` it is given.
struct Amp {
    heard: Arc<Mutex<Vec<String>>>,
}

impl DriverModule for Amp {
    fn on_bind(&self, _inst: &mut Instance) -> Vec<HostCall> {
        vec![HostCall::Tx {
            control: 0,
            data: b"0s0001 c4.amp.out 01 02\r\n".to_vec(),
        }]
    }

    fn on_command(&self, _: &mut Instance, _: LocalId, _: &str, _: &Args) -> Vec<HostCall> {
        Vec::new()
    }

    fn on_event(&self, _: &mut Instance, _: LocalId, note: &str, args: &Args) -> Vec<HostCall> {
        if note == "rx"
            && let Some(data) = args.get("data").and_then(|d| d.as_str())
        {
            self.heard.lock().push(data.to_string());
        }
        Vec::new()
    }
}

#[test]
fn a_datagram_goes_out_and_what_comes_back_is_heard() {
    // The device: answers each datagram to its source port, then speaks once more unasked.
    let device = UdpSocket::bind("127.0.0.1:0").unwrap();
    let port = device.local_addr().unwrap().port();
    let got: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&got);
    std::thread::spawn(move || {
        let mut buf = [0u8; 1500];
        let (n, from) = device.recv_from(&mut buf).unwrap();
        seen.lock()
            .push(String::from_utf8_lossy(&buf[..n]).into_owned());
        device.send_to(b"0r0001 000\r\n", from).unwrap();
        std::thread::sleep(Duration::from_millis(400));
        device.send_to(b"c4.amp.status 01\r\n", from).unwrap();
    });

    let heard: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let mut rt = Runtime::new(ProxyRegistry::bundled().unwrap());
    let manifest = Manifest::parse(&MANIFEST.replace("port = 0", &format!("port = {port}")))
        .expect("manifest parses");
    rt.load_driver(
        manifest,
        Arc::new(Amp {
            heard: Arc::clone(&heard),
        }),
    )
    .expect("loads");
    let amp = rt.add_device("test.udp", "Amp").expect("adds");
    rt.set_property(amp, "Address", json!("127.0.0.1"));
    rt.bind_device(amp).expect("binds");

    let rt = Mutex::new(rt);
    let io = Mutex::new(junod::transport::Io::new());
    for _ in 0..100 {
        junod::transport::pump(&rt, &io);
        junod::transport::listen(&rt, &io);
        if heard.lock().len() >= 2 {
            break;
        }
        std::thread::sleep(Duration::from_millis(30));
    }

    assert_eq!(
        got.lock().as_slice(),
        ["0s0001 c4.amp.out 01 02\r\n"],
        "one datagram, exactly what the driver wrote"
    );
    let heard = heard.lock().clone();
    assert!(
        heard.iter().any(|d| d.contains("0r0001 000")),
        "the reply comes back as rx: {heard:?}"
    );
    assert!(
        heard.iter().any(|d| d.contains("c4.amp.status 01")),
        "and so does what the device says unasked, on the same socket: {heard:?}"
    );
}
