//! The declarative runtime: template rendering, control invocation, follow rules, IR codes.

use junod::driver::declarative::{render, subst};
use junod::driver::{Args, Declarative, DriverModule, HostCall, Instance};
use serde_json::{Value, json};

fn args(pairs: &[(&str, Value)]) -> Args {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.clone()))
        .collect()
}

#[test]
fn templates_hit_the_formats_serial_protocols_want() {
    let a = args(&[
        ("input", json!(3)),
        ("level", json!(7)),
        ("temp", json!(21.567)),
        ("name", json!("Kitchen")),
    ]);
    assert_eq!(render("SOURCE {input:02X}\r", &a).unwrap(), "SOURCE 03\r");
    assert_eq!(render("VOL{level:03d}\r", &a).unwrap(), "VOL007\r");
    assert_eq!(render("T{temp:.1f}", &a).unwrap(), "T21.6");
    assert_eq!(render("hi {name}", &a).unwrap(), "hi Kitchen");
    assert_eq!(render("{{literal}", &a).unwrap(), "{literal}");
    assert_eq!(render("{input}", &a).unwrap(), "3");

    assert!(render("{missing}", &a).is_err());
    assert!(render("{input", &a).is_err(), "unterminated brace");
    assert!(
        render("{name:02X}", &a).is_err(),
        "a string is not hex-able"
    );
}

#[test]
fn placeholder_args_keep_their_type() {
    let a = args(&[("ms", json!(500))]);
    assert_eq!(subst(&json!("{ms}"), &a).unwrap(), json!(500));
    assert_eq!(subst(&json!("t={ms}"), &a).unwrap(), json!("t=500"));
    assert_eq!(subst(&json!(250), &a).unwrap(), json!(250));

    let note = args(&[("closed", json!(true))]);
    assert_eq!(subst(&json!("$closed"), &note).unwrap(), json!(true));
    assert!(subst(&json!("$nope"), &note).is_err());
}

const FIREPLACE: &str = r#"
command.on     = { control = 1, invoke = "close" }
command.off    = { control = 1, invoke = "open" }
command.toggle = { control = 1, invoke = "toggle" }

[[follow]]
control = 1
on      = "relay_changed"
notify  = "switch_changed"
args    = { on = "$closed" }
"#;

#[test]
fn the_fireplace_from_the_docs_works() {
    let d = Declarative::parse(FIREPLACE, 1).unwrap();
    let mut inst = Instance::new(1);

    assert_eq!(
        d.on_command(&mut inst, 1, "on", &Args::new()),
        vec![HostCall::Invoke {
            control: 1,
            cmd: "close".into(),
            args: Args::new()
        }]
    );

    // The relay reports back; we mirror it as our own switch state.
    assert_eq!(
        d.on_event(
            &mut inst,
            1,
            "relay_changed",
            &args(&[("closed", json!(true))])
        ),
        vec![HostCall::Notify {
            proxy: 1,
            name: "switch_changed".into(),
            args: args(&[("on", json!(true))])
        }]
    );

    // A notification from a control connection we do not follow is ignored.
    assert!(
        d.on_event(&mut inst, 9, "relay_changed", &Args::new())
            .is_empty()
    );
    // An unmapped command warns rather than failing silently.
    assert!(matches!(
        d.on_command(&mut inst, 1, "set_auto_off", &Args::new())
            .as_slice(),
        [HostCall::Log { .. }]
    ));
}

#[test]
fn a_pulse_command_carries_its_literal_args() {
    let d = Declarative::parse(
        r#"command.open_gate = { control = 1, invoke = "pulse", args = { ms = 500 } }"#,
        1,
    )
    .unwrap();
    let mut inst = Instance::new(1);
    assert_eq!(
        d.on_command(&mut inst, 1, "open_gate", &Args::new()),
        vec![HostCall::Invoke {
            control: 1,
            cmd: "pulse".into(),
            args: args(&[("ms", json!(500))])
        }]
    );
}

#[test]
fn ir_codes_resolve_by_name() {
    let d = Declarative::parse(
        r#"
command.volume_up = { control = 2, invoke = "send", args = { code = "VOL_UP" } }

[ir]
format = "pronto"
codes.VOL_UP = "0000 006D 0020 0000"
"#,
        1,
    )
    .unwrap();
    let mut inst = Instance::new(1);
    assert_eq!(
        d.on_command(&mut inst, 1, "volume_up", &Args::new()),
        vec![HostCall::Invoke {
            control: 2,
            cmd: "send".into(),
            args: args(&[("code", json!("0000 006D 0020 0000"))])
        }]
    );
}

