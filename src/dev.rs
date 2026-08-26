//! Pull and restart, from the configurator. Not in a house.
//!
//! Every line of this file is behind the `devtools` feature, which `run.sh` turns on only when
//! the checkout it is starting is a git repository whose remote answers. A controller in a
//! house is built without it, so the routes below do not exist there, `/dev/status` is a 404,
//! and the button in the configurator that reads it never draws. Nothing here is reachable from
//! the rest of core either — `api::route` asks this module first and does not know what it does.
//!
//! What it is for: a change is pushed from somewhere else — another machine, another agent —
//! and the controller running on this desk is a commit or two behind. Noticing that used to
//! mean remembering to look. So:
//!
//! ```text
//!   GET  /dev/status   the branch, how far behind, what is waiting, and what is uncommitted
//!   POST /dev/update   fast-forward, then exit 75 — `run.sh` builds and comes back up
//!   POST /dev/restart  exit 75 without pulling, for a build already made here
//! ```
//!
//! **Local work wins.** A pull is only ever offered when `git status` is empty. Anything
//! uncommitted — a file being edited, a new file not yet added — and `/dev/update` refuses and
//! says which files, because the alternative is a script deciding how to merge somebody's
//! afternoon.

use crate::runtime::Runtime;
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::process::Command;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

/// The checkout this binary was compiled from, baked in at build time.
///
/// Not the working directory: `junod` is started with `--data` somewhere else entirely, and a
/// controller run from `/` would otherwise ask git about `/`. Since this build only exists
/// because that checkout does, the path is known and correct by construction.
const REPO: &str = env!("CARGO_MANIFEST_DIR");

/// "Pulled — start me again." Read by `run.sh`, which builds and re-runs on exactly this code.
///
/// 75 is `EX_TEMPFAIL`: a value nothing else in this process returns, well clear of the shell's
/// signal range (128+) so a Ctrl-C is never mistaken for a restart request.
pub const RESTART: i32 = 75;

/// How often a status read is allowed to touch the network.
///
/// Whether the checkout is behind is a question about the remote, so somebody has to fetch —
/// and the configurator re-reads this on every house event, which is far too often to ask
/// GitHub. One fetch a minute, and the arithmetic in between is local.
const FETCH_EVERY: Duration = Duration::from_secs(60);

fn git(args: &[&str]) -> Result<String, String> {
    let out = Command::new("git")
        .current_dir(REPO)
        .args(args)
        .output()
        .map_err(|error| error.to_string())?;
    let said = |bytes: &[u8]| String::from_utf8_lossy(bytes).trim().to_string();
    if out.status.success() {
        Ok(said(&out.stdout))
    } else {
        // stderr, falling back to stdout: `git pull` reports a refused fast-forward on stdout.
        Err(match said(&out.stderr) {
            empty if empty.is_empty() => said(&out.stdout),
            error => error,
        })
    }
}

/// `git fetch`, at most once a [`FETCH_EVERY`].
fn fetch_occasionally() {
    static LAST: OnceLock<Mutex<Option<Instant>>> = OnceLock::new();
    let last = LAST.get_or_init(|| Mutex::new(None));
    {
        let mut held = last.lock();
        match *held {
            Some(when) if when.elapsed() < FETCH_EVERY => return,
            _ => *held = Some(Instant::now()),
        }
    }
    if let Err(error) = git(&["fetch", "--quiet"]) {
        tracing::debug!("fetch failed: {error}");
    }
}

/// `git rev-list --left-right --count HEAD...@{u}` — "2\t5", ours then theirs.
fn counts(line: &str) -> (u32, u32) {
    let mut fields = line.split_whitespace().map(|n| n.parse().unwrap_or(0));
    (fields.next().unwrap_or(0), fields.next().unwrap_or(0))
}

/// The uncommitted files, as git names them. Empty means a pull is safe.
fn dirty() -> Vec<String> {
    git(&["status", "--porcelain"])
        .unwrap_or_default()
        .lines()
        .map(|line| line.trim().to_string())
        .filter(|line| !line.is_empty())
        .collect()
}

