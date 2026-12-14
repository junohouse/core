//! Driver repositories followed straight from GitHub — the third way a driver arrives, beside
//! the registry and a hand upload.
//!
//! The registry indexes what we certify, and only a repository inside junohouse can be indexed
//! — that is what "certified" means. A driver somebody writes for their own house, in their own
//! account, is neither of those, and before this the only way in was downloading the
//! `.junodrv` from its releases and dropping it on the configurator: by hand, every build,
//! with nothing ever saying a newer one existed.
//!
//! Nothing here builds anything. `driver-ci`'s public `driver.yml` already compiles, validates
//! and attaches a `.junodrv` to the repository's own releases, for anyone, with no credentials;
//! a link reads those releases. And nothing here decides anything either: a linked repository's
//! releases become ordinary catalog [`Entry`] rows — see [`overlay`] — so the update policy,
//! pins, the versions pane and rollback are the registry's code, not a second copy of it.
//!
//! **Verified** the way a registry download is: the bytes must match the SHA-256 GitHub itself
//! computed when the asset was uploaded (`.sha256` beside it, for assets older than GitHub's
//! digests), and the package must pass the same manifest validation every install does. That
//! proves the file is the one the repository published. It does not prove who wrote it — the
//! trust is in whoever can publish releases on that repository, which for a link somebody made
//! to their own account is the point.
//!
//! **Private** repositories need a token: a fine-grained personal access token with read-only
//! *Contents* on the repositories in question. It is kept in `config.db` beside the site's own
//! signing seed, handed back by no route, and never put in an error or a log line — see
//! [`crate::transport::Http::fetch_url_with`].
//!
//! **Local-first**: everything installed is on disk and runs with no route out. A link only
//! matters when GitHub can be reached, and when it cannot, nothing changes and nothing warns.
//!
//! Not a GitHub App, as Pulzr uses. An App needs a private key and somewhere for GitHub to call
//! back to; a controller in a cupboard has neither, and a key shared by every controller is a
//! key nobody can rotate. ponytail: tokens per account; an App minted through the cloud portal
//! is the upgrade if pasting a token proves to be the thing people get wrong.

use super::catalog::{Entry, Index, Release, SUPPORTED_SCHEMA};
use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

/// What an account link looks for. A repository opts in by carrying it.
///
/// Rather than reading the releases of every repository an account has: that is one request
/// each, an account of a hundred repositories is past GitHub's sixty-an-hour unauthenticated
/// limit on the first look, and most of what it found would be offered as drivers by accident.
/// A repository linked by name needs no topic.
pub const TOPIC: &str = "juno-driver";

/// GitHub's API, or a fake one standing in for it in a test — the only way to check what is
/// sent where without a real token on a real private repository.
fn api() -> String {
    #[cfg(test)]
    if let Some(fake) = FAKE_API.read().clone() {
        return fake;
    }
    "https://api.github.com".to_string()
}

#[cfg(test)]
static FAKE_API: LazyLock<RwLock<Option<String>>> = LazyLock::new(Default::default);

/// Whether a name can be an account or a repository on GitHub. Checked before either goes into
/// an API path or a search query: a link is typed by a person, and `../` or a `+` in one would
/// address something other than what they meant — with their token attached.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 100
        && !name.starts_with('.')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// How long a repository's releases are believed. The Drivers page asks on every load, and a
/// house checking hourly does not need an answer fresher than this.
const FRESH: Duration = Duration::from_secs(300);

/// Everything a house follows on GitHub. Kept as one document in `config.db`'s `meta` table, so
/// a restore brings back what the house was following along with everything else.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Links {
    #[serde(default)]
    pub links: Vec<Link>,
    /// Which repository each installed driver follows, by driver id.
    #[serde(default)]
    pub installed: BTreeMap<String, Followed>,
    /// Packages somebody removed, as `owner/repo/package`. An automatic install must not put
    /// back what a person took out; installing it again by hand clears this.
    #[serde(default)]
    pub declined: BTreeSet<String>,
}

