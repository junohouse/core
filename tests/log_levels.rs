//! How loud each driver is allowed to be.
//!
//! A driver says a great deal about itself and most of it is worth nothing until something is
//! wrong. The level it is held to is therefore a setting rather than a property of the build —
//! and the thing that has to hold is that turning one driver down does not turn down another,
//! and never turns down the controller's own account of the same device.

use driver_sdk::proxy::ProxyRegistry;
use junod::driver::{Args, DriverModule, HostCall, Instance};
use junod::runtime::Runtime;
use std::sync::Arc;

/// Declares a level, so it can be adjusted.
const CHATTY: &str = r#"
[driver]
id = "test.chatty"
name = "Chatty Light (test)"
manufacturer = "Test"
version = "1.0.0"
runtime = "builtin"
log_level = "warn"

[[proxy]]
id = 1
type = "light"
primary = true
capabilities = { dimmer = false }
"#;

/// Declares nothing, so it sits at `info` and is left alone.
const SILENT: &str = r#"
[driver]
id = "test.silent"
name = "Silent Light (test)"
manufacturer = "Test"
version = "1.0.0"
runtime = "builtin"

[[proxy]]
id = 1
type = "light"
primary = true
capabilities = { dimmer = false }
"#;

/// A light that says one thing at each level whenever it is switched.
struct Talker;

impl DriverModule for Talker {
    fn on_command(
        &self,
        _inst: &mut Instance,
        _proxy: u32,
        cmd: &str,
        _args: &Args,
    ) -> Vec<HostCall> {
        vec![
            HostCall::Log {
                level: "warn".into(),
                msg: format!("warn about {cmd}"),
            },
            HostCall::Log {
                level: "info".into(),
                msg: format!("narrate {cmd}"),
            },
            HostCall::Log {
                level: "debug".into(),
                msg: format!("wire for {cmd}"),
            },
        ]
    }
}

fn rt() -> (Runtime, u32, u32) {
    let mut rt = Runtime::new(ProxyRegistry::bundled().expect("bundled proxies parse"));
    for source in [CHATTY, SILENT] {
        let manifest = junod::driver::manifest::Manifest::parse(source).expect("parses");
        rt.load_driver(manifest, Arc::new(Talker)).expect("loads");
    }
    let chatty = rt.add_device("test.chatty", "Chatty").expect("adds");
    let silent = rt.add_device("test.silent", "Silent").expect("adds");
    (rt, chatty, silent)
}

/// Everything said about one device since the log was last read, oldest first.
fn said_about(rt: &Runtime, device: u32) -> Vec<String> {
    let mut lines: Vec<String> = rt
        .recent_logs(500)
        .into_iter()
        .filter(|e| e.device == Some(device))
        .map(|e| format!("{} {}", e.level, e.message))
        .collect();
    lines.reverse();
    lines
}

/// The lines about `device` whose message ends in `word`, oldest first. The ring is not reset
/// between phases, so each assertion names the press it is about.
fn said_since(rt: &Runtime, device: u32, word: &str) -> Vec<String> {
    said_about(rt, device)
        .into_iter()
        .filter(|line| line.ends_with(word))
        .collect()
}

fn press(rt: &mut Runtime, device: u32, cmd: &str) {
    let binding = rt
        .project
        .bindings_of(device)
        .find(|b| b.proxy_type == "light")
        .expect("a light binding")
        .id;
    let _ = rt.command(binding, cmd, &Args::new());
}

/// One test rather than three: the ring is the controller's, one per process, and three tests
/// in this binary would be three runtimes numbering their devices the same way and reading each
/// other's lines. Phases, in order, in one process.
#[test]
fn a_driver_is_held_to_the_level_it_declared_until_somebody_says_otherwise() {
    let (mut rt, chatty, silent) = rt();

    // The manifest asked for `warn`, so its `info` and `debug` lines are dropped — and the
    // driver is not consulted about it, which is the point: it goes on saying all three.
    press(&mut rt, chatty, "on");
    assert_eq!(said_about(&rt, chatty), ["warn warn about on"]);

    // A driver that declared nothing sits at `info`: it keeps the narration and drops the wire.
    press(&mut rt, silent, "on");
    assert_eq!(
        said_about(&rt, silent),
        ["warn warn about on", "info narrate on"]
    );

    // Only the one that declared a level may be changed.
    assert!(junod::log::adjustable("test.chatty"));
    assert!(!junod::log::adjustable("test.silent"));

    // A choice outranks the manifest.
    junod::log::choose("test.chatty", junod::log::parse("debug"));
    press(&mut rt, chatty, "off");
    assert_eq!(
        said_since(&rt, chatty, "off"),
        ["warn warn about off", "info narrate off", "debug wire for off"]
    );

    // Turning one driver up leaves the other where it was.
    press(&mut rt, silent, "off");
    assert_eq!(
        said_since(&rt, silent, "off"),
        ["warn warn about off", "info narrate off"]
    );

    // `error` is as quiet as a driver gets. Core's own observation of the same device is not
    // the driver's line and is kept regardless — otherwise the way to stop hearing that a
    // bridge has gone offline would be to turn its driver down.
    junod::log::choose("test.chatty", junod::log::parse("error"));
    rt.record_log(Some(chatty), "info", "cannot be reached: no route to host");
    let before = said_about(&rt, chatty).len();
    press(&mut rt, chatty, "on");
    assert_eq!(
        said_since(&rt, chatty, "host"),
        ["info cannot be reached: no route to host"]
    );
    // The press said three things and none of them survived — but the controller's own line
    // about the same device, recorded a moment ago, did.
    assert_eq!(said_about(&rt, chatty).len(), before);

    // Cleared rather than pinned: back to the `warn` the manifest asked for, not left at the
    // level somebody happened to be watching at.
    junod::log::choose("test.chatty", None);
    assert_eq!(
        junod::log::lower(&junod::log::level_for("test.chatty")),
        "warn"
    );
}
