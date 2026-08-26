use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use driver_sdk::proxy::ProxyRegistry;
use junod::driver::catalog::Index;
use junod::driver::manifest::Manifest;
use std::path::{Path, PathBuf};

/// The contracts to work against: whatever `--proxies` names, or the ones compiled in.
fn registry(dir: Option<&std::path::Path>) -> anyhow::Result<ProxyRegistry> {
    match dir {
        Some(dir) => ProxyRegistry::load_dir(dir),
        None => ProxyRegistry::bundled(),
    }
}

#[derive(Parser)]
#[command(name = "junod", about = "Juno automation core")]
struct Cli {
    /// Directory holding the proxy contracts. Defaults to the ones compiled in.
    ///
    /// The contracts ship inside `driver-sdk`, so there is nothing to point at in the normal
    /// case. This exists for editing one and re-running without a rebuild.
    #[arg(long, global = true)]
    proxies: Option<PathBuf>,

    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Load and structurally check every proxy contract.
    Validate,
    /// List the loaded proxies.
    List,
    /// Validate a driver's manifest.toml against the proxy contracts. Used by the driver
    /// release workflow, so a driver cannot be certified without passing this.
    ValidateDriver {
        /// Path to the driver's manifest.toml.
        manifest: PathBuf,
    },
    /// Check a registry index.json: schema, and that every proxy it advertises exists here.
    ValidateIndex { index: PathBuf },
    /// Build a .junodrv from a driver directory: manifest.toml plus its compiled file.
    Pack {
        /// Directory holding manifest.toml.
        dir: PathBuf,
        #[arg(long, default_value = "dist")]
        out: PathBuf,
        /// Copy the compiled library from a cargo target directory first.
        #[arg(long)]
        from_target: bool,
    },
    /// Inspect a .junodrv without installing it.
    Inspect { package: PathBuf },
    /// List what the registry offers.
    Catalog {
        #[arg(long, value_enum, default_value = "stable")]
        channel: ChannelArg,
    },
    /// Download a driver from the registry into the local driver directory.
    ///
    /// The controller picks the newest build *it* can run, so this can legitimately install
    /// something older than the newest published — see `Entry::best_for`. Sideloading a
    /// `.junodrv` by hand stays available and is the path for testing an unreleased driver.
    Install {
        /// Driver id, as it appears in the catalog.
        driver_id: String,
        #[arg(long, value_enum, default_value = "stable")]
        channel: ChannelArg,
        /// Where downloaded packages are kept.
        ///
        /// Defaults to the directory the controller loads from, so installing and then
        /// restarting is the whole story. It used to default to `dist`, which downloaded
        /// successfully into a directory nothing reads.
        #[arg(long, default_value = "drivers")]
        out: PathBuf,
    },
    /// Emit the registry index entries for a built .junodrv, as JSON.
    ///
    /// The release workflow calls this and dispatches the result to the registry, which
    /// merges it verbatim. That is why the registry does not parse manifests itself: there is
    /// one TOML parser in this system, and a driver's own metadata comes from the artifact
    /// that actually shipped rather than from a re-reading of the repo.
    ///
    /// A package carrying several drivers produces several entries — a Hue bulb has to be
    /// installable by name — all pointing at the one artifact that contains them.
    Entry {
        /// The built package.
        package: PathBuf,
        /// `owner/name` of the repo it was built from. The provenance claim.
        #[arg(long)]
        repo: String,
        /// Where the artifact can be downloaded.
        #[arg(long)]
        url: String,
        #[arg(long, default_value = "")]
        sha256: String,
        /// Overrides the manifest version — how a beta build gets a prerelease version
        /// without the committed manifest having to carry one.
        #[arg(long)]
        version: Option<String>,
        /// Repo description, for the catalog.
        #[arg(long, default_value = "")]
        description: String,
        /// Whether the repo this was built from can be read: `open` or `closed`.
        ///
        /// Unset leaves it unstated, which the catalog reads as open — right for every row
        /// written before the field existed. CI asks GitHub rather than letting a driver
        /// declare it, so it cannot drift from the truth. Kept in step with `junodrv entry`,
        /// which is the one CI actually calls; the two must not emit different JSON for the
        /// same package.
        #[arg(long)]
        source: Option<String>,
    },
    /// Run the controller: install the driver packages, restore the saved house, serve the
    /// API. Pages are `juno-ui`'s job, in this repo but not this process.
    Run {
        #[arg(long, default_value = "127.0.0.1:7420")]
        addr: String,
        /// Where the house is kept. Three SQLite files land here — see ARCHITECTURE.md §7.
        #[arg(long, default_value = "data")]
        data: PathBuf,
        /// Driver packages to install at start.
        #[arg(long, default_value = "dist")]
        drivers: PathBuf,
        /// Drivers that ship *with* the controller and cannot be removed from it.
        ///
        /// A protocol stack is not an optional extra. Zigbee and Z-Wave arrive with the
        /// controller, so it has them on the day it is unboxed and still has them after somebody
        /// has been through the Drivers page — which is how a house lost both of them and every
        /// device behind them in one afternoon.
        ///
        /// Each path is a `.junodrv`, a directory of them, or a driver's own source tree.
        /// The container passes the directory it baked them into; `run.sh` passes the two
        /// checkouts beside this one, which is the same arrangement without a build step — see
        /// `Runtime::install_unpacked_as`, which packages in memory and links the working copy's
        /// `node_modules` so an edit is live at the next start.
        ///
        /// Repeatable. Nothing at a path is not a complaint: a build that carries none, and a
        /// checkout without its siblings, are both legitimate.
        #[arg(long)]
        bundled_drivers: Vec<PathBuf>,
        /// Run a dummy house: virtual devices with no hardware behind them.
        ///
        /// Seeds a small flat the first time, into whatever `--data` points at, and then
        /// behaves exactly like a real controller — so the floorplan you draw against it is
        /// saved, and `--data` is how you keep more than one of these.
        #[arg(long)]
        demo: bool,
        /// Load the saved house and driver contracts without starting physical adapters.
        ///
        /// Intended for isolated test-session hosts built from a copied project. Requests tagged
        /// with `x-juno-test-session` still run through Core's contract simulator, while the
        /// untagged copied runtime remains a static snapshot and never connects to hardware.
        #[arg(long)]
        offline: bool,
        /// Do not start the configurator alongside the controller.
        ///
        /// For a controller that is not being configured from this machine — an appliance, or
        /// a test run — and for running `juno-ui` yourself against a Vite dev server.
        #[arg(long)]
        no_ui: bool,
        /// Which catalog this controller follows.
        ///
        /// Beta is opt-in per controller and never the default. It is a flag rather than a
        /// mode: everything else — the continuous survey, what it offers, what it notifies
        /// about — behaves identically, it is only reading a different index.
        #[arg(long, value_enum, default_value = "stable")]
        channel: ChannelArg,
    },
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum ChannelArg {
    Stable,
    Beta,
}

impl From<ChannelArg> for junod::driver::catalog::Channel {
    fn from(c: ChannelArg) -> Self {
        match c {
            ChannelArg::Stable => junod::driver::catalog::Channel::Stable,
            ChannelArg::Beta => junod::driver::catalog::Channel::Beta,
        }
    }
}

/// The controller announcing itself, once, at the top of a terminal.
///
/// Deliberately not a log line and deliberately not filterable. It carries nothing a log line
/// should carry; what it is for is being the thing you can find when scrolling back through a
/// day of output to where *this* run started. Everything after it is [`junod::log`]'s.
///
/// The real `slant` font from `figlet-rs`, bundled with `include_str!` rather than shelled out
/// to a `figlet` binary — this runs the same way whether or not one happens to be installed.
fn splash() -> String {
    let Ok(font) = figlet_rs::FIGlet::slant() else {
        return "Juno\n".into();
    };
    match font.convert("Juno") {
        Some(figure) => figure.to_string(),
        None => "Juno\n".into(),
    }
}

fn main() -> Result<()> {
    // Before anything that could have something to say. Every subcommand here can load
    // drivers or touch the store, and a diagnostic emitted before the subscriber exists goes
    // nowhere at all — which is the one failure mode a logging change must not introduce.
    junod::log::init();
    let cli = Cli::parse();
    let proxies = cli.proxies.clone();

    match cli.cmd {
        Cmd::Validate => {
            let reg = registry(proxies.as_deref())?;
            println!("{} proxies OK", reg.len());
        }
        Cmd::List => {
            let reg = registry(proxies.as_deref())?;
            for p in reg.iter() {
                println!(
                    "{:<14} {:<12} {:>2} commands  {:>2} notifications",
                    p.name,
                    p.category,
                    p.commands.len(),
                    p.notifications.len()
                );
            }
        }
        Cmd::ValidateDriver { manifest } => {
            let reg = registry(proxies.as_deref())?;
            let src = std::fs::read_to_string(&manifest)
                .with_context(|| format!("reading {}", manifest.display()))?;
            let m =
                Manifest::parse(&src).with_context(|| format!("parsing {}", manifest.display()))?;

            let errs = m.validate(&reg);
            if !errs.is_empty() {
                bail!(
                    "{} is not a valid driver manifest:\n  {}",
                    manifest.display(),
                    errs.join("\n  ")
                );
            }
            println!(
                "{} v{} OK — {} {}, {} control connection(s)",
                m.driver.id,
                m.driver.version,
                m.proxy.len(),
                if m.proxy.len() == 1 {
                    "proxy"
                } else {
                    "proxies"
                },
                m.control.len()
            );
        }
        Cmd::ValidateIndex { index } => {
            let reg = registry(proxies.as_deref())?;
            let src = std::fs::read_to_string(&index)
                .with_context(|| format!("reading {}", index.display()))?;
            let idx = Index::parse(&src)?;
            idx.check_schema().map_err(|e| anyhow::anyhow!(e))?;

            // An index advertising a proxy this core does not have would show the installer a
            // driver it could never usefully bind.
            let mut problems = Vec::new();
            for d in &idx.drivers {
                for p in &d.proxies {
                    if reg.get(p).is_none() {
                        problems.push(format!("{}: advertises unknown proxy `{p}`", d.id));
                    }
                }
                if d.versions.is_empty() {
                    problems.push(format!("{}: has no releases", d.id));
                }
            }
            if !problems.is_empty() {
                bail!("index problems:\n  {}", problems.join("\n  "));
            }
            println!("{} drivers OK", idx.drivers.len());
        }
        Cmd::Pack {
            dir,
            out,
            from_target,
        } => {
            // A payload `--from-target` copied in, to be removed once it is inside the archive.
            //
            // Leaving it behind changes what a *later* command means: a plain `pack` packs
            // whatever `driver-<os>-<arch>.<ext>` is sitting in the directory, so the sequence
            // "pack --from-target, rebuild, pack" ships the binary from before the rebuild, with
            // nothing to see. That sequence is not hypothetical here — copying the dylib in by
            // hand and packing without the flag is the documented workaround for the bug that
            // made `--from-target` fail in the first place.
            let mut staged: Option<PathBuf> = None;

            if from_target {
                // Cargo puts the artefact in the crate's own `target/` when it is standalone,
                // and in the workspace's when it is a member. Look in both rather than making
                // the caller know which.
                // Look in both the crate's own target and the workspace's, and take the
                // *newest*. Taking the first hit silently shipped a stale binary for hours:
                // a leftover per-crate `target/` from before the workspace shadowed the
                // build that had actually just run.
                let mut searched = Vec::new();
                let mut candidates: Vec<(std::time::SystemTime, PathBuf)> = Vec::new();
                for dir_to_search in [dir.join("target/release"), workspace_release(&dir)] {
                    searched.push(dir_to_search.display().to_string());
                    let Ok(entries) = std::fs::read_dir(&dir_to_search) else {
                        continue;
                    };
                    for entry in entries.filter_map(std::result::Result::ok) {
                        let path = entry.path();
                        let is_lib = path
                            .extension()
                            .is_some_and(|x| x == "dylib" || x == "so" || x == "dll");
                        // Several drivers share one workspace target, so match on name.
                        if is_lib && junod::driver::package::belongs_to(&path, &dir) {
                            let when = entry
                                .metadata()
                                .and_then(|m| m.modified())
                                .unwrap_or(std::time::UNIX_EPOCH);
                            candidates.push((when, path));
                        }
                    }
                }
                candidates.sort_by_key(|(when, _)| *when);
                let found = candidates.pop().map(|(_, p)| p);
                let found = found.ok_or_else(|| {
                    anyhow::anyhow!(
                        "no compiled driver for {} — run `cargo build --release` first \
                         (looked in {})",
                        dir.display(),
                        searched.join(", ")
                    )
                })?;
                // Named for the machine that built it, which is this one. CI stages each
                // platform's build under its own name so one package can carry them all.
                let payload = dir.join(junod::driver::package::platform_payload());
                // Only clean up a payload this command put there. One that was already in the
                // directory is somebody's deliberate act — staged by CI, or copied in by hand —
                // and deleting it because a `--from-target` run happened to overwrite it would
                // be destroying an input.
                staged = (!payload.exists()).then(|| payload.clone());
                std::fs::copy(&found, &payload)?;
            }

            let reg = registry(proxies.as_deref())?;
            let built = junod::driver::Package::build(&dir, &out);
            // Removed whether the build worked or not — a failed pack that leaves a payload
            // behind arms the same trap as a successful one.
            if let Some(payload) = &staged {
                let _ = std::fs::remove_file(payload);
            }
            let path = built?;
            // Building is not enough: read it back the way core will, so a broken package
            // fails here rather than on someone's controller.
            let pkg = junod::driver::Package::open(&path, &reg)?;
            println!(
                "{} v{} -> {}  ({}, {} proxies)",
                pkg.manifest.driver.id,
                pkg.manifest.driver.version,
                path.display(),
                pkg.payload_name,
                pkg.manifest.proxy.len()
            );
        }

        Cmd::Inspect { package } => {
            let reg = registry(proxies.as_deref())?;
            let pkg = junod::driver::Package::open(&package, &reg)?;
            let m = &pkg.manifest;
            println!("{} v{}", m.driver.id, m.driver.version);
            println!("  name        {}", m.driver.name);
            println!("  manufacturer{:>1} {}", "", m.driver.manufacturer);
            println!("  runtime     {:?}", m.driver.runtime);
            println!(
                "  payload     {} ({} bytes)",
                pkg.payload_name,
                pkg.payload.len()
            );
            for p in &m.proxy {
                println!("  proxy {}     {}", p.id, p.ty);
            }
            for c in &m.control {
                println!("  needs       {:?} — {}", c.kind, c.name);
            }
            for p in &m.property {
                println!("  property    {}", p.name);
            }
        }

        Cmd::Catalog { channel } => {
            let channel: junod::driver::catalog::Channel = channel.into();
            let index = junod::driver::catalog::fetch_index(&channel.url())
                .map_err(|e| anyhow::anyhow!(e))?;
            let core_version = semver::Version::parse(env!("CARGO_PKG_VERSION"))?;

            println!("{} drivers ({})", index.drivers.len(), channel.url());
            for d in &index.drivers {
                match d.best_for(&core_version) {
                    Some(r) => println!("  {:<28} {:<10} {}", d.id, r.version, d.name),
                    // Saying why is the point: a driver that is present but unusable looks
                    // like a missing driver unless the reason is on screen.
                    None => {
                        let newest = d.blocked_for(&core_version);
                        let why = newest
                            .first()
                            .map(|r| format!("needs core {}", r.core_req))
                            .unwrap_or_else(|| "no builds".into());
                        println!("  {:<28} {:<10} {} — {why}", d.id, "-", d.name);
                    }
                }
            }
        }

        Cmd::Install {
            driver_id,
            channel,
            out,
        } => {
            let channel: junod::driver::catalog::Channel = channel.into();
            let index = junod::driver::catalog::fetch_index(&channel.url())
                .map_err(|e| anyhow::anyhow!(e))?;
            let entry = index
                .get(&driver_id)
                .ok_or_else(|| anyhow::anyhow!("no driver `{driver_id}` in the catalog"))?;

            let core_version = semver::Version::parse(env!("CARGO_PKG_VERSION"))?;
            let release = entry.best_for(&core_version).ok_or_else(|| {
                let blocked = entry.blocked_for(&core_version);
                match blocked.first() {
                    Some(r) => anyhow::anyhow!(
                        "{driver_id} {} needs core {} — this is core {core_version}",
                        r.version,
                        r.core_req
                    ),
                    None => anyhow::anyhow!("{driver_id} has no builds"),
                }
            })?;

            let path = junod::driver::catalog::download_release(&release, &out)
                .map_err(|e| anyhow::anyhow!(e))?;
            // Opening it validates against the proxy contracts, so a package that would not
            // install is reported here rather than at the next controller start.
            let reg = registry(proxies.as_deref())?;
            let pkg = junod::driver::Package::open(&path, &reg)?;
            println!(
                "{} v{} -> {}  ({} driver(s))",
                pkg.manifest.driver.id,
                release.version,
                path.display(),
                1 + pkg.extra.len()
            );
        }

        Cmd::Entry {
            package,
            repo,
            url,
            sha256,
            version,
            description,
            source,
        } => {
            // Unstated rather than guessed. A wrong answer here either 404s a Source link or
            // hides one that works, and both are worse than saying nothing.
            let source = match source.as_deref() {
                None => None,
                Some("open") => Some(junod::driver::catalog::Source::Open),
                Some("closed") => Some(junod::driver::catalog::Source::Closed),
                Some(other) => anyhow::bail!("--source is open or closed, not `{other}`"),
            };
            let reg = registry(proxies.as_deref())?;
            // Opening rather than reading the source tree validates as a side effect: an
            // entry can only be emitted for a package that would actually install.
            let pkg = junod::driver::Package::open(&package, &reg)?;
            let size = std::fs::metadata(&package).map(|m| m.len()).unwrap_or(0);

            let entries: Vec<junod::driver::catalog::Entry> = std::iter::once(&pkg.manifest)
                .chain(pkg.extra.iter())
                .map(|m| junod::driver::catalog::Entry {
                    id: m.driver.id.clone(),
                    name: m.driver.name.clone(),
                    manufacturer: m.driver.manufacturer.clone(),
                    icon: m.driver.icon.clone(),
                    parent: m.driver.parent.clone(),
                    product: m.driver.product.clone(),
                    // Resolved, not copied — the far end must never have to guess a group out
                    // of `proxies`, which gets every hub wrong.
                    kind: m.kind().map(str::to_string),
                    variant_of: m.driver.variant_of.clone(),
                    connections: m
                        .control
                        .iter()
                        .map(|c| c.kind.as_str().to_string())
                        .collect(),
                    repo: repo.clone(),
                    source,
                    proxies: m.proxy.iter().map(|p| p.ty.clone()).collect(),
                    runtime: format!("{:?}", m.driver.runtime).to_lowercase(),
                    description: description.clone(),
                    discovery: junod::driver::catalog::DiscoveryHints {
                        mdns: m.discovery.mdns.clone(),
                        ssdp: m.discovery.ssdp.clone(),
                        sddp: m.discovery.sddp.clone(),
                        mac_oui: m.discovery.mac_oui.clone(),
                        udp: m.discovery.udp.clone(),
                        zigbee: m.discovery.zigbee.clone(),
                        adopt_as: m.discovery.adopt_as.clone(),
                    },
                    versions: vec![junod::driver::catalog::Release {
                        // Every driver in a package ships at the package's version. Letting
                        // them differ would mean one artifact claiming two versions of itself.
                        version: version
                            .clone()
                            .unwrap_or_else(|| pkg.manifest.driver.version.clone()),
                        core_req: m.driver.min_core.clone().unwrap_or_default(),
                        url: url.clone(),
                        sha256: sha256.clone(),
                        size,
                        // Built by hand rather than by CI, which is the one place that knows
                        // the commit. Unanswerable is the honest answer — see `Release::commit`.
                        commit: String::new(),
                        // Hand-built artifacts have no release changelog to publish either.
                        notes: String::new(),
                    }],
                })
                .collect();

            println!("{}", serde_json::to_string_pretty(&entries)?);
        }

        Cmd::Run {
            addr,
            data,
            drivers,
            bundled_drivers,
            demo,
            offline,
            no_ui,
            channel,
        } => {
            use junod::house::store::Store;
            use junod::runtime::Runtime;
            use parking_lot::Mutex;
            use std::sync::Arc;

            print!("{}", splash());

            junod::driver::catalog::Channel::from(channel).set_configured();

            let reg = registry(proxies.as_deref())?;
            let store = Store::open(&data)
                .with_context(|| format!("opening the house at {}", data.display()))?;

            let mut rt = Runtime::new(reg);
            // Plugins are unpacked beside the house rather than into a temp directory: a
            // driver's code should not vanish because the machine rebooted and /tmp was
            // cleared, leaving a saved project referring to drivers that are gone.
            rt.set_plugin_dir(data.join("plugins"));
            rt.set_adapter_state_dir(data.join("adapter-state"));
            // Where a driver fetched from the registry lands, so it is still there next start.
            rt.set_driver_dir(drivers.clone());
            // What this controller calls itself to hardware that remembers who it is paired
            // with. Read once, here, because the store is not the runtime's to reach — see
            // `Store::install_id`, and `discovery::start_seed_with`, which passes it on.
            rt.set_install_id(store.install_id());

            // The virtual drivers go in before `restore` for the same reason the packaged
            // ones do: a saved dummy house names them, and a project whose drivers are
            // missing is refused.
            if demo && let Err(e) = junod::demo::load(&mut rt) {
                bail!("could not load the virtual drivers: {e}");
            }

            // The built-ins are core's own, so this is not behind `--demo`: a real house saves a
            // group and a speaker, and `restore` refuses a project whose drivers are missing.
            if let Err(e) = junod::builtin_drivers::load_all(&mut rt) {
                bail!("could not load the built-in drivers: {e}");
            }

            // What ships with the controller, before what somebody installed on it: a driver
            // present in both places should be the copy that was chosen deliberately, and the
            // later install wins.
            //
            // Defaulted here rather than on the flag so that naming one path does not silently
            // drop the image's own directory — on a controller that is where the stacks are, and
            // a developer adding a third would have removed both.
            let bundled = match bundled_drivers.is_empty() {
                true => vec![PathBuf::from("/usr/lib/juno/drivers")],
                false => bundled_drivers,
            };
            let mut carried = 0;
            for path in &bundled {
                if path.is_file() {
                    match rt.install_package(path, junod::driver::BUNDLED_ORIGIN) {
                        Ok(_) => carried += 1,
                        Err(e) => tracing::error!("bundled driver {}: {e}", path.display()),
                    }
                } else if path.join("manifest.toml").is_file() || path.join("manifests").is_dir() {
                    // A driver's own checkout. Packaged in memory, so the shortcut cannot accept
                    // anything the packaged path would refuse.
                    match rt.install_unpacked_as(path, junod::driver::BUNDLED_ORIGIN) {
                        Ok(_) => carried += 1,
                        Err(e) => tracing::error!("bundled driver {}: {e}", path.display()),
                    }
                } else if path.is_dir() {
                    let (loaded, failed) = rt.install_dir(path, junod::driver::BUNDLED_ORIGIN);
                    for problem in &failed {
                        tracing::error!("bundled driver failed to load: {problem}");
                    }
                    carried += loaded.len();
                }
            }
            if carried > 0 {
                tracing::info!("{carried} driver(s) bundled with this controller");
            }

            // Drivers first — `restore` refuses a project whose drivers are missing, and it is
            // right to, so they have to be in place before the house is read back.
            if drivers.is_dir() {
                let (loaded, failed) = rt.install_dir(&drivers, "package");
                for problem in &failed {
                    tracing::error!("driver package failed to load: {problem}");
                }
                tracing::info!(
                    "{} driver package(s) from {}",
                    loaded.len(),
                    drivers.display()
                );
            } else {
                tracing::warn!(
                    "no driver packages at {} — nothing to drive",
                    drivers.display()
                );
            }

            // Contract-generated simulators are available in an ordinary project. They go in
            // before `restore`, for the same reason real drivers do: a saved virtual item or
            // contract-accurate device copy still names its driver after a restart.
            tracing::info!(
                "{} simulator driver(s) — full dummy device catalog",
                rt.load_simulators()
            );

            for problem in rt.restore(&store)? {
                tracing::warn!("restoring: {problem}");
            }

            // A group's contract is the intersection of its members', so it can only be worked
            // out once both the membership (from the project) and the members' own contracts
            // (from the drivers) are in place. That is here, and nowhere earlier.
            rt.refresh_all_groups();

            // A house commissioned before rooms had endpoints has none, and nothing would ever
            // give it any: they are only worked out when a device is added, and its devices were
            // added long ago. Without them every `watch` fails with nowhere to route to, so the
            // gap is closed on the way up. Only ever fills a blank — a stated choice is left be.
            for room in rt.project.rooms.iter().map(|r| r.id).collect::<Vec<_>>() {
                rt.infer_room_endpoints(room);
            }

            // Only when there is nothing there. A dummy house is seeded once and then
            // belongs to whoever is using it — re-seeding on every start would throw away
            // the floorplan they drew against it, which is the entire reason it exists.
            if demo && rt.project.rooms.is_empty() && rt.project.devices.is_empty() {
                junod::demo::seed(&mut rt).map_err(|e| anyhow::anyhow!(e))?;
                rt.save(&store)?;
                tracing::info!(
                    "seeded a dummy house at {} — no hardware behind it",
                    data.display()
                );
            }

            let devices = rt.project.devices.len();
            if devices > 0 && !offline {
                // Ask everything where it stands rather than trusting saved state: the house
                // kept running while the controller was down.
                let _ = rt.bind_all();
            }

            // A URL to click, not the bind string: `http://0.0.0.0:7420` is not somewhere to
            // go. Where it is listening is still said, because "every interface" is the part
            // worth knowing when it is true.
            tracing::info!(
                "Juno on http://{}{}  —  {} rooms, {devices} devices, house at {}",
                reachable(&addr),
                if reachable(&addr) == addr {
                    String::new()
                } else {
                    format!(" (listening on {addr} — every interface)")
                },
                rt.project.rooms.len(),
                data.display()
            );
            // Only when there really are no pages here. It said this unconditionally, four
            // lines above announcing the configurator it had just started — so the terminal
            // told you to start a second one, and a second one is not harmless: it binds
            // 127.0.0.1:7421 while the real one binds the wildcard, both listeners coexist,
            // and a browser asking for `localhost` gets whichever is more specific. Which is
            // the one nobody is maintaining, forwarding wherever it was told to when it
            // started. That is the 502 that looks like the controller is down while the
            // controller is plainly up in the terminal beside it.
            if no_ui {
                tracing::info!("API only — the configurator is `cargo run --bin juno-ui`");
            }

            let rt = Arc::new(Mutex::new(rt));
            let store = Arc::new(Mutex::new(store));

            // The way in from outside the house, when there is one. Off unless `JUNO_LINK`
            // names a cloud: a controller that dialled out by default would be a controller
            // that phones home, and nobody asked it to.
            //
            // A plain thread, before the server starts, because it holds a blocking socket and
            // forwards to the API over loopback — one hop, which Rule 1 says is free, and which
            // buys remote and local clients travelling identical routes.
            match std::env::var("JUNO_LINK") {
                Ok(url) if !url.trim().is_empty() => {
                    tracing::info!("remote access via {url}");
                    let (store, api) = (Arc::clone(&store), addr.clone());
                    std::thread::spawn(move || junod::site::link::run(&url, store, api));
                }
                _ => tracing::info!("no remote access — set JUNO_LINK to a wss:// address"),
            }

            // Announce the controller so voice endpoints find it by themselves. Held for the
            // life of the process: dropping the handle withdraws the advert, so binding it to
            // `_` here would un-announce core immediately and silently.
            //
            // The port is the API's. The route is where endpoints should send voice, from
            // JUNO_VOICE_ROUTE — empty until voice-switch is pointed at, which endpoints read
            // as "core is here but has nowhere to send audio yet".
            let voice_route = std::env::var("JUNO_VOICE_ROUTE").unwrap_or_default();
            let api_port = addr
                .rsplit(':')
                .next()
                .and_then(|p| p.parse::<u16>().ok())
                .unwrap_or(7420);
            // What this controller is called. Somebody's choice if they have made one, and the
            // machine's own name if not — see `default_controller_name`. Read from the store
            // rather than the project: a name is a fact about *this box*, and two controllers
            // sharing a project would otherwise fight over one field.
            let controller_name = store
                .lock()
                .meta(junod::api::CONTROLLER_NAME)
                .ok()
                .flatten()
                .map(|n| n.trim().to_string())
                .filter(|n| !n.is_empty())
                .unwrap_or_else(junod::discovery::default_controller_name);
            let announced =
                junod::discovery::announce_controller(&controller_name, api_port, &voice_route);
            if announced {
                tracing::info!(
                    "announcing `{controller_name}` as _junocore._tcp on {api_port}{}",
                    if voice_route.is_empty() {
                        " — no voice route set (JUNO_VOICE_ROUTE)".to_string()
                    } else {
                        format!(" — voice to {voice_route}")
                    }
                );
            }

            // The configurator, alongside the controller rather than instead of it.
            //
            // Still a separate process — see `bin/juno-ui.rs`: the controller holds the
            // pairing keys and is the thing that must stay up, and a static file server has no
            // business in that address space. What was wrong was making somebody *start* two
            // things, which meant a second terminal, a second thing to forget, and a blank page
            // when they forgot it.
            //
            // ponytail: the child is left in this process group, so a Ctrl-C at a terminal
            // reaches both. A `kill` aimed only at junod leaves the configurator up; if that
            // starts mattering, this wants a signal handler rather than a bigger spawn.
            let _configurator = (!no_ui)
                .then(|| {
                    let binary = std::env::current_exe().ok()?.with_file_name("juno-ui");
                    if !binary.exists() {
                        // Not an error. A controller built with `--bin junod` alone is a legal
                        // thing to run, and refusing to start over a missing page server would
                        // be the wrong end of the stick entirely.
                        tracing::warn!("no configurator beside this binary — build `juno-ui` for a UI");
                        return None;
                    }
                    match std::process::Command::new(&binary)
                        // Where the configurator should *reach* core, which is not the same
                        // string as where core listens. `0.0.0.0` means "every interface" to a
                        // listener and nothing at all to a client — forwarding to
                        // `http://0.0.0.0:7420` is a 502 and reads as the controller being
                        // down, seconds after it printed that it was up.
                        .env("JUNO_CORE", format!("http://{}", reachable(&addr)))
                        // And it listens wherever core does. Binding core to the LAN so a
                        // screen elsewhere in the house can see it, while the pages stay on
                        // loopback, gets that screen an API and no UI.
                        .env("JUNO_LISTEN", ui_listen(&addr))
                        // Tells it to stop when this process does, however this process ends.
                        // The `Drop` below covers an orderly exit; this covers a kill.
                        .env("JUNO_PARENT", std::process::id().to_string())
                        .spawn()
                    {
                        Ok(child) => Some(Child(child)),
                        Err(e) => {
                            tracing::error!("configurator did not start: {e}");
                            None
                        }
                    }
                })
                .flatten();

            // Carry out whatever `bind_all` queued before the first request arrives.
            junod::api::serve_with(rt, &addr, Some(store))?;
        }
    }
    Ok(())
}

/// An address a client can connect to, from one a listener was given.
///
/// `0.0.0.0` and `::` mean "every interface" when binding and are not destinations: connecting
/// to either is an error on some platforms and a surprise on the rest. Anything else is already
/// somewhere to go.
fn reachable(addr: &str) -> String {
    match addr.rsplit_once(':') {
        Some(("0.0.0.0", port)) => format!("127.0.0.1:{port}"),
        Some(("[::]" | "::", port)) => format!("[::1]:{port}"),
        _ => addr.to_string(),
    }
}

/// Where the configurator should listen, given where core was told to.
///
/// The same host, its own port: one decision — should this controller be reachable from the
/// rest of the house — should not have to be made twice, and a controller on the LAN whose
/// pages are on loopback is the half that looks broken.
fn ui_listen(addr: &str) -> String {
    let port = std::env::var("JUNO_LISTEN")
        .ok()
        .and_then(|listen| listen.rsplit(':').next().map(str::to_string))
        .unwrap_or_else(|| "7421".to_string());
    match addr.rsplit_once(':') {
        Some((host, _)) => format!("{host}:{port}"),
        None => format!("127.0.0.1:{port}"),
    }
}

/// Where a workspace member's artefacts land: up from `core/drivers/<name>` to the root.
fn workspace_release(dir: &Path) -> PathBuf {
    let mut p = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
    for _ in 0..4 {
        if p.join("Cargo.toml").exists() && p.join("target/release").is_dir() {
            return p.join("target/release");
        }
        match p.parent() {
            Some(up) => p = up.to_path_buf(),
            None => break,
        }
    }
    dir.join("target/release")
}

/// A child process that does not outlive this one.
///
/// The configurator is started by the controller and has no reason to survive it: a page
/// server forwarding to a controller that has gone is a blank screen with no explanation,
/// which is worse than no page at all.
struct Child(std::process::Child);

impl Drop for Child {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[cfg(test)]
mod address_tests {
    use super::{reachable, ui_listen};