/// An account, or one repository in it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Link {
    pub owner: String,
    /// One repository. Absent: every repository of `owner` carrying [`TOPIC`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    /// Take prerelease builds — every push to `main`, as `driver-ci` publishes them.
    #[serde(default)]
    pub beta: bool,
    /// Install what is found without being asked. Off: found packages are offered, not taken.
    #[serde(default = "yes")]
    pub auto: bool,
}

fn yes() -> bool {
    true
}

impl Link {
    /// Whether this link is what makes `full_name` followed.
    pub fn covers(&self, full_name: &str) -> bool {
        let Some((owner, name)) = full_name.split_once('/') else {
            return false;
        };
        self.owner.eq_ignore_ascii_case(owner)
            && self
                .repo
                .as_deref()
                .is_none_or(|r| r.eq_ignore_ascii_case(name))
    }
}

/// Where one installed driver comes from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Followed {
    /// `owner/name`.
    pub repo: String,
    /// The asset name without its version: `sony-receiver`, or `ecobee-hap` from a repository
    /// that ships two packages. What tells one package's builds from another's in one release.
    pub package: String,
}

static LINKS: LazyLock<RwLock<Links>> = LazyLock::new(Default::default);
/// Owner, lowercased, to token. Never serialized anywhere but `config.db`.
static TOKENS: LazyLock<RwLock<BTreeMap<String, String>>> = LazyLock::new(Default::default);
static CACHE: LazyLock<Mutex<BTreeMap<String, (Instant, Vec<Build>)>>> =
    LazyLock::new(Default::default);

const LINKS_KEY: &str = "github_links";
const TOKENS_KEY: &str = "github_tokens";

/// Read what this house follows. Once, at start, before anything asks.
pub fn load(store: &crate::house::store::Store) {
    let read = |key| store.meta(key).ok().flatten().unwrap_or_default();
    *LINKS.write() = serde_json::from_str(&read(LINKS_KEY)).unwrap_or_default();
    *TOKENS.write() = serde_json::from_str(&read(TOKENS_KEY)).unwrap_or_default();
}

/// What this house follows, as it stands.
pub fn links() -> Links {
    LINKS.read().clone()
}

/// Change what this house follows, and keep it.
pub fn update(
    store: &crate::house::store::Store,
    change: impl FnOnce(&mut Links),
) -> Result<Links, String> {
    let mut links = LINKS.write();
    let mut next = links.clone();
    change(&mut next);
    // Saved before it is believed: a link that is live until the next restart and then gone
    // is worse than one that failed to save and said so.
    let doc = serde_json::to_string(&next).map_err(|e| e.to_string())?;
    store.set_meta(LINKS_KEY, &doc).map_err(|e| e.to_string())?;
    *links = next.clone();
    Ok(next)
}

/// Keep a token for an account, or forget it when `token` is empty.
pub fn set_token(
    store: &crate::house::store::Store,
    owner: &str,
    token: &str,
) -> Result<(), String> {
    let mut tokens = TOKENS.write();
    let mut next = tokens.clone();
    match token.trim() {
        "" => next.remove(&owner.to_ascii_lowercase()),
        t => next.insert(owner.to_ascii_lowercase(), t.to_string()),
    };
    let doc = serde_json::to_string(&next).map_err(|e| e.to_string())?;
    store
        .set_meta(TOKENS_KEY, &doc)
        .map_err(|e| e.to_string())?;
    *tokens = next;
    // What was read without the token is not what the token can see.
    CACHE
        .lock()
        .retain(|repo, _| !owner_of(repo).eq_ignore_ascii_case(owner));
    Ok(())
}

/// Whether a token is kept for an account. The token itself never leaves this module.
pub fn has_token(owner: &str) -> bool {
    TOKENS.read().contains_key(&owner.to_ascii_lowercase())
}

fn token(owner: &str) -> Option<String> {
    TOKENS.read().get(&owner.to_ascii_lowercase()).cloned()
}

fn owner_of(full_name: &str) -> &str {
    full_name.split('/').next().unwrap_or_default()
}

