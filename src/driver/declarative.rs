//! The declarative runtime: a driver that is a `commands.toml` and nothing else.
//!
//! Covers IR, RS-232, relays, contacts, and simple HTTP — most of an AV rack. The spec is
//! parsed once and shared by every device using the driver; there is no per-device state
//! beyond what the [`Instance`] carries.

use crate::driver::manifest::LocalId;
use crate::driver::{Args, DriverModule, HostCall, Instance};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Spec {
    #[serde(default)]
    pub command: BTreeMap<String, CommandSpec>,
    #[serde(default)]
    pub follow: Vec<Follow>,
    #[serde(default)]
    pub transport: Option<TransportCfg>,
    #[serde(default)]
    pub ir: Option<Ir>,
    #[serde(default)]
    pub receive: Option<Receive>,
    #[serde(default)]
    pub poll: BTreeMap<String, Poll>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CommandSpec {
    /// Bytes to send. Proxy parameters interpolate as `{name}` or `{name:02X}`.
    pub tx: Option<String>,
    /// Control connection to act on.
    pub control: Option<LocalId>,
    /// Command to invoke on that control connection — `pulse`, `send`, `write`.
    pub invoke: Option<String>,
    #[serde(default)]
    pub args: BTreeMap<String, Value>,
    pub expect: Option<String>,
    pub timeout_ms: Option<u32>,
    pub proxy: Option<LocalId>,
}

/// Mirror a bound provider's notification as one of our own. This is what makes a fireplace
/// that is nothing but a relay report its own on/off state.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Follow {
    pub control: LocalId,
    pub on: String,
    pub notify: String,
    #[serde(default)]
    pub args: BTreeMap<String, Value>,
    pub proxy: Option<LocalId>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TransportCfg {
    pub kind: String,
    pub baud: Option<u32>,
    pub databits: Option<u8>,
    pub parity: Option<String>,
    pub stopbits: Option<u8>,
    pub flow: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Ir {
    #[serde(default)]
    pub format: String,
    #[serde(default)]
    pub codes: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Receive {
    pub delimiter: Option<String>,
    #[serde(default)]
    pub parse: Vec<ParseRule>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ParseRule {
    pub regex: String,
    pub notify: String,
    #[serde(default)]
    pub args: BTreeMap<String, Value>,
    pub proxy: Option<LocalId>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Poll {
    pub tx: String,
    pub every_ms: u32,
    pub only_when: Option<String>,
}

// ---------------------------------------------------------------------------------------
// Template rendering
// ---------------------------------------------------------------------------------------

/// `{name}` · `{name:02X}` · `{name:03d}` · `{name:.1f}` — enough to hit the format every
/// serial protocol in the rack wants, and no expression language.
pub fn render(tpl: &str, args: &Args) -> Result<String, String> {
    let mut out = String::new();
    let mut chars = tpl.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '{' {
            out.push(c);
            continue;
        }
        if chars.peek() == Some(&'{') {
            chars.next();
            out.push('{');
            continue;
        }
        let mut field = String::new();
        let mut closed = false;
        for c in chars.by_ref() {
            if c == '}' {
                closed = true;
                break;
            }
            field.push(c);
        }
        if !closed {
            return Err(format!("unterminated `{{` in `{tpl}`"));
        }
        let (name, spec) = match field.split_once(':') {
            Some((n, s)) => (n, s),
            None => (field.as_str(), ""),
        };
        let v = args
            .get(name)
            .ok_or_else(|| format!("template needs `{name}`, which was not supplied"))?;
        out.push_str(&format_value(v, spec)?);
    }
    Ok(out)
}

fn format_value(v: &Value, spec: &str) -> Result<String, String> {
    if spec.is_empty() {
        return Ok(match v {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        });
    }
    let ty = spec.chars().last().unwrap();
    let body = &spec[..spec.len() - ty.len_utf8()];
    let (body, prec) = match body.split_once('.') {
        Some((b, p)) => (b, p.parse::<usize>().unwrap_or(0)),
        None => (body, 0),
    };
    let zero = body.starts_with('0');
    let width: usize = body.trim_start_matches('0').parse().unwrap_or(0);

    let num = v
        .as_f64()
        .ok_or_else(|| format!("`{v}` is not a number but the template formats it as `{spec}`"))?;

    Ok(match (ty, zero) {
        ('X', true) => format!("{:0width$X}", num as i64, width = width),
        ('X', false) => format!("{:width$X}", num as i64, width = width),
        ('x', true) => format!("{:0width$x}", num as i64, width = width),
        ('x', false) => format!("{:width$x}", num as i64, width = width),
        ('d', true) => format!("{:0width$}", num as i64, width = width),
        ('d', false) => format!("{:width$}", num as i64, width = width),
        ('f', true) => format!("{:0width$.prec$}", num, width = width, prec = prec),
        ('f', false) => format!("{:width$.prec$}", num, width = width, prec = prec),
        _ => return Err(format!("unknown format type `{ty}` in `{spec}`")),
    })
}

/// Substitute into an arg value. A string that is *exactly* one placeholder keeps the
/// original type — `{level}` stays a number rather than becoming `"50"`.
pub fn subst(v: &Value, src: &Args) -> Result<Value, String> {
    let Value::String(s) = v else {
        return Ok(v.clone());
    };
    if let Some(name) = s.strip_prefix('$')
        && !name.is_empty()
    {
        return src
            .get(name)
            .cloned()
            .ok_or_else(|| format!("`${name}` was not in the incoming notification"));
    }
    if s.starts_with('{') && s.ends_with('}') && !s[1..s.len() - 1].contains('{') {
        let (name, spec) = match s[1..s.len() - 1].split_once(':') {
            Some((n, sp)) => (n, sp),
            None => (&s[1..s.len() - 1], ""),
        };
        if spec.is_empty() {
            return src
                .get(name)
                .cloned()
                .ok_or_else(|| format!("`{{{name}}}` was not supplied"));
        }
    }
    if s.contains('{') {
        return render(s, src).map(Value::String);
    }
    Ok(v.clone())
}

// ---------------------------------------------------------------------------------------

#[derive(Debug)]
pub struct Declarative {
    spec: Spec,
    default_proxy: LocalId,
}

impl Declarative {
    pub fn new(spec: Spec, default_proxy: LocalId) -> Self {
        Declarative {
            spec,
            default_proxy,
        }
    }

    pub fn parse(src: &str, default_proxy: LocalId) -> Result<Self, toml::de::Error> {
        Ok(Declarative::new(toml::from_str(src)?, default_proxy))
    }

    /// Resolve an IR code name against the `[ir]` table, so a command can say `VOL_UP`
    /// instead of carrying a pronto string.
    fn resolve_ir(&self, args: &mut Args) {
        let Some(ir) = &self.spec.ir else { return };
        if let Some(Value::String(name)) = args.get("code")
            && let Some(code) = ir.codes.get(name)
        {
            args.insert("code".into(), Value::String(code.clone()));
        }
    }
}

impl DriverModule for Declarative {
    fn on_command(
        &self,
        _inst: &mut Instance,
        _proxy: LocalId,
        cmd: &str,
        args: &Args,
    ) -> Vec<HostCall> {
        let Some(spec) = self.spec.command.get(cmd) else {
            return vec![HostCall::warn(format!(
                "no declarative mapping for `{cmd}`"
            ))];
        };

        match (spec.control, &spec.invoke, &spec.tx) {
            (Some(control), Some(invoke), _) => {
                let mut out = Args::new();
                for (k, v) in &spec.args {
                    match subst(v, args) {
                        Ok(v) => {
                            out.insert(k.clone(), v);
                        }
                        Err(e) => return vec![HostCall::warn(format!("`{cmd}`: {e}"))],
                    }
                }
                // Any call carrying a `code`, not just `send`.
                //
                // It used to be `send` alone, which meant `start_repeat` — the command a volume
                // ramp is built out of — handed the emitter the literal string "volume_up"
                // instead of a pronto payload. Nothing reported it: an unresolved name is also
                // what the deliberately-absent-code case produces, so the failure looked like a
                // missing table entry rather than a command that could never resolve.
                //
                // Gated on the driver having an `[ir]` table at all, so nothing else that
                // happens to take a `code` argument is touched.
                self.resolve_ir(&mut out);
                vec![HostCall::Invoke {
                    control,
                    cmd: invoke.clone(),
                    args: out,
                }]
            }
            (control, None, Some(tpl)) => match render(tpl, args) {
                Ok(s) => vec![HostCall::Tx {
                    control: control.unwrap_or(1),
                    data: s.into_bytes(),
                }],
                Err(e) => vec![HostCall::warn(format!("`{cmd}`: {e}"))],
            },
            _ => vec![HostCall::warn(format!(
                "`{cmd}` has neither `tx` nor `control`+`invoke`"
            ))],
        }
    }

    fn on_event(
        &self,
        _inst: &mut Instance,
        control: LocalId,
        note: &str,
        args: &Args,
    ) -> Vec<HostCall> {
        let mut out = Vec::new();
        for f in &self.spec.follow {
            if f.control != control || f.on != note {
                continue;
            }
            let mut mapped = Args::new();
            let mut failed = None;
            for (k, v) in &f.args {
                match subst(v, args) {
                    Ok(v) => {
                        mapped.insert(k.clone(), v);
                    }
                    Err(e) => failed = Some(e),
                }
            }
            match failed {
                Some(e) => out.push(HostCall::warn(format!("follow `{}`: {e}", f.notify))),
                None => out.push(HostCall::Notify {
                    proxy: f.proxy.unwrap_or(self.default_proxy),
                    name: f.notify.clone(),
                    args: mapped,
                }),
            }
        }
        out
    }

    fn on_bind(&self, _inst: &mut Instance) -> Vec<HostCall> {
        // A serial consumer must configure its port before anything else is written to it.
        let Some(t) = &self.spec.transport else {
            return Vec::new();
        };
        if t.kind != "serial" {
            return Vec::new();
        }
        let Some(control) = self
            .spec
            .command
            .values()
            .find_map(|c| c.control)
            .or(Some(1))
        else {
            return Vec::new();
        };
        let mut args = Args::new();
        if let Some(b) = t.baud {
            args.insert("baud".into(), b.into());
        }
        if let Some(d) = t.databits {
            args.insert("databits".into(), d.into());
        }
        if let Some(p) = &t.parity {
            args.insert("parity".into(), p.clone().into());
        }
        if let Some(s) = t.stopbits {
            args.insert("stopbits".into(), s.into());
        }
        if let Some(f) = &t.flow {
            args.insert("flow".into(), f.clone().into());
        }
        vec![HostCall::Invoke {
            control,
            cmd: "configure".into(),
            args,
        }]
    }

    fn unsupported(&self) -> Vec<String> {
        let mut out = Vec::new();
        // ponytail: parsed but not executed — needs the async I/O layer and a regex engine.
        // Drivers using these load and warn rather than silently doing nothing.
        if self.spec.receive.is_some() {
            out.push("[receive] parsing is not executed yet".into());
        }
        if !self.spec.poll.is_empty() {
            out.push("[poll] is not executed yet".into());
        }
        out
    }
}
