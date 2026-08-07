//! The driver registry — the catalog core's configurator installs from.
//!
//! Not to be confused with [`crate::proxy::ProxyRegistry`], which is the set of device-class
//! contracts compiled into this build. This module is about *distribution*: which drivers
//! exist, where their builds are, and which of them we vouch for.
//!
//! First-party drivers live one-per-repo under `Juno-Certified-Drivers`; a shared Action
//! builds each on tag and the `registry` repo aggregates the releases into one index. Core
//! fetches only that index — but an integrator can always sideload a `.junodrv` for a job we
//! have never heard of, and the two are kept visibly distinct forever after.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Bumped when the index format changes incompatibly. Core refuses an index it cannot read
/// rather than silently showing a partial catalog.
pub const SUPPORTED_SCHEMA: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Index {
    pub schema: u32,
    #[serde(default)]
    pub generated: String,
    #[serde(default)]
    pub drivers: Vec<Entry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entry {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub manufacturer: String,
    /// Driver id of the bridge these devices live behind, straight from the manifest's
    /// [`crate::driver::manifest::DriverMeta::parent`].
    ///
    /// The runtime has always known this — a child reads its parent's properties rather than
    /// carrying its own copy of the bridge address. It is in the index so the catalog can show
    /// a product the way it is actually installed, without a reader guessing the hierarchy
    /// back out of id prefixes and getting it wrong.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// `Juno-Certified-Drivers/sony-bravia-ip`. The provenance claim.
    #[serde(default)]
    pub repo: String,
    #[serde(default)]
    pub proxies: Vec<String>,
    #[serde(default)]
    pub runtime: String,
    #[serde(default)]
    pub description: String,
    /// Carried in the *index* so core can match a device found on the network against
    /// drivers that are not installed yet.
    #[serde(default)]
    pub discovery: DiscoveryHints,
    #[serde(default)]
    pub versions: Vec<Release>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DiscoveryHints {
    #[serde(default)]
    pub mdns: Vec<String>,
    #[serde(default)]
    pub ssdp: Vec<String>,
    /// What an SDDP announcement has to look like. See [`SddpMatch`].
    #[serde(default)]
    pub sddp: Vec<SddpMatch>,
    /// First three octets of the MAC, any separator style.
    #[serde(default)]
    pub mac_oui: Vec<String>,
}

/// What a driver claims from an SDDP announcement.
///
/// Every field is optional and every one that is set must match — so a rule is as loose or as
/// tight as the driver author needs, from "any Sony display" to one exact model. Values are
/// globs: `*` stands for any run of characters, because the thing most worth matching on is a
/// driver filename and those carry the model in them.
///
/// A bare string is shorthand for `{ type = "..." }`, which is what the hints were before
/// there was anything else to match on.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(from = "SddpMatchRepr", into = "SddpMatchRepr")]
pub struct SddpMatch {
    /// `Type`, e.g. `sony:display`.
    pub ty: Option<String>,
    /// `Driver` — the filename the device says a controller should hold for it.
    ///
    /// The most specific thing a device volunteers, and the reason this exists: a great deal
    /// of AV hardware announces a Control4 driver filename whether or not a Control4 system is
    /// listening, and that filename names the exact model. Matching it is how our own driver
    /// claims a device we would otherwise have no way to recognise.
    ///
    /// It is an opaque label. Nothing reads, ships or derives from the file it names.
    pub driver: Option<String>,
    pub manufacturer: Option<String>,
    pub model: Option<String>,
    /// `Primary-Proxy` — the device class it wants driving as.
    pub primary_proxy: Option<String>,
}

/// How a match is written down: either a bare type string, or a table of fields.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
enum SddpMatchRepr {
    Type(String),
    Fields {
        #[serde(default, skip_serializing_if = "Option::is_none", rename = "type")]
        ty: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        driver: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        manufacturer: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        primary_proxy: Option<String>,
    },
}

impl From<SddpMatchRepr> for SddpMatch {
    fn from(r: SddpMatchRepr) -> Self {
        match r {
            SddpMatchRepr::Type(ty) => SddpMatch {
                ty: Some(ty),
                ..Default::default()
            },
            SddpMatchRepr::Fields {
                ty,
                driver,
                manufacturer,
                model,
                primary_proxy,
            } => SddpMatch {
                ty,
                driver,
                manufacturer,
                model,
                primary_proxy,
            },
        }
    }
}

impl From<SddpMatch> for SddpMatchRepr {
    fn from(m: SddpMatch) -> Self {
        SddpMatchRepr::Fields {
            ty: m.ty,
            driver: m.driver,
            manufacturer: m.manufacturer,
            model: m.model,
            primary_proxy: m.primary_proxy,
        }
    }
}

impl SddpMatch {
    /// Whether an announcement satisfies every field this rule sets.
    ///
    /// A rule with no fields set matches nothing. Matching everything would mean one careless
    /// driver claiming every device in the house.
    pub fn matches(&self, seen: &crate::discovery::sddp::Found) -> bool {
        let checks = [
            (self.ty.as_deref(), seen.ty.as_str()),
            (self.driver.as_deref(), seen.driver.as_str()),
            (self.manufacturer.as_deref(), seen.manufacturer.as_str()),
            (self.model.as_deref(), seen.model.as_str()),
            (self.primary_proxy.as_deref(), seen.primary_proxy.as_str()),
        ];
        let mut asked = false;
        for (pattern, value) in checks {
            let Some(pattern) = pattern else { continue };
            asked = true;
            // A field the device did not send cannot satisfy a rule that asks about it —
            // not even `*`. Otherwise a rule reading "any model" would claim a device that
            // never mentioned a model, which is the opposite of what it says.
            if value.is_empty() || !glob_match(pattern, value) {
                return false;
            }
        }
        asked
    }
}

/// `*` stands for any run of characters; everything else is literal and case-insensitive.
///
/// Enough for driver filenames and model numbers, which is all this matches. A full regex
/// would let a driver author write one that takes exponential time on an attacker-supplied
/// announcement, and nothing here needs the expressiveness.
fn glob_match(pattern: &str, value: &str) -> bool {
    let (pattern, value) = (pattern.to_ascii_lowercase(), value.to_ascii_lowercase());
    let mut parts = pattern.split('*');
    let Some(first) = parts.next() else {
        return false;
    };
    if !value.starts_with(first) {
        return false;
    }
    let mut rest = &value[first.len()..];
    let mut last: Option<&str> = None;
    for part in parts {
        last = Some(part);
        if part.is_empty() {
            continue;
        }
        match rest.find(part) {
            Some(at) => rest = &rest[at + part.len()..],
            None => return false,
        }
    }
    // A pattern not ending in `*` has to reach the end of the value.
    match last {
        None => rest.is_empty(),
        Some(part) if !pattern.ends_with('*') => rest.is_empty() || part.is_empty(),
        Some(_) => true,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Release {
    pub version: String,
    /// Which core versions can run this build, as a semver requirement (`">=0.4"`).
    #[serde(rename = "core", default)]
    pub core_req: String,
    pub url: String,
    #[serde(default)]
    pub sha256: String,
    #[serde(default)]
    pub size: u64,
}

/// Where an installed driver came from. Never discarded: a resident asking why their lights
/// misbehave must be able to see which drivers we stand behind without having to ask.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Origin {
    Certified {
        repo: String,
        version: String,
    },
    /// Uploaded by hand. Legitimate — an integrator writing a driver for one job must not
    /// need our permission — but always labelled, and never auto-updated.
    Sideloaded {
        filename: String,
        installed_at: String,
    },
}

impl Origin {
    pub fn is_certified(&self) -> bool {
        matches!(self, Origin::Certified { .. })
    }

    /// What the UI must show beside the driver name.
    pub fn badge(&self) -> &'static str {
        match self {
            Origin::Certified { .. } => "Certified",
            Origin::Sideloaded { .. } => "Third-party",
        }
    }

    /// Only certified drivers are offered updates from the index.
    pub fn auto_updates(&self) -> bool {
        self.is_certified()
    }
}

/// What a discovery probe saw on the network.
#[derive(Debug, Clone, Default)]
pub struct Discovered {
    pub mdns: Vec<String>,
    pub ssdp: Vec<String>,
    /// Whole announcements, not just their type — matching happens across several of their
    /// fields at once, so the fields have to survive this far.
    pub sddp: Vec<crate::discovery::sddp::Found>,
    pub mac: Option<String>,
}

/// Normalise a MAC or OUI to bare uppercase hex so `FC:F1:52`, `fc-f1-52` and `FCF152` all
/// compare equal. Vendors are not consistent and neither are driver authors.
fn norm_mac(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_hexdigit())
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

/// Where a controller looks for the catalog, unless it is told otherwise.
///
/// The published catalog, not the registry repo: the registry is private and holds the source
/// of truth, and its `publish` workflow deploys these two files somewhere anyone can read. A
/// controller in someone's house has no token and must never need one.
///
/// A domain of ours rather than the host's own — moving off Cloudflare later must not strand
/// every controller already in the field on a dead URL. This is only the default: see
/// [`Channel::url`], which lets an installation point somewhere else without a new build.
pub const DEFAULT_REGISTRY: &str = "https://driver.juno.house";

/// Which catalog a controller is following. Beta is opt-in per controller and never the
/// default: an installation that did not ask to test things must not be handed a build that
/// exists because someone pushed to a branch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Channel {
    #[default]
    Stable,
    Beta,
}

impl Channel {
    /// The file this channel reads, under whichever registry this controller follows.
    ///
    /// `JUNO_REGISTRY` overrides the base, so a container points at a staging catalog with an
    /// environment variable and moving to a custom domain later is a setting rather than a
    /// release. A trailing slash is tolerated because half the people who set this will add
    /// one.
    pub fn url(self) -> String {
        let base = std::env::var("JUNO_REGISTRY")
            .ok()
            .map(|s| s.trim().trim_end_matches('/').to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| DEFAULT_REGISTRY.to_string());
        match self {
            Channel::Stable => format!("{base}/index.json"),
            Channel::Beta => format!("{base}/beta.json"),
        }
    }
}

impl Index {
    pub fn parse(src: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(src)
    }

    /// Fetch and parse a catalog.
    pub fn fetch(url: &str) -> Result<Index, String> {
        let body = crate::transport::Http::fetch_url(url)?;
        let src = String::from_utf8(body).map_err(|_| format!("{url} is not UTF-8"))?;
        let index = Index::parse(&src).map_err(|e| format!("{url} is not a valid index: {e}"))?;
        index.check_schema()?;
        Ok(index)
    }
}

impl Release {
    /// Download this build into `dir` and return where it landed.
    ///
    /// The digest is checked before the file is written, not after: a package that failed
    /// verification must never exist on disk, because the next thing to walk that directory
    /// would install it without asking where it came from.
    pub fn download_to(&self, dir: &std::path::Path) -> Result<std::path::PathBuf, String> {
        let bytes = crate::transport::Http::fetch_url(&self.url)?;

        if self.sha256.trim().is_empty() {
            // An index row without a digest is the registry's bug. Refusing is the only safe
            // reading: the alternative is running unverified code off the internet.
            return Err(format!(
                "the registry lists {} with no sha256, so it cannot be verified",
                self.url
            ));
        }
        let got = sha256_hex(&bytes);
        if !got.eq_ignore_ascii_case(self.sha256.trim()) {
            return Err(format!(
                "{} does not match the digest the registry published \
                 (expected {}, got {got}) — refusing to install it",
                self.url,
                self.sha256.trim()
            ));
        }

        std::fs::create_dir_all(dir).map_err(|e| format!("creating {}: {e}", dir.display()))?;
        let name = self
            .url
            .rsplit('/')
            .next()
            .filter(|n| n.ends_with(".junodrv"))
            .map(str::to_string)
            .unwrap_or_else(|| format!("driver-{}.junodrv", self.version));
        let path = dir.join(name);
        std::fs::write(&path, &bytes).map_err(|e| format!("writing {}: {e}", path.display()))?;
        Ok(path)
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

impl Index {
    /// Refuse an index from a newer format rather than showing a partial catalog.
    pub fn check_schema(&self) -> Result<(), String> {
        if self.schema > SUPPORTED_SCHEMA {
            return Err(format!(
                "registry index is schema {} but this core understands {SUPPORTED_SCHEMA} — \
                 update core",
                self.schema
            ));
        }
        Ok(())
    }

    pub fn get(&self, id: &str) -> Option<&Entry> {
        self.drivers.iter().find(|d| d.id == id)
    }

    /// Drivers that could plausibly be for a device we just found on the network. This is
    /// what turns the Discovery list from a dead end into one click.
    pub fn match_discovery(&self, found: &Discovered) -> Vec<&Entry> {
        let mac = found.mac.as_deref().map(norm_mac);
        self.drivers
            .iter()
            .filter(|d| {
                let h = &d.discovery;
                let service_hit = |theirs: &[String], ours: &[String]| {
                    theirs.iter().any(|t| ours.iter().any(|o| o == t))
                };
                service_hit(&h.mdns, &found.mdns)
                    || service_hit(&h.ssdp, &found.ssdp)
                    || h.sddp
                        .iter()
                        .any(|rule| found.sddp.iter().any(|a| rule.matches(a)))
                    || mac.as_ref().is_some_and(|m| {
                        h.mac_oui
                            .iter()
                            .any(|o| m.starts_with(&norm_mac(o)) && !norm_mac(o).is_empty())
                    })
            })
            .collect()
    }

    /// Every driver providing a given proxy — "what can I use for a thermostat?"
    pub fn providing(&self, proxy: &str) -> Vec<&Entry> {
        self.drivers
            .iter()
            .filter(|d| d.proxies.iter().any(|p| p == proxy))
            .collect()
    }
}

impl Entry {
    /// The newest release this core can actually run.
    ///
    /// Resolution lives here, not in the registry, on purpose: a registry that assumed every
    /// controller was current would strand exactly the installations least able to update.
    pub fn best_for(&self, core_version: &semver::Version) -> Option<&Release> {
        self.versions
            .iter()
            .filter(|r| r.runs_on(core_version))
            .filter_map(|r| r.semver().map(|v| (v, r)))
            .max_by(|(a, _), (b, _)| a.cmp(b))
            .map(|(_, r)| r)
    }

    /// Releases this core cannot run, newest first — so the UI can say *why* an update is not
    /// being offered instead of just hiding it.
    pub fn blocked_for(&self, core_version: &semver::Version) -> Vec<&Release> {
        let mut out: Vec<_> = self
            .versions
            .iter()
            .filter(|r| !r.runs_on(core_version))
            .collect();
        out.sort_by(|a, b| b.semver().cmp(&a.semver()));
        out
    }
}

impl Release {
    pub fn semver(&self) -> Option<semver::Version> {
        semver::Version::parse(&self.version).ok()
    }

    pub fn runs_on(&self, core_version: &semver::Version) -> bool {
        if self.core_req.trim().is_empty() {
            return true;
        }
        match semver::VersionReq::parse(&self.core_req) {
            Ok(req) => req.matches(core_version),
            // An unparseable requirement is the registry's bug, not the user's. Refusing to
            // install is safer than guessing it is compatible.
            Err(_) => false,
        }
    }
}

/// What core tracks about each installed driver, whatever its origin.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Installed {
    pub driver_id: String,
    pub version: String,
    pub origin: Origin,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct InstalledSet {
    #[serde(default)]
    pub drivers: BTreeMap<String, Installed>,
}

impl InstalledSet {
    pub fn insert(&mut self, installed: Installed) {
        self.drivers.insert(installed.driver_id.clone(), installed);
    }

    /// Certified drivers with a newer release available, as (installed, release).
    pub fn updates<'a>(
        &'a self,
        index: &'a Index,
        core_version: &semver::Version,
    ) -> Vec<(&'a Installed, &'a Release)> {
        self.drivers
            .values()
            .filter(|i| i.origin.auto_updates())
            .filter_map(|i| {
                let best = index.get(&i.driver_id)?.best_for(core_version)?;
                let have = semver::Version::parse(&i.version).ok()?;
                (best.semver()? > have).then_some((i, best))
            })
            .collect()
    }

    pub fn sideloaded(&self) -> impl Iterator<Item = &Installed> {
        self.drivers.values().filter(|i| !i.origin.is_certified())
    }
}

#[cfg(test)]
mod sddp_tests {
    use super::*;
    use crate::discovery::sddp::Found;

    fn sony() -> Found {
        Found {
            address: "10.0.0.42".into(),
            host: "SONY-KDL50W800B".into(),
            ty: "sony:display".into(),
            primary_proxy: "display".into(),
            manufacturer: "Sony".into(),
            model: "KDL-50W800B".into(),
            driver: "sony_display_ip_kdl50w800b.c4i".into(),
            ..Default::default()
        }
    }

    fn rule(toml_value: &str) -> SddpMatch {
        toml::from_str::<BTreeMap<String, Vec<SddpMatch>>>(&format!("sddp = [{toml_value}]"))
            .expect("rule parses")
            .remove("sddp")
            .unwrap()
            .remove(0)
    }

    /// The headline case: a device announces the filename of somebody else's driver, and ours
    /// claims it by recognising the name. The filename carries the model, so the pattern has
    /// to be a glob rather than an equality.
    #[test]
    fn a_driver_claims_a_device_by_the_driver_file_it_announces() {
        assert!(rule(r#"{ driver = "sony_display_ip*" }"#).matches(&sony()));
        assert!(rule(r#"{ driver = "*kdl50w800b.c4i" }"#).matches(&sony()));
        assert!(rule(r#"{ driver = "sony_display_ip_kdl50w800b.c4i" }"#).matches(&sony()));
        // Case is not something a vendor is consistent about.
        assert!(rule(r#"{ driver = "SONY_Display_IP*" }"#).matches(&sony()));

        assert!(!rule(r#"{ driver = "samsung*" }"#).matches(&sony()));
        // Without a trailing star the whole value has to be consumed, or one model's driver
        // would claim every longer filename that starts the same way.
        assert!(!rule(r#"{ driver = "sony_display_ip" }"#).matches(&sony()));
    }

    #[test]
    fn every_field_a_rule_sets_has_to_match() {
        assert!(rule(r#"{ manufacturer = "Sony", primary_proxy = "display" }"#).matches(&sony()));
        // Right manufacturer, wrong class.
        assert!(!rule(r#"{ manufacturer = "Sony", primary_proxy = "receiver" }"#).matches(&sony()));
    }

    /// A bare string stays shorthand for a type, so hints written before there was anything
    /// else to match on keep working.
    #[test]
    fn a_bare_string_still_means_the_type() {
        assert!(rule(r#""sony:display""#).matches(&sony()));
        assert!(!rule(r#""roku:ecp""#).matches(&sony()));
    }

    /// An empty rule matching everything would be one careless driver claiming the house.
    #[test]
    fn a_rule_that_asks_for_nothing_claims_nothing() {
        assert!(!SddpMatch::default().matches(&sony()));
        // And a field the device did not send is not a wildcard.
        assert!(!rule(r#"{ model = "*" }"#).matches(&Found::default()));
    }
}
