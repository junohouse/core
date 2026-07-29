//! Finding devices that are actually there.
//!
//! Nothing in this module invents a device. A thing appears in the list because it answered
//! on the network, and adoption fails if it stops answering between the two — a controller
//! that lists hardware you do not own is worse than one that lists nothing.
//!
//! | Method | Finds |
//! | --- | --- |
//! | SSDP (`M-SEARCH` on 239.255.255.250:1900) | Hue bridges, Roku players and TVs |
//! | Direct probe of an address | Anything, including Caséta, which announces nothing useful |
//!
//! Ecobee is a cloud service reached over HTTPS and cannot be probed by this build; it is
//! added by hand once its OAuth tokens exist.

use crate::driver::DeviceId;
use crate::io::{Http, Line};
use crate::project::RoomId;
use crate::runtime::Runtime;
use crate::driver::host::HttpRequest;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::net::UdpSocket;
use std::time::{Duration, Instant};

/// Something that answered. Every field came off the wire.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Found {
    /// What to call it in a conversation — model and address, so two of the same are distinct.
    pub name: String,
    pub kind: String,
    pub address: String,
    pub driver_id: String,
    /// Filled in from the probe: bridge address, light id, integration id.
    #[serde(default)]
    pub properties: BTreeMap<String, Value>,
    /// What still has to be supplied before this can be adopted — a Hue key, a Caséta id.
    #[serde(default)]
    pub needs: Vec<String>,
    /// Anything the installer should know: "press the link button first".
    #[serde(default)]
    pub note: Option<String>,
}

// ---------------------------------------------------------------------------------------
// SSDP
// ---------------------------------------------------------------------------------------

/// Broadcast an `M-SEARCH` and collect who replies.
///
/// Returns `(address, headers)` per responder. Unicast replies come back to the socket we
/// sent from, which is why this binds `0.0.0.0:0` and reads rather than joining a group.
pub fn ssdp(search_target: &str, wait: Duration) -> Vec<(String, String)> {
    let Ok(socket) = UdpSocket::bind("0.0.0.0:0") else {
        return Vec::new();
    };
    socket.set_read_timeout(Some(Duration::from_millis(400))).ok();
    let _ = socket.set_broadcast(true);

    let msg = format!(
        "M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nMAN: \"ssdp:discover\"\r\n\
         MX: 2\r\nST: {search_target}\r\n\r\n"
    );
    // Ask more than once: SSDP is UDP and the first datagram is routinely dropped.
    for _ in 0..2 {
        let _ = socket.send_to(msg.as_bytes(), "239.255.255.250:1900");
    }

    let mut seen: BTreeMap<String, String> = BTreeMap::new();
    let deadline = Instant::now() + wait;
    let mut buf = [0u8; 2048];
    while Instant::now() < deadline {
        match socket.recv_from(&mut buf) {
            Ok((n, from)) => {
                let text = String::from_utf8_lossy(&buf[..n]).to_string();
                seen.insert(from.ip().to_string(), text);
            }
            Err(_) => continue, // read timeout; keep waiting until the deadline
        }
    }
    seen.into_iter().collect()
}

fn header<'a>(headers: &'a str, name: &str) -> Option<&'a str> {
    headers.lines().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        k.trim().eq_ignore_ascii_case(name).then(|| v.trim())
    })
}

// ---------------------------------------------------------------------------------------
// Probes — is this specific thing there, and what is it?
// ---------------------------------------------------------------------------------------

/// Ask an address what it is. Used by discovery and by "add by IP" alike.
pub fn probe(address: &str) -> Vec<Found> {
    let mut out = Vec::new();
    if let Some(f) = probe_hue(address) {
        out.push(f);
    }
    if let Some(f) = probe_roku(address) {
        out.push(f);
    }
    if let Some(f) = probe_caseta(address) {
        out.push(f);
    }
    out
}

/// A Hue bridge answers `/api/config` unauthenticated with its name and model.
pub fn probe_hue(address: &str) -> Option<Found> {
    let r = Http::request(&HttpRequest::new(
        "GET",
        format!("http://{address}/api/config"),
    ))
    .ok()?;
    let config: Value = serde_json::from_str(&r.body).ok()?;
    let model = config.get("modelid")?.as_str()?.to_string();
    if !model.starts_with("BSB") {
        return None; // only a bridge answers with a BSB model id
    }
    let name = config
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("Hue Bridge");

    Some(Found {
        name: format!("{name} ({address})"),
        kind: "Philips Hue bridge".into(),
        address: address.to_string(),
        driver_id: "signify.hue.bulb".into(),
        properties: [("Bridge address".to_string(), json!(address))].into(),
        needs: vec!["Application key".into()],
        note: Some(
            "Press the bridge's link button, then pair — the key cannot be issued without it."
                .into(),
        ),
    })
}