/// Whether any installed driver is followed from GitHub.
pub fn follows_any() -> bool {
    !LINKS.read().installed.is_empty()
}

fn headers(owner: &str, accept: &str) -> Vec<(String, String)> {
    let mut out = vec![
        ("accept".to_string(), accept.to_string()),
        ("x-github-api-version".to_string(), "2022-11-28".to_string()),
    ];
    if let Some(token) = token(owner) {
        out.push(("authorization".to_string(), format!("Bearer {token}")));
    }
    out
}

/// What a download of `url` has to send. Nothing, unless it is a GitHub release asset — which
/// is only addressed through the API when the repository needed a token to read.
pub fn download_headers(url: &str) -> Vec<(String, String)> {
    match url
        .strip_prefix(&format!("{}/repos/", api()))
        .and_then(|rest| rest.split('/').next())
    {
        Some(owner) => headers(owner, "application/octet-stream"),
        None => Vec::new(),
    }
}

fn get(owner: &str, url: &str) -> Result<Value, String> {
    let body =
        crate::transport::Http::fetch_url_with(url, &headers(owner, "application/vnd.github+json"))
            .map_err(|e| explain(owner, e))?;
    serde_json::from_slice(&body).map_err(|e| format!("{url}: {e}"))
}

/// GitHub's refusals, in words that say what to do about them.
fn explain(owner: &str, e: String) -> String {
    let has = has_token(owner);
    if e.contains("HTTP 401") {
        format!("GitHub refused the token kept for {owner} — it may have expired ({e})")
    } else if (e.contains("HTTP 403") || e.contains("HTTP 429")) && !has {
        format!(
            "{e} — GitHub allows sixty unauthenticated reads an hour; a token for {owner} raises \
             that"
        )
    } else if e.contains("HTTP 404") && !has {
        format!("{e} — not found, or private: a private repository needs a token for {owner}")
    } else {
        e
    }
}

/// A repository a link found.
#[derive(Debug, Clone, Serialize)]
pub struct Repo {
    pub full_name: String,
    pub description: String,
    pub private: bool,
}

