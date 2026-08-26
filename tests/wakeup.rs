//! A driver asking to be woken up later.
//!
//! A driver has no clock. It runs when something happens to it and does not exist in between,
//! so anything measured in elapsed time — how long a keypad button has been down — is beyond
//! it. `HostCall::After` is the whole of the answer, and what these check is that it comes
//! back, comes back once, and comes back with what the driver asked to be told.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use driver_sdk::host::{Args, DriverModule, HostCall, Instance};
use driver_sdk::proxy::ProxyRegistry;
use driver_sdk::LocalId;
use junod::runtime::Runtime;

const SLEEPER: &str = r#"
[driver]
id = "test.sleeper"
name = "Sleeper (test)"
manufacturer = "Test"
version = "1.0.0"
runtime = "builtin"

[[proxy]]
id = 1
type = "switch"
primary = true
"#;

/// Asks for a wake-up when it binds, and counts what comes back.
struct Sleeper {
    ms: u32,
    woken: Arc<AtomicUsize>,
    note_seen: Arc<std::sync::Mutex<String>>,
}

impl DriverModule for Sleeper {
    fn on_bind(&self, _inst: &mut Instance) -> Vec<HostCall> {
        vec![HostCall::After { ms: self.ms, note: "held:2".into() }]
    }

    fn on_event(&self, _inst: &mut Instance, _control: LocalId, note: &str, args: &Args) -> Vec<HostCall> {
        if note == "timer" {
            self.woken.fetch_add(1, Ordering::SeqCst);
            if let Some(what) = args.get("note").and_then(|v| v.as_str()) {
                *self.note_seen.lock().expect("not poisoned") = what.to_string();
            }
        }
        Vec::new()
    }

    fn on_command(&self, _i: &mut Instance, _p: LocalId, _c: &str, _a: &Args) -> Vec<HostCall> {
        Vec::new()
    }
}

fn house(ms: u32) -> (Runtime, Arc<AtomicUsize>, Arc<std::sync::Mutex<String>>) {
    let mut rt = Runtime::new(ProxyRegistry::bundled().expect("bundled proxies load"));
    let woken = Arc::new(AtomicUsize::new(0));
    let note = Arc::new(std::sync::Mutex::new(String::new()));
    rt.load_driver(
        junod::driver::manifest::Manifest::parse(SLEEPER).expect("parses"),
        Arc::new(Sleeper { ms, woken: woken.clone(), note_seen: note.clone() }),
    )
    .expect("the sleeper loads");
    rt.add_device("test.sleeper", "Sleeper").expect("a device");
    (rt, woken, note)
}

/// Tick until it fires, the way the controller's own loop does, with a ceiling so a broken
/// implementation fails rather than hangs.
fn tick_until(rt: &mut Runtime, woken: &AtomicUsize, at_least: usize) -> bool {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    while std::time::Instant::now() < deadline {
        rt.tick_wakeups();
        if woken.load(Ordering::SeqCst) >= at_least {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    false
}

#[test]
fn a_driver_that_asks_to_be_woken_is_woken_once_and_told_which_clock() {
    let (mut rt, woken, note) = house(20);
    rt.bind_all().expect("binds");

    // Not before it is due. The whole point is elapsed time, so a wake-up that arrives
    // immediately is the same as no clock at all.
    rt.tick_wakeups();
    assert_eq!(woken.load(Ordering::SeqCst), 0, "woken before it was due");

    assert!(tick_until(&mut rt, &woken, 1), "never woken at all");
    assert_eq!(
        *note.lock().expect("not poisoned"),
        "held:2",
        "the driver's own note comes back to it, unread by core",
    );

    // And once. A wake-up that repeats is a driver that ramps for ever after one press.
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(300);
    while std::time::Instant::now() < deadline {
        rt.tick_wakeups();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(woken.load(Ordering::SeqCst), 1, "a wake-up must not repeat");
}

/// Asking again with the same note moves the one clock rather than starting a second, which is
/// what makes "restart the timer on every press" the natural thing to write instead of a leak.
#[test]
fn asking_again_with_the_same_note_moves_it_rather_than_queuing_another() {
    let (mut rt, woken, _) = house(20);
    rt.bind_all().expect("binds");
    // Bind again: the same driver asks for the same note a second time.
    rt.bind_all().expect("binds again");

    assert!(tick_until(&mut rt, &woken, 1), "never woken");
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(300);
    while std::time::Instant::now() < deadline {
        rt.tick_wakeups();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(woken.load(Ordering::SeqCst), 1, "two asks on one note is one wake-up");
}
