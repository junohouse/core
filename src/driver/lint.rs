//! Whether a driver has declared itself sensibly, checked when it is installed.
//!
//! `manifest.rs` decides whether a package is *valid* — the schema parses, the proxies exist, the
//! capabilities are the right types. That is a yes-or-no question and it is already answered.
//!
//! This asks a different one: **is what it declared plausible for the thing it says it is?** A
//! `light` with no `dimmer` is perfectly valid, and it is also the single most common way a driver
//! is wrong, because almost every light on the market dims. So is a `sensor` with no `kind`, which
//! parses fine and then cannot be found by anything looking for occupancy.
//!
//! # Why this belongs at install, not later
//!
//! Because of where the symptom otherwise shows up. An under-declared light produces a resolved
//! contract with no `set_level` — so:
//!
//! - the dashboard draws a toggle with no slider, and nobody knows whether that is the device or a
//!   mistake;
//! - a rule that dims it cannot be written, and the reason is invisible;
//! - the assistant is told the command does not exist and says so, correctly and unhelpfully.
//!
//! Every one of those is a long way from the cause. The person who can fix it is the installer, at
//! the moment they add the device, and this is the only point in the system where those two things
//! coincide.
//!
//! # These are warnings, never refusals
//!
//! A device really might be a non-dimming light. Refusing to install it would be wrong, and worse,
//! would push driver authors to declare capabilities they do not have. So every finding here is
//! advisory, carries what to do about it, and is shown rather than enforced.

use crate::driver::manifest::Manifest;
use driver_sdk::proxy::ProxyRegistry;
use serde::Serialize;

/// Something about a driver's declaration that looks like a mistake.
#[derive(Debug, Clone, Serialize)]
pub struct Finding {
    /// The proxy it is about, so a multi-proxy package points at the right half of itself.
    pub proxy: String,
    /// What looks wrong, in a sentence an installer can act on.
    pub says: String,
    /// What to do — usually a capability to add to the manifest.
    pub fix: String,
    /// `likely` for something that is probably a mistake, `worth_checking` for something that is
    /// merely unusual. Separated because an installer will ignore a list that cries wolf.
    pub confidence: &'static str,
}

