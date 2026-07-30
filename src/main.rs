use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use junod::{Index, Manifest, ProxyRegistry, docgen};
use std::path::{Path, PathBuf};

#[derive(Parser)]
#[command(name = "junod", about = "Juno automation core")]
struct Cli {
    /// Directory holding the proxy contracts.
    #[arg(long, global = true, default_value = "proxies")]
    proxies: PathBuf,

    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Load and structurally check every proxy contract.
    Validate,
    /// List the loaded proxies.
    List,
    /// Regenerate the proxy reference in the docs repo, which sits beside this one.
    Docs {
        #[arg(long, default_value = "../docs/content/proxies")]
        out: PathBuf,
        /// Fail instead of writing if the checked-in docs are stale. For CI.
        #[arg(long)]
        check: bool,
    },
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
    /// Run the controller: install the driver packages, restore the saved house, serve the
    /// API and the configurator.
    Run {
        #[arg(long, default_value = "127.0.0.1:7420")]
        addr: String,
        /// Where the house is kept. Three SQLite files land here — see ARCHITECTURE.md §7.
        #[arg(long, default_value = "data")]
        data: PathBuf,
        /// Driver packages to install at start.
        #[arg(long, default_value = "dist")]
        drivers: PathBuf,
        /// Run a dummy house: virtual devices with no hardware behind them.
        ///
        /// Seeds a small flat the first time, into whatever `--data` points at, and then
        /// behaves exactly like a real controller — so the floorplan you draw against it is
        /// saved, and `--data` is how you keep more than one of these.
        #[arg(long)]
        demo: bool,
        /// Run one of the drawn test houses instead: apartment, house, townhouse, mansion.
        ///
        /// Like `--demo` but with the plan already drawn — doors, storeys and stairs — which is
        /// what makes it useful for anything that reads a layout rather than draws one. Seeded
        /// once into `--data`, the same way.
        #[arg(long, value_name = "NAME")]
        house: Option<String>,
    },
}

