//! Containers the controller runs on an adapter's behalf.
//!
//! # Why this exists at all
//!
//! An adapter is a child process on a pipe, and that is enough for a radio: `zwave-js` is a Node
//! package, it goes in the driver's package, and core spawns it. It is not enough for a *service*.
//! Music Assistant is a Python application with ffmpeg, a database, and two dozen provider
//! integrations behind it, and the only way anybody ships it is an image. Putting that in a
//! `.junodrv` would mean maintaining somebody else's build for every architecture a controller
//! runs on.
//!
//! So a driver may declare an image, and this runs it — **if Docker is there**. Docker is not a
//! requirement of Juno and must not become one. A controller without it refuses that one driver,
//! with a sentence saying so, and everything else in the house carries on.
//!
//! # Why it is off the tick
//!
//! `docker pull` on a first install is minutes, and `docker run` on a cold image is seconds. The
//! adapter tick runs with the `Runtime` lock held — see invariant 1 in ARCHITECTURE.md — so a
//! blocking call here would be a frozen house for the length of a download over somebody's
//! broadband.
//!
//! Every container therefore has a thread, and the tick only ever *reads a status*. That is also
//! what makes "still pulling" a thing the configurator can say, rather than a controller that
//! looks wedged.
//!
//! # What the controller owns
//!
//! The container is named after the driver and its volumes are named after the driver, so nothing
//! here can collide with an image an operator is running themselves. Nothing may name a host path:
//! a driver that could would be a driver that can read the house's database.

use driver_sdk::manifest::DockerDecl;
use parking_lot::Mutex;
use std::collections::BTreeMap;
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How often to ask again after Docker has said no.
///
/// Somebody who installs Docker in response to the notification should not have to restart the
/// controller to be believed.
const RECHECK: Duration = Duration::from_secs(30);

/// How long a `docker` invocation may take before it is treated as wedged.
///
/// Not applied to the pull, which legitimately takes minutes. This is for `info`, `inspect` and
/// `rm`, which answer instantly or not at all.
const QUICK: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq)]
pub enum Status {
    /// Working on it, with something worth putting on a screen.
    Starting(String),
    Ready,
    /// Not going to happen until something changes, with the sentence to show whoever asks.
    Failed(String),
}

#[derive(Default)]
struct Entry {
    status: Option<Status>,
    /// Set while a worker thread is alive, so a tick every 200 ms does not start a thousand of
    /// them.
    working: bool,
    /// What the worker is currently trying to achieve. Compared rather than assumed, so editing
    /// an image tag in a manifest actually replaces the container.
    want: Option<DockerDecl>,
}

#[derive(Clone, Default)]
pub struct Containers {
    inner: Arc<Mutex<BTreeMap<String, Entry>>>,
}

/// `music_assistant.server` -> `juno-music-assistant-server`.
///
/// Dots and underscores are legal in a driver id and awkward in a container name; more to the
/// point, the `juno-` prefix is what says whose container this is when somebody runs `docker ps`
/// on a controller and finds one they did not start.
fn container_name(driver_id: &str) -> String {
    let mut name = String::from("juno-");
    for c in driver_id.chars() {
        name.push(match c {
            'a'..='z' | '0'..='9' => c,
            _ => '-',
        });
    }
    name
}

/// `data:/data` -> `juno-<driver>-data:/data`.
///
/// The one thing in this module that is a security boundary rather than an operational
/// convenience. A declaration with a `/` on the left is a path on the controller's disk, and a
/// driver that could ask for one could ask for the house's database.
fn volume_arg(driver_id: &str, volume: &str) -> Result<String, String> {
    let Some((declared, path)) = volume.split_once(':') else {
        return Err(format!("`{volume}` is not `name:/path`"));
    };
    if declared.is_empty() || declared.contains('/') || !path.starts_with('/') {
        return Err(format!(
            "`{volume}` names a path on this machine; a driver may only ask for a named volume"
        ));
    }
    Ok(format!("{}-{}:{}", container_name(driver_id), declared, path))
}

