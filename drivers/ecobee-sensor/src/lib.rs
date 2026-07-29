//! Ecobee thermostats and SmartSensors over the cloud API.
//!
//! Two things make this driver different from the lighting ones:
//!
//! - **It is a cloud API**, so it is the one driver here that stops working when the internet
//!   does. Juno is offline-first; this is a device limitation, not a design choice, and the
//!   thermostat keeps running its own schedule regardless.
//! - **Ecobee rate-limits hard.** Polling is deliberately slow (3 min default) and setpoint
//!   writes are absolute, never read-modify-write, so a throttled read cannot corrupt a write.
//!
//! Ecobee speaks Fahrenheit×10 internally. The proxy contract is Celsius, so the conversion
//! lives here — which is exactly where a unit conversion should live.

use juno_driver_sdk::*;
use serde_json::Value;

const API: &str = "https://api.ecobee.com/1/thermostat";

#[derive(Default)]
pub struct EcobeeThermostat;
#[derive(Default)]
pub struct EcobeeRemoteSensor;

/// Celsius -> ecobee's tenths-of-Fahrenheit.
pub fn c_to_f10(c: f64) -> i64 {
    (c * 9.0 / 5.0 + 32.0).round() as i64 * 10
}

/// Ecobee's tenths-of-Fahrenheit -> Celsius, to one decimal.
pub fn f10_to_c(f10: i64) -> f64 {
    let c = (f10 as f64 / 10.0 - 32.0) * 5.0 / 9.0;
    (c * 10.0).round() / 10.0
}

fn auth(inst: &Instance, req: HttpRequest) -> HttpRequest {
    let token = inst.property("Refresh token").as_str().unwrap_or("");
    req.header("authorization", format!("Bearer {token}"))
}

impl EcobeeThermostat {
    fn identifier(inst: &Instance) -> Option<String> {
        inst.property("Thermostat identifier")
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    }

    /// Every write is a `setHold` with both setpoints stated absolutely. Ecobee requires both
    /// even when only one is changing, so we carry the other from last known state.
    fn hold(inst: &Instance, heat_c: f64, cool_c: f64) -> Option<HostCall> {
        let id = Self::identifier(inst)?;
        let body = json!({
            "selection": { "selectionType": "thermostats", "selectionMatch": id },
            "functions": [{
                "type": "setHold",
                "params": {
                    "holdType": "nextTransition",
                    "heatHoldTemp": c_to_f10(heat_c),
                    "coolHoldTemp": c_to_f10(cool_c),
                }
            }]
        });
        Some(HostCall::Http(auth(
            inst,
            HttpRequest::new("POST", API).json(body.to_string()),
        )))
    }

    fn setpoints(inst: &Instance) -> (f64, f64) {
        (
            inst.scratch
                .get("heat_c")
                .and_then(Value::as_f64)
                .unwrap_or(20.0),
            inst.scratch
                .get("cool_c")
                .and_then(Value::as_f64)
                .unwrap_or(24.0),
        )
    }
}

