//! What is on the network, and which driver would claim it.
//!
//! The step before setup. [`super`] runs a driver's own wizard once you know which driver you
//! want; this works out which driver that is — including when it is not installed yet.
//!
//! The whole point is that a controller ships with no drivers. Someone opening the box should
//! see their television listed, not an empty screen and a catalog to go shopping in. So the
//! match runs against the *registry index*, which carries every certified driver's discovery
//! hints whether or not its code is here — that is why those hints live in the index at all.
//!
//! Nothing is installed as a side effect of looking. A broadcast on a network is not consent
//! to fetch and load code, so a [`Candidate`] says what *would* be installed and stops there.

use crate::driver::catalog::{self, Discovered, Index, norm_mac};
use crate::runtime::Runtime;
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::time::Duration;

/// How long to listen. Long enough for a bridge that answers slowly, short enough that
/// someone does not think the page has hung — both scans run concurrently, so this is the
/// wait, not twice it.
const WINDOW: Duration = Duration::from_secs(4);

/// One service an address answered on, with the port and TXT *that* service published.
///
/// A device answers on several and they disagree about everything except the address. A VIZIO
/// television publishes `_viziocast._tcp` on 7345, `_airplay._tcp` on 7000, and Chromecast on
/// 8009 — three ports, three TXT records, three names for one set. A row that keeps one of each
/// is right for a picker and wrong for the driver being handed a port to dial.
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct Answer {
    pub service: String,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub port: u16,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub txt: BTreeMap<String, String>,
}

/// Something that answered, and what could drive it.
///
/// `Default` is derived so that adding a field here does not break every literal at once —
/// which `reply` did, and which is the same reason [`driver_sdk::HttpRequest`] and
/// [`driver_sdk::Candidate`] derive it. Nothing constructs a blank one deliberately.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Sighting {
    /// What to call it on screen. The device's own name where it gave one.
    pub name: String,
    pub address: String,
    /// `mdns` or `ssdp` — worth showing, because it explains why something is missing when
    /// multicast is blocked.
    pub via: String,
    /// The service type or search target it answered to.
    pub service: String,
    /// The advertised port, where one was advertised. Kept because it is half of what a
    /// driver's setup flow needs, and re-finding it means another listen window — see
    /// [`Runtime::seed_from_survey`].
    ///
    /// **It is the port of whichever service matched, which is not necessarily the driver's.**
    /// A device announces several, a manifest may claim more than one of them, and only one
    /// sighting is kept per address — so a driver that reads this without checking `service`
    /// dials a port belonging to something else on the same box. A VIZIO claims `_viziocast._tcp`
    /// and `_airplay._tcp`; filed under AirPlay it handed its setup flow **7000**, and pairing
    /// timed out against a television that was answering perfectly on 7345. Read `service` first,
    /// and fall back to the port your own protocol uses.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub port: u16,
    /// A driver already installed that claims this. Nothing to fetch.
    pub installed: Option<String>,
    /// Some driver browses for the service type this answered to.
    ///
    /// The mDNS meta-query asks the network what it advertises and browses all of it, which is
    /// what lets a controller with no drivers and an unreachable catalog find a Hue bridge at
    /// all — see [`super::mdns::service_types`]. The cost of that reach is a page of laptops: a
    /// MacBook answers `_raop._tcp`, an iPhone answers `_remotepairing._tcp`, and nothing will
    /// ever drive either.
    ///
    /// Recorded rather than filtered, because dropping the row would take real things with it —
    /// a television answers on two service types and only one is declared, and the other is how
    /// its setup flow learns which port to pair on. The two arrive in different listen windows,
    /// so no single scan can tell that the second belongs to a device the first already
    /// claimed. So everything heard is kept, and what a person is shown is decided where the
    /// whole picture is: see the configurator's discovery pane.
    ///
    /// Always true of SDDP, SSDP, a probe and a UDP reply — each of those is sent or listened
    /// for on some driver's behalf, so there is nothing there that nobody asked about.
    #[serde(default)]
    pub browsed: bool,
    /// What this would be, as a device class — a proxy name.
    ///
    /// Of the driver the row would actually use: the installed one that claims it, else the
    /// first candidate. So a row can be drawn as what it is rather than as a dot, and the same
    /// mark it will have in the tree the moment it is added. Empty when nothing claims it,
    /// which is exactly the row that has nothing to say about itself.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub kind: String,
    /// Certified drivers that claim it but are not installed yet.
    pub candidates: Vec<Candidate>,
    /// Exactly what the device said about itself, when it said anything.
    ///
    /// Here so that a device nothing claims is still useful: the fields shown are the ones a
    /// `[[discovery.sddp]]` rule matches on, so an integrator looking at an unclaimed row can
    /// read off what to write. Without it, authoring a rule means running a packet capture.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub announced: BTreeMap<String, String>,
    /// The device that reported this, for a find a driver made rather than one heard on the
    /// network — see [`driver_sdk::HostCall::Offers`]. Absent for everything on the wire.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reported_by: Option<driver_sdk::DeviceId>,
    /// What to adopt, for one of those.
    ///
    /// Carried whole because there is nothing to go back and ask: a network sighting can be
    /// re-found by scanning again, and a bulb behind a bridge exists only in what that bridge
    /// last said about it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offer: Option<driver_sdk::Candidate>,
    /// The mesh node this row is, when it is one. Adopted down a different path — a node has
    /// no driver of its own and is driven through its coordinator.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub node: String,
    /// Every service this address answered on, each with its own port and TXT.
    ///
    /// `service`, `port` and `announced` above are one of these, flattened, because a row on
    /// screen is one device and a picker showing a television four times is worse than showing
    /// it once. Which one they are flattened *to* is whichever service answered in the most
    /// recent window — a sample, not a census, so it moves between scans.
    ///
    /// That is fine for a label and wrong for a driver: a setup flow dials the port it is
    /// given. A VIZIO filed under `_airplay._tcp` handed its own flow **7000**, pairing timed
    /// out, and the flow reported the address was wrong about a television answering perfectly
    /// on 7345. So the per-service facts are kept here rather than reduced, and `seed_for` hands
    /// a driver all of them — see `start_seed_with`, which puts the ones that driver's own
    /// manifest asked for first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub answers: Vec<Answer>,
    /// What a `udp` responder actually sent, undecoded.
    ///
    /// Kept so that pressing Add on the row hands the driver's own flow what this window
    /// already heard, rather than making it broadcast again — the same bargain `port` makes
    /// above. Skipped in the survey's own JSON: it is a vendor's bytes, `announced` already
    /// carries whatever of it was printable, and a screenful of numbers per row is not what
    /// somebody scanning the list needs.
    #[serde(skip)]
    pub reply: Vec<u8>,
}

