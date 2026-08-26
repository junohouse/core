//! Where every diagnostic line in the controller goes.
//!
//! One call, two readers. `tracing` puts the line on stderr in one format for whoever is
//! running the service, and a bounded ring here holds the recent ones for the Logs page —
//! which is the only account anybody has when the controller is a box in a cupboard with no
//! terminal attached to it.
//!
//! This is deliberately not the journal. The journal is the timestamped history of what the
//! house *did* — every state change, kept durably in `config.db` and read back by rules, the
//! AI and the history views. This is what the controller *observed while doing it*: a socket
//! that would not open, a frame that would not parse, a driver saying something about itself.
//! One is a record and the other is an explanation, and mixing them makes a history nobody can
//! read and a diagnostic trail that cannot be pruned.
//!
//! # Levels
//!
//! `error` and `warn` are for a person: something is broken, or is about to be. `info` is the
//! narration a running controller is worth — a driver loaded, a device came back, an adapter
//! restarted — and stays quiet in a house where nothing is happening. `debug` is the wire:
//! frames, payloads, the arguments a command went out with. It is off on stderr by default and
//! kept in the ring regardless, because the moment somebody needs it is always after it
//! happened.
//!
//! # Per driver
//!
//! A driver that declares `log_level` in its manifest can have that level changed from the
//! Logs page, and everything it says — [`driver_sdk::HostCall::Log`], and whatever it printed
//! at the raw stream, which is assumed to be `debug` — is held to it. A driver that declares
//! nothing is not adjustable and sits at `info`: the level control in the UI would otherwise
//! be a switch that does nothing, which is worse than no switch.

use crate::driver::DeviceId;
use parking_lot::Mutex;
use serde::Serialize;
use std::collections::{BTreeMap, VecDeque};
use std::io::IsTerminal;
use std::sync::OnceLock;
use tracing::{Event, Level, Subscriber};
use tracing_subscriber::layer::{Context, Layer, SubscriberExt};
use tracing_subscriber::util::SubscriberInitExt;

/// Recent lines are intentionally bounded and live here rather than in the browser, so a
/// controller restart or a second tab never makes a device look quieter than it is.
///
/// Five thousand is roughly an hour of a busy mesh at `debug` and days of an idle house. The
/// bound is what stops a driver stuck in a retry loop from taking the memory of the one
/// process that must not run out of it.
const MAX: usize = 5_000;

/// `info`, minus the state echo.
///
/// Every state change is narrated at `info` so the Logs page can show what the house is doing
/// in real time — see [`state`]. On a terminal that is a line per motion report forever, and
/// eighty of them the moment a controller starts and every device reports what it is. So the
/// page keeps them and stderr does not, until somebody asks: `JUNO_LOG=info,junod::state=info`.
const DEFAULT_FILTER: &str = "info,junod::state=off";

/// What a level means when nobody has said otherwise. Not `debug`: every driver at `debug` is
/// a Zigbee network's worth of frames in the ring, and the one driver somebody is actually
/// debugging is then the hardest thing in it to find.
const DEFAULT_DRIVER_LEVEL: Level = Level::INFO;

#[derive(Debug, Clone, Serialize)]
pub struct LogEntry {
    pub at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device: Option<DeviceId>,
    /// Which driver said it, where one did. Present without a `device` for anything a driver
    /// says before or after it has one — a package failing to load, an adapter's own stderr.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub driver: Option<String>,
    pub level: String,
    /// The module it came from — `junod::discovery::mdns`. What `JUNO_LOG` filters on, so
    /// showing it is what tells somebody which filter to write.
    pub target: String,
    pub message: String,
}

#[derive(Default)]
struct Levels {
    /// What each driver's manifest asked for. Refreshed whenever drivers are loaded; a driver
    /// missing from here has not opted into level control at all.
    declared: BTreeMap<String, Level>,
    /// What somebody chose in the Logs page. Outranks the manifest, and clearing it hands the
    /// level back rather than pinning the manifest's value as though it had been chosen.
    chosen: BTreeMap<String, Level>,
}

static RING: Mutex<VecDeque<LogEntry>> = Mutex::new(VecDeque::new());
static LEVELS: OnceLock<Mutex<Levels>> = OnceLock::new();

