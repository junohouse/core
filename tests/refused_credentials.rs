//! A device that answers and refuses us.
//!
//! The one failure that looks like health from every other angle: the request reached the
//! hardware and came back, so the device is reachable, the transport is fine, and the driver is
//! talking to the right box on the right port. What is wrong is the credential — expired,
//! revoked, or superseded by the same thing being paired somewhere else.
//!
//! Before this it was invisible. Core counted a 401 as reached (it is: a television replying at
//! all is plugged in), drew no mark, and wrote one warning line per request — so a VIZIO holding
//! a stale token produced a wall of `answered 401 to PUT` in the log and a device that looked
//! perfectly well in the tree.

mod common;

use driver_sdk::proxy::ProxyRegistry;
use junod::driver::manifest::Manifest;
use junod::runtime::Runtime;
use std::sync::Arc;

const TV: &str = r#"
[driver]
id = "test.set"
name = "Set (test)"
manufacturer = "Test"
version = "1.0.0"
runtime = "builtin"

[[proxy]]
id = 1
type = "tv"
primary = true
"#;

struct Nothing;
impl driver_sdk::host::DriverModule for Nothing {
    fn on_command(
        &self,
        _i: &mut driver_sdk::host::Instance,
        _p: driver_sdk::LocalId,
        _c: &str,
        _a: &driver_sdk::host::Args,
    ) -> Vec<driver_sdk::host::HostCall> {
        Vec::new()
    }
}

fn a_set() -> (Runtime, u32) {
    let mut rt = Runtime::new(ProxyRegistry::bundled().expect("bundled proxies parse"));
    rt.load_driver(Manifest::parse(TV).expect("parses"), Arc::new(Nothing))
        .expect("loads");
    let device = rt.add_device("test.set", "Living Room").expect("adds");
    (rt, device)
}

/// Recorded where reachability cannot say it, said once, and cleared by being accepted.
///
/// One test rather than three, because the log ring `recent_logs` reads is process-wide: a
/// second test in this binary writing its own refusals is counted by this one's filter, and the
/// count is half of what is being checked here.
#[test]
fn a_refusal_is_recorded_once_and_cleared_by_being_accepted() {
    let (mut rt, device) = a_set();
    let lines = |rt: &Runtime| {
        rt.recent_logs(200)
            .iter()
            .filter(|line| line.message.contains("refusing this controller"))
            .count()
    };
    let before = lines(&rt);
    assert_eq!(rt.refused(device), None, "nothing has happened yet");

    rt.note_refused(device, 401);
    assert_eq!(
        rt.refused(device),
        Some(401),
        "and the status, because 401 and 403 are the same problem worded differently by \
         different paths on the same television",
    );

    // Still reachable, deliberately. It answered — that is what `reachable` asks, and the answer
    // is yes. Conflating the two would report a set that needs re-pairing as one that needs a
    // power lead.
    rt.note_reachable(device);
    assert!(rt.reachable(device), "answering is answering");
    assert_eq!(rt.refused(device), Some(401), "and it is still refusing");

    // Said once, not once per request. A television refusing a poll every ten seconds would
    // otherwise write a line every ten seconds — which is exactly what this was: seventeen
    // identical warnings in five seconds, with the one that explained them nowhere to be found.
    rt.note_refused(device, 401);
    rt.note_refused(device, 403);
    assert_eq!(lines(&rt) - before, 1, "the tenth refusal is not news");

    // Re-paired: any reply that is not a refusal clears it, so nobody has to find a flag and
    // turn it off by hand.
    rt.note_accepted(device);
    assert_eq!(rt.refused(device), None);
    assert!(
        rt.recent_logs(200)
            .iter()
            .any(|l| l.message.contains("accepting this controller again")),
        "and it says so, because the wall of warnings above needs an end as well as a start",
    );

    // And it can happen again afterwards.
    rt.note_refused(device, 401);
    assert_eq!(rt.refused(device), Some(401));
    assert_eq!(lines(&rt) - before, 2);
}