/// Fold what the network just said into what is already known about the same address.
///
/// The new sighting leads, because it is what answered this time. What it cannot be allowed to
/// do is *unsay* things a previous window established, and it does not know it is doing that:
/// one four-second listen is a sample, and a device answering on three services rarely answers
/// on all three at once.
///
/// Replacing the row outright meant a VIZIO alternated between `Living Room`, claimed by its
/// driver — the AirPlay answer — and `V505-H9-5a8aae4d0515af67d4f8a711ee2f17d6`, claimed by
/// nothing, which is the Chromecast answer to the same television. Which one was on screen came
/// down to which service happened to reply in the last four seconds.
///
fn absorb(previous: &mut Sighting, incoming: Sighting) {
    // `describe_scan` only offers a catalog candidate when that *same* driver is not loaded.
    // This is stronger evidence than a silent service response: the device answered again,
    // the live runtime did not claim it, and the catalog supplied the package that would.
    // Carrying an old `installed` value through that transition makes Discovery skip the
    // download and try to open setup for a driver the controller no longer has.
    //
    // Same id is load-bearing. A television can answer one service claimed by its installed
    // driver in one window and another service claimed by a different driver in the next; the
    // second driver's offer does not prove the first driver was uninstalled.
    let offered_after_uninstall = incoming.installed.is_none()
        && previous.installed.as_deref().is_some_and(|installed| {
            incoming
                .candidates
                .iter()
                .any(|candidate| candidate.driver_id == installed)
        });
    let was = std::mem::replace(previous, incoming);
    // Whether a driver claimed each of the two, read before the merging below blurs it. A
    // Caséta bridge answers `_lutron._tcp`, which its driver claims, and `_hap._tcp`, which
    // nothing here does — and the unclaimed half of the same box calls itself something else.
    let claimed = |sighting: &Sighting| {
        sighting.installed.is_some() || !sighting.candidates.is_empty()
    };
    let (was_claimed, now_claimed) = (claimed(&was), claimed(previous));

    // A driver being installed is not something a silent or unrelated service response
    // disproves. A current registry offer does disprove it — see above.
    if previous.installed.is_none() && !offered_after_uninstall {
        previous.installed = was.installed;
    }
    // Nor is a device somebody browses for. A television answers on two service types and only
    // one of them is declared; whichever window heard the declared one is what makes the row
    // worth showing, and the other window must not unsay it.
    previous.browsed |= was.browsed;
    // Nor is a device that answered a broadcast last window and only mDNS this one. The reply
    // is the only place a model number lives for those vendors, and losing it means the flow
    // has to go and ask again.
    if previous.reply.is_empty() {
        previous.reply = was.reply;
    }
    for candidate in was.candidates {
        // The incoming scan leads. Preserve claims learned from a different service, but not
        // an older release of the same driver: Discovery should describe — and fetch — the
        // newest compatible build in the catalog now.
        if !previous
            .candidates
            .iter()
            .any(|current| current.driver_id == candidate.driver_id)
        {
            previous.candidates.push(candidate);
        }
    }
    // The better of the two names, by the same test used within one scan — and, failing that,
    // the one from the service a driver recognised. Which service replies in a four-second
    // window is a sample rather than a census, so without this a bridge alternates between the
    // name its driver's own protocol gave it and whatever the other one calls the same box.
    if (!named_well(&previous.name) && named_well(&was.name)) || (was_claimed && !now_claimed) {
        previous.name = was.name;
    }
    if previous.port == 0 {
        previous.port = was.port;
    }
    for (key, value) in was.announced {
        previous.announced.entry(key).or_insert(value);
    }
    // Union by service, incoming winning. This is the half that must not be flattened: one
    // window rarely hears every service a device offers, so a set that answered `_viziocast`
    // last time and only `_airplay` this time still has to be able to say what port SmartCast
    // is on. Ageing is per *address* — see `merge` — so a service that has genuinely gone stays
    // until the whole row does, which is the same bargain `installed` and `reply` make above.
    for answer in was.answers {
        if !previous.answers.iter().any(|a| a.service == answer.service) {
            previous.answers.push(answer);
        }
    }
    previous.answers.sort_by(|a, b| a.service.cmp(&b.service));
}

/// Whether a name reads as something a person chose.
///
/// Not a guess at meaning — just whether it is an identifier wearing a name's clothes. A device
/// advertises the same hardware under several services and names them inconsistently: `Living
/// Room` over AirPlay, `V505-H9-5a8aae4d0515af67d4f8a711ee2f17d6` over Chromecast,
/// `d9900a93-bbb6-5ac7-9466-a21a1adc6608` over Spotify Connect. All three are the name of that
/// service instance; only one is what somebody called the television.
///
/// A long unbroken run of hex is the tell, and it is the only test here: anything cleverer
/// would start having opinions about languages it cannot read.
fn named_well(name: &str) -> bool {
    if name.parse::<std::net::IpAddr>().is_ok() {
        return false;
    }
    // The honest fallback for a nameless device is its manufacturer and the last three
    // octets of its MAC. Useful enough to tell two identical switches apart, but still an
    // identifier: a later authenticated or driver-reported name must replace it.
    if let Some(last) = name.split_whitespace().next_back() {
        let mac = norm_mac(last);
        if mac.len() == 6 && last.chars().any(|c| matches!(c, ':' | '-')) {
            return false;
        }
    }
    let mut hex = 0usize;
    for c in name.chars() {
        if c.is_ascii_hexdigit() {
            hex += 1;
            if hex >= 12 {
                return false;
            }
        } else if c != '-' {
            // A dash does not break the run, or a UUID would read as five short ones and pass:
            // `5B07FE77-DFCE-44B4-B55A-8C4A1F0D9E22` is not a name somebody typed.
            hex = 0;
        }
    }
    true
}

/// Whether an announced name is the vendor talking rather than the owner.
///
/// A companion to [`named_well`], for the other way a name can fail to be one. That test
/// catches an identifier wearing a name's clothes; this catches a *product* wearing one.
/// `_lutron._tcp` answers to `Lutron Status` on every Caséta bridge ever sold — a service
/// label, the same string in every house — and there is no serial number in it to give it
/// away. What gives it away is that it says the manufacturer's own name back: somebody who
/// names a bridge calls it `Hallway`, not `Lutron` anything. So a name sharing a word with the
/// manufacturer of the driver that claims it is the vendor's, and the driver's own name for
/// the product beats it. Everything else — `Living Room` over AirPlay — is somebody's and
/// survives untouched.
fn vendor_named(name: &str, manufacturer: &str) -> bool {
    // Short words are dropped on both sides: `TV` and `Co` are not evidence of anything.
    let words = |text: &str| {
        text.split(|c: char| !c.is_alphanumeric())
            .filter(|word| word.chars().count() > 2)
            .map(str::to_lowercase)
            .collect::<Vec<_>>()
    };
    let theirs = words(manufacturer);
    !theirs.is_empty() && words(name).iter().any(|word| theirs.contains(word))
}

/// The JSON portion of a vendor discovery reply.
fn reply_json(reply: &[u8]) -> Option<Value> {
    let first = reply.iter().position(|b| *b == b'{')?;
    let last = reply.iter().rposition(|b| *b == b'}')?;
    (first <= last)
        .then(|| serde_json::from_slice(&reply[first..=last]).ok())
        .flatten()
}

/// Pull printable scalar fields out of a discovery document.
fn announced_json(value: &Value, out: &mut BTreeMap<String, String>) {
    let Value::Object(fields) = value else { return };
    for (key, value) in fields {
        let scalar = match value {
            Value::String(value) => Some(value.clone()),
            Value::Number(value) => Some(value.to_string()),
            Value::Bool(value) => Some(value.to_string()),
            _ => None,
        };
        if let Some(value) = scalar.filter(|value| !value.trim().is_empty()) {
            out.entry(key.clone()).or_insert(value);
        } else {
            announced_json(value, out);
        }
    }
}

/// A useful name for a reply that does not expose the name its owner chose.
fn manufacturer_mac_name(
    manufacturer: &str,
    announced: &BTreeMap<String, String>,
) -> Option<String> {
    let mac = announced
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case("mac"))
        .map(|(_, value)| norm_mac(value))
        .filter(|value| value.len() >= 6)?;
    let tail = &mac[mac.len() - 6..];
    let suffix = format!("{}:{}:{}", &tail[0..2], &tail[2..4], &tail[4..6]).to_uppercase();
    let manufacturer = manufacturer.trim();
    (!manufacturer.is_empty()).then(|| format!("{manufacturer} {suffix}"))
}

/// What to call a package holding more than one driver.
///
/// The words the names start with, which for a package is its product: `Roku TV` beside
/// `Roku Player` is `Roku`; `Philips Hue Bridge` beside `Philips Hue Bulb` is `Philips Hue`.
/// Whole words rather than characters, or two drivers called `Screen` and `Screenshot` would
/// share a package called `Screen`.
///
/// Falls back to the first name when they share no leading word — better a name that is one
/// of the things in the package than an empty label. That is also why this never returns
/// something shorter than a word.
fn shared_name(a: &str, b: &str) -> String {
    let shared = a
        .split_whitespace()
        .zip(b.split_whitespace())
        .take_while(|(x, y)| x == y)
        .map(|(x, _)| x)
        .collect::<Vec<_>>()
        .join(" ");
    if shared.is_empty() {
        a.to_string()
    } else {
        shared
    }
}