    /// The bug this exists for: core bound to the LAN told the configurator to forward to
    /// `http://0.0.0.0:7420`, which is not a destination. The pane said "Controller
    /// unreachable" seconds after core printed that it was up.
    #[test]
    fn a_wildcard_bind_is_not_somewhere_to_connect() {
        assert_eq!(reachable("0.0.0.0:7420"), "127.0.0.1:7420");
        assert_eq!(reachable("[::]:7420"), "[::1]:7420");
    }

    /// And an address that names a host is already one to go to — including the loopback
    /// default, which must come through untouched.
    #[test]
    fn anything_that_names_a_host_is_left_alone() {
        assert_eq!(reachable("127.0.0.1:7420"), "127.0.0.1:7420");
        assert_eq!(reachable("192.168.1.10:7420"), "192.168.1.10:7420");
    }

    /// The pages follow the API onto the LAN. Deciding a controller should be reachable from
    /// the rest of the house is one decision; a controller answering on the LAN whose
    /// configurator is on loopback is the half of it that looks broken.
    #[test]
    fn the_configurator_listens_where_core_does() {
        assert_eq!(ui_listen("0.0.0.0:7420"), "0.0.0.0:7421");
        assert_eq!(ui_listen("127.0.0.1:7420"), "127.0.0.1:7421");
    }
}