/// A Roku answers ECP on 8060 with its model and serial.
pub fn probe_roku(address: &str) -> Option<Found> {
    let r = Http::request(&HttpRequest::new(
        "GET",
        format!("http://{address}:8060/query/device-info"),
    ))
    .ok()?;
    if !r.body.contains("<device-info>") {
        return None;
    }
    let tag = |name: &str| {
        let open = format!("<{name}>");
        let close = format!("</{name}>");
        let start = r.body.find(&open)? + open.len();
        let end = r.body[start..].find(&close)? + start;
        Some(r.body[start..end].trim().to_string())
    };
    let model = tag("model-name").unwrap_or_else(|| "Roku".into());
    // A Roku TV reports a display; a stick does not. They get different drivers because a
    // stick has no volume or inputs to offer.
    let is_tv = tag("is-tv").as_deref() == Some("true")
        || r.body.contains("<supports-ethernet>") && tag("device-type").as_deref() == Some("tv");

    Some(Found {
        name: format!("{model} ({address})"),
        kind: if is_tv { "Roku TV" } else { "Roku player" }.into(),
        address: address.to_string(),
        driver_id: if is_tv { "roku.tv" } else { "roku.player" }.into(),
        properties: [
            ("Address".to_string(), json!(address)),
            ("Port".to_string(), json!(8060)),
        ]
        .into(),
        needs: Vec::new(),
        note: None,
    })
}

/// A Caséta Smart Bridge PRO holds TCP 23 open and greets with a login prompt. The plain
/// Caséta bridge does not listen at all, which is the single most common reason one of these
/// installs does not work — so say that rather than reporting nothing.
pub fn probe_caseta(address: &str) -> Option<Found> {
    let mut line = Line::connect(address, 23).ok()?;
    let greeting = line.read_available(Duration::from_millis(700));
    if !greeting.to_lowercase().contains("login") {
        return None;
    }
    Some(Found {
        name: format!("Caséta Smart Bridge PRO ({address})"),
        kind: "Lutron Caséta bridge".into(),
        address: address.to_string(),
        driver_id: "lutron.caseta.dimmer".into(),
        properties: [
            ("Bridge address".to_string(), json!(address)),
            ("Default fade".to_string(), json!(1)),
        ]
        .into(),
        needs: vec!["Integration id".into()],
        note: Some(
            "Each dimmer needs its Integration ID from the bridge's integration report."
                .into(),
        ),
    })
}

// ---------------------------------------------------------------------------------------
// Scanning
// ---------------------------------------------------------------------------------------

/// Everything on the network right now, from SSDP plus a probe of each responder.
pub fn scan(rt: &Runtime) -> Vec<Found> {
    let mut found: Vec<Found> = Vec::new();

    // Roku answers a targeted search; Hue answers the generic one.
    for (address, headers) in ssdp("roku:ecp", Duration::from_millis(1500)) {
        if header(&headers, "ST").is_some_and(|st| st.contains("roku"))
            && let Some(f) = probe_roku(&address)
        {
            found.push(f);
        }
    }
    for (address, headers) in ssdp("upnp:rootdevice", Duration::from_millis(1500)) {
        let server = header(&headers, "SERVER").unwrap_or("");
        if server.contains("IpBridge")
            && let Some(f) = probe_hue(&address)
        {
            found.push(f);
        }
    }

    found.retain(|f| rt.driver_loaded(&f.driver_id) && !already_adopted(rt, f));
    found
}

/// Probe one address by hand. For Caséta, and for anything on a network where multicast is
/// blocked — which is most guest and enterprise Wi-Fi.
pub fn scan_address(rt: &Runtime, address: &str) -> Vec<Found> {
    probe(address)
        .into_iter()
        .filter(|f| rt.driver_loaded(&f.driver_id) && !already_adopted(rt, f))
        .collect()
}

/// The identifying property for each driver, so two identical bulbs stay distinct.
fn identity_key(driver_id: &str) -> &'static str {
    match driver_id {
        "signify.hue.bulb" => "Light id",
        "lutron.caseta.dimmer" => "Integration id",
        "ecobee.remote_sensor" => "Sensor id",
        "ecobee.thermostat" => "Thermostat identifier",
        _ => "Address",
    }
}