/// What to call an mDNS hit on screen.
///
/// `Hue Bridge - 6010C6._hue._tcp.local.` is the instance's identity and has to stay whole
/// everywhere it is matched or deduped on; the part before the service type is the bit the
/// owner named, and the only bit worth putting in a sentence addressed to them.
fn instance_name(fullname: &str, service: &str) -> String {
    fullname
        .strip_suffix(&format!(".{service}.local."))
        .unwrap_or(fullname)
        .to_string()
}

impl Sighting {
    /// What this device is, as opposed to where it currently is.
    ///
    /// An address is a lease. Every house here runs DHCP, so the number a bridge answers on
    /// today is not a fact about the bridge — and storing it as though it were is why a
    /// television stops working after a router reboot and a person is told to go and set a
    /// reservation. What does not move is what the device says about itself.
    ///
    /// In order of how much it is worth trusting: a serial number or vendor id out of the
    /// announcement, then SSDP's `USN` (a UUID that survives a reboot), then the mDNS instance
    /// name — which somebody chose and which only changes when they rename it. A name that is
    /// really an identifier is refused as a name but accepted here, since as an identity that
    /// is exactly what it is.
    ///
    /// `None` means nothing said anything durable, and this device can only be followed by its
    /// address — which is the behaviour everything had before.
    pub fn identity(&self) -> Option<String> {
        const FIELDS: &[&str] = &[
            "bridgeid",
            "serialnumber",
            "serial",
            "deviceid",
            "uuid",
            "usn",
            "id",
            "mac",
            "ap",
        ];
        let announced: BTreeMap<String, String> = self
            .announced
            .iter()
            .map(|(k, v)| (k.to_lowercase(), v.clone()))
            .collect();
        for field in FIELDS {
            if let Some(value) = announced
                .get(*field)
                .map(|v| v.trim())
                .filter(|v| !v.is_empty())
            {
                return Some(format!("{field}:{}", value.to_lowercase()));
            }
        }
        (!self.name.trim().is_empty() && self.name != self.address)
            .then(|| format!("name:{}", self.name.trim().to_lowercase()))
    }

    /// Whether there is something to press. Installed means Add, a candidate means Install;
    /// neither means a row that says what answered and nothing more.
    pub fn actionable(&self) -> bool {
        self.installed.is_some() || !self.candidates.is_empty()
    }
}

fn is_zero(port: &u16) -> bool {
    *port == 0
}

/// A driver the catalog says would claim this device, and what installing it would mean.
#[derive(Debug, Clone, Serialize)]
pub struct Candidate {
    pub driver_id: String,
    pub name: String,
    pub manufacturer: String,
    /// The build this controller would actually get — not necessarily the newest published.
    pub version: String,
    /// `owner/name`. The provenance behind the Certified badge, shown before anything is
    /// fetched rather than after.
    pub repo: String,
    pub size: u64,
}

/// What the network said, before anything has been matched against it.
///
/// The product of the slow half — listening — and the input to the fast half. Keeping them
/// apart is what lets the listening happen without the runtime lock held.
#[derive(Debug, Default)]
pub struct RawScan {
    pub mdns: Vec<super::mdns::Found>,
    pub sddp: Vec<super::sddp::Found>,
    pub ssdp: Vec<super::ssdp::Found>,
    pub probed: Vec<super::probe::Found>,
    pub udp: Vec<driver_sdk::udp::Found>,
}

/// Every address this machine holds.
///
/// A responder answers on every interface it has, so a controller running on somebody's laptop
/// finds *itself*: the Mac being configured from turned up as `Joey's MacBook Pro` over
/// `_raop._tcp` and `_airplay._tcp`, on a Parallels address, above the bridge somebody had
/// come to the pane to add.
///
/// The machine you are configuring from is not a thing to add to the house. Neither is the Pi
/// a controller runs on — the same filter covers both, and it is the controller's own idea of
/// its addresses rather than a guess from the subnet.
///
/// ponytail: this also hides anything genuinely running on the controller — a simulator, a
/// bridge daemon on the same box. Nothing needs that today; when something does, it wants to
/// be a label on the row rather than an absent row.
fn own_addresses() -> std::collections::BTreeSet<String> {
    if_addrs::get_if_addrs()
        .map(|interfaces| {
            interfaces
                .into_iter()
                .map(|interface| interface.addr.ip().to_string())
                .collect()
        })
        .unwrap_or_default()
}

/// Listen, and knock. Holds no lock and touches no shared state, which is the point.
///
/// The listens run at once, which is what makes [`WINDOW`] the wait rather than a multiple of
/// it. They were struct fields for a while, which reads as parallel and is not: each one sat
/// out its own full window in turn, so the comment on `WINDOW` promising otherwise was
/// describing something nothing did.
pub fn scan(
    mdns_types: &[String],
    ssdp_targets: &[String],
    probes: &[super::probe::Want],
    udp_wants: &[super::udp::Want],
) -> RawScan {
    std::thread::scope(|s| {
        // The only caller that wants the whole network. Ask what is being advertised, then
        // browse that together with what the manifests and the catalog declared — a responder
        // that missed the meta-query still answers a direct browse, and the declared types
        // cost one PTR query each.
        let mdns = s.spawn(|| {
            let mut types = super::mdns::service_types(super::mdns::META_WINDOW);
            types.extend(mdns_types.iter().cloned());
            types.sort();
            types.dedup();
            super::mdns::scan(&types, WINDOW)
        });
        // SDDP takes no targets: devices announce themselves and we listen to everything,
        // then let each driver's rules decide what it claims.
        let sddp = s.spawn(|| super::sddp::scan(WINDOW));
        let ssdp = s.spawn(|| super::ssdp::scan(ssdp_targets, WINDOW));
        // Only for drivers that are installed — see `probe`. The others are listening to what
        // was already being said; this one talks, so it is the one with a consent rule.
        let probed = s.spawn(|| super::probe::scan(probes));
        // This one talks too, but says one thing to the broadcast address rather than knocking
        // on every door — the same shape as the `M-SEARCH` above it, so it runs for the whole
        // catalog rather than only what is installed. See `udp`.
        let udp = s.spawn(|| super::udp::scan(udp_wants, WINDOW));
        RawScan {
            mdns: mdns.join().unwrap_or_default(),
            sddp: sddp.join().unwrap_or_default(),
            ssdp: ssdp.join().unwrap_or_default(),
            probed: probed.join().unwrap_or_default(),
            udp: udp.join().unwrap_or_default(),
        }
    })
}

