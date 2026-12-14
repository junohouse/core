//! The driver registry — the catalog core's configurator installs from.
//!
//! The *format* lives in `driver-sdk` and is re-exported here: a driver's CI has to emit an
//! index row for the package it just built, and it should not need read access to this
//! repository to describe its own artifact.
//!
//! What stays is everything about *reaching* a catalog — fetching one, verifying a download,
//! and deciding which channel this controller follows. That is a controller's business.
//!
//! Not to be confused with [`driver_sdk::proxy::ProxyRegistry`], which is the set of device-class
//! contracts. This module is about *distribution*: which drivers exist, where their builds
//! are, and which of them we vouch for.

pub use driver_sdk::catalog::{
    Discovered, DiscoveryHints, Entry, Index, Release, SUPPORTED_SCHEMA, Source, Update, norm_mac,
};
pub use driver_sdk::sddp::SddpMatch;

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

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

/// What this controller follows when nobody asked for anything else.
///
/// A process-wide setting rather than a parameter threaded down from `main`: every other
/// caller here is a request with a `?channel=` on it and is already deciding for itself. The
/// one thing with nobody to ask is the survey running on its own timer, and before this it
/// followed stable unconditionally — so a controller deliberately started on beta discovered
/// against an index it was not using, and on a registry whose stable channel is empty that
/// meant discovering against nothing at all.
static BETA: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

impl Channel {
    /// The spelling used by the CLI and API.
    pub fn name(self) -> &'static str {
        match self {
            Channel::Stable => "stable",
            Channel::Beta => "beta",
        }
    }

    /// Set once, at startup, from `--channel`.
    pub fn set_configured(self) {
        BETA.store(self == Channel::Beta, std::sync::atomic::Ordering::Relaxed);
    }

    /// What a request meant, or what this controller follows when it did not say.
    ///
    /// Asking is the exception. A controller is started on a channel and everything it does
    /// should follow it — a pane that had to remember to send `?channel=beta` on every call
    /// was one missed call away from searching a catalog the house is not on, which on a
    /// registry whose stable channel is empty means finding nothing.
    pub fn asked_for(named: Option<&str>) -> Self {
        match named {
            Some("beta") => Channel::Beta,
            Some("stable") => Channel::Stable,
            _ => Channel::configured(),
        }
    }

    pub fn configured() -> Self {
        match BETA.load(std::sync::atomic::Ordering::Relaxed) {
            true => Channel::Beta,
            false => Channel::Stable,
        }
    }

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

/// Fetch and parse a catalog.
///
/// A free function rather than a method, because the type is the SDK's and reaching out to
/// the network is ours. Which side owns which is exactly the split this module is about.
pub fn fetch_index(url: &str) -> Result<Index, String> {
    let body = crate::transport::Http::fetch_url(url)?;
    let src = String::from_utf8(body).map_err(|_| format!("{url} is not UTF-8"))?;
    let index = Index::parse(&src).map_err(|e| format!("{url} is not a valid index: {e}"))?;
    index.check_schema()?;
    Ok(index)
}

/// What this controller installs from: the registry's catalog, with every driver followed from
/// a linked GitHub repository laid over it — see [`super::github`].
///
/// One index rather than two, so that everything downstream of it — the update policy, pins,
/// the versions pane, a rollback — is the same code whichever of the two a driver came from.
/// A linked driver's entry *replaces* the registry's: somebody pointed this house at that
/// repository, and following two sources for one driver is two answers to "is this current".
///
/// An unreachable registry is only an error when nothing is linked either. A house following
/// its owner's own repositories should not stop updating them because driver.juno.house is
/// down, and a house with no route out gets the same error it always did.
pub fn catalog_for(channel: Channel) -> Result<Index, String> {
    let mut index = match fetch_index(&channel.url()) {
        Ok(index) => index,
        Err(e) if !super::github::follows_any() => return Err(e),
        Err(e) => {
            tracing::info!("registry unreachable, following linked repositories only: {e}");
            Index {
                schema: SUPPORTED_SCHEMA,
                generated: String::new(),
                drivers: Vec::new(),
            }
        }
    };
    super::github::overlay(&mut index);
    Ok(index)
}

/// Download a build into `dir` and return where it landed.
///
/// The digest is checked before the file is written, not after: a package that failed
/// verification must never exist on disk, because the next thing to walk that directory
/// would install it without asking where it came from.
pub fn download_release(
    release: &Release,
    dir: &std::path::Path,
) -> Result<std::path::PathBuf, String> {
    let bytes = crate::transport::Http::fetch_url_with(
        &release.url,
        &super::github::download_headers(&release.url),
    )?;

    if release.sha256.trim().is_empty() {
        // An index row without a digest is the registry's bug. Refusing is the only safe
        // reading: the alternative is running unverified code off the internet.
        return Err(format!(
            "the registry lists {} with no sha256, so it cannot be verified",
            release.url
        ));
    }
    let got = hex::encode(<sha2::Sha256 as sha2::Digest>::digest(&bytes));
    if !got.eq_ignore_ascii_case(release.sha256.trim()) {
        return Err(format!(
            "{} does not match the digest the registry published \
             (expected {}, got {got}) — refusing to install it",
            release.url,
            release.sha256.trim()
        ));
    }

    std::fs::create_dir_all(dir).map_err(|e| format!("creating {}: {e}", dir.display()))?;
    let name = release
        .url
        .rsplit('/')
        .next()
        .filter(|n| n.ends_with(".junodrv"))
        .map(str::to_string)
        // A private repository's asset is addressed by number, not by name. The digest is in
        // the fallback because the version alone is not unique: two linked drivers both at
        // 1.0.0 would otherwise be written over each other.
        .unwrap_or_else(|| format!("driver-{}-{}.junodrv", release.version, &got[..12]));
    let path = dir.join(name);
    std::fs::write(&path, &bytes).map_err(|e| format!("writing {}: {e}", path.display()))?;
    Ok(path)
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
    /// claims it by recognizing the name. The filename carries the model, so the pattern has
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
