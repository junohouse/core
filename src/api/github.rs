//! The GitHub link: drivers followed from their own repositories — see [`crate::driver::github`]
//! for what is read and how it is verified.
//!
//! ```text
//!   GET  /github                every link, whether each has a token, what each installed
//!                               driver follows
//!   GET  /github/repos          ?owner=&repo= — what a link finds: each repository, the newest
//!                               build of each package in it, and whether it is installed
//!   POST /github/link           {owner, repo?, beta?, auto?, token?} — and look now
//!   POST /github/unlink         {owner, repo?} — installed drivers stay, and stop updating
//!   POST /github/token          {owner, token} — empty forgets it. Never read back.
//!   POST /github/install        {repo, package, version?} — a version is a rollback, and pins
//!   POST /github/sync           install what is new and take what is newer, now
//! ```
//!
//! Updates, the versions pane, pins and rollback of a driver already installed from a link are
//! the ordinary `/drivers` routes: a linked driver is a catalog entry like any other — see
//! [`crate::driver::catalog::catalog_for`].

use super::job;
use crate::driver::github::{self, Followed, Link};
use crate::house::store::Store;
use crate::runtime::Runtime;
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::sync::Arc;

/// Answer, if this is one of ours. `None` means it was not a GitHub route.
pub fn route(
    rt: &Arc<Mutex<Runtime>>,
    jobs: &Arc<job::Jobs>,
    store: Option<&Arc<Mutex<Store>>>,
    method: &str,
    path: &str,
    param: &dyn Fn(&str) -> Option<String>,
    body: &[u8],
) -> Option<Value> {
    if !path.starts_with("/github") {
        return None;
    }
    // What a house follows is one process-wide fact, kept in the house's own store. A test
    // session has a store of its own and must not be able to change what the real house runs.
    if rt.lock().testing_mode() {
        return Some(json!({ "error": "the GitHub link is not available in a test session" }));
    }
    let Some(store) = store else {
        return Some(json!({ "error": "the GitHub link needs a persistent controller store" }));
    };
    let req: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    let text = |key: &str| {
        req.get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };

    Some(match (method, path) {
        ("GET", "/github") => {
            let links = github::links();
            json!({
                "topic": github::TOPIC,
                "links": links.links.iter().map(|l| json!({
                    "owner": l.owner, "repo": l.repo, "beta": l.beta, "auto": l.auto,
                    // Whether there is one, never what it is.
                    "token": github::has_token(&l.owner),
                })).collect::<Vec<_>>(),
                "installed": links.installed,
            })
        }

        // What a link finds. A fetch per repository, and only on request: the Drivers page
        // does not need it, the link pane does.
        ("GET", "/github/repos") => {
            let Some(owner) = param("owner").filter(|o| !o.trim().is_empty()) else {
                return Some(json!({ "error": "owner is required" }));
            };
            let repo = param("repo").filter(|r| !r.trim().is_empty());
            let link = github::links()
                .links
                .into_iter()
                .find(|l| {
                    l.owner.eq_ignore_ascii_case(&owner)
                        && l.repo.as_deref().map(str::to_ascii_lowercase)
                            == repo.as_deref().map(str::to_ascii_lowercase)
                })
                .unwrap_or(Link {
                    owner,
                    repo,
                    beta: false,
                    auto: false,
                });
            match github::repos(&link) {
                Ok(repos) => {
                    json!({ "repos": repos.iter().map(|r| found(r, &link)).collect::<Vec<_>>() })
                }
                Err(e) => json!({ "error": e }),
            }
        }

        ("POST", "/github/link") => {
            let Some(owner) = text("owner") else {
                return Some(json!({ "error": "owner is required" }));
            };
            // `owner/repo` pasted whole is the obvious thing to type, so it is read that way.
            let (owner, repo) = match owner.split_once('/') {
                Some((o, r)) => (o.to_string(), Some(r.to_string())),
                None => (owner, text("repo")),
            };
            if !github::valid_name(&owner)
                || repo.as_deref().is_some_and(|r| !github::valid_name(r))
            {
                return Some(json!({
                    "error": "an account or repository name is letters, digits, `-`, `_` and `.`"
                }));
            }
            let link = Link {
                owner: owner.clone(),
                repo,
                beta: req.get("beta").and_then(Value::as_bool).unwrap_or(false),
                auto: req.get("auto").and_then(Value::as_bool).unwrap_or(true),
            };
            if let Some(token) = text("token")
                && let Err(e) = github::set_token(&store.lock(), &owner, &token)
            {
                return Some(json!({ "error": e }));
            }
            // Checked before it is kept: a link to a repository that does not exist, or that
            // this house cannot read, is a mistake to say now rather than a silence later.
            if let Err(e) = github::repos(&link) {
                return Some(json!({ "error": e }));
            }
            let saved = github::update(&store.lock(), |links| {
                links.links.retain(|l| {
                    !(l.owner.eq_ignore_ascii_case(&link.owner) && same_repo(l, &link))
                });
                links.links.push(link.clone());
            });
            if let Err(e) = saved {
                return Some(json!({ "error": e }));
            }
            json!({ "ok": true, "job": start_sync(rt, jobs, store) })
        }

        ("POST", "/github/unlink") => {
            let Some(owner) = text("owner") else {
                return Some(json!({ "error": "owner is required" }));
            };
            let gone = Link {
                owner,
                repo: text("repo"),
                beta: false,
                auto: false,
            };
            let saved = github::update(&store.lock(), |links| {
                links.links.retain(|l| {
                    !(l.owner.eq_ignore_ascii_case(&gone.owner) && same_repo(l, &gone))
                });
                let still = links.links.clone();
                // What nothing follows any more goes back to being an ordinary installed
                // package: still there, still running, no longer updated.
                links
                    .installed
                    .retain(|_, f| still.iter().any(|l| l.covers(&f.repo)));
            });
            match saved {
                Ok(_) => json!({ "ok": true }),
                Err(e) => json!({ "error": e }),
            }
        }

        ("POST", "/github/token") => {
            let Some(owner) = text("owner") else {
                return Some(json!({ "error": "owner is required" }));
            };
            match github::set_token(&store.lock(), &owner, &text("token").unwrap_or_default()) {
                Ok(()) => json!({ "ok": true, "token": github::has_token(&owner) }),
                Err(e) => json!({ "error": e }),
            }
        }

        ("POST", "/github/install") => {
            let (Some(repo), Some(package)) = (text("repo"), text("package")) else {
                return Some(json!({ "error": "repo and package are required" }));
            };
            let links = github::links();
            if !links.links.iter().any(|l| l.covers(&repo)) {
                return Some(json!({ "error": format!("{repo} is not linked") }));
            }
            let beta = github::beta_for(&links, &repo);
            let want = text("version");
            let (rt2, store2) = (Arc::clone(rt), Arc::clone(store));
            let started = jobs.start(
                rt,
                "install",
                &format!("{repo}/{package}"),
                move |progress| {
                    progress.note(format!("fetching {package} from {repo}"));
                    let ids = install(&rt2, &store2, &repo, &package, beta, want.as_deref())?;
                    Ok(json!({ "installed": ids }))
                },
            );
            json!({ "ok": true, "job": started })
        }

        ("POST", "/github/sync") => json!({ "ok": true, "job": start_sync(rt, jobs, store) }),

        _ => json!({ "error": format!("no route for {method} {path}") }),
    })
}