fn already_adopted(rt: &Runtime, found: &Found) -> bool {
    let key = identity_key(&found.driver_id);
    let Some(value) = found.properties.get(key) else {
        // Without an identity there is nothing to compare, so it is always still on offer —
        // a Hue bridge stays listed because each bulb behind it is a separate device.
        return false;
    };
    rt.project.devices.iter().any(|d| {
        d.driver_id == found.driver_id
            && rt
                .instance(d.id)
                .is_some_and(|i| i.properties.get(key) == Some(value))
    })
}

// ---------------------------------------------------------------------------------------
// Pairing and enumeration
// ---------------------------------------------------------------------------------------

/// Ask a Hue bridge for an application key. Fails until the link button is pressed, which is
/// the bridge telling us someone with physical access approved this.
pub fn hue_pair(address: &str) -> Result<String, String> {
    let response = Http::request(
        &HttpRequest::new("POST", format!("http://{address}/api"))
            .json(json!({ "devicetype": "juno#controller" }).to_string()),
    )
    .map_err(|e| format!("cannot reach the bridge: {e}"))?;

    let parsed: Value = serde_json::from_str(&response.body)
        .map_err(|_| format!("the bridge answered something unexpected: {}", response.body))?;
    let first = parsed.get(0).ok_or("the bridge answered nothing")?;

    if let Some(key) = first.pointer("/success/username").and_then(Value::as_str) {
        return Ok(key.to_string());
    }
    let description = first
        .pointer("/error/description")
        .and_then(Value::as_str)
        .unwrap_or("unknown error");
    Err(if description.contains("link button") {
        "press the link button on the bridge, then try again".to_string()
    } else {
        description.to_string()
    })
}

/// Every bulb the bridge knows about. This is what adoption offers — real lights, read from
/// the hardware, not a list anyone typed.
pub fn hue_lights(address: &str, key: &str) -> Result<Vec<Found>, String> {
    let response = Http::request(&HttpRequest::new(
        "GET",
        format!("http://{address}/api/{key}/lights"),
    ))
    .map_err(|e| format!("cannot reach the bridge: {e}"))?;

    let parsed: Value = serde_json::from_str(&response.body)
        .map_err(|_| "the bridge did not return a light list".to_string())?;
    if parsed.get(0).and_then(|e| e.get("error")).is_some() {
        return Err("that application key was rejected — pair again".into());
    }
    let map = parsed
        .as_object()
        .ok_or("the bridge did not return a light list")?;

    Ok(map
        .iter()
        .map(|(id, light)| {
            let name = light
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("Hue light");
            Found {
                name: format!("{name} (Hue {id})"),
                kind: light
                    .get("type")
                    .and_then(Value::as_str)
                    .unwrap_or("Hue light")
                    .to_string(),
                address: address.to_string(),
                driver_id: "signify.hue.bulb".into(),
                properties: [
                    ("Bridge address".to_string(), json!(address)),
                    ("Application key".to_string(), json!(key)),
                    ("Light id".to_string(), json!(id)),
                ]
                .into(),
                needs: Vec::new(),
                note: None,
            }
        })
        .collect())
}

/// Confirm a Caséta dimmer is really at that integration id before adopting it.
pub fn caseta_check(address: &str, integration_id: i64) -> Result<u8, String> {
    let mut line = Line::connect(address, 23)?;
    let _ = line.read_available(Duration::from_millis(500)); // login prompt
    line.send(format!("?OUTPUT,{integration_id},1\r\n").as_bytes())?;
    let heard = line.read_available(Duration::from_millis(900));

    for l in heard.split(['\r', '\n']).filter(|l| !l.is_empty()) {
        let parts: Vec<&str> = l.trim().trim_start_matches('~').split(',').collect();
        if parts.len() >= 4
            && parts[0] == "OUTPUT"
            && parts[1].parse::<i64>() == Ok(integration_id)
            && let Ok(level) = parts[3].trim().parse::<f64>()
        {
            return Ok(level.round().clamp(0.0, 100.0) as u8);
        }
    }
    Err(format!(
        "the bridge did not report an output {integration_id} — check the integration report, \
         and that this is a Smart Bridge PRO"
    ))
}

