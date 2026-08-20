//! Real LAN discovery — mostly bridges, since a bridge is the one thing worth finding
//! automatically. Nobody should have to type an IP for hardware that is already announcing
//! itself over multicast DNS.
//!
//! Two questions, in order: *what is out there* (the DNS-SD meta-query — see
//! [`service_types`]) and then *who is answering to it*. Asking only about the service types
//! somebody already declared is what made a fresh controller with an empty catalog report an
//! empty network.
//!
//! A silent scan (mDNS blocked, wrong VLAN, the device just isn't there) is not an error —
//! the setup flow already knows how to fall back to asking for an address by hand.

use serde::Serialize;
use std::collections::BTreeMap;
#[cfg(target_os = "macos")]
use std::process::{Command, Stdio};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

// One process, one mDNS socket owner. In particular on macOS, two independent daemons bound to
// 5353 with SO_REUSEPORT can split replies so the advertiser receives a browse response meant
// for the survey (or vice versa). Cloned ServiceDaemon handles all talk to the same worker.
static SHARED_DAEMON: LazyLock<Mutex<Option<mdns_sd::ServiceDaemon>>> =
    LazyLock::new(|| Mutex::new(None));

pub(crate) fn shared_daemon() -> Result<mdns_sd::ServiceDaemon, String> {
    let mut shared = SHARED_DAEMON
        .lock()
        .map_err(|_| "mDNS daemon lock was poisoned".to_string())?;
    if let Some(daemon) = shared.as_ref() {
        return Ok(daemon.clone());
    }
    let daemon = mdns_sd::ServiceDaemon::new().map_err(|e| format!("mDNS: {e}"))?;
    *shared = Some(daemon.clone());
    Ok(daemon)
}

#[derive(Debug, Clone, Serialize)]
pub struct Found {
    pub name: String,
    /// The service type this answered to. Two drivers can both be found over mDNS, so the
    /// match needs to know which browse produced this, not just that something replied.
    #[serde(default)]
    pub service: String,
    pub address: String,
    /// The advertised port. A Hue bridge is always 443 and a driver can assume it, but a
    /// HomeKit accessory picks its own, so dropping this would mean nothing could reach one.
    pub port: u16,
    /// The TXT record, flattened. What is in it is the service's business, not ours — HAP puts
    /// the accessory's pairing id and its "already paired" flag here, and a driver that knows
    /// what they mean can tell someone why pairing would fail *before* they try it.
    pub txt: BTreeMap<String, String>,
}

/// How long to spend asking what service types exist before browsing them.
///
/// Short because a PTR answer to the meta-query comes out of every responder's cache
/// immediately — it is not a resolve, and nothing has to be woken up to answer it.
pub const META_WINDOW: Duration = Duration::from_millis(1200);

/// The DNS-SD meta-query. Every conforming responder answers it with the service types it
/// advertises, which is how a controller finds out what is out there without being told first.
const META_QUERY: &str = "_services._dns-sd._udp";

/// A ceiling on how many types one browse round will chase.
///
/// ponytail: a flat cap, not a priority order. A home LAN advertises a dozen types; anything
/// answering with hundreds is a campus network or something wrong, and browsing all of them
/// would turn a four-second survey into a minute of queries. Sort the declared types first if
/// this ever bites.
const MAX_TYPES: usize = 64;

/// Every service type anything on this network is currently advertising.
///
/// Without this a survey can only ask about types somebody already told core about — the
/// installed manifests and the registry index — so a controller with no drivers yet and an
/// empty or unreachable catalog browses for *nothing* and reports an empty network while a Hue
/// bridge is shouting `_hue._tcp` at it. That is the exact case the survey exists to fix, and
/// it was the common case rather than the corner one: a catalog is empty until somebody
/// publishes to it, and a driver written for one job never appears in one at all.
///
/// SDDP has always listened to everything and let the matching decide. This is the same
/// bargain for mDNS.
pub fn service_types(window: Duration) -> Vec<String> {
    #[cfg(target_os = "macos")]
    if let Some(types) = bonjour_service_types(window) {
        return types;
    }

    let Ok(daemon) = shared_daemon() else {
        return Vec::new();
    };
    let full = format!("{META_QUERY}.local.");
    let Ok(receiver) = daemon.browse(&full) else {
        return Vec::new();
    };

    let mut types = Vec::new();
    let deadline = Instant::now() + window;
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        // The answer to a meta-query is a PTR whose alias is a service type rather than an
        // instance, which arrives as the same event as an ordinary browse hit.
        match receiver.recv_timeout(left) {
            Ok(mdns_sd::ServiceEvent::ServiceFound(_, alias)) => types.push(alias),
            Ok(_) => {}
            Err(_) => break,
        }
    }
    let _ = daemon.stop_browse(&full);
    clean_types(types)
}