impl DriverModule for EcobeeThermostat {
    fn on_command(
        &self,
        inst: &mut Instance,
        _proxy: LocalId,
        cmd: &str,
        args: &Args,
    ) -> Vec<HostCall> {
        let (heat, cool) = Self::setpoints(inst);

        match cmd {
            "set_heat_setpoint" | "set_cool_setpoint" => {
                let Some(c) = args.get("celsius").and_then(Value::as_f64) else {
                    return vec![HostCall::warn("ecobee: no celsius value")];
                };
                let heating = cmd == "set_heat_setpoint";
                // Ecobee rejects a hold whose setpoints are closer than its deadband, so
                // push the other one out of the way rather than sending a request that fails.
                let (h, c2) = if heating {
                    (c, cool.max(c + 2.0))
                } else {
                    (heat.min(c - 2.0), c)
                };
                inst.scratch.insert("heat_c".into(), json!(h));
                inst.scratch.insert("cool_c".into(), json!(c2));

                let Some(req) = Self::hold(inst, h, c2) else {
                    return vec![HostCall::warn(
                        "ecobee: set the Thermostat identifier on this device first",
                    )];
                };
                let mut a = Args::new();
                a.insert("which".into(), json!(if heating { "heat" } else { "cool" }));
                a.insert("celsius".into(), json!(c));
                vec![req, HostCall::notify(1, "setpoint_changed", a)]
            }
            "set_mode" => {
                let Some(mode) = args.get("mode").and_then(Value::as_str) else {
                    return vec![HostCall::warn("ecobee: no mode")];
                };
                let Some(id) = Self::identifier(inst) else {
                    return vec![HostCall::warn("ecobee: no Thermostat identifier")];
                };
                let body = json!({
                    "selection": { "selectionType": "thermostats", "selectionMatch": id },
                    "thermostat": { "settings": { "hvacMode": mode } }
                });
                let mut a = Args::new();
                a.insert("mode".into(), json!(mode));
                vec![
                    HostCall::Http(auth(inst, HttpRequest::new("POST", API).json(body.to_string()))),
                    HostCall::notify(1, "mode_changed", a),
                ]
            }
            "set_fan_mode" => {
                let Some(mode) = args.get("mode").and_then(Value::as_str) else {
                    return vec![HostCall::warn("ecobee: no fan mode")];
                };
                let Some(id) = Self::identifier(inst) else {
                    return vec![HostCall::warn("ecobee: no Thermostat identifier")];
                };
                let body = json!({
                    "selection": { "selectionType": "thermostats", "selectionMatch": id },
                    "functions": [{
                        "type": "setHold",
                        "params": {
                            "holdType": "nextTransition",
                            "heatHoldTemp": c_to_f10(heat),
                            "coolHoldTemp": c_to_f10(cool),
                            "fan": mode,
                        }
                    }]
                });
                vec![HostCall::Http(auth(
                    inst,
                    HttpRequest::new("POST", API).json(body.to_string()),
                ))]
            }
            "set_hold" => {
                let on = args.get("hold").and_then(Value::as_bool).unwrap_or(false);
                let Some(id) = Self::identifier(inst) else {
                    return vec![HostCall::warn("ecobee: no Thermostat identifier")];
                };
                let body = if on {
                    json!({
                        "selection": { "selectionType": "thermostats", "selectionMatch": id },
                        "functions": [{ "type": "setHold", "params": {
                            "holdType": "indefinite",
                            "heatHoldTemp": c_to_f10(heat),
                            "coolHoldTemp": c_to_f10(cool) }}]
                    })
                } else {
                    json!({
                        "selection": { "selectionType": "thermostats", "selectionMatch": id },
                        "functions": [{ "type": "resumeProgram", "params": { "resumeAll": false }}]
                    })
                };
                vec![HostCall::Http(auth(
                    inst,
                    HttpRequest::new("POST", API).json(body.to_string()),
                ))]
            }
            other => vec![HostCall::warn(format!("ecobee: unhandled `{other}`"))],
        }
    }

    /// A poll came back. Ecobee returns the thermostat, its runtime, and its remote sensors
    /// in one document — we fan that out to the right bindings.
    fn on_event(
        &self,
        inst: &mut Instance,
        _control: LocalId,
        note: &str,
        args: &Args,
    ) -> Vec<HostCall> {
        if note != "http_response" {
            return Vec::new();
        }
        let Some(doc) = args.get("body") else {
            return Vec::new();
        };
        let Some(t) = doc
            .get("thermostatList")
            .and_then(|l| l.as_array())
            .and_then(|l| l.first())
        else {
            return Vec::new();
        };
        let mut out = Vec::new();

        if let Some(temp) = t.pointer("/runtime/actualTemperature").and_then(Value::as_i64) {
            let c = f10_to_c(temp);
            let mut a = Args::new();
            a.insert("celsius".into(), json!(c));
            out.push(HostCall::notify(1, "temperature_changed", a));
            let mut s = Args::new();
            s.insert("value".into(), json!(c));
            out.push(HostCall::notify(3, "value_changed", s));
        }
        if let Some(h) = t.pointer("/runtime/actualHumidity").and_then(Value::as_i64) {
            let mut a = Args::new();
            a.insert("percent".into(), json!(h as f64));
            out.push(HostCall::notify(1, "humidity_changed", a));
        }
        if let Some(heat) = t.pointer("/runtime/desiredHeat").and_then(Value::as_i64) {
            inst.scratch.insert("heat_c".into(), json!(f10_to_c(heat)));
        }
        if let Some(cool) = t.pointer("/runtime/desiredCool").and_then(Value::as_i64) {
            inst.scratch.insert("cool_c".into(), json!(f10_to_c(cool)));
        }
        if let Some(mode) = t.pointer("/settings/hvacMode").and_then(Value::as_str) {
            let mut a = Args::new();
            a.insert("mode".into(), json!(mode));
            out.push(HostCall::notify(1, "mode_changed", a));
        }
        // The thermostat's own occupancy sensor lives in the remoteSensors list too, as the
        // one whose type is "thermostat".
        if let Some(sensors) = t.get("remoteSensors").and_then(Value::as_array)
            && let Some(built_in) = sensors
                .iter()
                .find(|s| s.get("type").and_then(Value::as_str) == Some("thermostat"))
            && let Some(occ) = read_occupancy(built_in)
        {
            let mut a = Args::new();
            a.insert("detected".into(), json!(occ));
            out.push(HostCall::notify(2, "detected_changed", a));
        }
        out
    }