fn levels() -> &'static Mutex<Levels> {
    LEVELS.get_or_init(|| Mutex::new(Levels::default()))
}

/// Install the subscriber. Idempotent, because tests and the several binaries here all want a
/// controller and only the first of them can own the global subscriber.
pub fn init() {
    // Two filters rather than one, and the split is the point:
    //
    // stderr answers to `JUNO_LOG` and is `info` by default, because a terminal that scrolls
    // every wire frame past is a terminal nobody reads. The ring takes `debug` always, because
    // the Logs page has a Debug tab and the moment anybody wants that detail is always after
    // the thing they wanted it for has already happened.
    let stderr = tracing_subscriber::fmt::layer()
        .with_writer(std::io::stderr)
        .with_ansi(std::io::stderr().is_terminal())
        .with_timer(Stamp)
        .with_target(true)
        .with_filter(
            tracing_subscriber::EnvFilter::try_from_env("JUNO_LOG")
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(DEFAULT_FILTER)),
        );

    let _ = tracing_subscriber::registry()
        .with(stderr)
        .with(Capture.with_filter(tracing_subscriber::filter::LevelFilter::DEBUG))
        .try_init();
}

/// Local wall-clock, to the millisecond.
///
/// `jiff` rather than the subscriber's own timer, which would mean a second date library
/// beside the one the house already keeps its time in — and in UTC, on lines somebody reads
/// next to a Logs page showing them in the house's zone.
struct Stamp;

impl tracing_subscriber::fmt::time::FormatTime for Stamp {
    fn format_time(&self, w: &mut tracing_subscriber::fmt::format::Writer<'_>) -> std::fmt::Result {
        write!(w, "{}", jiff::Zoned::now().strftime("%Y-%m-%d %H:%M:%S%.3f"))
    }
}

/// The half of the subscriber the Logs page reads.
struct Capture;

impl<S: Subscriber> Layer<S> for Capture {
    fn on_event(&self, event: &Event<'_>, _ctx: Context<'_, S>) {
        let mut fields = Fields::default();
        event.record(&mut fields);
        if fields.message.is_empty() {
            return;
        }
        push(LogEntry {
            at: crate::house::automation::unix_now(),
            device: fields.device,
            driver: fields.driver,
            level: lower(event.metadata().level()),
            target: event.metadata().target().to_string(),
            message: fields.message,
        });
    }
}

/// The three fields anything here attaches. Everything else a call site records still reaches
/// stderr through the fmt layer; this only picks out what the Logs page has a column for.
#[derive(Default)]
struct Fields {
    message: String,
    device: Option<DeviceId>,
    driver: Option<String>,
}

impl tracing::field::Visit for Fields {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            self.message = format!("{value:?}");
        }
    }

    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        match field.name() {
            "message" => self.message = value.to_string(),
            "driver" => self.driver = Some(value.to_string()),
            _ => {}
        }
    }

    fn record_u64(&mut self, field: &tracing::field::Field, value: u64) {
        if field.name() == "device" {
            self.device = Some(value as DeviceId);
        }
    }
}

fn push(entry: LogEntry) {
    let mut ring = RING.lock();
    if ring.len() >= MAX {
        ring.pop_front();
    }
    ring.push_back(entry);
}

/// Newest-first. `limit` is capped so a dashboard cannot turn a diagnostic request into a
/// large render while a busy mesh is reporting.
pub fn recent(limit: usize) -> Vec<LogEntry> {
    RING.lock()
        .iter()
        .rev()
        .take(limit.min(MAX))
        .cloned()
        .collect()
}

/// Say something on behalf of a driver, at that driver's own level.
///
/// The threshold is applied here rather than left to the global filter because it is a
/// per-driver decision and `tracing`'s filters are per-target — every driver shares the one
/// target, since they are data this binary loads rather than modules compiled into it.
pub fn driver_line(driver: &str, device: Option<DeviceId>, level: Level, message: &str) {
    if level > level_for(driver) {
        return;
    }
    let device = device.map(u64::from);
    // Five arms because `event!` takes a level at compile time. The alternative is a `dyn`
    // subscriber call by hand, which is more code to say the same thing.
    // The target is this module's by default — the macro takes it from where it is written,
    // which is here for every driver in the house. Stated instead, so `JUNO_LOG` has something
    // to name and the Logs page has something to show: which driver is in the `driver` field.
    match level {
        Level::ERROR => tracing::error!(target: DRIVER_TARGET, driver, device, "{message}"),
        Level::WARN => tracing::warn!(target: DRIVER_TARGET, driver, device, "{message}"),
        Level::INFO => tracing::info!(target: DRIVER_TARGET, driver, device, "{message}"),
        Level::DEBUG => tracing::debug!(target: DRIVER_TARGET, driver, device, "{message}"),
        Level::TRACE => tracing::trace!(target: DRIVER_TARGET, driver, device, "{message}"),
    }
}