/// Trim `_hue._tcp.local.` to `_hue._tcp`, drop anything that is not a service type, dedupe.
fn clean_types(types: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = types
        .into_iter()
        .map(|ty| {
            ty.trim_end_matches('.')
                .trim_end_matches(".local")
                .to_string()
        })
        .filter(|ty| ty.ends_with("._tcp") || ty.ends_with("._udp"))
        // Browsing the meta-query for the meta-query answers itself forever.
        .filter(|ty| ty != META_QUERY)
        .collect();
    out.sort();
    out.dedup();
    out.truncate(MAX_TYPES);
    out
}

#[cfg(target_os = "macos")]
fn bonjour_service_types(window: Duration) -> Option<Vec<String>> {
    let mut child = Command::new("/usr/bin/dns-sd")
        .args(["-B", META_QUERY, "local."])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    std::thread::sleep(window);
    let _ = child.kill();
    let output = child.wait_with_output().ok()?;
    Some(parse_bonjour_types(&String::from_utf8_lossy(&output.stdout)))
}

/// `dns-sd -B` prints one line per type, with the domain and the type split across the last
/// two columns: `... Add 3 14 . _tcp.local. _hue`.
#[cfg(target_os = "macos")]
fn parse_bonjour_types(listing: &str) -> Vec<String> {
    clean_types(
        listing
            .lines()
            .filter_map(|line| {
                let fields = line.split_whitespace().collect::<Vec<_>>();
                // "A/R" is the header row, "Rmv" is a type going away.
                match fields.as_slice() {
                    [_, "Add", _, _, _, domain, name] => Some(format!("{name}.{domain}")),
                    _ => None,
                }
            })
            .collect(),
    )
}

