//! The virtual drivers, driven directly.
//!
//! A manifest declaring a contract and a driver implementing it are two different things, and
//! the gap between them is invisible: the device installs, the command validates, the UI offers
//! the button, and nothing happens. That is what these check — not that the manifests parse,
//! which `manifest.rs` already covers, but that pressing the button moves something.

mod common;

use junod::driver::{Args, DriverModule, HostCall};
use serde_json::json;

fn instance() -> junod::driver::Instance {
    junod::driver::Instance::new(1)
}

/// What a call reported, as (notification, first argument).
fn reported(calls: &[HostCall]) -> Vec<(String, serde_json::Value)> {
    calls
        .iter()
        .filter_map(|c| match c {
            HostCall::Notify { name, args, .. } => Some((
                name.clone(),
                args.values().next().cloned().unwrap_or(json!(null)),
            )),
            _ => None,
        })
        .collect()
}

/// Position is what a blind *is*. `open` and `close` are the ends of one axis, not separate
/// states — modelling them as a flag makes a half-open blind unrepresentable, and then a rule
/// that closes the blinds at dusk cannot leave the kitchen one at 40%.
#[test]
fn a_blind_moves_to_a_position_and_reports_where_it_is() {
    let blind = junod::demo::KINDS
        .iter()
        .find(|k| k.id == "juno.virtual.blind")
        .expect("a virtual blind exists")
        .module();
    let mut inst = instance();

    for (cmd, args, expect) in [("close", Args::new(), 0.0), ("open", Args::new(), 100.0)] {
        let calls = blind.on_command(&mut inst, 1, cmd, &args);
        let said = reported(&calls);
        assert!(
            said.iter()
                .any(|(n, v)| n == "position_changed" && v == &json!(expect)),
            "`{cmd}` should report position {expect}, said {said:?}"
        );
    }

    let mut args = Args::new();
    args.insert("position".into(), json!(40));
    let calls = blind.on_command(&mut inst, 1, "set_position", &args);
    assert!(
        reported(&calls)
            .iter()
            .any(|(n, v)| n == "position_changed" && v == &json!(40.0)),
        "a blind must be able to sit at 40%"
    );
}

/// `stop` leaves the blind where it is. Reporting it open or closed is the lie that makes the
/// command useless — and it is the one somebody notices only when a blind they stopped halfway
/// snaps to an end.
#[test]
fn stopping_a_blind_does_not_move_it() {
    let blind = junod::demo::KINDS
        .iter()
        .find(|k| k.id == "juno.virtual.blind")
        .unwrap()
        .module();
    let mut inst = instance();

    let mut args = Args::new();
    args.insert("position".into(), json!(55));
    blind.on_command(&mut inst, 1, "set_position", &args);

    let calls = blind.on_command(&mut inst, 1, "stop", &Args::new());
    let said = reported(&calls);
    assert!(
        said.iter().any(|(n, _)| n == "moving_changed"),
        "stop reports it has stopped"
    );
    assert!(
        !said.iter().any(|(n, _)| n == "position_changed"),
        "and does not claim it moved: {said:?}"
    );
}

#[test]
fn a_lock_locks_and_unlocks() {
    let lock = junod::demo::KINDS
        .iter()
        .find(|k| k.id == "juno.virtual.lock")
        .expect("a virtual lock exists")
        .module();
    let mut inst = instance();

    for (cmd, expect) in [("lock", true), ("unlock", false)] {
        let calls = lock.on_command(&mut inst, 1, cmd, &Args::new());
        assert!(
            reported(&calls)
                .iter()
                .any(|(n, v)| n == "lock_changed" && v == &json!(expect)),
            "`{cmd}` should report locked={expect}"
        );
    }
}

/// Routing is per output. A matrix that sends one source everywhere is not a matrix, and
/// pathfinding tested against one would pass on hardware that cannot do what the test assumed.
#[test]
fn a_matrix_routes_each_output_separately() {
    let matrix = junod::demo::KINDS
        .iter()
        .find(|k| k.id == "juno.virtual.av_switch")
        .expect("a virtual matrix exists")
        .module();
    let mut inst = instance();

    for (output, input) in [(1u64, 3u64), (2, 1)] {
        let mut args = Args::new();
        args.insert("output".into(), json!(output));
        args.insert("input".into(), json!(input));
        let calls = matrix.on_command(&mut inst, 1, "set_output_input", &args);

        let routed = calls.iter().any(|c| match c {
            HostCall::Notify { name, args, .. } => {
                name == "input_changed"
                    && args.get("output") == Some(&json!(output))
                    && args.get("input") == Some(&json!(input))
            }
            _ => false,
        });
        assert!(routed, "output {output} should route to input {input}");
    }
}