/// The last scan, and whether one is running.
///
/// The configurator asks for this the moment it loads and gets whatever is known immediately,
/// rather than waiting out a listen window before it can draw anything.
#[derive(Debug, Default, Serialize)]
pub struct SurveyCache {
    pub found: Vec<Sighting>,
    /// Seconds since the last scan finished. `None` means none has.
    pub age_secs: Option<u64>,
    pub scanning: bool,
    #[serde(skip)]
    pub finished_at: Option<std::time::Instant>,
    /// When each address last answered, for ageing rows out — see [`SurveyCache::merge`].
    #[serde(skip)]
    pub seen_at: BTreeMap<String, std::time::Instant>,
    /// Addresses somebody has already been told about, so the scan that runs every couple of
    /// minutes does not announce the same bridge every couple of minutes.
    ///
    /// Deliberately not the notification list's own repeat check, which only holds while the
    /// notification is unread: dismissing "your Hue bridge is on the network" has to mean it,
    /// and the next scan must not bring it straight back.
    ///
    /// ponytail: in memory, so a restart re-announces what is on the network. That is the
    /// right side to err on — a controller that has just come up telling you what it can see
    /// is not noise — and persisting it means a table nobody reads.
    #[serde(skip)]
    pub announced_addresses: std::collections::BTreeSet<String>,
    /// Which addresses the project reached something at, as of the last scan.
    ///
    /// Kept so the *next* scan can tell "still added" from "just removed". A device somebody
    /// deletes has to become offerable again — it is on the network and nothing is driving it,
    /// which is the definition of something to discover — and `announced_addresses` would
    /// otherwise remember it forever.
    #[serde(skip)]
    pub was_in_project: std::collections::BTreeSet<String>,
    /// The catalog the last scan matched against, and when it was fetched.
    ///
    /// Kept because scanning is now continuous: refetching the index on every scan would turn
    /// a background survey into a request to the registry every two minutes, from every house,
    /// for a file that changes when somebody publishes a driver. A person pressing Scan gets a
    /// fresh one.
    #[serde(skip)]
    pub catalog: Option<(std::time::Instant, Index)>,
}

/// How long a fetched catalog is good for on a background scan.
pub const CATALOG_TTL: Duration = Duration::from_secs(15 * 60);

/// How long an address can stay silent before it stops being listed.
///
/// Several scans rather than one, because missing a single window is normal — see
/// [`SurveyCache::merge`].
pub const GONE: Duration = Duration::from_secs(3 * 120);

/// How often to look, once the controller is up.
///
/// Discovery is not a page somebody visits, it is how the house notices a bridge that was
/// plugged in while nobody was looking at a screen. Two minutes is under the time it takes to
/// get a device out of its box and back to a laptop, and it is four seconds of listening — the
/// scan holds no lock and the listening is passive.
pub const EVERY: Duration = Duration::from_secs(120);

impl SurveyCache {
    /// What is worth telling somebody about, and marking it told.
    ///
    /// Two filters, and both are the difference between a bell somebody reads and one they
    /// turn off. *Actionable*: a sighting nothing can drive is a row on a pane, not a sentence
    /// addressed to a person — every laptop on the network advertises something. *New*: the
    /// scan runs every couple of minutes forever, so anything that fires per scan fires
    /// eleven thousand times a fortnight.
    /// Forget having announced anything that has just left the project.
    ///
    /// Returns the addresses that were dropped, which is what makes a removed device offerable
    /// again rather than silently suppressed by a prompt it was given an hour ago.
    pub fn forget_removed(
        &mut self,
        in_project: &std::collections::BTreeSet<String>,
    ) -> Vec<String> {
        let gone: Vec<String> = self
            .was_in_project
            .difference(in_project)
            .cloned()
            .collect();
        for address in &gone {
            self.announced_addresses.remove(address);
        }
        self.was_in_project = in_project.clone();
        gone
    }

    pub fn newly_actionable(
        &mut self,
        found: &[Sighting],
        in_project: &std::collections::BTreeSet<String>,
    ) -> Vec<Sighting> {
        found
            .iter()
            .filter(|s| s.actionable())
            // Already added. Offering to set up a bridge that is in the tree is a prompt that
            // was wrong the moment it appeared, and it is the pane's rule too — a device in the
            // project is not something to discover.
            .filter(|s| !in_project.contains(&s.address))
            .filter(|s| self.announced_addresses.insert(s.address.clone()))
            .cloned()
            .collect()
    }

    /// Fold a scan into what is already known. Returns whether a screen showing this is now
    /// out of date.
    ///
    /// Replacing the list wholesale was the obvious thing and the wrong one: one four-second
    /// window is a sample, not a census. Measured over three background scans on a quiet
    /// house, two of them came back with a different set — a responder that was busy is simply
    /// missing from that window — so rows appeared and vanished every two minutes, and the
    /// revision bumped to tell every screen in the house about it both times. Somebody
    /// reaching for Install on a bridge that disappears under the cursor is the whole reason
    /// this is a merge and not an assignment.
    ///
    /// Ageing out rather than keeping forever, because a bridge that has been unplugged has to
    /// stop being offered: [`GONE`] is several scans' grace, so it takes sustained silence
    /// rather than one unlucky window.
    pub fn merge(&mut self, found: Vec<Sighting>) -> bool {
        let before = serde_json::to_vec(&self.found).ok();
        let now = std::time::Instant::now();

        let mut kept = std::mem::take(&mut self.found);
        for sighting in found {
            self.seen_at.insert(sighting.address.clone(), now);
            match kept.iter_mut().find(|k| k.address == sighting.address) {
                Some(previous) => absorb(previous, sighting),
                None => kept.push(sighting),
            }
        }

        self.seen_at.retain(|_, at| at.elapsed() < GONE);
        kept.retain(|s| self.seen_at.contains_key(&s.address));
        // A stable order, so the pane does not reshuffle itself under somebody reading it.
        kept.sort_by(|a, b| a.address.cmp(&b.address));
        self.found = kept;

        before != serde_json::to_vec(&self.found).ok()
    }

    /// Replace an identifier-shaped survey label with the name an installed driver confirmed.
    pub fn learn_names(&mut self, devices: &[crate::driver::host::Candidate]) -> bool {
        let mut changed = false;
        for candidate in devices {
            let name = candidate.label.trim();
            if candidate.driver_id.is_empty() || name.is_empty() || !named_well(name) {
                continue;
            }
            let addresses = candidate.properties.iter().filter_map(|(key, value)| {
                let key = key.to_ascii_lowercase();
                (key == "address" || key.ends_with(" address"))
                    .then(|| value.as_str())
                    .flatten()
            });
            for address in addresses {
                let host = address
                    .parse::<std::net::SocketAddr>()
                    .map(|endpoint| endpoint.ip().to_string())
                    .unwrap_or_else(|_| address.to_string());
                let Some(sighting) = self.found.iter_mut().find(|sighting| {
                    sighting.address == host
                        && sighting.installed.as_deref() == Some(candidate.driver_id.as_str())
                }) else {
                    continue;
                };
                if !named_well(&sighting.name) && sighting.name != name {
                    sighting.name = name.to_string();
                    changed = true;
                }
                break;
            }
        }
        changed
    }