/// Browse exactly these service types for a bounded window and return whatever answered.
///
/// Deliberately only what was asked for. Callers who want to know what is on the network at
/// all ask [`service_types`] first and pass the answer in — see [`super::survey::scan`], which
/// is the one caller that wants everything. The others are looking something specific up (an
/// adapter's coordinator, the AI server) and take the first hit, so a function that quietly
/// returned the whole network would hand them somebody else's television.
pub fn scan(service_types: &[String], window: Duration) -> Vec<Found> {

    // macOS's Local Network privacy gate applies to a launchd agent's raw multicast socket even
    // after the interactive app that installed it was allowed. Bonjour's system resolver is the
    // platform-owned path through that gate, and is also the one `dns-sd` itself uses. Keeping
    // the raw daemon for every other platform preserves the small embedded/Linux deployment.
    #[cfg(target_os = "macos")]
    if let Some(found) = bonjour_scan(service_types, window) {
        return dedupe(found);
    }

    let Ok(daemon) = shared_daemon() else {
        return Vec::new();
    };

    let receivers: Vec<_> = service_types
        .iter()
        .filter_map(|ty| {
            let full = if ty.ends_with(".local.") {
                ty.clone()
            } else {
                format!("{ty}.local.")
            };
            match daemon.browse(&full) {
                Ok(receiver) => Some(receiver),
                Err(error) => {
                    eprintln!("mDNS browse failed for {full}: {error}");
                    None
                }
            }
        })
        .collect();

    let mut found = Vec::new();
    let deadline = Instant::now() + window;
    while Instant::now() < deadline {
        for rx in &receivers {
            while let Ok(event) = rx.try_recv() {
                if let mdns_sd::ServiceEvent::ServiceResolved(info) = event
                    && let Some(addr) = info.get_addresses().iter().find(|a| a.is_ipv4())
                {
                    found.push(Found {
                        name: info.get_fullname().to_string(),
                        // `instance._hue._tcp.local.` — everything after the instance name
                        // is the service type, which the resolved event does not hand over
                        // directly.
                        service: info
                            .get_fullname()
                            .split_once('.')
                            .map(|(_, ty)| {
                                ty.trim_end_matches('.')
                                    .trim_end_matches(".local")
                                    .to_string()
                            })
                            .unwrap_or_default(),
                        address: addr.to_string(),
                        port: info.get_port(),
                        txt: info
                            .get_properties()
                            .iter()
                            .map(|p| (p.key().to_string(), p.val_str().to_string()))
                            .collect(),
                    });
                }
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }

    for ty in service_types {
        let full = if ty.ends_with(".local.") {
            ty.clone()
        } else {
            format!("{ty}.local.")
        };
        let _ = daemon.stop_browse(&full);
    }
    dedupe(found)
}

#[cfg(target_os = "macos")]
fn bonjour_scan(service_types: &[String], window: Duration) -> Option<Vec<Found>> {
    let mut browsers = Vec::new();
    for service in service_types {
        let service = service
            .trim_end_matches('.')
            .trim_end_matches(".local")
            .to_string();
        let child = Command::new("/usr/bin/dns-sd")
            .args(["-Z", &service, "local."])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        browsers.push((service, child));
    }

    std::thread::sleep(window);
    let mut records = Vec::new();
    for (service, mut child) in browsers {
        let _ = child.kill();
        let Ok(output) = child.wait_with_output() else {
            continue;
        };
        records.extend(parse_bonjour_zone(
            &service,
            &String::from_utf8_lossy(&output.stdout),
        ));
    }

    let hosts = records
        .iter()
        .filter_map(|record| record.txt.get("__host").cloned())
        .collect::<std::collections::BTreeSet<_>>();
    let addresses = bonjour_ipv4(&hosts);
    for record in &mut records {
        if let Some(host) = record.txt.remove("__host") {
            record.address = addresses.get(&host).cloned().unwrap_or_default();
        }
    }
    records.retain(|record| !record.address.is_empty());
    Some(records)
}

/// Resolve every host at once.
///
/// One `dns-sd -G` per host and a single wait, not a wait each. Serially this was a second per
/// host, which was invisible while the survey only asked about service types somebody had
/// declared — two or three hosts — and became fifteen seconds the moment it started asking the
/// network what it was advertising.
#[cfg(target_os = "macos")]
fn bonjour_ipv4(hosts: &std::collections::BTreeSet<String>) -> BTreeMap<String, String> {
    let mut lookups = Vec::new();
    for host in hosts {
        if let Ok(child) = Command::new("/usr/bin/dns-sd")
            .args(["-G", "v4", host])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
        {
            lookups.push((host.clone(), child));
        }
    }
    // Responses normally come from mDNSResponder's cache immediately. A second leaves room for
    // a fresh A query.
    if !lookups.is_empty() {
        std::thread::sleep(Duration::from_secs(1));
    }

    let mut out = BTreeMap::new();
    for (host, mut child) in lookups {
        let _ = child.kill();
        let Ok(output) = child.wait_with_output() else {
            continue;
        };
        if let Some(address) = String::from_utf8_lossy(&output.stdout)
            .split_whitespace()
            .find_map(|word| word.parse::<std::net::Ipv4Addr>().ok())
        {
            out.insert(host, address.to_string());
        }
    }
    out
}

/// Parse the stable zone-file form emitted by Apple's `dns-sd -Z`.
#[cfg(target_os = "macos")]
fn parse_bonjour_zone(service: &str, zone: &str) -> Vec<Found> {
    let mut records: BTreeMap<String, Found> = BTreeMap::new();
    for line in zone.lines() {
        let fields = line.split_whitespace().collect::<Vec<_>>();
        let Some(kind) = fields.get(1).copied() else {
            continue;
        };
        match kind {
            "SRV" if fields.len() >= 6 => {
                let Ok(port) = fields[4].parse::<u16>() else {
                    continue;
                };
                let instance = fields[0].to_string();
                records.insert(
                    instance.clone(),
                    Found {
                        name: format!("{}.local.", decode_zone_name(&instance)),
                        service: service.to_string(),
                        address: String::new(),
                        port,
                        txt: BTreeMap::from([(
                            "__host".to_string(),
                            fields[5].to_string(),
                        )]),
                    },
                );
            }
            "TXT" => {
                let Some(record) = records.get_mut(fields[0]) else {
                    continue;
                };
                for value in quoted_zone_values(line) {
                    let Some((key, value)) = value.split_once('=') else {
                        continue;
                    };
                    record.txt.insert(key.to_string(), value.to_string());
                }
            }
            _ => {}
        }
    }
    records.into_values().collect()
}

/// `Joey\\226\\128\\153s` back into `Joey\u{2019}s`.
///
/// Bytes, then one decode at the end. Decoding each escape straight into a `char` looks
/// right and is wrong for everything outside ASCII: an apostrophe is three bytes of UTF-8,
/// and pushing them as three separate chars renders `Joey\u{e2}\u{80}\u{99}s` — which is
/// what the Discovery pane showed for every Apple device on the network.
#[cfg(target_os = "macos")]
fn decode_zone_name(value: &str) -> String {
    let mut out: Vec<u8> = Vec::with_capacity(value.len());
    let bytes = value.as_bytes();
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'\\'
            && at + 3 < bytes.len()
            && bytes[at + 1..at + 4].iter().all(u8::is_ascii_digit)
        {
            // Saturating rather than wrapping: `\255` is a legal escape and 255 does not fit
            // the arithmetic below in a debug build, which panics rather than mis-renders.
            let number = (bytes[at + 1] - b'0') as u32 * 100
                + (bytes[at + 2] - b'0') as u32 * 10
                + (bytes[at + 3] - b'0') as u32;
            out.push(number.min(255) as u8);
            at += 4;
        } else {
            out.push(bytes[at]);
            at += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(target_os = "macos")]
fn quoted_zone_values(line: &str) -> Vec<String> {
    let mut values = Vec::new();
    let mut rest = line;
    while let Some(start) = rest.find('"') {
        rest = &rest[start + 1..];
        let Some(end) = rest.find('"') else {
            break;
        };
        values.push(rest[..end].to_string());
        rest = &rest[end + 1..];
    }
    values
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn apple_zone_output_keeps_identity_port_host_and_txt() {
        let zone = r#"
_hue._tcp PTR Hue\032Bridge\032-\0324D64A8._hue._tcp
Hue\032Bridge\032-\0324D64A8._hue._tcp SRV 0 0 443 0017884d64a8.local.
Hue\032Bridge\032-\0324D64A8._hue._tcp TXT "bridgeid=001788fffe4d64a8" "modelid=BSB002"
"#;
        let found = parse_bonjour_zone("_hue._tcp", zone);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name, "Hue Bridge - 4D64A8._hue._tcp.local.");
        assert_eq!(found[0].port, 443);
        assert_eq!(found[0].txt["__host"], "0017884d64a8.local.");
        assert_eq!(found[0].txt["bridgeid"], "001788fffe4d64a8");
    }

    /// Apple puts the owner's name in the instance, and owners have apostrophes in their names.
    #[test]
    fn a_name_with_a_multibyte_character_survives_decoding() {
        let zone = "\
Joey\\226\\128\\153s\\032MacBook\\032Pro._raop._tcp SRV 0 0 7000 joeys-mbp.local.
";
        let found = parse_bonjour_zone("_raop._tcp", zone);
        assert_eq!(found[0].name, "Joey\u{2019}s MacBook Pro._raop._tcp.local.");
    }

    /// The listing a controller with no drivers and an empty catalog has to work from.
    #[test]
    fn apple_browse_listing_yields_service_types() {
        let listing = "\
Browsing for _services._dns-sd._udp.local.
Timestamp     A/R    Flags  if Domain               Service Type         Instance Name
 1:42:58.417  Add        3  14 .                    _tcp.local.          _hue
 1:42:58.417  Add        3  14 .                    _tcp.local.          _googlecast
 1:42:58.417  Add        3   1 .                    _tcp.local.          _hue
 1:42:58.417  Rmv        3  14 .                    _tcp.local.          _gone
 1:42:58.417  Add        2  14 .                    _udp.local.          _asquic
";
        assert_eq!(
            parse_bonjour_types(listing),
            ["_asquic._udp", "_googlecast._tcp", "_hue._tcp"],
            "one row per type, the header and the withdrawal dropped",
        );
    }
}

/// One entry per service, with the most useful address.
///
/// A responder answers on every interface it has, so the same bridge arrives several times —
/// once per address, including loopback when it is on this machine. Showing a picker with
/// three copies of one bridge, two of them unreachable from anywhere else, is worse than
/// showing one.
fn dedupe(found: Vec<Found>) -> Vec<Found> {
    let routable = |a: &str| !a.starts_with("127.") && !a.starts_with("169.254.") && a != "0.0.0.0";
    let mut best: BTreeMap<String, Found> = BTreeMap::new();
    for f in found {
        match best.get(&f.name) {
            // Prefer an address something else on the network could actually reach.
            Some(kept) if routable(&kept.address) || !routable(&f.address) => {}
            _ => {
                best.insert(f.name.clone(), f);
            }
        }
    }
    best.into_values().collect()
}
