//! Persistence — three SQLite files, deliberately.
//!
//! | File | Contents | Shape |
//! | --- | --- | --- |
//! | `config.db` | Rooms, devices, wiring, automations, installed drivers | Small, rarely written, **the backup artifact** |
//! | `state.db` | Last-known value per binding, and each driver's per-device memory | Small, hot, disposable |
//! | `history.db` | The event stream | Large, append-only, WAL, pruned |
//!
//! Separated so that "export this project" is one file with no event noise in it, a corrupt
//! history cannot take the project with it, and the history writer's churn never blocks a
//! config read. Restoring a house to a new controller is `config.db` and nothing else.
//!
//! History is a product feature, not telemetry: "I noticed you turn off the lamp when you
//! watch TV at night — want me to do that for you?" is a query over that table. It exists
//! from day one or that feature never ships.

use crate::house::automation::Automation;
use crate::driver::{Args, DeviceId};
use crate::house::project::{BindingId, Project};
use crate::runtime::{Event, Runtime};
use anyhow::{Context, Result};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;

/// Bumped when a schema change needs a migration. Refusing to open a newer file is safer than
/// reading it wrong.
pub const SCHEMA: i64 = 1;

pub struct Store {
    config: Connection,
    state: Connection,
    history: Connection,
}

impl Store {
    /// Open (or create) the three files in `dir`.
    pub fn open(dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(dir)
            .with_context(|| format!("creating {}", dir.display()))?;
        let store = Store {
            config: Connection::open(dir.join("config.db"))?,
            state: Connection::open(dir.join("state.db"))?,
            history: Connection::open(dir.join("history.db"))?,
        };
        store.migrate()?;
        Ok(store)
    }

    /// An in-memory store, for tests.
    pub fn memory() -> Result<Self> {
        let store = Store {
            config: Connection::open_in_memory()?,
            state: Connection::open_in_memory()?,
            history: Connection::open_in_memory()?,
        };
        store.migrate()?;
        Ok(store)
    }

    fn migrate(&self) -> Result<()> {
        // WAL everywhere: the history writer must never block a config read, and a power cut
        // mid-write should cost the last event, not the file.
        for c in [&self.config, &self.state, &self.history] {
            c.pragma_update(None, "journal_mode", "WAL")?;
            c.pragma_update(None, "synchronous", "NORMAL")?;
        }

        self.config.execute_batch(
            "CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             -- The project is one JSON document rather than a dozen tables. It is small, it
             -- is always read whole, and this way an export is a file you can read and diff.
             -- ponytail: normalise it when someone needs to query devices in SQL.
             CREATE TABLE IF NOT EXISTS project (id INTEGER PRIMARY KEY CHECK (id = 1),
                                                 doc TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS automations (id INTEGER PRIMARY KEY, doc TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS drivers (
                 driver_id TEXT PRIMARY KEY,
                 version   TEXT NOT NULL,
                 origin    TEXT NOT NULL,
                 path      TEXT);",
        )?;

        self.state.execute_batch(
            "CREATE TABLE IF NOT EXISTS state (
                 binding INTEGER NOT NULL, key TEXT NOT NULL,
                 value TEXT NOT NULL, updated INTEGER NOT NULL,
                 PRIMARY KEY (binding, key));
             -- A driver's per-device memory: the level a bulb should return to, a bridge
             -- token. Lost state is a nuisance; lost config is a re-install.
             CREATE TABLE IF NOT EXISTS instances (device INTEGER PRIMARY KEY,
                                                   scratch TEXT NOT NULL);",
        )?;

        self.history.execute_batch(
            "CREATE TABLE IF NOT EXISTS events (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 at INTEGER NOT NULL,
                 binding INTEGER,
                 kind TEXT NOT NULL,
                 key TEXT,
                 value TEXT);
             CREATE INDEX IF NOT EXISTS events_at ON events (at);
             CREATE INDEX IF NOT EXISTS events_binding ON events (binding, at);",
        )?;

        let found: Option<i64> = self
            .config
            .query_row("SELECT value FROM meta WHERE key = 'schema'", [], |r| {
                r.get::<_, String>(0)
            })
            .optional()?
            .and_then(|s| s.parse().ok());

        match found {
            Some(v) if v > SCHEMA => anyhow::bail!(
                "this project was written by a newer Juno (schema {v}, this build reads {SCHEMA})"
            ),
            Some(_) => {}
            None => {
                self.config.execute(
                    "INSERT OR REPLACE INTO meta (key, value) VALUES ('schema', ?1)",
                    params![SCHEMA.to_string()],
                )?;
            }
        }
        Ok(())
    }

    // -- config ---------------------------------------------------------------------------

    pub fn save_project(&self, project: &Project) -> Result<()> {
        let doc = serde_json::to_string(project)?;
        self.config.execute(
            "INSERT INTO project (id, doc) VALUES (1, ?1)
             ON CONFLICT(id) DO UPDATE SET doc = excluded.doc",
            params![doc],
        )?;
        Ok(())
    }

