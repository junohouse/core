//! What "Netflix" means, across every box that has one — and how each of them opens it.
//!
//! A Roku lists `Prime Video`. An older Fire TV lists `Amazon Instant Video`. A VIDAA
//! television lists `Amazon Prime`. Somebody standing in the room says "prime". Those are one
//! service, and until something says so a room with three of those boxes has three unrelated app
//! tiles and has to ask which television's Prime Video was meant — which is not a question
//! anybody in a house wants to be asked.
//!
//! The second half is launching. Some devices say what they have installed and some do not, and
//! one that does not has to be handed the id its platform uses — a Roku channel number, an
//! Android package, a bundle id. Those are the strings in `launch`.
//!
//! # Why this is data, in another repo, rather than a table in here
//!
//! All of it is knowledge about the world. It changes when HBO Max becomes Max, when a vendor
//! re-issues its app ids in a firmware update, when a service shuts down and boxes keep listing
//! it anyway. None of those are code changes and none should wait for a release — so the list
//! lives in [junohouse/apps](https://github.com/junohouse/apps), it is public so anyone may open
//! a pull request against it, and a controller fetches it.
//!
//! [`Catalog::bundled`] is the copy compiled in, which is what a controller starts from and falls
//! back to. A house with no internet still knows what Netflix is; a house with internet is at
//! most a day behind. A published file that will not parse cannot take a house down — it can only
//! stop updates arriving, which is what that repo's CI exists to catch.
//!
//! # Matching is exact, deliberately
//!
//! Case and punctuation are ignored — `Disney+`, `disney plus` and `DisneyPlus` are one key — and
//! nothing else is. No prefixes, no substrings, no edit distance. `Netflix Kids` is its own app
//! and stays its own app, and `Sky Sports Box Office` does not collapse into `Sky Go`.
//!
//! Fuzzy matching still happens, in the place it belongs: the *driver* takes the name a room
//! settled on and finds the closest thing in its own device's list, because only it has that
//! list. What this file decides is whether two devices are talking about the same service — and
//! getting that wrong merges two apps in a way nobody can see and nobody can undo. A miss is
//! fixed by adding a spelling, which is one line that every house then gets.

use serde::Deserialize;
use std::collections::{BTreeMap, HashMap};

