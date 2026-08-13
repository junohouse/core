//! Every ```toml block in our markdown must parse — and the ones that are manifests or
//! proxy contracts must parse *as those*, not merely as valid TOML.
//!
//! That distinction cost us once already: `control = [...]` written after a `[[proxy]]`
//! header is perfectly good TOML that silently binds to the wrong table. Syntax checking
//! passed; the example was still wrong. So we deserialize into the real types.

mod common;

use driver_sdk::proxy::Proxy;
use junod::driver::manifest::Manifest;
use std::path::{Path, PathBuf};

fn markdown_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.filter_map(Result::ok) {
        let p = e.path();
        if p.is_dir() {
            // `.claude` holds git worktrees — somebody else's checkout of this repo, with
            // their uncommitted edits in it. Walking into one makes this suite report on work
            // that is not in this tree: it went red here because a branch nobody had merged
            // still wrote a field the contract had dropped, and no amount of reading the diff
            // explained it. A test may only judge the files it is checked out beside.
            if p.file_name().is_some_and(|n| {
                n == "target" || n == "node_modules" || n == ".git" || n == ".claude"
            }) {
                continue;
            }
            markdown_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "md") {
            out.push(p);
        }
    }
}

/// Pull fenced ```toml blocks out of a markdown source, with their line numbers.
fn toml_blocks(src: &str) -> Vec<(usize, String)> {
    let mut blocks = Vec::new();
    let mut current: Option<(usize, String)> = None;
    for (lineno, line) in src.lines().enumerate() {
        let fence = line.trim_start().starts_with("```");
        match &mut current {
            None if fence && line.trim_start().starts_with("```toml") => {
                current = Some((lineno + 1, String::new()));
            }
            None => {}
            Some(_) if fence => blocks.push(current.take().unwrap()),
            Some((_, body)) => {
                body.push_str(line);
                body.push('\n');
            }
        }
    }
    blocks
}

fn all_blocks() -> Vec<(String, usize, String)> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    markdown_files(root, &mut files);

    // The SDK guides live in the sibling `docs` repo. Check them too when it is checked out
    // beside us, which is the normal layout — skip quietly when it is not.
    let sdk = common::beside("docs").join("content");
    if sdk.is_dir() {
        markdown_files(&sdk, &mut files);
    }
    files.sort();

    let mut out = Vec::new();
    for file in &files {
        let src = std::fs::read_to_string(file).unwrap();
        let name = file
            .strip_prefix(root)
            .unwrap_or(file)
            .display()
            .to_string();
        for (line, body) in toml_blocks(&src) {
            // Snippets that deliberately elide content mark it with `…`.
            if body.contains('…') {
                continue;
            }
            out.push((name.clone(), line, body));
        }
    }
    out
}

#[test]
fn every_toml_example_is_valid_toml() {
    let blocks = all_blocks();
    assert!(blocks.len() > 10, "only found {} blocks", blocks.len());

    let failures: Vec<_> = blocks
        .iter()
        .filter_map(|(file, line, body)| {
            body.parse::<toml::Table>()
                .err()
                .map(|e| format!("{file}:{line}\n    {e}"))
        })
        .collect();

    assert!(
        failures.is_empty(),
        "{} of {} toml examples do not parse:\n  {}",
        failures.len(),
        blocks.len(),
        failures.join("\n  ")
    );
}

#[test]
fn manifest_examples_deserialize_as_manifests() {
    let blocks = all_blocks();
    let manifests: Vec<_> = blocks
        .iter()
        .filter(|(_, _, body)| body.contains("[driver]"))
        .collect();
    assert!(
        manifests.len() >= 2,
        "expected manifest examples, found {}",
        manifests.len()
    );

    let mut failures = Vec::new();
    for (file, line, body) in &manifests {
        match Manifest::parse(body) {
            Err(e) => failures.push(format!("{file}:{line}\n    {e}")),
            Ok(m) => {
                // A manifest example that declares control connections must actually have
                // them at the root — the exact mistake this test exists to catch.
                if body.contains("[[control]]") && m.control.is_empty() {
                    failures.push(format!(
                        "{file}:{line}\n    declares [[control]] but parsed into none"
                    ));
                }
                if body.contains("[[proxy]]") && m.proxy.is_empty() {
                    failures.push(format!("{file}:{line}\n    [[proxy]] did not parse"));
                }
            }
        }
    }
    assert!(failures.is_empty(), "\n  {}", failures.join("\n  "));
}

#[test]
fn manifest_examples_validate_against_the_real_proxy_contracts() {
    let registry = driver_sdk::proxy::ProxyRegistry::bundled().unwrap();
    let mut failures = Vec::new();

    for (file, line, body) in all_blocks() {
        // Reference fragments show one section at a time; only whole manifests can be
        // held to "must declare a proxy".
        if !body.contains("[driver]") || !body.contains("[[proxy]]") {
            continue;
        }
        let Ok(m) = Manifest::parse(&body) else {
            continue; // reported by the test above
        };
        let errs = m.validate(&registry);
        if !errs.is_empty() {
            failures.push(format!("{file}:{line}\n    {}", errs.join("\n    ")));
        }
    }

    assert!(
        failures.is_empty(),
        "manifest examples in the docs do not validate:\n  {}",
        failures.join("\n  ")
    );
}

#[test]
fn proxy_contract_examples_deserialize_as_proxies() {
    let mut failures = Vec::new();
    let mut checked = 0;
    for (file, line, body) in all_blocks() {
        // A proxy contract has a bare `title` at the root and declares capabilities or commands,
        // and unlike a manifest it has no `[driver]`.
        //
        // It used to be found by `version`, which the contract no longer has. Nothing failed when
        // that field went: the filter simply stopped matching, and this test spent a while
        // examining zero blocks and passing. Hence the count below — a detector that silently
        // matches nothing is worse than no test, because it reads as coverage in the list.
        let is_contract = body.contains("\ntitle = ")
            && !body.contains("[driver]")
            && (body.contains("[capabilities]") || body.contains("[commands."));
        if !is_contract {
            continue;
        }
        checked += 1;
        if let Err(e) = Proxy::parse(&body) {
            failures.push(format!("{file}:{line}\n    {e}"));
        }
    }
    assert!(failures.is_empty(), "\n  {}", failures.join("\n  "));
    assert!(
        checked > 0,
        "no proxy contract examples were found — has the filter gone stale?"
    );
}