fn main() -> Result<()> {
    let cli = Cli::parse();

    match cli.cmd {
        Cmd::Validate => {
            let reg = ProxyRegistry::load_dir(&cli.proxies)?;
            println!("{} proxies OK", reg.len());
        }
        Cmd::List => {
            let reg = ProxyRegistry::load_dir(&cli.proxies)?;
            for p in reg.iter() {
                println!(
                    "{:<14} v{}  {:<12} {:>2} commands  {:>2} notifications",
                    p.name,
                    p.version,
                    p.category,
                    p.commands.len(),
                    p.notifications.len()
                );
            }
        }
        Cmd::Docs { out, check } => {
            let reg = ProxyRegistry::load_dir(&cli.proxies)?;
            let files = docgen::all(&reg);
            if check {
                check_docs(&out, &files)?;
                println!("docs up to date ({} files)", files.len());
            } else {
                std::fs::create_dir_all(&out)?;
                for (name, body) in &files {
                    std::fs::write(out.join(name), body)
                        .with_context(|| format!("writing {name}"))?;
                }
                println!("wrote {} files to {}", files.len(), out.display());
            }
        }
        Cmd::ValidateDriver { manifest } => {
            let reg = ProxyRegistry::load_dir(&cli.proxies)?;
            let src = std::fs::read_to_string(&manifest)
                .with_context(|| format!("reading {}", manifest.display()))?;
            let m = Manifest::parse(&src)
                .with_context(|| format!("parsing {}", manifest.display()))?;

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
                if m.proxy.len() == 1 { "proxy" } else { "proxies" },
                m.control.len()
            );
        }
        Cmd::ValidateIndex { index } => {
            let reg = ProxyRegistry::load_dir(&cli.proxies)?;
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
                        let stem = path.file_stem().unwrap_or_default().to_string_lossy().to_string();
                        if is_lib && matches_package(&stem, &dir) {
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
                let ext = found.extension().unwrap().to_string_lossy().to_string();
                std::fs::copy(&found, dir.join(format!("driver.{ext}")))?;
            }

            let reg = ProxyRegistry::load_dir(&cli.proxies)?;
            let path = junod::driver::Package::build(&dir, &out)?;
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
            let reg = ProxyRegistry::load_dir(&cli.proxies)?;
            let pkg = junod::driver::Package::open(&package, &reg)?;
            let m = &pkg.manifest;
            println!("{} v{}", m.driver.id, m.driver.version);
            println!("  name        {}", m.driver.name);
            println!("  manufacturer{:>1} {}", "", m.driver.manufacturer);
            println!("  runtime     {:?}", m.driver.runtime);
            println!("  payload     {} ({} bytes)", pkg.payload_name, pkg.payload.len());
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

        Cmd::Run {
            addr,
            data,
            drivers,
            demo,
            house,
        } => {
            // A drawn test house is a dummy house with a plan on it, so everything `--demo`
            // arranges — the virtual drivers, the seed-once rule — applies to it unchanged.
            let demo = demo || house.is_some();
            use junod::{Runtime, store::Store};
            use std::sync::{Arc, Mutex};

            let reg = ProxyRegistry::load_dir(&cli.proxies)?;
            let store = Store::open(&data)
                .with_context(|| format!("opening the house at {}", data.display()))?;

            let mut rt = Runtime::new(reg);
            // Plugins are unpacked beside the house rather than into a temp directory: a
            // driver's code should not vanish because the machine rebooted and /tmp was
            // cleared, leaving a saved project referring to drivers that are gone.
            rt.set_plugin_dir(data.join("plugins"));

            // The virtual drivers go in before `restore` for the same reason the packaged
            // ones do: a saved dummy house names them, and a project whose drivers are
            // missing is refused.
            if demo && let Err(e) = junod::demo::load(&mut rt) {
                bail!("could not load the virtual drivers: {e}");
            }

            // Drivers first — `restore` refuses a project whose drivers are missing, and it is
            // right to, so they have to be in place before the house is read back.
            if drivers.is_dir() {
                let (loaded, failed) = rt.install_dir(&drivers, "package");
                for problem in &failed {
                    eprintln!("driver package failed to load: {problem}");
                }
                println!("{} driver package(s) from {}", loaded.len(), drivers.display());
            } else {
                eprintln!("no driver packages at {} — nothing to drive", drivers.display());
            }

            for problem in rt.restore(&store)? {
                eprintln!("restoring: {problem}");
            }

            // Only when there is nothing there. A dummy house is seeded once and then
            // belongs to whoever is using it — re-seeding on every start would throw away
            // the floorplan they drew against it, which is the entire reason it exists.
            if demo && rt.project.rooms.is_empty() && rt.project.devices.is_empty() {
                match &house {
                    Some(name) => {
                        junod::houses::seed(name, &mut rt).map_err(|e| anyhow::anyhow!(e))?;
                        println!(
                            "seeded the `{name}` house at {} — drawn, and with no hardware behind it",
                            data.display()
                        );
                    }
                    None => {
                        junod::demo::seed(&mut rt).map_err(|e| anyhow::anyhow!(e))?;
                        println!("seeded a dummy house at {} — no hardware behind it", data.display());
                    }
                }
                rt.save(&store)?;
            }

            let devices = rt.project.devices.len();
            if devices > 0 {
                // Ask everything where it stands rather than trusting saved state: the house
                // kept running while the controller was down.
                let _ = rt.bind_all();
            }

            println!(
                "Juno on http://{addr}  —  {} rooms, {devices} devices, house at {}",
                rt.project.rooms.len(),
                data.display()
            );
            println!("  Configurator  http://{addr}/ui");
            println!("  Dashboard     http://{addr}/");

            let rt = Arc::new(Mutex::new(rt));
            let store = Arc::new(Mutex::new(store));
            // Carry out whatever `bind_all` queued before the first request arrives.
            junod::api::serve_with(rt, &addr, Some(store))?;
        }
    }
    Ok(())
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

/// `libjuno_driver_hue.dylib` belongs to `core/drivers/hue`.
fn matches_package(stem: &str, dir: &Path) -> bool {
    let Some(name) = dir
        .canonicalize()
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_string()))
    else {
        return true;
    };
    let wanted = name.replace('-', "_");
    stem.trim_start_matches("lib").ends_with(&wanted)
        || stem.trim_start_matches("lib") == format!("juno_driver_{wanted}")
}

fn check_docs(out: &Path, files: &[(String, String)]) -> Result<()> {
    let stale: Vec<_> = files
        .iter()
        .filter(|(name, body)| {
            std::fs::read_to_string(out.join(name)).ok().as_deref() != Some(body.as_str())
        })
        .map(|(name, _)| name.as_str())
        .collect();
    if !stale.is_empty() {
        bail!(
            "docs are stale, run `junod docs`:\n  {}",
            stale.join("\n  ")
        );
    }
    Ok(())
}