/// One service: what it is called, and how each platform opens it.
#[derive(Debug, Clone, Deserialize)]
pub struct App {
    /// Stable id. Never reused, never changed — a project may have written one down.
    pub slug: String,
    /// What a person is shown, and the name a room is asked for.
    pub name: String,
    /// The spellings that differ from `name` and `slug`, which are matched anyway.
    #[serde(default)]
    pub aliases: Vec<String>,
    /// A link to the brand's own published artwork. Empty for most of them.
    ///
    /// Only ever consulted for a platform that cannot list what it has installed, because a box
    /// that lists its own apps reports its own artwork with them and that is a fact about *this*
    /// box rather than a guess about its platform. Dereferenced in exactly one place — the
    /// controller's `/artwork` endpoint — so that a screen which is not on the house network
    /// still gets a picture, and so nothing here is ever asked to fetch a URL a caller supplied.
    #[serde(default)]
    pub icon: String,
    /// Per platform, the string that opens this app. Sparse, and opaque to core — only the
    /// driver for that platform knows whether it is a channel number or a package name.
    #[serde(default)]
    pub launch: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Catalog {
    /// Deliberately not `#[serde(default)]`: a document with no `apps` key is not a catalog with
    /// nothing in it, it is something else entirely — an error page, a half-written file — and
    /// accepting it as empty would un-merge every room's app list without saying why.
    apps: Vec<App>,
    /// Every spelling to the app that claims it. Built on load, because a room's app list asks
    /// this once per app per player per snapshot, and a snapshot is polled by every screen in
    /// the house.
    #[serde(skip)]
    index: HashMap<String, usize>,
}

/// The catalog beside this file, as it stood when this controller was built.
const BUNDLED: &str = include_str!("apps.json");

/// Lowercase, alphanumerics only. `Disney+` and `disney plus` are the same key.
///
/// The same reduction three drivers already apply to their own device's app list, kept separately
/// rather than shared: a driver compiles to wasm against the SDK and this is core, and one
/// `filter(is_alphanumeric)` is not worth a contract between them.
fn key(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

impl Default for Catalog {
    fn default() -> Self {
        Self::bundled()
    }
}

impl Catalog {
    /// The copy compiled into this controller. Infallible, and a test in this module is what
    /// makes that true — a broken paste cannot be built rather than being found at run time.
    pub fn bundled() -> Catalog {
        Catalog::parse(BUNDLED).expect("the bundled app catalog is valid — see tests")
    }

    pub fn parse(src: &str) -> Result<Catalog, String> {
        let mut catalog: Catalog =
            serde_json::from_str(src).map_err(|e| format!("not a valid app catalog: {e}"))?;
        catalog.reindex();
        Ok(catalog)
    }

    /// First claim wins, so a duplicate spelling cannot make an earlier app stop matching. The
    /// catalog's own CI rejects one before it is published; this is what keeps a fetched file
    /// harmless if it slips through.
    fn reindex(&mut self) {
        self.index.clear();
        for (i, app) in self.apps.iter().enumerate() {
            for spelling in [&app.slug, &app.name].into_iter().chain(app.aliases.iter()) {
                self.index.entry(key(spelling)).or_insert(i);
            }
        }
    }

    /// Where a controller reads the catalog. `JUNO_APPS` overrides it, for a staging copy.
    ///
    /// Its own host rather than the driver registry's, because it is its own repo with its own
    /// audience: the registry is generated by CI and gated on a token, and this is a file
    /// strangers are invited to edit.
    pub fn url() -> String {
        std::env::var("JUNO_APPS")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "https://apps.juno.house/apps.json".to_string())
    }

    /// Fetch the published catalog. Ordinary for this to fail — a controller with no internet
    /// keeps the copy it has.
    pub fn fetch() -> Result<Catalog, String> {
        let url = Self::url();
        let body = crate::transport::Http::fetch_url(&url)?;
        let src = String::from_utf8(body).map_err(|_| format!("{url} is not UTF-8"))?;
        Catalog::parse(&src)
    }

    pub fn len(&self) -> usize {
        self.apps.len()
    }

    pub fn is_empty(&self) -> bool {
        self.apps.is_empty()
    }

    /// The service this spelling names, if the catalog knows it.
    pub fn find(&self, spelling: &str) -> Option<&App> {
        self.index
            .get(&key(spelling))
            .and_then(|i| self.apps.get(*i))
    }

    /// The name to show, and to ask a room for.
    ///
    /// An app nobody has catalogd keeps the device's own spelling rather than disappearing: a
    /// sideloaded player, a regional service, a channel added last week. It is then simply not
    /// merged with anything, which is the honest answer — we do not know that it is the same as
    /// anything else.
    pub fn canonical(&self, reported: &str) -> String {
        self.find(reported)
            .map(|a| a.name.clone())
            .unwrap_or_else(|| reported.trim().to_string())
    }

    /// Whether two spellings, from two different boxes, are the same service.
    ///
    /// Falls back to comparing reduced spellings, so two boxes that both list an uncatalogd app
    /// still agree about it.
    pub fn same(&self, a: &str, b: &str) -> bool {
        match (self.find(a), self.find(b)) {
            (Some(x), Some(y)) => x.slug == y.slug,
            _ => key(a) == key(b),
        }
    }

    /// Artwork for this service, when the catalog has a link to any.
    pub fn icon(&self, spelling: &str) -> Option<&str> {
        self.find(spelling)
            .map(|a| a.icon.trim())
            .filter(|u| u.starts_with("https://"))
    }

    /// The string this platform needs to open this app, when the catalog has one.
    ///
    /// Never interpreted here. Core's whole job is knowing which platform a device is and handing
    /// over the right row; what the value means belongs to the one driver that speaks that
    /// protocol.
    pub fn launch_id(&self, spelling: &str, platform: &str) -> Option<&str> {
        self.find(spelling)?
            .launch
            .get(platform)
            .map(String::as_str)
    }

    /// Everything in it, in the order the file lists them.
    pub fn iter(&self) -> impl Iterator<Item = &App> {
        self.apps.iter()
    }

    /// Every app the catalog can launch on this platform.
    ///
    /// For a device that will not list what it has installed — a VIZIO's local API has no such
    /// endpoint — this is the only app list there is. It is a claim about the platform and not
    /// about this box, so what it offers is "apps a set like this can run", which is why a device
    /// that *does* report its own list must always be believed over this.
    pub fn on_platform(&self, platform: &str) -> impl Iterator<Item = &App> {
        self.apps
            .iter()
            .filter(move |a| a.launch.contains_key(platform))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The bundled copy has to parse, because `bundled()` unwraps it. Everything else here is
    /// worthless if a bad paste can be compiled in.
    #[test]
    fn the_bundled_catalog_is_valid() {
        let c = Catalog::bundled();
        assert!(c.len() > 20, "the bundled catalog looks empty: {}", c.len());
        assert_eq!(c.canonical("netflix"), "Netflix");
        assert!(
            c.icon("Netflix").is_some_and(|u| u.starts_with("https://")),
            "the bundled catalog lost its artwork links"
        );
    }

    #[test]
    fn one_service_under_every_spelling_a_box_uses() {
        let c = Catalog::bundled();
        for spelling in [
            "Prime Video",
            "prime video",
            "Amazon Instant Video",
            "amazon prime",
            "PRIME-VIDEO",
        ] {
            assert_eq!(c.canonical(spelling), "Prime Video", "for `{spelling}`");
        }
        assert!(c.same("Amazon Instant Video", "amazon prime"));
        assert!(c.same("HBO Max", "Max"), "Max is what HBO Max became");
        // The name reduces to `disney`, so the short form nobody spells out still lands.
        assert_eq!(c.canonical("disney"), "Disney+");
    }

    /// The property that makes this safe to merge on. A near-miss must stay its own app.
    #[test]
    fn a_near_miss_is_not_merged() {
        let c = Catalog::bundled();
        assert_eq!(
            c.canonical("Netflix Kids"),
            "Netflix Kids",
            "prefix matching here would silently fold a different app into Netflix"
        );
        assert!(!c.same("Netflix", "Netflix Kids"));
        // And an app nobody has catalogd keeps its own name rather than vanishing.
        assert_eq!(c.canonical("Some Local Sideload"), "Some Local Sideload");
        assert!(c.same("Some Local Sideload", "some local sideload"));
    }

    /// The launch strings, reachable by any spelling of the app — including the one a *different*
    /// platform uses for it, which is the point of them living in one table.
    #[test]
    fn a_launch_id_per_platform() {
        let c = Catalog::bundled();
        assert_eq!(c.launch_id("Netflix", "roku"), Some("12"));
        assert_eq!(
            c.launch_id("netflix", "apple_tv"),
            Some("com.netflix.Netflix")
        );
        assert_eq!(
            c.launch_id("Amazon Instant Video", "roku"),
            Some("13"),
            "a Fire TV's spelling has to resolve to Roku's channel number"
        );
        // Sparse, and absent means nobody has filled it in — never guessed.
        assert_eq!(c.launch_id("The Roku Channel", "tizen"), None);
        assert_eq!(c.launch_id("Netflix", "no_such_platform"), None);
        assert_eq!(c.launch_id("Some Local Sideload", "roku"), None);
    }

    /// What a device that cannot list its own apps would be offered.
    #[test]
    fn the_apps_a_platform_can_run() {
        let c = Catalog::bundled();
        let roku: Vec<&str> = c.on_platform("roku").map(|a| a.name.as_str()).collect();
        assert!(roku.contains(&"Netflix"));
        assert!(roku.len() > 30, "only {} Roku channels", roku.len());
        // Every one it offers can actually be launched there — an app list with entries that do
        // nothing is worse than a shorter one.
        for app in c.on_platform("roku") {
            assert!(c.launch_id(&app.name, "roku").is_some(), "{}", app.name);
        }
        assert_eq!(c.on_platform("no_such_platform").count(), 0);
    }

    /// No two apps may claim one spelling — the second would silently never match.
    #[test]
    fn no_spelling_is_claimed_twice() {
        let c = Catalog::bundled();
        let mut claimed: HashMap<String, &str> = HashMap::new();
        for app in &c.apps {
            for spelling in [&app.slug, &app.name].into_iter().chain(app.aliases.iter()) {
                if let Some(other) = claimed.insert(key(spelling), &app.slug)
                    && other != app.slug
                {
                    panic!("`{spelling}` is claimed by both {other} and {}", app.slug);
                }
            }
        }
    }

    /// A fetched catalog that is nonsense must be refused whole, not half-loaded — the caller
    /// keeps whatever it already had.
    #[test]
    fn rubbish_is_refused() {
        assert!(Catalog::parse("not json").is_err());
        assert!(Catalog::parse("{}").is_err(), "`apps` is required");
        let empty = Catalog::parse(r#"{"apps":[]}"#).expect("an empty list parses");
        assert!(empty.is_empty());
    }
}