fn same_repo(a: &Link, b: &Link) -> bool {
    a.repo.as_deref().map(str::to_ascii_lowercase) == b.repo.as_deref().map(str::to_ascii_lowercase)
}

/// One repository as the link pane shows it.
fn found(repo: &github::Repo, link: &Link) -> Value {
    let links = github::links();
    let mut out = serde_json::to_value(repo).unwrap_or_default();
    let packages = match github::builds(&repo.full_name) {
        Ok(builds) => github::packages(&builds)
            .into_iter()
            .map(|package| {
                let newest = github::newest(&builds, &package, link.beta);
                let drivers: Vec<&String> = links
                    .installed
                    .iter()
                    .filter(|(_, f)| f.repo.eq_ignore_ascii_case(&repo.full_name) && f.package == package)
                    .map(|(id, _)| id)
                    .collect();
                json!({
                    "package": package,
                    // Absent: nothing on this link's channel — a repository that has only
                    // ever published betas, followed on stable.
                    "version": newest.map(|r| &r.version),
                    "size": newest.map(|r| r.size),
                    "installed": drivers,
                    "declined": links.declined.contains(&github::declined_key(&repo.full_name, &package)),
                })
            })
            .collect::<Vec<_>>(),
        Err(e) => {
            out["error"] = json!(e);
            Vec::new()
        }
    };
    out["packages"] = json!(packages);
    out
}