    /// What a driver's setup flow would have found, for one device the survey already found.
    ///
    /// The wizard opens by listening: four seconds of multicast to work out what is out there,
    /// and then a list to pick from. Reaching it by pressing Add on a row means both halves
    /// were already done — the device is on screen, and it is the one being pointed at — so
    /// the flow re-ran a search whose answer was the thing that started it, and then asked
    /// which of the results was meant.
    ///
    /// Shaped exactly like [`crate::discovery::mdns::Found`] because that is what the seed
    /// already carries and what every driver's flow already reads. Nothing new to support on
    /// the driver side; a flow that ignores the seed simply searches as it did before.
    pub fn seed_for(&self, address: &str) -> Option<serde_json::Value> {
        let sighting = self.found.iter().find(|s| s.address == address)?;

        // Under the key for the protocol that found it. A driver reads the list its own
        // hardware answers on — a Roku's flow works from `ssdp_candidates` and a Hue bridge's
        // from `mdns_candidates` — and this only ever filled in the mDNS one. So a Roku, which
        // is found by answering `roku:ecp`, got no seed at all: core fell back to a fresh
        // five-second search, and the driver then asked which of the results was meant.
        // One per service the device answered on, not one per device. They disagree about the
        // port and the TXT, which is exactly what a setup flow reads — see `Sighting::answers`.
        // The flattened row leads, so a driver that takes the first still gets what it always
        // got, and `start_seed_with` reorders these so the first is the one that driver asked
        // for.
        let mut candidates: Vec<serde_json::Value> = sighting
            .answers
            .iter()
            .map(|answer| {
                serde_json::json!({
                    "name": sighting.name,
                    "service": answer.service,
                    "address": sighting.address,
                    "port": answer.port,
                    "txt": answer.txt,
                })
            })
            .collect();
        if candidates.is_empty() {
            candidates.push(serde_json::json!({
                "name": sighting.name,
                "service": sighting.service,
                "address": sighting.address,
                "port": sighting.port,
                "txt": sighting.announced,
            }));
        }
        // The flattened row first, so a driver that reads `.first()` and knows nothing about
        // any of this gets exactly what it got before.
        if let Some(at) = candidates.iter().position(|c| {
            c.get("service").and_then(serde_json::Value::as_str) == Some(sighting.service.as_str())
        }) {
            candidates.swap(0, at);
        }
        let candidates = serde_json::Value::Array(candidates);
        let empty = serde_json::json!([]);
        let (mdns, ssdp, sddp, udp) = match sighting.via.as_str() {
            "mdns" => (candidates, empty.clone(), empty.clone(), empty),
            // `probe` answered a TCP knock the driver's own manifest described, which is the
            // same thing it would have found by searching — so it goes in beside SSDP rather
            // than nowhere.
            "ssdp" | "probe" => (empty.clone(), candidates, empty.clone(), empty),
            "sddp" => (empty.clone(), empty.clone(), candidates, empty),
            // Its own key, because unlike the others this one carries an *answer* and not just
            // the fact of one. A driver reads the model, the MAC and — for TP-Link — which
            // encryption scheme the device wants out of it, which is the whole reason the reply
            // is kept whole rather than reduced to an address.
            "udp" => (
                empty.clone(),
                empty.clone(),
                empty,
                serde_json::json!([{
                    "address": sighting.address,
                    "port": sighting.port,
                    "reply": sighting.reply,
                }]),
            ),
            _ => return None,
        };
        Some(serde_json::json!({
            // Which device, so the flow does not open by asking a person to confirm the row
            // they just pressed — see the `Pick` arm of `discovery::drive`.
            "chosen_address": sighting.address,
            "mdns_candidates": mdns,
            "ssdp_candidates": ssdp,
            "sddp_candidates": sddp,
            "udp_candidates": udp,
        }))
    }

    pub fn snapshot(&self) -> serde_json::Value {
        serde_json::json!({
            "found": self.found,
            "scanning": self.scanning,
            "age_secs": self.finished_at.map(|t| t.elapsed().as_secs()),
            // How many drivers the catalog offered. `0` is the difference between "nothing out
            // there is supported" and "there is no catalog to check against", and a pane that
            // cannot tell them apart makes an empty registry look like broken discovery — which
            // is exactly how it read.
            "catalog": self.catalog.as_ref().map(|(_, index)| index.drivers.len()),
        })
    }
}

impl Runtime {
    /// Every service any known driver cares about, installed or not.
    ///
    /// Asking only about installed drivers is the trap: a controller with nothing installed
    /// would scan for nothing and report an empty network.
    ///
    /// Split out from the scan on purpose. This reads the runtime and is instant; the scan
    /// is seconds of listening and must not hold the lock while it does — a survey used to
    /// stall every other request in the house for the length of a scan, including the ones
    /// the configurator makes to draw the page you started it from.
    pub fn survey_targets(
        &self,
        index: &Index,
    ) -> (
        Vec<String>,
        Vec<String>,
        Vec<super::probe::Want>,
        Vec<super::udp::Want>,
    ) {
        let (mut mdns_types, mut ssdp_targets) = (Vec::new(), Vec::new());
        let mut udp_wants: Vec<super::udp::Want> = Vec::new();
        // One datagram to the broadcast address, so it goes with the listens rather than with
        // the sweep — see `super::udp`. A payload that will not decode was refused when the
        // manifest was validated; a row published from an older tool that carries one anyway is
        // skipped here rather than broadcast short.
        let mut want_udp = |rules: &[driver_sdk::udp::UdpMatch]| {
            for rule in rules {
                let Some(payload) = rule.payload().filter(|_| rule.port != 0) else {
                    continue;
                };
                let want = super::udp::Want {
                    port: rule.port,
                    payload,
                };
                // Two drivers declaring the same query is one broadcast, not two: the reply
                // comes back to both of them either way, and it is each driver's own rule that
                // decides which of them claims it.
                if !udp_wants.contains(&want) {
                    udp_wants.push(want);
                }
            }
        };
        // A loaded manifest is the controller's source of truth for that driver id.
        for entry in index
            .drivers
            .iter()
            .filter(|entry| !self.driver_loaded(&entry.id))
        {
            mdns_types.extend(entry.discovery.mdns.iter().map(|m| m.service.clone()));
            ssdp_targets.extend(entry.discovery.ssdp.iter().cloned());
            want_udp(&entry.discovery.udp);
        }
        // Probes are the exception to the rule above: the index is not consulted, only what is
        // installed. Listening on behalf of a driver nobody has is free and helpful; knocking
        // on every door in the house on behalf of one is not. Installing is the consent.
        let mut probes = Vec::new();
        for m in self.manifests() {
            mdns_types.extend(m.discovery.mdns.iter().map(|m| m.service.clone()));
            ssdp_targets.extend(m.discovery.ssdp.iter().cloned());
            // An installed driver that is not in the index — a sideload, or a build newer than
            // the catalog — still gets its query sent.
            want_udp(&m.discovery.udp);
            for t in &m.control {
                let (Some(port), Some(probe)) = (t.port, t.probe.as_ref()) else {
                    continue;
                };
                probes.push(super::probe::Want {
                    driver_id: m.driver.id.clone(),
                    port,
                    send: probe.send.clone(),
                    expect: probe.expect.clone(),
                });
            }
        }
        mdns_types.sort();
        mdns_types.dedup();
        ssdp_targets.sort();
        ssdp_targets.dedup();
        (mdns_types, ssdp_targets, probes, udp_wants)
    }

    /// Every mDNS service type some driver browses for — installed, or published in the index.
    ///
    /// The same two sources `wants` collects for the scan itself, which is the point: a type
    /// nobody browses for is a type nobody could match a rule against, so a row that answered
    /// only to it can never become a device.
    fn browsed_mdns(&self, index: &Index) -> std::collections::BTreeSet<String> {
        let mut out: std::collections::BTreeSet<String> = index
            .drivers
            .iter()
            .flat_map(|e| e.discovery.mdns.iter().map(|m| m.service.clone()))
            .collect();
        for m in self.manifests() {
            out.extend(m.discovery.mdns.iter().map(|r| r.service.clone()));
        }
        out
    }