/// Core's own line, about a device or about nothing in particular.
///
/// No driver threshold: this is the controller talking, and `JUNO_LOG` is what turns it down.
pub fn line(device: Option<DeviceId>, level: Level, message: &str) {
    let device = device.map(u64::from);
    match level {
        Level::ERROR => tracing::error!(target: CORE_TARGET, device, "{message}"),
        Level::WARN => tracing::warn!(target: CORE_TARGET, device, "{message}"),
        Level::INFO => tracing::info!(target: CORE_TARGET, device, "{message}"),
        Level::DEBUG => tracing::debug!(target: CORE_TARGET, device, "{message}"),
        Level::TRACE => tracing::trace!(target: CORE_TARGET, device, "{message}"),
    }
}

/// Core's own line *about* a named driver.
///
/// Between [`line`] and [`driver_line`], and it has to be: the controller says things about a
/// driver that the driver did not say and is not responsible for — that it was updated, that
/// two packages here provide it. Those are core's voice, so no driver threshold applies (the
/// way to stop being told a package is duplicated must not be to turn that driver down), but
/// they are *about* one, and a line with nothing in its `driver` field cannot be found from the
/// driver it names. A device's Logs tab opened empty for exactly that reason, with four lines
/// about that driver sitting in the buffer.
pub fn about(driver: &str, device: Option<DeviceId>, level: Level, message: &str) {
    let device = device.map(u64::from);
    match level {
        Level::ERROR => tracing::error!(target: CORE_TARGET, driver, device, "{message}"),
        Level::WARN => tracing::warn!(target: CORE_TARGET, driver, device, "{message}"),
        Level::INFO => tracing::info!(target: CORE_TARGET, driver, device, "{message}"),
        Level::DEBUG => tracing::debug!(target: CORE_TARGET, driver, device, "{message}"),
        Level::TRACE => tracing::trace!(target: CORE_TARGET, driver, device, "{message}"),
    }
}

/// The house doing something: a light on, a sensor reporting, a transport stopping.
///
/// Core's own observation rather than a driver's line, so no driver level applies to it — a
/// driver turned down to `error` is still a device whose state somebody is watching. Its own
/// target because of what there is of it: see [`DEFAULT_FILTER`].
pub fn state(device: Option<DeviceId>, message: &str) {
    tracing::info!(target: STATE_TARGET, device = device.map(u64::from), "{message}");
}

/// Where a line came from, for anything routed through this module rather than logged where it
/// happened. Without these the target on every one of them is `junod::log`, which is true and
/// says nothing.
const DRIVER_TARGET: &str = "junod::driver";
const CORE_TARGET: &str = "junod::runtime";
const STATE_TARGET: &str = "junod::state";

/// Whatever a driver printed rather than logged.
///
/// A `println!` in a wasm driver, a line an adapter wrote to its own stderr. It is not
/// addressed to anybody and carries no level, so it is taken as `debug`: a driver's own
/// working-out, kept because it is often the only thing that explains what it did, and out of
/// the way of the lines that were written for a reader.
pub fn driver_print(driver: &str, device: Option<DeviceId>, text: &str) {
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        driver_line(driver, device, Level::DEBUG, line);
    }
}

/// The level a driver's output is held to: what somebody chose, else what its manifest asked
/// for, else `info`.
pub fn level_for(driver: &str) -> Level {
    let levels = levels().lock();
    levels
        .chosen
        .get(driver)
        .or_else(|| levels.declared.get(driver))
        .copied()
        .unwrap_or(DEFAULT_DRIVER_LEVEL)
}