    pub fn load_project(&self) -> Result<Option<Project>> {
        let doc: Option<String> = self
            .config
            .query_row("SELECT doc FROM project WHERE id = 1", [], |r| r.get(0))
            .optional()?;
        match doc {
            None => Ok(None),
            Some(d) => Ok(Some(serde_json::from_str(&d)?)),
        }
    }

    /// Replace the whole set. Wrapped in a transaction so a crash mid-write cannot leave a
    /// house with half its rules.
    pub fn save_automations(&self, list: &[Automation]) -> Result<()> {
        self.config.execute_batch("BEGIN IMMEDIATE")?;
        let result = (|| -> Result<()> {
            self.config.execute("DELETE FROM automations", [])?;
            for a in list {
                self.config.execute(
                    "INSERT INTO automations (id, doc) VALUES (?1, ?2)",
                    params![a.id, serde_json::to_string(a)?],
                )?;
            }
            Ok(())
        })();
        match result {
            Ok(()) => self.config.execute_batch("COMMIT")?,
            Err(e) => {
                let _ = self.config.execute_batch("ROLLBACK");
                return Err(e);
            }
        }
        Ok(())
    }

    pub fn load_automations(&self) -> Result<Vec<Automation>> {
        let mut stmt = self
            .config
            .prepare("SELECT doc FROM automations ORDER BY id")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(serde_json::from_str(&row?)?);
        }
        Ok(out)
    }

    /// Which driver packages are installed, so they can be reloaded at start-up.
    pub fn save_driver(&self, driver_id: &str, version: &str, origin: &str, path: Option<&str>) -> Result<()> {
        self.config.execute(
            "INSERT INTO drivers (driver_id, version, origin, path) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(driver_id) DO UPDATE SET
               version = excluded.version, origin = excluded.origin, path = excluded.path",
            params![driver_id, version, origin, path],
        )?;
        Ok(())
    }

    pub fn installed_drivers(&self) -> Result<Vec<(String, String, String, Option<String>)>> {
        let mut stmt = self
            .config
            .prepare("SELECT driver_id, version, origin, path FROM drivers ORDER BY driver_id")?;
        let rows = stmt.query_map([], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    pub fn forget_driver(&self, driver_id: &str) -> Result<()> {
        self.config
            .execute("DELETE FROM drivers WHERE driver_id = ?1", params![driver_id])?;
        Ok(())
    }

    // -- state ----------------------------------------------------------------------------

    pub fn save_state(&self, state: &BTreeMap<BindingId, Args>) -> Result<()> {
        let now = unix_now();
        for (binding, values) in state {
            for (key, value) in values {
                self.state.execute(
                    "INSERT INTO state (binding, key, value, updated) VALUES (?1, ?2, ?3, ?4)
                     ON CONFLICT(binding, key) DO UPDATE SET
                       value = excluded.value, updated = excluded.updated",
                    params![binding, key, value.to_string(), now],
                )?;
            }
        }
        Ok(())
    }

    pub fn load_state(&self) -> Result<BTreeMap<BindingId, Args>> {
        let mut stmt = self.state.prepare("SELECT binding, key, value FROM state")?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, u32>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        let mut out: BTreeMap<BindingId, Args> = BTreeMap::new();
        for row in rows {
            let (binding, key, value) = row?;
            let parsed: Value = serde_json::from_str(&value).unwrap_or(Value::Null);
            out.entry(binding).or_default().insert(key, parsed);
        }
        Ok(out)
    }

    pub fn save_scratch(&self, device: DeviceId, scratch: &BTreeMap<String, Value>) -> Result<()> {
        self.state.execute(
            "INSERT INTO instances (device, scratch) VALUES (?1, ?2)
             ON CONFLICT(device) DO UPDATE SET scratch = excluded.scratch",
            params![device, serde_json::to_string(scratch)?],
        )?;
        Ok(())
    }

    pub fn load_scratch(&self) -> Result<BTreeMap<DeviceId, BTreeMap<String, Value>>> {
        let mut stmt = self.state.prepare("SELECT device, scratch FROM instances")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, u32>(0)?, r.get::<_, String>(1)?)))?;
        let mut out = BTreeMap::new();
        for row in rows {
            let (device, doc) = row?;
            out.insert(device, serde_json::from_str(&doc).unwrap_or_default());
        }
        Ok(out)
    }

    // -- history --------------------------------------------------------------------------

    /// Append events. Only state changes are kept: notifications repeat, state changes are
    /// the ones you can actually answer a question with.
    pub fn record(&self, events: &[Event]) -> Result<usize> {
        let now = unix_now();
        let mut written = 0;
        for e in events {
            if let Event::State {
                binding,
                key,
                value,
            } = e
            {
                self.history.execute(
                    "INSERT INTO events (at, binding, kind, key, value) VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![now, binding, "state", key, value.to_string()],
                )?;
                written += 1;
            }
        }
        Ok(written)
    }

    pub fn event_count(&self) -> Result<i64> {
        Ok(self
            .history
            .query_row("SELECT COUNT(*) FROM events", [], |r| r.get(0))?)
    }

    /// Recent changes for one binding, newest first.
    pub fn recent(&self, binding: BindingId, limit: usize) -> Result<Vec<(i64, String, Value)>> {
        let mut stmt = self.history.prepare(
            "SELECT at, key, value FROM events WHERE binding = ?1 ORDER BY at DESC, id DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![binding, limit as i64], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        Ok(rows
            .filter_map(std::result::Result::ok)
            .map(|(at, key, v)| (at, key, serde_json::from_str(&v).unwrap_or(Value::Null)))
            .collect())
    }

    /// How often a binding reached a value, over a window of days.
    ///
    /// The point of returning a *number* rather than rows: history must never enter the
    /// model's context raw. Aggregate in SQL, hand the assistant one line.
    pub fn times_reached(&self, binding: BindingId, key: &str, value: &Value, days: i64) -> Result<i64> {
        let since = unix_now() - days * 86_400;
        Ok(self.history.query_row(
            "SELECT COUNT(*) FROM events
             WHERE binding = ?1 AND key = ?2 AND value = ?3 AND at >= ?4",
            params![binding, key, value.to_string(), since],
            |r| r.get(0),
        )?)
    }

    /// Drop events older than `days`. History is large by design; it should not be unbounded.
    ///
    /// Note an event written this second is not "older than 0 days" — use
    /// [`Self::prune_before`] when you mean *everything*.
    pub fn prune(&self, days: i64) -> Result<usize> {
        self.prune_before(unix_now() - days * 86_400)
    }

    /// Drop everything recorded before a unix timestamp. The primitive [`Self::prune`] is
    /// built on, and what a "clear history before this date" control calls.
    pub fn prune_before(&self, cutoff: i64) -> Result<usize> {
        Ok(self
            .history
            .execute("DELETE FROM events WHERE at < ?1", params![cutoff])?)
    }
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