#[test]
fn serial_drivers_configure_their_port_on_bind() {
    let d = Declarative::parse(
        r#"
command.on = { control = 1, invoke = "write", args = { data = "PWR ON" } }

[transport]
kind = "serial"
baud = 9600
databits = 8
parity = "none"
"#,
        1,
    )
    .unwrap();
    let mut inst = Instance::new(1);
    let calls = d.on_bind(&mut inst);
    assert_eq!(
        calls,
        vec![HostCall::Invoke {
            control: 1,
            cmd: "configure".into(),
            args: args(&[
                ("baud", json!(9600)),
                ("databits", json!(8)),
                ("parity", json!("none")),
            ])
        }]
    );
}

#[test]
fn unimplemented_features_are_reported_not_silent() {
    let d = Declarative::parse(
        r#"
command.on = { tx = "PWR ON\r" }
[poll.power]
tx = "PWR?\r"
every_ms = 5000
"#,
        1,
    )
    .unwrap();
    assert_eq!(d.unsupported().len(), 1);
}

#[test]
fn tx_commands_emit_bytes() {
    let d =
        Declarative::parse(r#"command.set_input = { tx = "SOURCE {input:02X}\r" }"#, 1).unwrap();
    let mut inst = Instance::new(1);
    assert_eq!(
        d.on_command(&mut inst, 1, "set_input", &args(&[("input", json!(3))])),
        vec![HostCall::Tx {
            control: 1,
            data: b"SOURCE 03\r".to_vec()
        }]
    );
}

/// A parameter substituted into an IR code *name*, then resolved against the table.
///
/// The two features are tested apart and are used together: an Apple TV over IR is one `dpad`
/// command whose `key` argument picks the code, rather than eight near-identical lines. If
/// substitution ran after resolution — or if resolution only looked at literals — the emitter
/// would be handed the string "up" and the remote would do nothing, with no error anywhere.
#[test]
fn a_substituted_parameter_still_resolves_as_an_ir_code_name() {
    let d = Declarative::parse(
        r#"
command.dpad = { control = 1, invoke = "send", args = { code = "{key}" } }

[ir]
format = "pronto"
codes.up = "0000 006C 0022 0002 UP"
codes.down = "0000 006C 0022 0002 DOWN"
"#,
        1,
    )
    .unwrap();
    let mut inst = Instance::new(1);

    assert_eq!(
        d.on_command(&mut inst, 1, "dpad", &args(&[("key", json!("up"))])),
        vec![HostCall::Invoke {
            control: 1,
            cmd: "send".into(),
            args: args(&[("code", json!("0000 006C 0022 0002 UP"))]),
        }]
    );
    assert_eq!(
        d.on_command(&mut inst, 1, "dpad", &args(&[("key", json!("down"))])),
        vec![HostCall::Invoke {
            control: 1,
            cmd: "send".into(),
            args: args(&[("code", json!("0000 006C 0022 0002 DOWN"))]),
        }]
    );

    // A key with no code in the table passes the name through rather than inventing one. The
    // emitter refuses it, which is a visible failure — an Apple TV has no IR Home, and quietly
    // sending Menu instead would go back one level and look like it worked.
    assert_eq!(
        d.on_command(&mut inst, 1, "dpad", &args(&[("key", json!("home"))])),
        vec![HostCall::Invoke {
            control: 1,
            cmd: "send".into(),
            args: args(&[("code", json!("home"))]),
        }]
    );
}

/// A ramp resolves its code too — not only a one-shot `send`.
///
/// `resolve_ir` used to run for `invoke = "send"` alone, so `start_repeat` handed the emitter
/// the literal string "volume_up" instead of a pronto payload. Nothing reported it: an
/// unresolved name is also what a deliberately-absent code produces, so a command that could
/// never work looked exactly like a table with a missing row.
///
/// This is what a held volume key is built out of, so it is the difference between a ramp and
/// an emitter quietly refusing every frame of one.
#[test]
fn a_repeat_resolves_its_ir_code_the_same_as_a_single_send() {
    let d = Declarative::parse(
        r#"
command.hold = { control = 2, invoke = "start_repeat", args = { code = "{what}" } }
command.release = { control = 2, invoke = "stop_repeat" }

[ir]
format = "pronto"
codes.volume_up = "0000 006C VOLUP"
"#,
        1,
    )
    .unwrap();
    let mut inst = Instance::new(1);

    assert_eq!(
        d.on_command(&mut inst, 1, "hold", &args(&[("what", json!("volume_up"))])),
        vec![HostCall::Invoke {
            control: 2,
            cmd: "start_repeat".into(),
            args: args(&[("code", json!("0000 006C VOLUP"))]),
        }],
        "a ramp must carry a pronto payload, not the name of one"
    );

    // The other half of the pair carries nothing, and must not acquire a `code` on the way out.
    assert_eq!(
        d.on_command(&mut inst, 1, "release", &Args::new()),
        vec![HostCall::Invoke {
            control: 2,
            cmd: "stop_repeat".into(),
            args: Args::new(),
        }]
    );
}