/// What a driver's manifest asked for, and by saying so, that its level can be changed at all.
pub fn declare(driver: &str, level: Option<Level>) {
    let mut levels = levels().lock();
    match level {
        Some(level) => levels.declared.insert(driver.to_string(), level),
        None => levels.declared.remove(driver),
    };
}

/// Whether this driver exposed a level to change. A driver that did not is left alone rather
/// than given a control that quietly does nothing.
pub fn adjustable(driver: &str) -> bool {
    levels().lock().declared.contains_key(driver)
}

/// Somebody's choice for one driver. `None` clears it, handing the level back to the manifest.
pub fn choose(driver: &str, level: Option<Level>) {
    let mut levels = levels().lock();
    match level {
        Some(level) => levels.chosen.insert(driver.to_string(), level),
        None => levels.chosen.remove(driver),
    };
}

/// Every choice that has been made, for persisting. Manifest defaults are deliberately not in
/// here: they come back with the driver, and storing a copy is how a manifest that changes its
/// mind gets overruled by a value nobody chose.
pub fn chosen() -> BTreeMap<String, String> {
    levels()
        .lock()
        .chosen
        .iter()
        .map(|(k, v)| (k.clone(), lower(v)))
        .collect()
}

/// Restore what was persisted. Unknown level names are dropped rather than refused: the file
/// is not a request anybody is waiting on, and one bad row must not cost the other drivers
/// their setting.
pub fn restore(saved: &BTreeMap<String, String>) {
    let mut levels = levels().lock();
    levels.chosen = saved
        .iter()
        .filter_map(|(k, v)| Some((k.clone(), parse(v)?)))
        .collect();
}

pub fn parse(level: &str) -> Option<Level> {
    match level.trim().to_lowercase().as_str() {
        "error" => Some(Level::ERROR),
        "warn" | "warning" => Some(Level::WARN),
        "info" => Some(Level::INFO),
        "debug" => Some(Level::DEBUG),
        "trace" => Some(Level::TRACE),
        _ => None,
    }
}

/// `Level`'s own `Display` is uppercase, and every level that has ever crossed this API — in a
/// manifest, in the project, out of `/logs` — is lowercase.
pub fn lower(level: &Level) -> String {
    match *level {
        Level::ERROR => "error",
        Level::WARN => "warn",
        Level::INFO => "info",
        Level::DEBUG => "debug",
        Level::TRACE => "trace",
    }
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drivers_level_decides_what_is_kept() {
        // Not `init()`: these run in one process with every other test, and the point here is
        // the threshold rather than the subscriber.
        declare("noisy", Some(Level::DEBUG));
        declare("quiet", None);

        assert_eq!(level_for("noisy"), Level::DEBUG);
        assert!(adjustable("noisy"));
        // No manifest level, so it is not offered a control and sits at the default.
        assert_eq!(level_for("quiet"), Level::INFO);
        assert!(!adjustable("quiet"));

        // A choice outranks the manifest in both directions — quieter than it asked for, and
        // louder than it asked for.
        choose("noisy", Some(Level::ERROR));
        assert_eq!(level_for("noisy"), Level::ERROR);
        choose("quiet", Some(Level::TRACE));
        assert_eq!(level_for("quiet"), Level::TRACE);

        // Cleared, not pinned: each goes back to what its manifest said, which for `quiet` is
        // nothing at all.
        choose("noisy", None);
        choose("quiet", None);
        assert_eq!(level_for("noisy"), Level::DEBUG);
        assert_eq!(level_for("quiet"), Level::INFO);

        assert_eq!(parse("WARNING"), Some(Level::WARN));
        assert_eq!(parse("chatty"), None);
        assert_eq!(lower(&Level::WARN), "warn");
    }

    #[test]
    fn the_ring_keeps_the_newest() {
        for i in 0..MAX + 10 {
            push(LogEntry {
                at: i as i64,
                device: None,
                driver: None,
                level: "info".into(),
                target: "test".into(),
                message: format!("{i}"),
            });
        }
        let recent = recent(3);
        assert_eq!(recent.len(), 3);
        // Newest first, and the oldest are gone rather than the newest being refused.
        assert_eq!(recent[0].message, format!("{}", MAX + 9));
        assert!(RING.lock().len() <= MAX);
    }
}