/// The repositories a link stands for.
pub fn repos(link: &Link) -> Result<Vec<Repo>, String> {
    let owner = link.owner.trim();
    if let Some(name) = &link.repo {
        let v = get(owner, &format!("{}/repos/{owner}/{name}", api()))?;
        return Ok(vec![repo_of(&v)]);
    }
    // Search rather than listing the account: `user:` covers an organization too, and the
    // search sees the private repositories the token can — the plain listing of somebody
    // else's account does not, whatever the token.
    //
    // ponytail: the first hundred. An account with more driver repositories than that pages.
    let v = get(
        owner,
        &format!(
            "{}/search/repositories?q=user:{owner}+topic:{TOPIC}+fork:true&per_page=100",
            api()
        ),
    )?;
    Ok(v["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| !r["archived"].as_bool().unwrap_or(false))
        .map(repo_of)
        .collect())
}

fn repo_of(v: &Value) -> Repo {
    Repo {
        full_name: v["full_name"].as_str().unwrap_or_default().to_string(),
        description: v["description"].as_str().unwrap_or_default().to_string(),
        private: v["private"].as_bool().unwrap_or(false),
    }
}

/// One `.junodrv` attached to one release.
#[derive(Debug, Clone, Serialize)]
pub struct Build {
    pub package: String,
    pub prerelease: bool,
    pub release: Release,
    /// Where the `.sha256` published beside it is, if one was. Read only when GitHub recorded
    /// no digest for the package itself.
    #[serde(skip)]
    pub sidecar: String,
}

/// Every build a repository has published, newest release first.
pub fn builds(full_name: &str) -> Result<Vec<Build>, String> {
    if let Some((at, builds)) = CACHE.lock().get(full_name)
        && at.elapsed() < FRESH
    {
        return Ok(builds.clone());
    }
    let owner = owner_of(full_name);
    // ponytail: the newest hundred releases. Rolling back further than that is a hand upload.
    let v = get(
        owner,
        &format!("{}/repos/{full_name}/releases?per_page=100", api()),
    )?;
    let mut builds = parse_releases(&v, has_token(owner));
    for build in builds.iter_mut().filter(|b| b.release.sha256.is_empty()) {
        // An asset uploaded before GitHub recorded digests. `driver-ci` puts a `.sha256` beside
        // every package for exactly this reader.
        //
        // Found by name in the listing, not by appending to the package's URL: a private
        // repository's assets are addressed by number, and `…/assets/123.sha256` is nothing.
        let sidecar = &build.sidecar;
        if sidecar.is_empty() {
            continue;
        }
        if let Ok(body) =
            crate::transport::Http::fetch_url_with(sidecar, &download_headers(sidecar))
        {
            build.release.sha256 = String::from_utf8_lossy(&body)
                .split_whitespace()
                .next()
                .unwrap_or_default()
                .to_string();
        }
    }
    CACHE
        .lock()
        .insert(full_name.to_string(), (Instant::now(), builds.clone()));
    Ok(builds)
}

/// A releases listing, as builds. Separate from the fetch so it can be checked without GitHub.
///
/// Drafts are skipped: a draft is not published, nobody without push access can see it, and
/// its download URL answers 404 — which is how `driver-ci`'s rolling beta looks on the day a
/// run fails between deleting the last beta and publishing the next.
///
/// `private_url`: address assets through the API, which a token can read on a private
/// repository. Otherwise the public download URL, which needs nothing and keeps the asset's own
/// name for the file on disk.
pub fn parse_releases(v: &Value, private_url: bool) -> Vec<Build> {
    let mut out = Vec::new();
    for release in v.as_array().into_iter().flatten() {
        if release["draft"].as_bool().unwrap_or(false) {
            continue;
        }
        let prerelease = release["prerelease"].as_bool().unwrap_or(false);
        let tag = release["tag_name"].as_str().unwrap_or_default();
        // A beta release is cut `--target <sha>`; a tag release says only its branch.
        let commit = release["target_commitish"]
            .as_str()
            .filter(|c| c.len() == 40 && c.chars().all(|ch| ch.is_ascii_hexdigit()))
            .unwrap_or_default();
        let url = if private_url {
            "url"
        } else {
            "browser_download_url"
        };
        let assets = release["assets"].as_array().cloned().unwrap_or_default();
        for asset in &assets {
            let name = asset["name"].as_str().unwrap_or_default();
            let Some((package, version)) = split_asset(name, tag) else {
                continue;
            };
            let sidecar = assets
                .iter()
                .find(|a| a["name"].as_str() == Some(&format!("{name}.sha256")))
                .and_then(|a| a[url].as_str())
                .unwrap_or_default()
                .to_string();
            out.push(Build {
                package,
                prerelease,
                sidecar,
                release: Release {
                    version,
                    core_req: String::new(),
                    url: asset[url].as_str().unwrap_or_default().to_string(),
                    sha256: asset["digest"]
                        .as_str()
                        .and_then(|d| d.strip_prefix("sha256:"))
                        .unwrap_or_default()
                        .to_string(),
                    size: asset["size"].as_u64().unwrap_or(0),
                    commit: commit.to_string(),
                    // The same rule the registry keeps: a rolling build has no notes.
                    notes: if prerelease {
                        String::new()
                    } else {
                        release["body"].as_str().unwrap_or_default().to_string()
                    },
                },
            });
        }
    }
    out
}

/// `sony-receiver-1.2.0-beta.4.junodrv` → (`sony-receiver`, `1.2.0-beta.4`).
///
/// `driver-ci` names an asset `<repo>[-<package>]-<version>.junodrv`, and a repository's name
/// can itself hold dashes and digits — so the version is the first dash-separated tail that
/// parses as one. An asset that has no such tail falls back to the release's tag.
pub fn split_asset(name: &str, tag: &str) -> Option<(String, String)> {
    let stem = name.strip_suffix(".junodrv")?;
    for (i, _) in stem.match_indices('-') {
        let tail = &stem[i + 1..];
        if semver::Version::parse(tail).is_ok() {
            return Some((stem[..i].to_string(), tail.to_string()));
        }
    }
    let version = tag.strip_prefix('v').unwrap_or(tag);
    semver::Version::parse(version)
        .ok()
        .map(|_| (stem.to_string(), version.to_string()))
}

/// One package's builds as a catalog entry named `id`, for the channel a link follows.
pub fn entry(id: &str, builds: &[Build], package: &str, beta: bool, repo: &str) -> Entry {
    Entry {
        id: id.to_string(),
        name: package.to_string(),
        manufacturer: String::new(),
        icon: String::new(),
        parent: None,
        product: None,
        kind: None,
        variant_of: None,
        connections: Vec::new(),
        repo: repo.to_string(),
        source: None,
        proxies: Vec::new(),
        runtime: String::new(),
        description: String::new(),
        discovery: Default::default(),
        versions: builds
            .iter()
            .filter(|b| b.package == package && (beta || !b.prerelease))
            .map(|b| b.release.clone())
            .collect(),
    }
}

/// Whether the link following `repo` takes prereleases. False when nothing follows it.
pub fn beta_for(links: &Links, repo: &str) -> bool {
    links.links.iter().any(|l| l.covers(repo) && l.beta)
}

/// Lay every linked driver over a catalog, replacing what the registry says about it.
///
/// A repository GitHub will not answer for leaves its drivers out rather than failing the
/// whole catalog: a house with one private repository whose token expired still updates
/// everything else.
pub fn overlay(index: &mut Index) {
    let links = links();
    for (id, followed) in &links.installed {
        // Followed only while a link still covers it. An unlinked repository's drivers stay
        // installed — removing code from a working house is not what "unlink" means — and stop
        // being updated, which is.
        if !links.links.iter().any(|l| l.covers(&followed.repo)) {
            continue;
        }
        let builds = match builds(&followed.repo) {
            Ok(builds) => builds,
            Err(e) => {
                tracing::info!(driver = %id, "not checking {}: {e}", followed.repo);
                continue;
            }
        };
        let beta = beta_for(&links, &followed.repo);
        index.drivers.retain(|d| &d.id != id);
        index
            .drivers
            .push(entry(id, &builds, &followed.package, beta, &followed.repo));
    }
    if index.schema == 0 {
        index.schema = SUPPORTED_SCHEMA;
    }
}

/// What the registry calls a release, for the newest build of a package on a link's channel.
pub fn newest<'a>(builds: &'a [Build], package: &str, beta: bool) -> Option<&'a Release> {
    builds
        .iter()
        .filter(|b| b.package == package && (beta || !b.prerelease))
        .filter_map(|b| b.release.semver().map(|v| (v, &b.release)))
        .max_by(|(a, _), (b, _)| a.cmp(b))
        .map(|(_, r)| r)
}