/// Fetch, verify and install one package from a linked repository, and remember that its
/// drivers follow it.
///
/// The download, the digest check, the manifest validation and the install are the registry's
/// own — [`crate::discovery::survey::fetch_from`] and `install_fetched` — handed an index made
/// from the repository's releases instead of the catalog's.
pub fn install(
    rt: &Arc<Mutex<Runtime>>,
    store: &Arc<Mutex<Store>>,
    repo: &str,
    package: &str,
    beta: bool,
    want: Option<&str>,
) -> Result<Vec<String>, String> {
    let dir = rt.lock().driver_dir();
    let index = github::index_for(repo, package, beta)?;
    // No runtime held across this: it crosses the internet.
    let fetched = crate::discovery::survey::fetch_from(
        index,
        package,
        repo,
        &dir,
        env!("CARGO_PKG_VERSION"),
        want,
    )?;
    let ids = rt.lock().install_fetched(fetched)?;
    {
        let rt = rt.lock();
        // A named version is a rollback, held where it was put — the same as the registry's
        // install route. Taking the newest clears a hold.
        for id in &ids {
            rt.set_pin(id, want.unwrap_or(""));
        }
    }
    github::update(&store.lock(), |links| {
        for id in &ids {
            links.installed.insert(
                id.clone(),
                Followed {
                    repo: repo.to_string(),
                    package: package.to_string(),
                },
            );
        }
        links.declined.remove(&github::declined_key(repo, package));
    })?;
    Ok(ids)
}

/// Remember that a person removed a linked driver, so the next look does not put it back.
pub fn removed(store: Option<&Arc<Mutex<Store>>>, driver_ids: &[String]) {
    let Some(store) = store else { return };
    let links = github::links();
    let gone: Vec<Followed> = driver_ids
        .iter()
        .filter_map(|id| links.installed.get(id).cloned())
        .collect();
    if gone.is_empty() {
        return;
    }
    let _ = github::update(&store.lock(), |links| {
        for id in driver_ids {
            links.installed.remove(id);
        }
        for f in &gone {
            links
                .declined
                .insert(github::declined_key(&f.repo, &f.package));
        }
    });
}

fn start_sync(
    rt: &Arc<Mutex<Runtime>>,
    jobs: &Arc<job::Jobs>,
    store: &Arc<Mutex<Store>>,
) -> job::JobId {
    let (rt2, store2) = (Arc::clone(rt), Arc::clone(store));
    jobs.start(rt, "github", "sync", move |progress| {
        progress.note("looking at linked repositories");
        let installed = sync(&rt2, &store2);
        progress.note("taking newer builds");
        super::check_for_updates(&rt2, true);
        Ok(json!({ "installed": installed }))
    })
}

/// Install every package a link set to install on its own has that is not installed yet.
///
/// Updates to what is already installed are not here: those are `check_for_updates`, over the
/// catalog the linked drivers are part of, so they follow the same rule as every other driver.
///
/// Never an error. A link GitHub will not answer is one link's problem, said in that
/// repository's name, and the rest still get looked at.
pub fn sync(rt: &Arc<Mutex<Runtime>>, store: &Arc<Mutex<Store>>) -> Vec<String> {
    let mut done: Vec<String> = Vec::new();
    for link in github::links().links.into_iter().filter(|l| l.auto) {
        let repos = match github::repos(&link) {
            Ok(repos) => repos,
            Err(e) => {
                tracing::info!("not looking at {}: {e}", link.owner);
                continue;
            }
        };
        for repo in repos {
            let Ok(builds) = github::builds(&repo.full_name) else {
                continue;
            };
            for package in github::packages(&builds) {
                let links = github::links();
                let taken = links
                    .installed
                    .values()
                    .any(|f| f.repo.eq_ignore_ascii_case(&repo.full_name) && f.package == package);
                if taken
                    || links
                        .declined
                        .contains(&github::declined_key(&repo.full_name, &package))
                    || github::newest(&builds, &package, link.beta).is_none()
                {
                    continue;
                }
                match install(rt, store, &repo.full_name, &package, link.beta, None) {
                    Ok(ids) => done.extend(ids),
                    // Loud and attributed, and not fatal: the next look tries again.
                    Err(e) => rt.lock().record_log_about(
                        &package,
                        None,
                        "warn",
                        format!("could not install {package} from {}: {e}", repo.full_name),
                    ),
                }
            }
        }
    }
    if !done.is_empty() {
        rt.lock().notify_user(
            "drivers_linked",
            None,
            match done.len() {
                1 => "A driver was installed from GitHub".to_string(),
                n => format!("{n} drivers were installed from GitHub"),
            },
            done.join(", "),
        );
    }
    done
}