    /// Work out who could drive what, given a scan somebody else performed.
    ///
    /// Fast: it only reads the catalog and what is loaded. The listening already happened.
    pub fn describe_scan(&self, index: &Index, raw: RawScan) -> Vec<Sighting> {
        let core_version = semver::Version::parse(env!("CARGO_PKG_VERSION")).ok();
        let RawScan {
            mdns,
            sddp,
            ssdp,
            probed,
            udp,
        } = raw;
        let mut out = Vec::new();
        let mine = own_addresses();
        let browsed = self.browsed_mdns(index);

        for f in mdns {
            let seen = Discovered {
                mdns: vec![f.service.clone()],
                // What it said about itself, which is what a `txt = { … }` rule reads.
                mdns_txt: f.txt.clone(),
                mac: f.txt.get("id").cloned(),
                ..Default::default()
            };
            let name = instance_name(&f.name, &f.service);
            // With nothing declared anywhere — no drivers, and a catalog that could not be
            // reached — there is no basis to say nobody asked for this, and answering "nobody"
            // would hide the whole network. That is the case the meta-query exists for.
            let asked_for = browsed.is_empty() || browsed.contains(&f.service);
            out.push(self.describe(
                index,
                core_version.as_ref(),
                &seen,
                Sighting {
                    name: if name.is_empty() {
                        f.address.clone()
                    } else {
                        name
                    },
                    address: f.address,
                    via: "mdns".into(),
                    service: f.service,
                    port: f.port,
                    installed: None,
                    candidates: Vec::new(),
                    // The one kind of row that can be something nobody asked about: the
                    // meta-query browses every type the network advertises.
                    browsed: asked_for,
                    // The TXT, for the same reason SDDP keeps its fields: these are what a
                    // `{ service, txt = { … } }` rule matches on, so somebody writing one reads
                    // the row instead of running a packet capture. It was dropped here, which
                    // left every mDNS row with nothing to show.
                    announced: f.txt,
                    reply: Vec::new(),
                    ..Default::default()
                },
            ));
        }

        // SDDP takes no targets: devices announce themselves and we listen to everything,
        // then let each driver's rules decide what it claims. That is the difference from the
        // other two — there is nothing to ask *for*.
        for f in sddp {
            let name = [f.host.as_str(), f.model.as_str(), f.address.as_str()]
                .into_iter()
                .find(|s| !s.is_empty())
                .unwrap_or_default()
                .to_string();
            let service = if f.ty.is_empty() {
                f.driver.clone()
            } else {
                f.ty.clone()
            };
            let address = f.address.clone();
            let announced = [
                ("host", &f.host),
                ("type", &f.ty),
                ("primary_proxy", &f.primary_proxy),
                ("manufacturer", &f.manufacturer),
                ("model", &f.model),
                ("driver", &f.driver),
            ]
            .into_iter()
            .filter(|(_, v)| !v.is_empty())
            .map(|(k, v)| (k.to_string(), v.clone()))
            .chain(f.extra.clone())
            .collect();
            let seen = Discovered {
                sddp: vec![f],
                ..Default::default()
            };
            out.push(self.describe(
                index,
                core_version.as_ref(),
                &seen,
                Sighting {
                    name,
                    address,
                    via: "sddp".into(),
                    browsed: true,
                    service,
                    port: 0,
                    installed: None,
                    candidates: Vec::new(),
                    announced,
                    reply: Vec::new(),
                    ..Default::default()
                },
            ));
        }

        for f in ssdp {
            let seen = Discovered {
                ssdp: vec![f.target.clone()],
                ..Default::default()
            };
            // `USN` carries the device's own UUID and survives a reboot and a new lease, which
            // is what makes it worth keeping — see `Sighting::identity`. The rest is what a
            // person needs to write a rule against it.
            let announced = [
                ("usn", &f.usn),
                ("server", &f.server),
                ("location", &f.location),
            ]
            .into_iter()
            .filter(|(_, v)| !v.is_empty())
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect();
            out.push(self.describe(
                index,
                core_version.as_ref(),
                &seen,
                Sighting {
                    name: if f.server.is_empty() {
                        f.address.clone()
                    } else {
                        f.server
                    },
                    address: f.address,
                    via: "ssdp".into(),
                    browsed: true,
                    service: f.target,
                    port: 0,
                    installed: None,
                    candidates: Vec::new(),
                    announced,
                    reply: Vec::new(),
                    ..Default::default()
                },
            ));
        }

        // Something answered a broadcast. Matched against the whole index, like the other
        // listens and unlike a probe — see `super::udp`.
        for f in udp {
            // The reply is a vendor's own format, so nothing here parses it. What is shown is
            // what identifies it to a person: where it answered from, and — where the reply
            // happens to be text — the text, so somebody looking at the row can see the model
            // their device is reporting rather than a row that says only "10.0.0.4".
            let text = String::from_utf8_lossy(&f.reply);
            let printable: String = text
                .chars()
                .filter(|c| !c.is_control() && *c != '\u{FFFD}')
                .take(200)
                .collect();
            let mut announced: BTreeMap<String, String> = (!printable.trim().is_empty())
                .then(|| [("reply".to_string(), printable)].into_iter().collect())
                .unwrap_or_default();
            if let Some(document) = reply_json(&f.reply) {
                announced_json(&document, &mut announced);
            }
            let address = f.address.clone();
            let port = f.port;
            let reply = f.reply.clone();
            let seen = Discovered {
                udp: vec![f],
                ..Default::default()
            };
            out.push(self.describe(
                index,
                core_version.as_ref(),
                &seen,
                Sighting {
                    name: address.clone(),
                    address,
                    via: "udp".into(),
                    browsed: true,
                    service: format!("udp/{port}"),
                    port,
                    installed: None,
                    candidates: Vec::new(),
                    announced,
                    reply,
                    ..Default::default()
                },
            ));
        }

        // A probe answered. There is no matching to do: only an installed driver's ports are
        // ever swept, so the driver that asked the question owns the answer.
        for f in probed {
            let name = self
                .manifest_of_driver(&f.driver_id)
                .map(|m| m.driver.name.clone())
                .unwrap_or_else(|| f.driver_id.clone());
            out.push(Sighting {
                name: format!("{name} at {}", f.address),
                address: f.address,
                via: "probe".into(),
                    browsed: true,
                service: format!("tcp/{}", f.port),
                port: f.port,
                installed: Some(f.driver_id),
                candidates: Vec::new(),
                // Whether it identified itself or merely had the port open. Shown rather than
                // hidden: "something is listening on the right port" and "this is definitely
                // the thing" are different claims and must not be offered as one.
                announced: BTreeMap::from([("confirmed".to_string(), f.confirmed.to_string())]),
                reply: Vec::new(),
                ..Default::default()
            });
        }

        // The controller's own host, dropped. Filtered here rather than in each listener
        // because all three find it, and after matching rather than before so the cost is one
        // interface enumeration per scan instead of one per sighting.
        out.retain(|sighting| {
            // Nowhere anybody can reach. `0.0.0.0` is what a resolve that has not finished
            // looks like, and it made it as far as a notification offering to set up a
            // television at it.
            !mine.contains(&sighting.address)
                && !matches!(
                    sighting.address.as_str(),
                    "127.0.0.1" | "0.0.0.0" | "::" | ""
                )
        });

        // One physical device answers several times — a Roku speaks SSDP and mDNS both, and a
        // Hue bridge advertises `_hap._tcp` beside its own `_hue._tcp`. Collapsing on address
        // keeps it one row on screen, which is what a person expects to see.
        //
        // The row kept is the one somebody can act on. That became load-bearing when the mDNS
        // meta-query started turning up every service type a device advertises rather than only
        // the declared ones: the bridge arrived twice, once claimed by its driver and once as
        // an unclaimed "Philips Hue HomeKit", and which of the two survived was whichever
        // service type happened to sort first.
        out.sort_by(|a, b| {
            a.address
                .cmp(&b.address)
                .then(b.actionable().cmp(&a.actionable()))
                .then(a.via.cmp(&b.via))
        });

        // Merged rather than deduped. Dropping the later row silently threw away a *different
        // driver's* claim on the same device: a Hisense Roku TV answers `roku:ecp` over SSDP
        // and `_airplay._tcp` over mDNS, both matched, and `dedup_by` kept whichever sorted
        // first — which is `mdns`, alphabetically, so the Roku driver that correctly claimed
        // the television lost to one that should not have claimed it at all. Order decided
        // which driver you were offered.
        let mut merged: Vec<Sighting> = Vec::new();
        let mut named = std::collections::BTreeSet::new();
        for sighting in out {
            let Some(kept) = merged
                .iter_mut()
                .find(|kept| kept.address == sighting.address)
            else {
                merged.push(sighting);
                continue;
            };
            kept.installed = kept.installed.take().or(sighting.installed);
            // An mDNS instance name is what somebody called the device. An SSDP `SERVER`
            // header is a version banner: the Roku above was `Roku/15.3.4 UPnP/1.0 Roku/15.`
            // where mDNS had `40in Hisense Roku TV`.
            //
            // Which mDNS name matters, because a television advertises several services and
            // they are not equally well named. The same VIZIO is `Living Room` over AirPlay and
            // `V505-H9-5a8aae4d0515af67d4f8a711ee2f17d6` over Chromecast, and a Roku is
            // `d9900a93-bbb6-5ac7-9466-a21a1adc6608` over Spotify Connect — so taking whichever
            // answered first put an identifier on screen. See `named_well`.
            let upgrade = sighting.via == "mdns"
                && (kept.via != "mdns" || (!named_well(&kept.name) && named_well(&sighting.name)));
            if upgrade && (named.insert(kept.address.clone()) || named_well(&sighting.name)) {
                kept.name = sighting.name;
            }
            for candidate in sighting.candidates {
                if !kept.candidates.contains(&candidate) {
                    kept.candidates.push(candidate);
                }
            }
            // What a device said about itself over one protocol is not what it said over
            // another, and the pane shows this so somebody can write a matching rule from it.
            for (key, value) in sighting.announced {
                kept.announced.entry(key).or_insert(value);
            }
        }
        merged
    }