impl Runtime {
    /// Write everything worth keeping.
    pub fn save(&self, store: &Store) -> Result<()> {
        store.save_project(&self.project)?;
        store.save_automations(self.automations())?;
        store.save_state(self.all_state())?;
        for device in self.project.devices.iter().map(|d| d.id) {
            if let Some(inst) = self.instance(device) {
                store.save_scratch(device, &inst.scratch)?;
            }
        }
        Ok(())
    }

    /// Restore a saved project. Drivers must already be loaded — a project references them by
    /// id, and a device whose driver is missing is reported rather than silently dropped.
    pub fn restore(&mut self, store: &Store) -> Result<Vec<String>> {
        let Some(project) = store.load_project()? else {
            return Ok(Vec::new());
        };
        Ok(self.replace_project(
            project,
            store.load_automations()?,
            store.load_state()?,
            store.load_scratch()?,
        ))
    }

    /// Replace this controller's whole project, whatever it was read from.
    ///
    /// Restoring at start-up and importing a project file are the same operation over two
    /// sources, and they were worth keeping as one: the subtle part is rebuilding an instance
    /// per device with its properties *and* its scratch, and a second copy of that would
    /// eventually rebuild only one of them.
    pub(crate) fn replace_project(
        &mut self,
        project: crate::house::project::Project,
        automations: Vec<crate::house::automation::Automation>,
        state: BTreeMap<BindingId, Args>,
        scratch: BTreeMap<DeviceId, BTreeMap<String, Value>>,
    ) -> Vec<String> {
        let mut problems = Vec::new();
        for device in &project.devices {
            if !self.driver_loaded(&device.driver_id) {
                problems.push(format!(
                    "{}: driver `{}` is not installed",
                    device.name, device.driver_id
                ));
            }
        }
        self.project = project;

        // Instances are created from the restored project, not from `add_device`.
        for device in self.project.devices.iter().map(|d| d.id).collect::<Vec<_>>() {
            let mut inst = crate::driver::Instance::new(device);
            if let Some(s) = scratch.get(&device) {
                inst.scratch = s.clone();
            }
            self.put_instance(device, inst);
            // *Resolved* properties, not the device's own. A Hue bulb keeps only its light id;
            // the bridge address and application key live on the bridge and are inherited.
            // Copying `d.properties` restored a child that had forgotten how to reach its
            // bridge — every hop behind one came back after a restart saying to set the address
            // that was, in fact, already set.
            self.refresh_properties(device);
        }

        self.set_state(state);

        // Adopting replaces; it does not merge. An import that left the previous house's rules
        // in place would leave them pointing at binding ids that now mean different devices.
        self.automations.clear();
        for a in automations {
            let id = a.id;
            self.put_automation(a);
            self.bump_automation_counter(id);
        }
        problems
    }
}
