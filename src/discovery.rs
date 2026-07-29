//! Finding devices, and adopting them into the project.
//!
//! Discovery is what turns "install a home automation system" from a data-entry job into a
//! conversation. A device announces itself; core matches it against the installed drivers'
//! `[discovery]` blocks; the installer — or the assistant — says which room it is in.
//!
//! ponytail: the discovery *sources* here are a seeded list, not live mDNS/SSDP/SDDP. The
//! matching, adoption, and property-filling below are the real logic and do not change when
//! the sockets land — swap [`sources`] for live probes and everything downstream still works.

use crate::driver::DeviceId;
use crate::project::RoomId;
use crate::runtime::Runtime;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Something seen on the network, before anyone has decided what it is for.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Found {
    /// How the household will be asked about it — a name a person can repeat out loud.
    pub name: String,
    /// What it appears to be, for display.
    pub kind: String,
    pub address: String,
    /// The driver that claims it.
    pub driver_id: String,
    /// Properties this device needs, already filled in from what the probe learned.
    #[serde(default)]
    pub properties: std::collections::BTreeMap<String, Value>,
    /// What the device answers the first time its driver asks. A real Roku replies to
    /// `/query/apps` with its channel list; until the I/O layer lands, that reply is seeded
    /// here so an adopted device is immediately usable rather than blank.
    ///
    /// ponytail: delete this field when `Event::Http` is actually sent — the driver already
    /// parses the same response, so nothing else changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe: Option<Value>,
}

/// What is on the network.
///
/// The seeded set matches the demo kit: two Caséta dimmers, two Hue bulbs, an ecobee
/// thermostat with two remote sensors, and two Roku TVs.
pub fn sources() -> Vec<Found> {
    let mut out = Vec::new();

    let hue = |name: &str, id: &str| Found {
        name: name.into(),
        kind: "Philips Hue bulb".into(),
        address: "10.0.0.5".into(),
        driver_id: "signify.hue.bulb".into(),
        properties: [
            ("Bridge address".to_string(), json!("10.0.0.5")),
            ("Application key".to_string(), json!("demo-key")),
            ("Light id".to_string(), json!(id)),
        ]
        .into(),
        probe: None,
    };
    out.push(hue("Hue bulb 1", "hue-1"));
    out.push(hue("Hue bulb 2", "hue-2"));

    let caseta = |name: &str, id: i64| Found {
        name: name.into(),
        kind: "Lutron Caséta dimmer".into(),
        address: "10.0.0.9".into(),
        driver_id: "lutron.caseta.dimmer".into(),
        properties: [
            ("Bridge address".to_string(), json!("10.0.0.9")),
            ("Integration id".to_string(), json!(id)),
            ("Default fade".to_string(), json!(1)),
        ]
        .into(),
        // A Caséta bridge answers `?OUTPUT` with the dimmer's current level.
        probe: Some(json!({ "data": format!("~OUTPUT,{id},1,0.00\r\n") })),
    };
    out.push(caseta("Caseta dimmer 1", 7));
    out.push(caseta("Caseta dimmer 2", 12));

    out.push(Found {
        name: "Ecobee thermostat".into(),
        kind: "Ecobee thermostat".into(),
        address: "10.0.0.20".into(),
        driver_id: "ecobee.thermostat".into(),
        properties: [
            ("Thermostat identifier".to_string(), json!("511900000000")),
            ("Refresh token".to_string(), json!("demo-token")),
        ]
        .into(),
        probe: Some(json!({ "body": {
            "thermostatList": [{
                "runtime": { "actualTemperature": 712, "actualHumidity": 44,
                             "desiredHeat": 690, "desiredCool": 750 },
                "settings": { "hvacMode": "heat" },
                "remoteSensors": [{ "id": "rs:100", "type": "thermostat",
                    "capability": [{ "type": "occupancy", "value": "false" }] }]
            }]
        }})),
    });

    let sensor = |name: &str, id: &str| Found {
        name: name.into(),
        kind: "Ecobee motion sensor".into(),
        address: "10.0.0.20".into(),
        driver_id: "ecobee.remote_sensor".into(),
        properties: [
            ("Thermostat identifier".to_string(), json!("511900000000")),
            ("Sensor id".to_string(), json!(id)),
        ]
        .into(),
        probe: Some(json!({ "body": {
            "thermostatList": [{ "remoteSensors": [
                { "id": id, "capability": [
                    { "type": "occupancy", "value": "false" },
                    { "type": "temperature", "value": "700" } ] }] }]
        }})),
    };
    out.push(sensor("Motion sensor 1", "rs:100"));
    out.push(sensor("Motion sensor 2", "rs:200"));

    let roku = |name: &str, addr: &str| Found {
        name: name.into(),
        kind: "Roku TV".into(),
        address: addr.into(),
        driver_id: "roku.tv".into(),
        properties: [
            ("Address".to_string(), json!(addr)),
            ("Port".to_string(), json!(8060)),
        ]
        .into(),
        // What `/query/apps` returns. This is why "watch Netflix" works on a Roku the moment
        // it is adopted — the channel list comes off the device, not out of Juno.
        probe: Some(json!({ "body": concat!(
            "<apps>",
            r#"<app id="12" type="appl" version="4.1.218">Netflix</app>"#,
            r#"<app id="837" type="appl" version="2.9.1">YouTube</app>"#,
            r#"<app id="13" type="appl" version="13.1.0">Prime Video</app>"#,
            r#"<app id="291097" type="appl" version="2.4.0">Disney+</app>"#,
            r#"<app id="61322" type="appl" version="9.2.0">Max</app>"#,
            r#"<app id="151908" type="appl" version="6.1.0">Spotify</app>"#,
            r#"<app id="tvinput.hdmi1" type="tvin" version="1.0.0">HDMI 1</app>"#,
            "</apps>",
        )})),
    };
    out.push(roku("Roku TV 1", "10.0.0.31"));
    out.push(roku("Roku TV 2", "10.0.0.32"));

    out
}