/// Both streams, because `docker logs` uses them the way the container did: what a service wrote
/// to stdout comes back on stdout and what it wrote to stderr comes back on stderr. Keeping only
/// the first returns nothing at all for anything that logs the way Python does.
fn run_both(args: &[&str], timeout: Option<Duration>) -> Result<(String, String), String> {
    run_inner(args, timeout)
}

fn run(args: &[&str], timeout: Option<Duration>) -> Result<String, String> {
    run_inner(args, timeout).map(|(out, _)| out)
}

fn run_inner(args: &[&str], timeout: Option<Duration>) -> Result<(String, String), String> {
    let mut cmd = Command::new("docker");
    cmd.args(args);
    cmd.stdin(std::process::Stdio::null());
    let mut child = cmd
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => "the `docker` command is not installed".to_string(),
            _ => format!("could not run docker: {e}"),
        })?;

    if let Some(limit) = timeout {
        let deadline = Instant::now() + limit;
        loop {
            match child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                Ok(None) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("`docker {}` did not answer", args.join(" ")));
                }
                Err(e) => return Err(format!("docker: {e}")),
            }
        }
    }

    let out = child
        .wait_with_output()
        .map_err(|e| format!("docker: {e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&out.stderr);
    if out.status.success() {
        return Ok((stdout, stderr.trim().to_string()));
    }
    // The last line, because docker's failures are one useful sentence under a stack of
    // progress output, and the useful sentence is always the last one.
    let why = stderr
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("docker failed and said nothing")
        .trim()
        .to_string();
    Err(why)
}

/// Whether this machine can run a container at all, and why not when it cannot.
///
/// `docker info` rather than `docker --version`: a binary that exists and a daemon that answers
/// are different questions, and the second is the one that matters. Docker Desktop being
/// installed but not started is the common case, and it has to read as "start Docker" rather
/// than "install Docker".
pub fn available() -> Result<(), String> {
    match run(&["info", "--format", "{{.ServerVersion}}"], Some(QUICK)) {
        Ok(version) if !version.is_empty() => Ok(()),
        Ok(_) => Err("the Docker daemon answered but reported no version".into()),
        Err(e) if e.contains("not installed") => Err(e),
        Err(e) => Err(format!("the Docker daemon is not answering: {e}")),
    }
}

fn image_of(name: &str) -> Option<String> {
    run(
        &["inspect", "-f", "{{.Config.Image}}", name],
        Some(QUICK),
    )
    .ok()
    .filter(|s| !s.is_empty())
}

/// Whether this machine already has the image.
fn present(image: &str) -> bool {
    run(&["image", "inspect", "-f", "{{.Id}}", image], Some(QUICK)).is_ok_and(|id| !id.is_empty())
}

fn running(name: &str) -> bool {
    run(&["inspect", "-f", "{{.State.Running}}", name], Some(QUICK))
        .map(|s| s == "true")
        .unwrap_or(false)
}

/// Bring one container to the state the manifest describes. Blocking; runs on its own thread.
fn converge(driver_id: &str, decl: &DockerDecl, set: &dyn Fn(Status)) {
    let name = container_name(driver_id);

    if let Err(why) = available() {
        set(Status::Failed(why));
        return;
    }

    // An existing container built from a different image is the upgrade case, and replacing it
    // is the whole of the upgrade: the data is in a named volume, which `rm` does not touch.
    match image_of(&name) {
        Some(current) if current == decl.image => {
            if running(&name) {
                set(Status::Ready);
                return;
            }
            set(Status::Starting(format!("starting {}", decl.image)));
            match run(&["start", &name], Some(QUICK)) {
                Ok(_) => set(Status::Ready),
                Err(why) => set(Status::Failed(format!("could not start {name}: {why}"))),
            }
            return;
        }
        Some(current) => {
            set(Status::Starting(format!(
                "replacing {current} with {}",
                decl.image
            )));
            if let Err(why) = run(&["rm", "-f", &name], Some(QUICK)) {
                set(Status::Failed(format!("could not replace {name}: {why}")));
                return;
            }
        }
        None => {}
    }

    // Only when it is not already here.
    //
    // The tag is pinned, so there is nothing newer to find under it, and asking anyway costs a
    // round trip to a registry on every controller start. Which would be merely wasteful if it
    // failed quickly — it does not. A `docker pull` against an unreachable or rate-limiting
    // registry sits there, and with the image already on disk that is an adapter that never
    // starts, on a controller that could have started it, for a reason nothing shows. Measured at
    // over two minutes and still going on an image already present.
    //
    // Moving an image is therefore editing the tag in the manifest, which is what pinning means.
    if !present(&decl.image) {
        // Explicitly rather than leaving it to `run`, so "downloading Music Assistant" is a status
        // somebody can read instead of a controller that looks stuck.
        set(Status::Starting(format!("downloading {}", decl.image)));
        // Long, because a first pull of three gigabytes on a domestic connection is minutes and
        // killing it halfway is how a house never installs. Finite, because a pull that will never
        // finish has to become a sentence somebody can read.
        if let Err(why) = run(&["pull", &decl.image], Some(Duration::from_secs(45 * 60))) {
            set(Status::Failed(format!("could not fetch {}: {why}", decl.image)));
            return;
        }
    }

    let mut args: Vec<String> = vec![
        "run".into(),
        "-d".into(),
        "--name".into(),
        name.clone(),
        // So a controller that reboots comes back with its media server, without this having to
        // win a race against the adapter tick.
        "--restart".into(),
        "unless-stopped".into(),
    ];
    for port in &decl.ports {
        args.push("-p".into());
        args.push(port.clone());
    }
    for volume in &decl.volumes {
        match volume_arg(driver_id, volume) {
            Ok(arg) => {
                args.push("-v".into());
                args.push(arg);
            }
            Err(why) => {
                set(Status::Failed(why));
                return;
            }
        }
    }
    for (key, value) in &decl.env {
        args.push("-e".into());
        args.push(format!("{key}={value}"));
    }
    args.push(decl.image.clone());

    set(Status::Starting(format!("starting {}", decl.image)));
    let borrowed: Vec<&str> = args.iter().map(String::as_str).collect();
    match run(&borrowed, Some(Duration::from_secs(60))) {
        Ok(_) => set(Status::Ready),
        Err(why) => set(Status::Failed(format!("could not start {name}: {why}"))),
    }
}

impl Containers {
    /// Where this driver's container has got to, starting the work if it has not begun.
    ///
    /// Never blocks. Called from the adapter tick, which holds the `Runtime` lock.
    pub fn status(&self, driver_id: &str, decl: &DockerDecl) -> Status {
        let mut map = self.inner.lock();
        let entry = map.entry(driver_id.to_string()).or_default();

        let changed = entry.want.as_ref().map(|d| &d.image) != Some(&decl.image);
        if changed {
            entry.want = Some(decl.clone());
            entry.status = None;
        }
        // A failure is retried, because the reason for it is usually somebody's to fix and they
        // should not have to restart a controller to be noticed.
        let retry = matches!(entry.status, Some(Status::Failed(_)));
        let idle = entry.status.is_none();
        if !entry.working && (idle || retry) {
            entry.working = true;
            entry.status = Some(Status::Starting("checking Docker".into()));
            let inner = Arc::clone(&self.inner);
            let id = driver_id.to_string();
            let decl = decl.clone();
            let delay = if retry { RECHECK } else { Duration::ZERO };
            std::thread::spawn(move || {
                if !delay.is_zero() {
                    std::thread::sleep(delay);
                }
                let set = |status: Status| {
                    if let Some(entry) = inner.lock().get_mut(&id) {
                        entry.status = Some(status);
                    }
                };
                converge(&id, &decl, &set);
                if let Some(entry) = inner.lock().get_mut(&id) {
                    entry.working = false;
                }
            });
        }
        map.get(driver_id)
            .and_then(|e| e.status.clone())
            .unwrap_or(Status::Starting("checking Docker".into()))
    }

    /// The tail of what this adapter's container has said.
    ///
    /// The same thing an operator gets from `docker logs`, and for the same reason the controller
    /// carries the service's web interface: whoever is looking at the driver's screen is the
    /// person who needs it, and they are not necessarily anywhere near a shell on this machine.
    ///
    /// Read straight from docker rather than kept: the daemon already has it, with rotation and a
    /// size cap somebody else maintains, and a second copy in this process would be one more thing
    /// to bound.
    pub fn log(&self, driver_id: &str, lines: u32) -> Result<String, String> {
        let name = container_name(driver_id);
        // Capped, because the caller is a browser and this is a subprocess. `--tail` is the
        // daemon's own limit, so the whole file is never read to answer for the end of it.
        let tail = lines.clamp(1, 5_000).to_string();
        // stderr as well as stdout: a Python service logs to one and dies on the other, and the
        // useful half is whichever one nobody expected.
        let (out, err) = run_both(&["logs", "--tail", &tail, &name], Some(QUICK))?;
        // Interleaved as well as it can be without timestamps, which is to say not at all: the
        // two streams are returned in order, each already in its own. A service that uses one of
        // them — which is most — reads correctly, and one that uses both gets its halves adjacent
        // rather than woven. Weaving them would need `--timestamps` and a merge, and the cost of
        // that is every line carrying a second clock nobody asked about.
        Ok(match (out.is_empty(), err.is_empty()) {
            (true, _) => err,
            (_, true) => out,
            _ => format!("{out}\n{err}"),
        })
    }

    /// Remove what holds the service's own accounts, and nothing else.
    ///
    /// The gentle half of the dead end below. A service that has locked the controller out is
    /// holding an account in a file; the library, the provider credentials and the scan of
    /// somebody's music are in the same volume and have nothing to do with it. Deleting the volume
    /// to fix a password is the wrong trade when the driver can say which files to remove.
    ///
    /// Done from a second container rather than `docker exec`, because this one is stopped for it:
    /// a service holding its own database open does not take kindly to the file going out from
    /// under it, and the point of stopping is that it comes back up finding no accounts at all.
    pub fn forget_credentials(&self, driver_id: &str, decl: &DockerDecl) -> Result<(), String> {
        if decl.credentials.is_empty() {
            return Err("that service has not said where it keeps its accounts".into());
        }
        // Every path must sit under a declared volume. One outside them is in a layer that is
        // discarded when the container is replaced anyway, so naming it is a mistake rather than a
        // permission — and it is the check that stops this being "delete any path in the image".
        let mounts: Vec<(String, String)> = decl
            .volumes
            .iter()
            .filter_map(|v| {
                let arg = volume_arg(driver_id, v).ok()?;
                let (name, path) = arg.split_once(':')?;
                Some((name.to_string(), path.to_string()))
            })
            .collect();
        let mut targets = Vec::new();
        for path in &decl.credentials {
            let under = mounts
                .iter()
                .find(|(_, mount)| path == mount || path.starts_with(&format!("{mount}/")));
            match under {
                Some(_) if !path.contains("..") => targets.push(path.clone()),
                _ => {
                    return Err(format!(
                        "`{path}` is not inside anything this container keeps, so removing it                          would change nothing"
                    ));
                }
            }
        }

        let name = container_name(driver_id);
        let _ = run(&["stop", &name], Some(Duration::from_secs(30)));

        // `rm -f` on each, and the shell is the image's own: every image this could run against
        // has one, and the alternative is a `docker cp` dance to remove a file.
        let script = targets
            .iter()
            .map(|p| format!("rm -f '{p}' '{p}-wal' '{p}-shm'"))
            .collect::<Vec<_>>()
            .join("; ");
        let mut args: Vec<String> = vec!["run".into(), "--rm".into()];
        for (volume, mount) in &mounts {
            args.push("-v".into());
            args.push(format!("{volume}:{mount}"));
        }
        args.push("--entrypoint".into());
        args.push("sh".into());
        args.push(decl.image.clone());
        args.push("-c".into());
        args.push(script);
        let borrowed: Vec<&str> = args.iter().map(String::as_str).collect();
        let removed = run(&borrowed, Some(Duration::from_secs(60)));

        // Started again either way: leaving it stopped because the removal failed would turn a
        // recoverable state into a silent one.
        let _ = run(&["start", &name], Some(Duration::from_secs(30)));
        removed.map(|_| ()).map_err(|e| format!("could not clear the sign-in: {e}"))
    }

    /// Throw this adapter's container and its data away, so the next tick builds a new one.
    ///
    /// The way out of one specific dead end. A service the controller runs usually keeps an
    /// account the controller created — and if the house loses that credential while the container
    /// survives, neither end can get in: the service refuses every call, and it will not let
    /// anybody set it up again because it already has been. Nothing in the project can fix that,
    /// because the thing holding the stale account is a volume.
    ///
    /// Destructive, and there is no version of this that is not. The volume is where the service
    /// keeps everything it learned — a library, provider credentials, a scan of somebody's music.
    /// It is offered because the alternative is a driver that is installed, correct, and silent
    /// for ever, and because whatever is in that volume belongs to a house that can no longer
    /// reach it.
    pub fn reset(&self, driver_id: &str, decl: &DockerDecl) {
        {
            let mut map = self.inner.lock();
            let entry = map.entry(driver_id.to_string()).or_default();
            entry.status = None;
            entry.want = None;
        }
        let name = container_name(driver_id);
        let volumes: Vec<String> = decl
            .volumes
            .iter()
            .filter_map(|v| Some(volume_arg(driver_id, v).ok()?.split(':').next()?.to_string()))
            .collect();
        std::thread::spawn(move || {
            // Force, because a container that is running is the normal case here.
            let _ = run(&["rm", "-f", &name], Some(Duration::from_secs(30)));
            for volume in &volumes {
                let _ = run(&["volume", "rm", volume], Some(QUICK));
            }
            tracing::warn!(container = name, "container and its data removed on request");
        });
    }

    /// Take a container down because nothing in the project uses its driver any more.
    ///
    /// Stopped, not removed: the volume survives either way, and a container that is only
    /// stopped comes back in a second when somebody adds the device again — where a removed one
    /// is a fresh `docker run` and, on a bad day, another pull.
    pub fn stop(&self, driver_id: &str) {
        let mut map = self.inner.lock();
        let Some(entry) = map.get_mut(driver_id) else {
            return;
        };
        if entry.status.is_none() {
            return;
        }
        entry.status = None;
        entry.want = None;
        drop(map);
        let name = container_name(driver_id);
        std::thread::spawn(move || {
            let _ = run(&["stop", &name], Some(Duration::from_secs(30)));
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_container_is_named_after_its_driver_and_says_whose_it_is() {
        assert_eq!(
            container_name("music_assistant.server"),
            "juno-music-assistant-server",
            "a `docker ps` on a controller has to say which of these are ours"
        );
        assert_eq!(
            volume_arg("music_assistant.server", "data:/data").unwrap(),
            "juno-music-assistant-server-data:/data"
        );
    }

    /// A driver may name a volume, never a place on the disk.
    #[test]
    fn a_volume_may_not_name_a_path_on_this_machine() {
        for volume in [
            "/var/lib/juno:/data",
            "/:/host",
            "../secrets:/data",
            "data:relative",
            ":/data",
            "data",
        ] {
            assert!(
                volume_arg("x", volume).is_err(),
                "`{volume}` should have been refused"
            );
        }
    }
}