/// Everything that looks off about a driver's declaration.
///
/// Empty for a driver that declared itself fully, which is the common case and should stay quiet.
pub fn check(manifest: &Manifest, proxies: &ProxyRegistry) -> Vec<Finding> {
    let mut out = Vec::new();

    // A container the controller runs on the driver's behalf, pinned to whatever somebody
    // pushed most recently. The house then upgrades its media server on a restart it did not
    // ask for, because a tag moved somewhere else — and the version that worked is not
    // recoverable from anything in the project.
    if let Some(image) = manifest
        .adapter
        .as_ref()
        .and_then(|a| a.docker.as_ref())
        .map(|d| d.image.as_str())
        && (image.ends_with(":latest") || !image.contains(':'))
    {
        out.push(Finding {
            proxy: "adapter".into(),
            says: format!(
                "runs the container `{image}`, which is not pinned — the house will change what                  it is running whenever somebody else pushes a tag"
            ),
            fix: "name an exact version, as `ghcr.io/example/server:2.9.12`".into(),
            confidence: "likely",
        });
    }

    for declared in &manifest.proxy {
        let Some(proxy) = proxies.get(&declared.ty) else {
            continue; // `manifest.validate` already refuses this
        };
        let cap = |name: &str| declared.capabilities.get(name);
        let flag = |name: &str| cap(name).and_then(|v| v.as_bool()).unwrap_or(false);
        let text = |name: &str| {
            cap(name)
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string()
        };
        let mut finding = |says: &str, fix: &str, confidence: &'static str| {
            out.push(Finding {
                proxy: declared.ty.clone(),
                says: says.to_string(),
                fix: fix.to_string(),
                confidence,
            })
        };

        match declared.ty.as_str() {
            // The one everybody hits. A non-dimming light exists — a bathroom fan on a light
            // switch, a relay-driven floodlight — but it is the exception, and the symptom of
            // getting it wrong is a slider that silently is not there.
            "light" => {
                if !flag("dimmer") {
                    finding(
                        "declares no `dimmer`, so it will be shown and controlled as a plain \
                         on/off switch — no brightness slider, and no rule can set a level",
                        "if the light does dim, add `dimmer = true`; if it genuinely does not, \
                         this is correct and can be ignored",
                        "likely",
                    );
                }
                if flag("supports_color") && !flag("supports_cct") {
                    finding(
                        "declares full color but not tunable white",
                        "most color bulbs also do color temperature — add `supports_cct = true` \
                         with `cct_min`/`cct_max` if it does",
                        "worth_checking",
                    );
                }
                if flag("supports_cct") && (cap("cct_min").is_none() || cap("cct_max").is_none()) {
                    finding(
                        "says it is tunable but does not give its kelvin range, so the contract \
                         will advertise the proxy's 1000–10000 and the hardware will clamp",
                        "add `cct_min` and `cct_max` for this device",
                        "likely",
                    );
                }
            }

            // A sensor with no kind is invisible. Nothing looking for occupancy will find it, so
            // it cannot light a room, cannot tell the house somebody is home, and cannot be mined.
            "sensor" => {
                let kind = text("kind");
                if kind.is_empty() || kind == "generic" {
                    finding(
                        "declares no `kind`, so nothing can tell what it measures — it will not \
                         be found as an occupancy sensor, will not count towards whether anybody \
                         is home, and cannot be used to work out a routine",
                        "add `kind = \"motion\"` / `\"occupancy\"` / `\"temperature\"` / \
                         `\"door\"` — see the sensor contract for the full list",
                        "likely",
                    );
                }
                if flag("is_boolean") {
                    if cap("auto_clear_seconds").is_none() {
                        finding(
                            "reports detected/clear but does not say whether it clears itself",
                            "if the device only ever reports detection, set \
                             `auto_clear_seconds` to how long its detection lasts — otherwise \
                             every rule built on it is one-way and will leave lights on",
                            "worth_checking",
                        );
                    }
                } else if cap("unit").is_none() {
                    finding(
                        "reports a number with no unit, so nothing can label it",
                        "add `unit = \"°C\"` or whatever it measures in",
                        "worth_checking",
                    );
                }
            }

            "thermostat" | "receiver" | "media_player" | "tv" => {
                // These are all worth the same generic check below; nothing kind-specific yet.
            }

            // A keypad or remote reports `repeat` only while a key is being held down, so a driver
            // claiming one without the other has described half a gesture: rules would get a stream
            // of ticks with no `held` to start on and no `released` to stop on, which is precisely
            // the shape a hold-to-dim rule needs and cannot build.
            //
            // `remote` is here for the same reason and not by generalisation: its `hold`/`release`
            // actions are what a consumer turns into `media_player::hold`, so a remote that only
            // repeats produces volume steps where somebody asked for a ramp.
            "keypad" | "remote" if flag("has_repeat") && !flag("has_hold") => {
                finding(
                    "reports repeats while a button is held but never says a hold began or \
                     ended, so a hold-to-dim rule has nothing to start or stop on",
                    "add `has_hold = true` if the device distinguishes a long press — it almost \
                     certainly does if it sends repeats at all",
                    "likely",
                );
            }

            // Every entry in `remote`'s command vocabulary is gated on one of these, so a remote
            // that declares none of them resolves to an empty vocabulary: it installs cleanly, the
            // tile looks right, and no button it ever sends can be routed. The same invisible
            // failure as a sensor arriving without a `kind`.
            "remote"
                if ![
                    "has_transport",
                    "has_dpad",
                    "has_numeric",
                    "has_channel",
                    "has_volume",
                    "has_dimming",
                    "has_power",
                    "has_menu",
                ]
                .iter()
                .any(|f| flag(f)) =>
            {
                finding(
                    "declares no command groups, so every entry in the remote vocabulary is gated                      off and nothing it sends can be routed to a room",
                    "set the `has_*` flags for the keys the hardware actually has — a remote with                      none of them is indistinguishable from one that is broken",
                    "likely",
                );
            }

            "weather" if !flag("has_forecast") => {
                finding(
                    "reports current conditions but no forecast, so the house can react to \
                     weather but never prepare for it",
                    "if the source publishes a forecast, add `has_forecast = true` and \
                     `forecast_hours`",
                    "worth_checking",
                );
            }

            _ => {}
        }

        // Generic, and applies to everything: a capability the proxy defines with a *non-default*
        // meaning, left at its default, where leaving it there removes a command. That is the shape
        // of the light/dimmer problem, stated once for every proxy that has it.
        let gated: Vec<(&String, &String)> = proxy
            .commands
            .iter()
            .filter_map(|(name, sig)| sig.requires.as_ref().map(|r| (name, r)))
            .collect();
        let mut missing: Vec<String> = Vec::new();
        for (command, requires) in gated {
            let declared_true = declared
                .capabilities
                .get(requires)
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            // Only mention it once per capability, and only for capabilities this driver did not
            // set at all — a driver that explicitly said `false` has answered the question.
            if !declared_true && !declared.capabilities.contains_key(requires) {
                missing.push(format!("`{command}` (needs `{requires}`)"));
            }
        }
        if missing.len() > 2 {
            out.push(Finding {
                proxy: declared.ty.clone(),
                says: format!(
                    "leaves {} capabilities unset, so these commands will not exist on it: {}",
                    missing.len(),
                    missing.join(", ")
                ),
                fix: "declare the ones the device supports — an unset capability is read as \
                      \"cannot do this\", and the command is then absent everywhere rather than \
                      failing"
                    .to_string(),
                confidence: "worth_checking",
            });
        }
    }

    // A hub that may present nothing is a hub that will find your house and then drop it.
    //
    // Worth a finding rather than a refusal for the same reason as everything else here: a
    // coordinator with no children yet is a legitimate state, and an adapter could exist that
    // only ever reports its own bridge. But `[children]` is opt-in and defaults to refusing
    // everything, so the driver that forgot it fails at the one moment nobody is watching the
    // log — the first inventory, minutes after install, with the offers list staying empty.
    if manifest.children.is_none()
        && (manifest.adapter.is_some()
            || manifest
                .proxy
                .iter()
                .any(|p| p.ty == "bridge" && p.capabilities.contains_key("child_driver")))
    {
        out.push(Finding {
            proxy: "bridge".into(),
            says: "is a hub but declares no [children], so every node it offers will be \
                   refused and nothing will appear to adopt"
                .into(),
            fix: "add `[children]` with a `proxies` list of the device classes it can present — \
                  `proxies = [\"light\", \"sensor\"]`"
                .into(),
            confidence: "likely",
        });
    }

    out
}

/// Whether anything here is likely to be a mistake, as opposed to merely unusual.
///
/// What a UI uses to decide between a badge and a quiet line.
pub fn has_likely_problem(findings: &[Finding]) -> bool {
    findings.iter().any(|f| f.confidence == "likely")
}