    fn on_bind(&self, inst: &mut Instance) -> Vec<HostCall> {
        let Some(id) = Self::identifier(inst) else {
            return vec![HostCall::warn(
                "ecobee: set the Thermostat identifier and Refresh token on this device",
            )];
        };
        let selection = json!({
            "selection": {
                "selectionType": "thermostats",
                "selectionMatch": id,
                "includeRuntime": true,
                "includeSettings": true,
                "includeSensors": true,
            }
        });
        vec![HostCall::Http(auth(
            inst,
            HttpRequest::new("GET", format!("{API}?json={selection}")),
        ))]
    }
}

/// Ecobee reports every sensor value as a `{type, value}` pair in a list, with occupancy as
/// the *string* "true"/"false" rather than a bool.
fn read_occupancy(sensor: &Value) -> Option<bool> {
    sensor
        .get("capability")?
        .as_array()?
        .iter()
        .find(|c| c.get("type").and_then(Value::as_str) == Some("occupancy"))
        .and_then(|c| c.get("value"))
        .and_then(Value::as_str)
        .map(|v| v == "true")
}

fn read_temperature_c(sensor: &Value) -> Option<f64> {
    let raw = sensor
        .get("capability")?
        .as_array()?
        .iter()
        .find(|c| c.get("type").and_then(Value::as_str) == Some("temperature"))
        .and_then(|c| c.get("value"))
        .and_then(Value::as_str)?;
    // An unreachable sensor reports "unknown" rather than omitting the field.
    raw.parse::<i64>().ok().map(f10_to_c)
}

impl DriverModule for EcobeeRemoteSensor {
    fn on_command(
        &self,
        _inst: &mut Instance,
        _proxy: LocalId,
        cmd: &str,
        _args: &Args,
    ) -> Vec<HostCall> {
        vec![HostCall::warn(format!(
            "ecobee sensor is read-only, got `{cmd}`"
        ))]
    }

    fn on_event(
        &self,
        inst: &mut Instance,
        _control: LocalId,
        note: &str,
        args: &Args,
    ) -> Vec<HostCall> {
        if note != "http_response" {
            return Vec::new();
        }
        let want = inst.property("Sensor id").as_str().unwrap_or("").to_string();
        let Some(sensor) = args
            .get("body")
            .and_then(|d| d.get("thermostatList"))
            .and_then(Value::as_array)
            .and_then(|l| l.first())
            .and_then(|t| t.get("remoteSensors"))
            .and_then(Value::as_array)
            .and_then(|s| {
                s.iter()
                    .find(|s| s.get("id").and_then(Value::as_str) == Some(&want))
            })
        else {
            return Vec::new();
        };

        let mut out = Vec::new();
        if let Some(occ) = read_occupancy(sensor)
            && inst.scratch.get("occupied").and_then(Value::as_bool) != Some(occ)
        {
            inst.scratch.insert("occupied".into(), json!(occ));
            let mut a = Args::new();
            a.insert("detected".into(), json!(occ));
            out.push(HostCall::notify(1, "detected_changed", a));
        }
        if let Some(c) = read_temperature_c(sensor) {
            let mut a = Args::new();
            a.insert("value".into(), json!(c));
            out.push(HostCall::notify(2, "value_changed", a));
        }
        out
    }
}

export_driver!(EcobeeRemoteSensor);