/// The packages in a set of builds, once each.
pub fn packages(builds: &[Build]) -> Vec<String> {
    builds
        .iter()
        .map(|b| b.package.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// A package's builds as an index of one entry, named by the package — what installing one
/// that nothing has been installed from yet goes through. Its drivers' own ids are only known
/// once the package is on disk.
pub fn index_for(full_name: &str, package: &str, beta: bool) -> Result<Index, String> {
    let builds = builds(full_name)?;
    Ok(Index {
        schema: SUPPORTED_SCHEMA,
        generated: String::new(),
        drivers: vec![entry(package, &builds, package, beta, full_name)],
    })
}

/// The key a declined package is kept under.
pub fn declined_key(repo: &str, package: &str) -> String {
    format!("{}/{package}", repo.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::Arc;

    fn listing() -> Value {
        json!([
            {
                "tag_name": "beta", "draft": false, "prerelease": true,
                "target_commitish": "88c1d87ff7cb1a9492275935acd270d7930e6e8f",
                "body": "Built from 88c1d87. Unreviewed.",
                "assets": [
                    { "name": "sony-receiver-1.1.0-beta.3.junodrv", "size": 10,
                      "digest": "sha256:aa", "url": "https://api.github.com/repos/o/r/releases/assets/2",
                      "browser_download_url": "https://github.com/o/r/releases/download/beta/sony-receiver-1.1.0-beta.3.junodrv" },
                    { "name": "sony-receiver-1.1.0-beta.3.junodrv.sha256", "size": 93 }
                ]
            },
            {
                "tag_name": "beta-old", "draft": true, "prerelease": true,
                "assets": [{ "name": "sony-receiver-9.9.9.junodrv", "digest": "sha256:ff" }]
            },
            {
                "tag_name": "v1.0.0", "draft": false, "prerelease": false,
                "target_commitish": "main", "body": "Fixed input names.",
                "assets": [
                    { "name": "sony-receiver-1.0.0.junodrv", "size": 9, "digest": "sha256:bb",
                      "url": "https://api.github.com/repos/o/r/releases/assets/1",
                      "browser_download_url": "https://github.com/o/r/releases/download/v1.0.0/sony-receiver-1.0.0.junodrv" }
                ]
            }
        ])
    }

    #[test]
    fn an_asset_name_splits_at_the_version_whatever_the_repository_is_called() {
        let split = |n| split_asset(n, "");
        assert_eq!(
            split("tapo-1.0.0-beta.16.junodrv"),
            Some(("tapo".into(), "1.0.0-beta.16".into()))
        );
        assert_eq!(
            split("ecobee-hap-1.0.0.junodrv"),
            Some(("ecobee-hap".into(), "1.0.0".into()))
        );
        // Digits after a dash in the repository's own name are not a version.
        assert_eq!(
            split("rti-zrp6-2-0.3.1.junodrv"),
            Some(("rti-zrp6-2".into(), "0.3.1".into()))
        );
        assert_eq!(split("tapo-1.0.0.junodrv.sha256"), None);
        // No version in the name: the tag says it.
        assert_eq!(
            split_asset("leaf.junodrv", "v2.1.0"),
            Some(("leaf".into(), "2.1.0".into()))
        );
        assert_eq!(split_asset("leaf.junodrv", "beta"), None);
    }

    #[test]
    fn a_listing_becomes_builds_with_githubs_own_digest_and_no_drafts() {
        let builds = parse_releases(&listing(), false);
        assert_eq!(builds.len(), 2, "the sidecar and the draft are not builds");

        let beta = &builds[0];
        assert!(beta.prerelease);
        assert_eq!(beta.release.sha256, "aa");
        assert_eq!(
            beta.release.commit,
            "88c1d87ff7cb1a9492275935acd270d7930e6e8f"
        );
        assert!(
            beta.release.notes.is_empty(),
            "a rolling build carries no notes"
        );
        assert!(beta.release.url.starts_with("https://github.com/"));

        let stable = &builds[1];
        assert_eq!(stable.release.version, "1.0.0");
        assert_eq!(stable.release.commit, "", "a branch name is not a commit");
        assert_eq!(stable.release.notes, "Fixed input names.");
    }

    #[test]
    fn a_private_repository_is_downloaded_through_the_api() {
        let builds = parse_releases(&listing(), true);
        assert!(
            builds
                .iter()
                .all(|b| b.release.url.starts_with("https://api.github.com/"))
        );
        // What GitHub's headers are sent with, and where the token goes, is the fake-GitHub
        // test below: it needs the API address, which only that test may change.
    }

    /// Stable follows tags and never a beta; beta takes the newest build of either.
    #[test]
    fn the_channel_decides_which_builds_a_link_sees() {
        let builds = parse_releases(&listing(), false);
        assert_eq!(
            newest(&builds, "sony-receiver", false).unwrap().version,
            "1.0.0"
        );
        assert_eq!(
            newest(&builds, "sony-receiver", true).unwrap().version,
            "1.1.0-beta.3"
        );
        let e = entry("sony.receiver", &builds, "sony-receiver", false, "o/r");
        assert_eq!(e.versions.len(), 1);
        assert_eq!(e.id, "sony.receiver");
    }

    /// The registry's update rule, applied to a linked repository's builds unchanged: same
    /// major goes on its own, a beta is told apart by its commit.
    #[test]
    fn a_linked_build_is_judged_by_the_registrys_own_update_rule() {
        use super::super::catalog::Update;
        let core = semver::Version::new(0, 9, 0);
        let builds = parse_releases(&listing(), false);
        let stable = newest(&builds, "sony-receiver", false).unwrap();
        assert!(matches!(
            stable.update_from("0.9.0", "", &core),
            Update::Manual { .. }
        ));
        assert_eq!(stable.update_from("1.0.0", "", &core), Update::Current);

        let beta = newest(&builds, "sony-receiver", true).unwrap();
        assert!(
            beta.update_from("1.1.0-beta.2", "0000000", &core)
                .is_automatic()
        );
        assert_eq!(
            beta.update_from(
                "1.1.0-beta.3",
                "88c1d87ff7cb1a9492275935acd270d7930e6e8f",
                &core
            ),
            Update::Current
        );
    }

    #[test]
    fn an_account_link_covers_its_repositories_and_a_repository_link_only_itself() {
        let account = Link {
            owner: "The1TrueJoe".into(),
            repo: None,
            beta: false,
            auto: true,
        };
        let one = Link {
            repo: Some("leaf-matrix".into()),
            ..account.clone()
        };
        assert!(account.covers("the1truejoe/anything"));
        assert!(one.covers("The1TrueJoe/Leaf-Matrix"));
        assert!(!one.covers("The1TrueJoe/other"));
        assert!(!account.covers("junohouse/tapo"));
    }

    /// Unlinking stops updates and removes nothing: the driver leaves the overlay, not the
    /// house. Checked without the network, because an uncovered driver is skipped before any
    /// fetch.
    #[test]
    fn an_unlinked_repositorys_driver_is_left_as_the_registry_describes_it() {
        *LINKS.write() = Links {
            links: vec![],
            installed: [(
                "sony.receiver".to_string(),
                Followed {
                    repo: "o/r".into(),
                    package: "sony-receiver".into(),
                },
            )]
            .into(),
            declined: Default::default(),
        };
        let mut index = Index {
            schema: 1,
            generated: String::new(),
            drivers: vec![],
        };
        overlay(&mut index);
        assert!(index.drivers.is_empty());
        *LINKS.write() = Links::default();
    }

    #[test]
    fn a_name_that_could_address_something_else_is_refused() {
        assert!(
            valid_name("The1TrueJoe") && valid_name("juno-c4-matrix-amp") && valid_name("a.b_c")
        );
        for bad in [
            "",
            "..",
            "../victim",
            "a/b",
            "a+topic:x",
            "a b",
            ".hidden",
            "a?x=1",
        ] {
            assert!(!valid_name(bad), "{bad:?}");
        }
    }

    /// The private path, against a fake GitHub: the token goes to the API and nowhere else —
    /// not to the host the asset redirects to — a build GitHub recorded no digest for is
    /// checked against the `.sha256` beside it, and a build whose bytes do not match is
    /// refused without the token appearing in the error.
    #[test]
    fn a_private_build_is_fetched_with_the_token_and_the_token_goes_nowhere_else() {
        use sha2::Digest;
        use std::io::{BufRead, BufReader, Write};

        const TOKEN: &str = "test-token-not-a-real-one";
        let blob = b"a package's bytes".to_vec();
        let good = hex::encode(sha2::Sha256::digest(&blob));
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        // (path, the authorization header it arrived with)
        let seen: Arc<Mutex<Vec<(String, Option<String>)>>> = Default::default();
        {
            let (seen, base, good) = (Arc::clone(&seen), base.clone(), good.clone());
            let blob = blob.clone();
            std::thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    let mut reader = BufReader::new(stream.try_clone().unwrap());
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    let path = line
                        .split_whitespace()
                        .nth(1)
                        .unwrap_or_default()
                        .to_string();
                    let mut auth = None;
                    loop {
                        let mut h = String::new();
                        reader.read_line(&mut h).unwrap();
                        if h.trim().is_empty() {
                            break;
                        }
                        if let Some((k, v)) = h.split_once(':')
                            && k.eq_ignore_ascii_case("authorization")
                        {
                            auth = Some(v.trim().to_string());
                        }
                    }
                    seen.lock().push((path.clone(), auth));
                    let asset = |n: u32, name: &str, digest: Option<&str>| {
                        json!({ "name": name, "size": 17, "digest": digest,
                                "url": format!("{base}/repos/o/r/releases/assets/{n}"),
                                "browser_download_url": format!("{base}/public/{name}") })
                    };
                    let (status, extra, body): (&str, String, Vec<u8>) = match path.as_str() {
                        "/repos/o/r/releases?per_page=100" => (
                            "200 OK",
                            String::new(),
                            json!([
                                { "tag_name": "beta", "draft": false, "prerelease": true,
                                  "target_commitish": "main", "assets": [
                                    asset(1, "pkg-1.0.0-beta.2.junodrv", None),
                                    asset(2, "pkg-1.0.0-beta.2.junodrv.sha256", None),
                                  ] },
                                { "tag_name": "v0.9.0", "draft": false, "prerelease": false,
                                  "assets": [asset(3, "pkg-0.9.0.junodrv",
                                                   Some(&format!("sha256:{}", "0".repeat(64))))] }
                            ])
                            .to_string()
                            .into_bytes(),
                        ),
                        "/repos/o/r/releases/assets/1" | "/repos/o/r/releases/assets/3" => (
                            "302 Found",
                            format!("location: {base}/signed/blob\r\n"),
                            Vec::new(),
                        ),
                        "/repos/o/r/releases/assets/2" => (
                            "200 OK",
                            String::new(),
                            format!("{good}  pkg.junodrv\n").into_bytes(),
                        ),
                        "/signed/blob" => ("200 OK", String::new(), blob.clone()),
                        _ => ("404 Not Found", String::new(), Vec::new()),
                    };
                    let mut out = stream;
                    let _ = write!(
                        out,
                        "HTTP/1.1 {status}\r\n{extra}content-length: {}\r\nconnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = out.write_all(&body);
                }
            });
        }
        *FAKE_API.write() = Some(base.clone());
        TOKENS.write().insert("o".into(), TOKEN.into());
        CACHE.lock().remove("o/r");

        let builds = builds("o/r").expect("the fake listing reads");
        let beta = builds.iter().find(|b| b.prerelease).unwrap();
        assert!(
            beta.release
                .url
                .starts_with(&format!("{base}/repos/o/r/releases/assets/")),
            "with a token, assets are addressed through the API"
        );
        assert_eq!(
            beta.release.sha256, good,
            "no digest from GitHub: the sidecar answered"
        );

        let dir = std::env::temp_dir().join(format!("juno-gh-{}", std::process::id()));
        let path = crate::driver::catalog::download_release(&beta.release, &dir).expect("verified");
        assert_eq!(std::fs::read(&path).unwrap(), blob);

        let stable = builds.iter().find(|b| !b.prerelease).unwrap();
        let refused = crate::driver::catalog::download_release(&stable.release, &dir).unwrap_err();
        assert!(refused.contains("does not match"), "{refused}");
        assert!(!refused.contains(TOKEN));
        let _ = std::fs::remove_dir_all(&dir);

        let seen = seen.lock().clone();
        let bearer = Some(format!("Bearer {TOKEN}"));
        for (path, auth) in &seen {
            if path.starts_with("/repos/") {
                assert_eq!(
                    auth, &bearer,
                    "{path} is GitHub's API and carries the token"
                );
            } else {
                assert_eq!(
                    auth, &None,
                    "{path} is where an asset redirected, and must not"
                );
            }
        }
        assert!(
            seen.iter().any(|(p, _)| p == "/signed/blob"),
            "the redirect was followed"
        );

        *FAKE_API.write() = None;
        TOKENS.write().remove("o");
        CACHE.lock().remove("o/r");
    }
}