fn status() -> Value {
    fetch_occasionally();
    let Ok(range) = git(&["rev-list", "--left-right", "--count", "HEAD...@{u}"]) else {
        // No upstream, or no remote at all. Still a dev checkout — say so without a count,
        // which is what the configurator draws as "no upstream" rather than "up to date".
        return json!({
            "dev": true,
            "branch": git(&["rev-parse", "--abbrev-ref", "HEAD"]).unwrap_or_default(),
            "upstream": Value::Null,
            "dirty": dirty(),
        });
    };
    let (ahead, behind) = counts(&range);
    json!({
        "dev": true,
        "branch": git(&["rev-parse", "--abbrev-ref", "HEAD"]).unwrap_or_default(),
        "upstream": git(&["rev-parse", "--abbrev-ref", "@{u}"]).unwrap_or_default(),
        "head": git(&["log", "-1", "--pretty=%h %s"]).unwrap_or_default(),
        "ahead": ahead,
        "behind": behind,
        // What is actually waiting, oldest first, so the popup can show it rather than only a
        // number. Capped: a checkout left alone for a month is not worth 400 lines of JSON.
        "incoming": git(&["log", "--reverse", "-20", "--pretty=%h %s", "HEAD..@{u}"])
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect::<Vec<_>>(),
        "dirty": dirty(),
    })
}

fn update(rt: &Arc<Mutex<Runtime>>) -> Value {
    let dirty = dirty();
    if !dirty.is_empty() {
        return json!({
            "error": "there are uncommitted changes here — commit or stash them first",
            "dirty": dirty,
        });
    }
    // `--ff-only` on purpose. If the checkout has commits of its own the remote does not, this
    // stops rather than making a merge nobody watched, and the message says so.
    match git(&["pull", "--ff-only"]) {
        Err(error) => json!({ "error": error }),
        Ok(said) => {
            restart(rt);
            json!({ "ok": true, "pulled": said })
        }
    }
}

/// Exit with [`RESTART`], once this request has been answered.
///
/// The delay is the answer getting out: the socket is still open, and a browser told only that
/// the controller vanished cannot tell a successful restart from a crash.
///
/// The adapters are stopped on the way, best effort, for the reason `api`'s shutdown path
/// documents: `std::process::exit` runs no destructors, and a Zigbee bridge left holding its
/// radio is still holding it when the next controller starts and wants it. `try_lock` because a
/// restart that can hang is worse than an orphaned adapter — and the configurator we started
/// stops itself when it notices its parent is gone (`JUNO_PARENT`).
fn restart(rt: &Arc<Mutex<Runtime>>) {
    let leaving = Arc::clone(rt);
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(400));
        tracing::info!("pulled — restarting on it");
        for _ in 0..10 {
            if let Some(mut rt) = leaving.try_lock_for(Duration::from_millis(50)) {
                rt.adapters.stop_all();
                break;
            }
        }
        std::process::exit(RESTART);
    });
}

/// The whole surface. `None` means this was not one of ours, and the house is asked as usual.
pub fn route(rt: &Arc<Mutex<Runtime>>, method: &str, path: &str) -> Option<Value> {
    match (method, path) {
        ("GET", "/dev/status") => Some(status()),
        ("POST", "/dev/update") => Some(update(rt)),
        // Restart on what is here, rather than on what is upstream.
        //
        // `/dev/update` refuses while anything is uncommitted, which is right for a pull —
        // nothing should merge somebody's afternoon — but it also means that on a shared
        // checkout, where something is nearly always half-written, there is no way to restart
        // the controller onto a build that was just made. Killing it is not the same thing:
        // `run.sh` waits for exactly this code, so this comes back up and a kill does not.
        ("POST", "/dev/restart") => {
            restart(rt);
            Some(json!({ "ok": true, "restarting": true }))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_rev_list_count() {
        assert_eq!(counts("2\t5"), (2, 5));
        assert_eq!(counts("0\t0"), (0, 0));
        // A git that answered with something else, or an error swallowed into an empty string:
        // zero behind, so the configurator says "up to date" rather than offering a pull it
        // cannot explain.
        assert_eq!(counts(""), (0, 0));
        assert_eq!(counts("what"), (0, 0));
    }
}
