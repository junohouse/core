//! A screen's CEC line to the television — a built-in driver, behind the navigator.
//!
//! # Why this is its own device
//!
//! Because it is neither of the two things it sits between, and being filed as one of them made
//! both of them read wrong. On the navigator it was two buttons in among the d-pad, where
//! `tv_power` looked like a way to turn the *screen* off; and it cannot be the television,
//! because a `tv` reports which input it is on and this reports nothing at all.
//!
//! So: a device of its own, hanging under the screen whose wire it is, with a contract that says
//! exactly what a CEC link can do — see `cec_link`. Two kinds of control on one Pi, and now two
//! places to look for them.
//!
//! # Why it is created rather than discovered
//!
//! There is nothing to find. A screen plugged into a television's HDMI socket has a CEC line by
//! construction, so the moment a navigator is adopted the answer is already known — and asking
//! somebody to add a second device by hand to get the thing they thought they were getting is a
//! step that exists only because of how this is built. Core makes it, on adoption and on restore.
//!
//! # Why it stands itself down
//!
//! CEC is a shout down a wire. It can put a set into standby and it cannot tell you whether
//! anything happened. A television with a driver that can be *asked* knows, so it is the better
//! control path — and a room that has one takes this out of the way by itself rather than leaving
//! somebody to work it out and find the switch. See [`crate::runtime::Runtime::cec_status`].

use crate::driver::{Args, DriverModule, HostCall, Instance};
use driver_sdk::{LocalId, Value};

pub const DRIVER_ID: &str = "juno.ui.navigator.cec";

/// Where `juno-cec` listens. Fixed rather than discovered: it ships in the same image as the
/// screen, so a screen at a known address has its agent at a known port.
const CEC_PORT: u16 = 7460;

/// Everything it needs is the screen's: the CEC agent runs on the same Pi, and the switch that
/// says whether this is the control path is a decision about that screen. Both are inherited, so
/// neither is typed twice and neither can drift from the other.
pub const MANIFEST: &str = r#"
[driver]
id = "juno.ui.navigator.cec"
name = "Television (CEC)"
manufacturer = "Juno"
version = "1.0.0"
runtime = "builtin"
# Core's own driver, and one whose ordinary operation is what somebody debugging it wants to
# see. Declared so it can be turned up from the Logs page — see `crate::log`.
log_level = "info"
parent = "juno.ui.navigator"

[[proxy]]
id = 1
type = "cec_link"
primary = true
name = "CEC Controller"

# No properties of its own. A child's are resolved from its parent first — see
# `Project::resolved_properties` — so this reads the screen's `Address` and the screen's
# "Control the television over CEC" without either being typed twice or drifting from the other.
"#;

pub struct Cec;

impl DriverModule for Cec {
    fn on_command(
        &self,
        inst: &mut Instance,
        _proxy: LocalId,
        cmd: &str,
        args: &Args,
    ) -> Vec<HostCall> {
        // `juno-cec` owns `/dev/cec0` and speaks HTTP, because the browser drawing the OSD has no
        // business owning a hardware bus. Two directions on one wire, two listeners.
        let sent = match cmd {
            "tv_power" => request(
                inst,
                "/power",
                serde_json::json!({
                    "on": args.get("on").and_then(Value::as_bool).unwrap_or(true),
                }),
            ),
            // "Make this Pi the thing on screen" — how a set is switched to the input a device is
            // plugged into without anybody knowing which input that is.
            "tv_select" => request(inst, "/source", serde_json::json!({})),
            other => {
                return vec![HostCall::Log {
                    level: "warn".into(),
                    msg: format!("a CEC link cannot do `{other}`"),
                }];
            }
        };
        match sent {
            Some(call) => vec![call],
            None => vec![HostCall::Log {
                level: "warn".into(),
                msg: "this link has no screen address, so its CEC agent cannot be reached".into(),
            }],
        }
    }
}

fn request(inst: &Instance, path: &str, body: Value) -> Option<HostCall> {
    let address = inst.property("Address").as_str()?.to_string();
    if address.is_empty() {
        return None;
    }
    // Port-less: the property is a host, and the agent's port is its own business rather than
    // something an installer should have to type.
    let host = address.split(':').next().unwrap_or(&address);
    let mut request =
        driver_sdk::HttpRequest::new("POST", format!("http://{host}:{CEC_PORT}{path}"));
    request
        .headers
        .push(("content-type".into(), "application/json".into()));
    request.body = Some(body.to_string());
    Some(HostCall::Http(request))
}

pub fn load(rt: &mut crate::runtime::Runtime) -> Result<(), String> {
    let manifest = crate::driver::manifest::Manifest::parse(MANIFEST)
        .map_err(|e| format!("{DRIVER_ID}: {e}"))?;
    rt.load_driver_from(manifest, std::sync::Arc::new(Cec), "built-in", None)
        .map_err(|errs| format!("{DRIVER_ID}: {}", errs.join(", ")))?;
    Ok(())
}
