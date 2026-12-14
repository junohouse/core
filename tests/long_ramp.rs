//! Fades longer than the light can do on its own, stepped by core.
//!
//! The light here can fade for a minute at most (`ramp_rate_max_ms = 60000`), so a five-minute
//! fade is five one-minute legs. What is pinned is the line the legs follow, that core hands out a
//! leg only when the last is over, and that a person touching the light ends it — the property a
//! wake-up routine stands on.

use driver_sdk::proxy::ProxyRegistry;
use junod::driver::Args;
use junod::house::automation::Automation;
use junod::runtime::Runtime;
use serde_json::{Value, json};

const SHORT_FADE: &str = r#"
[driver]
id = "test.short_fade"
name = "Light with a one-minute fade"
version = "1.0.0"
runtime = "builtin"

[[proxy]]
id = 1
type = "light"
primary = true
capabilities = { dimmer = true, supports_ramp = true, ramp_rate_max_ms = 60000 }
"#;

const T0: i64 = 1_800_000_000;

fn house() -> (Runtime, u32) {
    let mut rt = Runtime::new(ProxyRegistry::bundled().expect("bundled proxies load"));
    let contract = rt.proxies.get("light").expect("a light contract").clone();
    rt.load_driver(
        junod::driver::manifest::Manifest::parse(SHORT_FADE).expect("parses"),
        std::sync::Arc::new(junod::driver::dummy::Dummy::new("Fade".into(), contract, 1)),
    )
    .expect("loads");
    let device = rt.add_device("test.short_fade", "Bedside").expect("adds");
    let light = rt.project.binding_of(device, 1).expect("binding");
    rt.bind_all().expect("binds");
    rt.command(light, "set_level", &level_args(0, None)).expect("starts dark");
    (rt, light)
}

fn level_args(level: u64, ramp_ms: Option<u64>) -> Args {
    let mut a = Args::new();
    a.insert("level".into(), json!(level));
    if let Some(ms) = ramp_ms {
        a.insert("ramp_ms".into(), json!(ms));
    }
    a
}

fn level(rt: &Runtime, light: u32) -> u64 {
    rt.state_of(light).and_then(|s| s.get("level")).and_then(Value::as_u64).unwrap_or(0)
}

fn tick(rt: &mut Runtime, at: i64) {
    rt.at_time_for_test(at, |rt| {
        let events = rt.tick_ramps();
        rt.fire(&events);
    });
}

#[test]
fn a_fade_past_the_lights_ceiling_is_walked_in_legs_it_can_do() {
    let (mut rt, light) = house();
    rt.at_time_for_test(T0, |rt| rt.command(light, "set_level", &level_args(100, Some(300_000))))
        .expect("accepted");
    assert_eq!(level(&rt, light), 20, "first leg handed to the light at once");

    tick(&mut rt, T0 + 59);
    assert_eq!(level(&rt, light), 20, "not before the light has finished the leg");
    for (minute, want) in [(1, 40), (2, 60), (3, 80), (4, 100)] {
        tick(&mut rt, T0 + 60 * minute);
        assert_eq!(level(&rt, light), want, "after {minute} minute(s)");
    }
    tick(&mut rt, T0 + 600);
    assert_eq!(level(&rt, light), 100, "and stops at the end");
}

#[test]
fn a_fade_the_light_can_do_is_left_to_the_light() {
    let (mut rt, light) = house();
    rt.at_time_for_test(T0, |rt| rt.command(light, "set_level", &level_args(100, Some(30_000))))
        .expect("accepted");
    assert_eq!(level(&rt, light), 100, "one command, straight through");
    rt.command(light, "set_level", &level_args(10, None)).expect("someone dims it");
    tick(&mut rt, T0 + 60);
    assert_eq!(level(&rt, light), 10, "no core ramp was running to undo that");
}

#[test]
fn somebody_else_commanding_the_light_ends_the_fade() {
    let (mut rt, light) = house();
    rt.at_time_for_test(T0, |rt| rt.command(light, "set_level", &level_args(100, Some(300_000))))
        .expect("accepted");
    rt.command(light, "off", &Args::new()).expect("turned off from the app");
    tick(&mut rt, T0 + 60);
    tick(&mut rt, T0 + 120);
    assert_eq!(level(&rt, light), 0, "the next leg must not turn it back on");
}

#[test]
fn a_level_from_the_wall_ends_the_fade() {
    let (mut rt, light) = house();
    rt.at_time_for_test(T0, |rt| rt.command(light, "set_level", &level_args(100, Some(300_000))))
        .expect("accepted");
    rt.simulate_report(light, "level", json!(65), None).expect("dimmer at the wall");
    tick(&mut rt, T0 + 60);
    assert_eq!(level(&rt, light), 65, "what the person chose stands");
}

#[test]
fn a_level_inside_the_leg_is_the_leg_not_a_person() {
    let (mut rt, light) = house();
    rt.at_time_for_test(T0, |rt| rt.command(light, "set_level", &level_args(100, Some(300_000))))
        .expect("accepted");
    // The light reporting its own progress through the first leg (0 → 20).
    rt.simulate_report(light, "level", json!(12), None).expect("progress");
    tick(&mut rt, T0 + 60);
    assert_eq!(level(&rt, light), 40, "still ramping");
}

/// The wake-up: an ordinary rule — a time trigger and one `set_level` with an hour's fade. Nothing
/// about it knows the light cannot fade that long; core does.
#[test]
fn a_wake_up_is_a_time_rule_with_a_long_fade() {
    let (mut rt, light) = house();
    let rule = Automation::parse(&format!(
        r#"
name = "Wake up"
[[trigger]]
kind = "time"
at = "06:30"
days = [1, 2, 3, 4, 5]
[[action]]
kind = "device"
binding = {light}
command = "set_level"
args = {{ level = 100, ramp_ms = 3600000 }}
"#
    ))
    .expect("parses");
    rt.add_automation(rule).expect("valid against the light's contract");

    // The first weekday 06:30 after T0, in this machine's zone.
    let at = (T0..T0 + 8 * 86_400)
        .step_by(60)
        .find(|t| {
            junod::house::clock::minute_of_day(*t) == 6 * 60 + 30
                && (1..=5).contains(&junod::house::clock::weekday(*t))
        })
        .expect("a weekday morning");
    rt.at_time_for_test(at - 60, |rt| rt.tick_schedules());
    rt.at_time_for_test(at, |rt| rt.tick_schedules());
    assert_eq!(level(&rt, light), 1, "first of sixty one-minute legs");
    tick(&mut rt, at + 30 * 60);
    assert_eq!(level(&rt, light), 51, "a tick that was half an hour late lands where the line is, not one leg on");
}