// ---------------------------------------------------------------------------------------
// Adoption
// ---------------------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub struct Adopted {
    pub device: DeviceId,
    pub name: String,
    pub bindings: Vec<String>,
    /// What the device said when we checked it. Proof it is really there.
    pub verified: String,
}

/// Set a device up — but only after confirming it answers.
///
/// The check is the point. Adopting something unreachable produces a project full of devices
/// that look configured and do nothing, which is the failure mode that makes people distrust
/// the whole system.
pub fn adopt(
    rt: &mut Runtime,
    found: &Found,
    room: RoomId,
    call_it: Option<&str>,
) -> Result<Adopted, String> {
    if !found.needs.is_empty() {
        return Err(format!(
            "{} still needs {} before it can be set up",
            found.name,
            found.needs.join(", ")
        ));
    }
    if !rt.driver_loaded(&found.driver_id) {
        return Err(format!("no driver `{}` is installed", found.driver_id));
    }

    let verified = verify(found)?;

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

    // A multi-proxy device needs distinguishable controls: "Bedroom Sensor Occupancy", not
    // two things both called "Bedroom Sensor".
    if bindings.len() > 1 {
        let suffixes: Vec<Option<String>> = rt
            .manifest_of(device)
            .map(|m| m.proxy.iter().map(|p| p.name.clone()).collect())
            .unwrap_or_default();
        for (i, (id, _)) in bindings.iter().enumerate() {
            if let Some(Some(suffix)) = suffixes.get(i)
                && let Some(b) = rt.project.bindings.iter_mut().find(|b| b.id == *id)
            {
                b.name = format!("{name} {suffix}");
            }
        }
    }

    Ok(Adopted {
        device,
        name,
        bindings: rt
            .project
            .bindings_of(device)
            .map(|b| b.name.clone())
            .collect(),
        verified,
    })
}

/// Talk to the device and report what it said. Errors are the reason not to adopt.
pub fn verify(found: &Found) -> Result<String, String> {
    match found.driver_id.as_str() {
        "signify.hue.bulb" => {
            let address = found
                .properties
                .get("Bridge address")
                .and_then(Value::as_str)
                .ok_or("no bridge address")?;
            let key = found
                .properties
                .get("Application key")
                .and_then(Value::as_str)
                .ok_or("no application key")?;
            let id = found
                .properties
                .get("Light id")
                .and_then(Value::as_str)
                .ok_or("no light id")?;

            let r = Http::request(&HttpRequest::new(
                "GET",
                format!("http://{address}/api/{key}/lights/{id}"),
            ))
            .map_err(|e| format!("cannot reach the bridge: {e}"))?;
            let light: Value = serde_json::from_str(&r.body)
                .map_err(|_| "the bridge answered unexpectedly".to_string())?;
            if light.get(0).and_then(|e| e.get("error")).is_some() {
                return Err(format!("the bridge does not have a light {id}"));
            }
            let on = light
                .pointer("/state/on")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let reachable = light
                .pointer("/state/reachable")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            if !reachable {
                return Err(format!(
                    "the bridge knows light {id} but cannot reach it — is it powered?"
                ));
            }
            Ok(format!("bridge reports it {}", if on { "on" } else { "off" }))
        }

        "lutron.caseta.dimmer" => {
            let address = found
                .properties
                .get("Bridge address")
                .and_then(Value::as_str)
                .ok_or("no bridge address")?;
            let id = match found.properties.get("Integration id") {
                Some(Value::Number(n)) => n.as_i64().ok_or("bad integration id")?,
                Some(Value::String(s)) => s.parse().map_err(|_| "bad integration id")?,
                _ => return Err("no integration id".into()),
            };
            let level = caseta_check(address, id)?;
            Ok(format!("bridge reports output {id} at {level}%"))
        }

        "roku.tv" | "roku.player" => {
            let address = found
                .properties
                .get("Address")
                .and_then(Value::as_str)
                .ok_or("no address")?;
            let r = Http::request(&HttpRequest::new(
                "GET",
                format!("http://{address}:8060/query/device-info"),
            ))
            .map_err(|e| format!("cannot reach it: {e}"))?;
            if !r.body.contains("<device-info>") {
                return Err("that address is not a Roku".into());
            }
            Ok("answered ECP".into())
        }

        // Cloud devices cannot be reached by this build; refuse rather than pretend.
        other => Err(format!(
            "`{other}` cannot be verified over the LAN — it is a cloud service and needs TLS, \
             which this build does not have"
        )),
    }
}