    /// Fill in who could drive one sighting.
    fn describe(
        &self,
        index: &Index,
        core_version: Option<&semver::Version>,
        seen: &Discovered,
        mut sighting: Sighting,
    ) -> Sighting {
        // From the sighting's own fields, here rather than at each of the five call sites that
        // build one — mDNS, SDDP, SSDP, a TCP probe and a UDP responder all come through this,
        // and a path that forgot would silently hand a driver nothing to choose from.
        if !sighting.service.is_empty() {
            sighting.answers = vec![Answer {
                service: sighting.service.clone(),
                port: sighting.port,
                txt: sighting.announced.clone(),
            }];
        }

        // Installed manifests shadow the public entry with the same id.
        let matches: Vec<_> = index
            .match_discovery(seen)
            .into_iter()
            .filter(|entry| !self.driver_loaded(&entry.id))
            .collect();

        // The catalog is not the only thing that knows what a driver claims. `survey_targets`
        // already reads both the index and the installed manifests to decide what to *look*
        // for; matching what came back has to read both too, or a driver that is installed and
        // sitting right there is not credited with the thing it just found.
        //
        // This is not a corner case. A house whose registry is unreachable — no internet, or
        // `driver.juno.house` serving something that is not an index — has an empty catalog, so
        // *nothing* is ever claimed and every sighting reads "No certified driver claims this
        // yet" with the driver for it loaded and running. Sideloaded drivers never appear in a
        // catalog at all and would be permanently unclaimable.
        let installed_match = self.manifests().find(|m| {
            let h = &m.discovery;
            let hit = |theirs: &[String], ours: &[String]| {
                theirs.iter().any(|t| ours.iter().any(|o| o == t))
            };
            // The same rules the catalog is matched by, so an installed driver and a published
            // one claim exactly the same hardware — including the TXT constraint, or an Apple
            // TV driver sitting right here would claim the television the catalog just declined
            // to claim.
            //
            // *All* of them, which this used to say and only half do: `sddp` and `mac_oui` were
            // matched against the catalog and not against what is installed, so a sideloaded
            // Control4 driver could never claim the announcement it was written for. `udp` would
            // have arrived with the same hole. Kept beside `Index::match_discovery` — the two
            // are one rule set read from two places, and they diverge silently when they drift.
            h.mdns
                .iter()
                .any(|rule| seen.mdns.iter().any(|s| rule.matches(s, &seen.mdns_txt)))
                || hit(&h.ssdp, &seen.ssdp)
                || h.sddp
                    .iter()
                    .any(|rule| seen.sddp.iter().any(|a| rule.matches(a)))
                || h.udp
                    .iter()
                    .any(|rule| seen.udp.iter().any(|reply| rule.matches(reply)))
                || seen.mac.as_deref().is_some_and(|mac| {
                    let mac = norm_mac(mac);
                    h.mac_oui
                        .iter()
                        .map(|o| norm_mac(o))
                        .any(|o| !o.is_empty() && mac.starts_with(&o))
                })
        });

        sighting.installed = installed_match.map(|m| m.driver.id.clone());

        // Vendor broadcasts commonly expose a model and MAC but withhold the human name until
        // authentication. Use a stable, explicitly weak fallback until the driver can name it.
        if sighting.via == "udp" && sighting.name == sighting.address {
            let manufacturer = installed_match
                .map(|manifest| manifest.driver.manufacturer.as_str())
                .or_else(|| matches.first().map(|entry| entry.manufacturer.as_str()));
            if let Some(name) = manufacturer
                .and_then(|manufacturer| manufacturer_mac_name(manufacturer, &sighting.announced))
            {
                sighting.name = name;
            }
        }

        // A bridge whose *children* are what answer — see `Discovery::adopt_as`.
        //
        // The same sighting means two different things depending on whether that bridge exists
        // yet. Nothing can be added behind an account nobody has signed into, so until one is
        // in the project this stays an offer to install and set up the bridge. Once one is,
        // the thing that actually answered is a child, and that is what pressing Add should
        // add — parented automatically, because `adopt_under` resolves a single candidate
        // parent on its own.
        //
        // Read off whichever manifest matched, installed or published, so this works for a
        // sighting the catalog claimed and one only a sideloaded driver did.
        let adopt_as = installed_match
            .and_then(|m| m.discovery.adopt_as.clone())
            .or_else(|| {
                matches
                    .iter()
                    .find_map(|entry| entry.discovery.adopt_as.clone())
            });
        if let Some(child) = adopt_as
            && let Some(bridge) = sighting.installed.clone()
            && self.driver_loaded(&child)
            && self.project.devices.iter().any(|d| d.driver_id == bridge)
        {
            sighting.installed = Some(child);
        }

        if sighting.installed.is_none() {
            // One offer per package, not per driver in it. A Roku answers `roku:ecp` and both
            // `roku.tv` and `roku.player` claim it, which put two Install buttons on one
            // television for a single download — and asked somebody to decide something the
            // driver settles for itself: its setup flow reads `is-tv` out of
            // `/query/device-info` and adopts as whichever it turns out to be.
            let mut by_package: Vec<(String, Candidate)> = Vec::new();
            for entry in matches.iter().filter(|e| !self.driver_loaded(&e.id)) {
                // The build *this* controller can run, which is the honest thing to offer:
                // naming the newest published and then failing to install it is worse than
                // saying nothing.
                let Some(release) = core_version.and_then(|v| entry.best_for(v)) else {
                    continue;
                };
                match by_package.iter_mut().find(|(url, _)| *url == release.url) {
                    // Already offered. Widen the name to what the package as a whole is,
                    // rather than leaving whichever of its drivers happened to be matched
                    // first — "Roku Player" on a television is worse than "Roku".
                    Some((_, kept)) => kept.name = shared_name(&kept.name, &entry.name),
                    None => by_package.push((
                        release.url.clone(),
                        Candidate {
                            driver_id: entry.id.clone(),
                            name: entry.name.clone(),
                            manufacturer: entry.manufacturer.clone(),
                            version: release.version.clone(),
                            repo: entry.repo.clone(),
                            size: release.size,
                        },
                    )),
                }
            }
            sighting.candidates = by_package.into_iter().map(|(_, c)| c).collect();
        }
        // A product label rather than a name somebody chose — see `vendor_named`. The driver
        // that claims it knows what the thing is called; a row reading `Lutron Status` does not
        // tell anybody what is on their network.
        let claimed_as = installed_match
            .map(|manifest| {
                (
                    manifest.driver.name.clone(),
                    manifest.driver.manufacturer.clone(),
                )
            })
            .or_else(|| {
                sighting
                    .candidates
                    .first()
                    .map(|entry| (entry.name.clone(), entry.manufacturer.clone()))
            });
        if let Some((name, manufacturer)) = claimed_as
            && !name.is_empty()
            // Not over the deliberately weak `manufacturer + MAC` above: that one is the
            // vendor's name by construction, and it is there precisely to tell two otherwise
            // identical boxes apart until a driver can say which is which.
            && named_well(&sighting.name)
            && vendor_named(&sighting.name, &manufacturer)
        {
            sighting.name = name;
        }

        // What the row will be drawn as: the class of whichever driver it would actually use.
        //
        // Resolved here rather than in the browser because only core holds the manifests — a
        // page can see a driver id and not that the thing behind it is a television. The same
        // answer the catalog gives, so a row keeps its mark from the moment it is found to
        // after it is added.
        sighting.kind = sighting
            .installed
            .as_deref()
            .and_then(|id| self.manifest_of_driver(id))
            .and_then(|m| m.kind().map(str::to_string))
            .or_else(|| {
                // A candidate is by definition *not* installed, so there is no manifest here
                // to ask — the index row is where its class comes from, which is exactly why
                // `kind` is carried there.
                let first = sighting.candidates.first()?;
                matches
                    .iter()
                    .find(|e| e.id == first.driver_id)
                    .and_then(|e| e.kind.clone())
            })
            .unwrap_or_default();

        sighting
    }
}

