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
    /// Run the core. Not implemented yet.
    Run,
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
        Cmd::Run => bail!("not implemented — see ARCHITECTURE.md §3"),
    }
    Ok(())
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
