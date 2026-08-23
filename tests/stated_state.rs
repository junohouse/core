//! A driver that reports a key itself owns it; core infers only what nobody said.

mod common;

use common::*;
use serde_json::json;

/// A Hue bulb keeps the brightness it will return to while it is off, so "brightness 47, off"
/// is a real state. Inferring power from level cannot express it — and worse, the next level
/// report would turn the light back on.
#[test]
fn a_reported_power_is_not_overwritten_by_a_level() {
    let mut hall = Hall::build(0);
    let lamp = hall.lamp;
    let rt = &mut hall.rt;

    // Inferred, because nothing has said otherwise. This is the old behavior and it stays.
    rt.command(lamp, "set_level", &args(&[("level", json!(47))]))
        .unwrap();
    assert_eq!(
        rt.state_of(lamp).and_then(|s| s.get("on").cloned()),
        Some(json!(true)),
        "a light at 47% is on, and no driver had to say so",
    );

    // The driver states it. From here core takes its word for this key.
    rt.report_as_device(
        lamp,
        "power_changed",
        &args(&[("on", json!(false))]),
        junod::runtime::Surface::Unknown,
    )
    .unwrap();
    assert_eq!(
        rt.state_of(lamp).and_then(|s| s.get("on").cloned()),
        Some(json!(false))
    );

    // The bulb reports a *different* level it will return to — somebody dragged the slider in
    // the Hue app while the lamp was off. Before this, that inferred `on` back to true and the
    // light came on again on screen.
    rt.report_as_device(
        lamp,
        "level_changed",
        &args(&[("level", json!(60))]),
        junod::runtime::Surface::Unknown,
    )
    .unwrap();
    assert_eq!(
        rt.state_of(lamp).and_then(|s| s.get("on").cloned()),
        Some(json!(false)),
        "the driver said off and nothing since has said otherwise",
    );
    assert_eq!(
        rt.state_of(lamp).and_then(|s| s.get("level").cloned()),
        Some(json!(60)),
        "and the brightness it will return to is still known",
    );
}