/// Discovered things that are not already set up.
///
/// A device is "already set up" when a device exists with the same driver *and* the same
/// identifying property — otherwise adopting two identical bulbs would hide the second one.
pub fn pending(rt: &Runtime) -> Vec<Found> {
    sources()
        .into_iter()
        .filter(|found| {
            // Only offer drivers this controller can actually run.
            rt.driver_loaded(&found.driver_id) && !already_adopted(rt, found)
        })
        .collect()
}

fn identity_of(found: &Found) -> Option<(&'static str, &Value)> {
    for key in [
        "Light id",
        "Integration id",
        "Sensor id",
        "Thermostat identifier",
        "Address",
    ] {
        if let Some(v) = found.properties.get(key) {
            // Leaked as a &'static str for the message; the value is what matters.
            let k: &'static str = match key {
                "Light id" => "Light id",
                "Integration id" => "Integration id",
                "Sensor id" => "Sensor id",
                "Thermostat identifier" => "Thermostat identifier",
                _ => "Address",
            };
            return Some((k, v));
        }
    }
    None
}

fn already_adopted(rt: &Runtime, found: &Found) -> bool {
    let Some((key, value)) = identity_of(found) else {
        return false;
    };
    rt.project.devices.iter().any(|d| {
        d.driver_id == found.driver_id
            && rt
                .instance(d.id)
                .is_some_and(|i| i.properties.get(key) == Some(value))
    })
}

#[derive(Debug, Clone, Serialize)]
pub struct Adopted {
    pub device: DeviceId,
    pub name: String,
    /// The controls this device now offers, by name.
    pub bindings: Vec<String>,
}

/// Set a discovered device up, fill in what the probe learned, and put it in a room.
pub fn adopt(
    rt: &mut Runtime,
    found_name: &str,
    room: RoomId,
    call_it: Option<&str>,
) -> Result<Adopted, String> {
    let found = pending(rt)
        .into_iter()
        .find(|f| f.name.eq_ignore_ascii_case(found_name.trim()))
        .or_else(|| {
            // People repeat these names loosely; match on a prefix too.
            pending(rt).into_iter().find(|f| {
                f.name
                    .to_lowercase()
                    .starts_with(&found_name.trim().to_lowercase())
            })
        })
        .ok_or_else(|| format!("nothing on the network is called `{found_name}`"))?;

    let name = call_it.unwrap_or(&found.name).to_string();
    let device = rt.add_device(&found.driver_id, &name)?;

    for (key, value) in &found.properties {
        rt.set_property(device, key, value.clone());
    }

    let bindings: Vec<(u32, String)> = rt
        .project
        .bindings_of(device)
        .map(|b| (b.id, b.name.clone()))
        .collect();
    for (id, _) in &bindings {
        rt.project.assign(room, *id);
    }

    // Give a multi-proxy device meaningful per-binding names once it has a household name:
    // "Ecobee thermostat — Occupancy" rather than two things both called "Ecobee thermostat".
    if bindings.len() > 1 {
        let manifest_names: Vec<Option<String>> = rt
            .manifest_of(device)
            .map(|m| m.proxy.iter().map(|p| p.name.clone()).collect())
            .unwrap_or_default();
        for (i, (id, _)) in bindings.iter().enumerate() {
            if let Some(Some(suffix)) = manifest_names.get(i)
                && let Some(b) = rt.project.bindings.iter_mut().find(|b| b.id == *id)
            {
                b.name = format!("{name} {suffix}");
            }
        }
    }

    // Ask the device where it stands rather than assuming.
    let _ = rt.bind_device(device);

    // ...and let it answer. A real device replies over the network; until that path exists,
    // discovery supplies the reply it would have sent.
    if let Some(probe) = &found.probe
        && let Some(map) = probe.as_object()
    {
        let args: crate::driver::Args =
            map.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        let note = if args.contains_key("data") { "rx" } else { "http_response" };
        let _ = rt.deliver(device, note, &args);
    }

    Ok(Adopted {
        device,
        name,
        bindings: rt
            .project
            .bindings_of(device)
            .map(|b| b.name.clone())
            .collect(),
    })
}