impl Runtime {
    /// Fetch a driver from the registry and load it.
    ///
    /// The digest is checked before the file is written and the manifest is validated against
    /// the proxy contracts before any of its code runs — see [`crate::driver::Package`]. By
    /// the time this returns, the driver is usable and the package is on disk for the next
    /// start.
    ///
    /// Returns every driver id the package carried: asking for a Hue bulb gets you the bridge
    /// as well, because they ship together and neither is useful alone.
    /// Install what [`fetch_for_install`] already pulled down.
    ///
    /// Split from the fetching on purpose, and not for tidiness: fetching crosses the internet
    /// with a sixty-second header budget and a five-minute body one, and this needs `&mut
    /// Runtime`. Doing both under one lock meant installing a driver stopped every room in the
    /// house until somebody else's CDN answered — see ARCHITECTURE.md §0, invariant 1, and
    /// `tests/install.rs`, which measures it.
    /// Delete other packages in the same directory that provide any of `ids`.
    ///
    /// Only the directory this controller downloads into, and only files it can read as
    /// packages carrying a driver the one just installed also carries. A `.junodrv` somebody
    /// put there by hand for a different driver is not touched.
    pub fn retire_superseded(&self, keeping: &std::path::Path, ids: &[String]) {
        let Some(dir) = keeping.parent() else { return };
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        let ids: std::collections::BTreeSet<&str> = ids.iter().map(String::as_str).collect();
        for path in entries
            .filter_map(std::result::Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path != keeping)
            .filter(|path| path.extension().is_some_and(|x| x == "junodrv"))
        {
            let Ok(package) = crate::driver::Package::open(&path, &self.proxies) else {
                continue;
            };
            let provides = std::iter::once(&package.manifest)
                .chain(package.extra.iter())
                .any(|m| ids.contains(m.driver.id.as_str()));
            if provides {
                let _ = std::fs::remove_file(&path);
            }
        }
    }

    pub fn install_fetched(&mut self, fetched: Fetched) -> Result<Vec<String>, String> {
        if let Err(e) = self.install_package(&fetched.package, "package") {
            // Verified but would not load — a payload this controller cannot run, most often.
            // Left in the drivers directory it fails again at every start, under a warning that
            // names a file rather than the install that put it there. `/drivers/upload` already
            // does this for the same reason.
            let _ = std::fs::remove_file(&fetched.package);
            return Err(format!("{e:#}"));
        }

        // Which build this is. Recorded against every driver the package carried, because they
        // all came out of the same artifact and the question "is this current" is asked of each
        // of them separately — see `Runtime::note_commit`.
        let commit = fetched
            .index
            .drivers
            .iter()
            .flat_map(|d| &d.versions)
            .find(|release| release.url == fetched.release_url)
            .map(|release| release.commit.clone())
            .unwrap_or_default();

        // Read from the package rather than the index: the package is what was installed, and
        // a repository followed from GitHub has no index row naming its drivers until after
        // they are installed — see `driver::github`.
        let package = crate::driver::Package::open(&fetched.package, &self.proxies)
            .map_err(|e| format!("{e:#}"))?;
        let ids: Vec<String> = std::iter::once(&package.manifest)
            .chain(package.extra.iter())
            .map(|m| m.driver.id.clone())
            .filter(|id| self.driver_loaded(id))
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        for id in &ids {
            self.note_commit(id, &commit);
        }

        // Take the build this one replaces off the disk.
        //
        // A package is saved under the release's own asset name — `vizio-1.0.0-beta.11` — so
        // every update lands as a *new file* beside the last one, and nothing ever removed the
        // one it superseded. A house updated twice had three builds of the same driver sitting
        // in its drivers directory, and which one it actually ran came down to how the loader
        // happened to order them.
        self.retire_superseded(&fetched.package, &ids);
        Ok(ids)
    }
}

/// Two candidates are the same offer if they are the same driver at the same version — the
/// rest of the struct is how it was found, which is not what makes it a duplicate.
impl PartialEq for Candidate {
    fn eq(&self, other: &Self) -> bool {
        self.driver_id == other.driver_id && self.version == other.version
    }
}

/// A driver package, off the network and on the disk, with what is needed to register it.
///
/// The point of the type is where it can be built: [`fetch_for_install`] takes no runtime, so
/// the download happens with nothing held.
pub struct Fetched {
    package: std::path::PathBuf,
    index: crate::driver::catalog::Index,
    release_url: String,
}

/// Everything a registry install does on the network, with no runtime in sight.
///
/// Deliberately a free function rather than a method. The compiler cannot stop somebody
/// holding a lock across this, but it can stop them holding *this* lock: there is no `self`
/// here to have come from a guard.
///
/// `want` names a version instead of taking the newest one this core can run — what a rollback
/// is. Still checked against this core: a build somebody picked off a list is as unrunnable as
/// one resolved automatically, and finding that out afterwards means a driver that will not
/// load rather than a sentence saying why.
pub fn fetch_for_install(
    driver_id: &str,
    channel: crate::driver::catalog::Channel,
    driver_dir: &std::path::Path,
    core_version: &str,
    want: Option<&str>,
) -> Result<Fetched, String> {
    let index = catalog::catalog_for(channel)?;
    fetch_from(index, driver_id, channel.name(), driver_dir, core_version, want)
}

/// [`fetch_for_install`] against an index the caller already has — a linked repository's
/// releases, which are not in any catalog until something from them is installed.
///
/// `catalog` names where the index came from, for the errors.
pub fn fetch_from(
    index: crate::driver::catalog::Index,
    driver_id: &str,
    catalog: &str,
    driver_dir: &std::path::Path,
    core_version: &str,
    want: Option<&str>,
) -> Result<Fetched, String> {
    let entry = index
        .get(driver_id)
        .ok_or_else(|| format!("no driver `{driver_id}` in the {catalog} catalog"))?;

    let core_version = semver::Version::parse(core_version).map_err(|e| e.to_string())?;
    let release = match want {
        Some(version) => {
            let release = entry
                .versions
                .iter()
                .find(|r| r.version == version)
                .ok_or_else(|| {
                    format!("the {catalog} catalog has no {driver_id} {version}")
                })?;
            if !release.runs_on(&core_version) {
                return Err(format!(
                    "{driver_id} {version} needs core {} — this is core {core_version}",
                    release.core_req
                ));
            }
            release
        }
        None => entry.best_for(&core_version).ok_or_else(|| {
            match entry.blocked_for(&core_version).first() {
                Some(r) => format!(
                    "{driver_id} {} needs core {} — this is core {core_version}",
                    r.version, r.core_req
                ),
                None => format!("{driver_id} has no builds"),
            }
        })?,
    };

    let package = catalog::download_release(release, driver_dir)?;
    let release_url = release.url.clone();
    Ok(Fetched {
        package,
        index,
        release_url,
    })
}
