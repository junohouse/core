//! Resident-owned clocks: alarms, countdown timers, and sleep timers.
//!
//! These are deliberately separate from automations. An alarm for tomorrow morning and a timer
//! for the pasta are one-shot promises, not standing rules that belong in the automation editor.
//! They are also separate from [`automation::ScheduledActions`](super::automation::ScheduledActions),
//! whose intentionally small job is delayed house commands such as path-light cleanup.

use crate::driver::Args;
use crate::house::command::{Command, Issued};
use crate::house::media::Source;
use crate::house::project::{BindingId, RoomId};
use crate::runtime::{Cause, Runtime, Surface};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;

pub type ScheduledTaskId = u32;

pub const DEFAULT_SNOOZE_SECONDS: u32 = 9 * 60;
pub const MAX_RING_SECONDS: i64 = 10 * 60;
pub const MAX_DELAY_SECONDS: u32 = 366 * 86_400;

/// Stable ids rather than filenames. The switch synthesizes these locally, so an ordinary alarm
/// still works with no media provider and no internet connection.
pub const BUILTIN_SOUNDS: &[(&str, &str)] = &[
    ("classic", "Classic Alarm"),
    ("bell", "Bell"),
    ("digital", "Digital Beep"),
    ("gentle", "Gentle Chime"),
    ("ascending", "Ascending Wake"),
];

pub fn known_sound(id: &str) -> bool {
    BUILTIN_SOUNDS.iter().any(|(known, _)| *known == id)
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ScheduledTaskState {
    #[default]
    Scheduled,
    Ringing,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "source", rename_all = "snake_case")]
pub enum AlarmSound {
    BuiltIn {
        sound: String,
    },
    /// A Music Assistant URI or provider URL resolved while the alarm is being created. Storing
    /// the stable identifier is what makes a named-song alarm independent of later search order.
    Media {
        media: Source,
    },
}

impl Default for AlarmSound {
    fn default() -> Self {
        Self::BuiltIn {
            sound: "classic".into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "target", rename_all = "snake_case")]
pub enum SleepTarget {
    /// Room AV plus room lighting. Core's ordinary `off` deliberately excludes lights, so this
    /// preset executes both commands rather than pretending one means the other.
    WholeRoom,
    Media,
    Lights,
    Devices {
        bindings: Vec<BindingId>,
    },
}

impl Default for SleepTarget {
    fn default() -> Self {
        Self::WholeRoom
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ScheduledTaskKind {
    Alarm {
        #[serde(default)]
        sound: AlarmSound,
        #[serde(default = "default_volume")]
        volume: u8,
        #[serde(default = "default_snooze")]
        snooze_seconds: u32,
    },
    Timer {
        #[serde(default = "digital_sound")]
        sound: AlarmSound,
        #[serde(default = "default_volume")]
        volume: u8,
    },
    Sleep {
        #[serde(default)]
        target: SleepTarget,
    },
}

fn default_volume() -> u8 {
    70
}

fn default_snooze() -> u32 {
    DEFAULT_SNOOZE_SECONDS
}

fn digital_sound() -> AlarmSound {
    AlarmSound::BuiltIn {
        sound: "digital".into(),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ScheduledTask {
    pub id: ScheduledTaskId,
    pub due: i64,
    pub created_at: i64,
    pub room: RoomId,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub owner: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
    #[serde(default)]
    pub state: ScheduledTaskState,
    pub surface: Surface,
    #[serde(flatten)]
    pub task: ScheduledTaskKind,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub snoozes: u32,
    /// Media sessions are operational state. A restart deliberately re-delivers a ringing alarm
    /// through the current room route rather than trusting a dead session id.
    #[serde(skip)]
    pub(crate) media_session: Option<u32>,
    #[serde(skip)]
    pub(crate) last_delivery: Option<i64>,
}

fn is_zero(value: &u32) -> bool {
    *value == 0
}

/// Last chosen sleep target per person and room. An empty identity is the household fallback used
/// by an anonymous wall panel. The value lives in Store metadata rather than Project because it is
/// a resident preference, not part of the installed system design.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SleepPreferences(pub BTreeMap<String, BTreeMap<RoomId, SleepTarget>>);

impl SleepPreferences {
    pub fn key(owner: &str) -> String {
        let owner = owner.trim().to_lowercase();
        if owner.is_empty() {
            "household".into()
        } else {
            owner
        }
    }

    pub fn get(&self, owner: &str, room: RoomId) -> Option<&SleepTarget> {
        self.0
            .get(&Self::key(owner))
            .and_then(|rooms| rooms.get(&room))
    }

    pub fn set(&mut self, owner: &str, room: RoomId, target: SleepTarget) {
        self.0
            .entry(Self::key(owner))
            .or_default()
            .insert(room, target);
    }
}

impl Runtime {
    fn validate_task(&self, room: RoomId, due: i64, task: &ScheduledTaskKind) -> Vec<String> {
        let mut problems = Vec::new();
        if self.project.room(room).is_none() {
            problems.push(format!("no room {room}"));
        }
        let delay = due.saturating_sub(self.now());
        if delay < 1 || delay > i64::from(MAX_DELAY_SECONDS) {
            problems.push("a scheduled task must be between 1 second and 366 days away".into());
        }
        match task {
            ScheduledTaskKind::Alarm {
                sound,
                volume,
                snooze_seconds,
            } => {
                validate_sound(sound, &mut problems);
                validate_volume(*volume, &mut problems);
                if !(60..=3600).contains(snooze_seconds) {
                    problems.push("alarm snooze must be between 1 and 60 minutes".into());
                }
            }
            ScheduledTaskKind::Timer { sound, volume } => {
                validate_sound(sound, &mut problems);
                validate_volume(*volume, &mut problems);
            }
            ScheduledTaskKind::Sleep { target } => {
                if let SleepTarget::Devices { bindings } = target {
                    if bindings.is_empty() {
                        problems
                            .push("a selected-device sleep timer needs at least one device".into());
                    }
                    for binding in bindings {
                        let Some(item) = self.project.binding(*binding) else {
                            problems
                                .push(format!("sleep timer refers to unknown device {binding}"));
                            continue;
                        };
                        if self.project.room_of(*binding) != Some(room) {
                            problems.push(format!("{} is not in the selected room", item.name));
                            continue;
                        }
                        let can_stop = self.contract_of(*binding).is_some_and(|contract| {
                            contract.supports("off") || contract.supports("stop")
                        });
                        if !can_stop {
                            problems.push(format!("{} cannot be turned off or stopped", item.name));
                        }
                    }
                }
            }
        }
        problems
    }

    pub fn add_scheduled_task(
        &mut self,
        due: i64,
        room: RoomId,
        owner: String,
        label: String,
        task: ScheduledTaskKind,
        surface: Surface,
    ) -> Result<ScheduledTask, Vec<String>> {
        let problems = self.validate_task(room, due, &task);
        if !problems.is_empty() {
            return Err(problems);
        }
        self.next_scheduled_task = self.next_scheduled_task.saturating_add(1);
        let scheduled = ScheduledTask {
            id: self.next_scheduled_task,
            due,
            created_at: self.now(),
            room,
            owner: owner.trim().to_string(),
            label: label.trim().to_string(),
            state: ScheduledTaskState::Scheduled,
            surface,
            task,
            snoozes: 0,
            media_session: None,
            last_delivery: None,
        };
        self.scheduled_tasks.push(scheduled.clone());
        self.sort_scheduled_tasks();
        self.record_log(
            None,
            "info",
            format!("scheduled task {} for {}", scheduled.id, due),
        );
        self.touched();
        Ok(scheduled)
    }

    pub fn scheduled_tasks(&self) -> &[ScheduledTask] {
        &self.scheduled_tasks
    }

    pub(crate) fn restore_scheduled_tasks(&mut self, mut tasks: Vec<ScheduledTask>) {
        self.next_scheduled_task = tasks.iter().map(|task| task.id).max().unwrap_or_default();
        for task in &mut tasks {
            task.media_session = None;
            task.last_delivery = None;
        }
        self.scheduled_tasks = tasks;
        self.sort_scheduled_tasks();
    }

    fn sort_scheduled_tasks(&mut self) {
        self.scheduled_tasks.sort_by_key(|task| (task.due, task.id));
    }

    pub fn cancel_scheduled_task(&mut self, id: ScheduledTaskId) -> bool {
        let Some(index) = self.scheduled_tasks.iter().position(|task| task.id == id) else {
            return false;
        };
        let task = self.scheduled_tasks.remove(index);
        self.stop_task_output(&task);
        self.record_log(None, "info", format!("cancelled scheduled task {id}"));
        self.touched();
        true
    }

    pub fn dismiss_scheduled_task(&mut self, id: ScheduledTaskId) -> bool {
        let Some(index) = self
            .scheduled_tasks
            .iter()
            .position(|task| task.id == id && task.state == ScheduledTaskState::Ringing)
        else {
            return false;
        };
        let task = self.scheduled_tasks.remove(index);
        self.stop_task_output(&task);
        self.record_log(None, "info", format!("dismissed scheduled task {id}"));
        self.touched();
        true
    }

    pub fn snooze_alarm(
        &mut self,
        id: ScheduledTaskId,
        seconds: Option<u32>,
    ) -> Result<i64, String> {
        let Some(index) = self.scheduled_tasks.iter().position(|task| task.id == id) else {
            return Err(format!("no scheduled task {id}"));
        };
        let default = match &self.scheduled_tasks[index].task {
            ScheduledTaskKind::Alarm { snooze_seconds, .. } => *snooze_seconds,
            _ => return Err("only an alarm can be snoozed".into()),
        };
        if self.scheduled_tasks[index].state != ScheduledTaskState::Ringing {
            return Err("that alarm is not ringing".into());
        }
        let seconds = seconds.unwrap_or(default);
        if !(60..=3600).contains(&seconds) {
            return Err("snooze must be between 1 and 60 minutes".into());
        }
        let before = self.scheduled_tasks[index].clone();
        self.stop_task_output(&before);
        let due = self.now() + i64::from(seconds);
        let task = &mut self.scheduled_tasks[index];
        task.due = due;
        task.state = ScheduledTaskState::Scheduled;
        task.snoozes = task.snoozes.saturating_add(1);
        task.media_session = None;
        task.last_delivery = None;
        self.sort_scheduled_tasks();
        self.record_log(
            None,
            "info",
            format!("snoozed alarm {id} for {seconds} seconds"),
        );
        self.touched();
        Ok(due)
    }

    pub fn add_time_to_timer(&mut self, id: ScheduledTaskId, seconds: u32) -> Result<i64, String> {
        if seconds == 0 || seconds > MAX_DELAY_SECONDS {
            return Err("added time must be between 1 second and 366 days".into());
        }
        let Some(task) = self.scheduled_tasks.iter_mut().find(|task| task.id == id) else {
            return Err(format!("no scheduled task {id}"));
        };
        if !matches!(task.task, ScheduledTaskKind::Timer { .. }) {
            return Err("time can only be added to a countdown timer".into());
        }
        if task.state == ScheduledTaskState::Ringing {
            return Err("dismiss the finished timer before starting another".into());
        }
        task.due = task.due.saturating_add(i64::from(seconds));
        let due = task.due;
        self.sort_scheduled_tasks();
        self.touched();
        Ok(due)
    }

    pub fn tick_scheduled_tasks(&mut self) -> bool {
        self.tick_scheduled_tasks_at(self.now())
    }

    pub fn tick_scheduled_tasks_at(&mut self, now: i64) -> bool {
        let mut changed = false;
        let expired = self
            .scheduled_tasks
            .iter()
            .filter(|task| {
                task.state == ScheduledTaskState::Ringing
                    && now.saturating_sub(task.due) >= MAX_RING_SECONDS
            })
            .map(|task| task.id)
            .collect::<Vec<_>>();
        for id in expired {
            changed |= self.dismiss_scheduled_task(id);
        }

        let due = self
            .scheduled_tasks
            .iter()
            .filter(|task| task.state == ScheduledTaskState::Scheduled && task.due <= now)
            .map(|task| task.id)
            .collect::<Vec<_>>();
        for id in due {
            let Some(index) = self.scheduled_tasks.iter().position(|task| task.id == id) else {
                continue;
            };
            if matches!(
                self.scheduled_tasks[index].task,
                ScheduledTaskKind::Sleep { .. }
            ) {
                let task = self.scheduled_tasks.remove(index);
                let problems = self.run_sleep_timer(&task, now);
                let level = if problems.is_empty() { "info" } else { "warn" };
                let suffix = if problems.is_empty() {
                    String::new()
                } else {
                    format!(": {}", problems.join("; "))
                };
                self.record_log(
                    None,
                    level,
                    format!("sleep timer {} completed{suffix}", task.id),
                );
                self.touched();
            } else {
                self.scheduled_tasks[index].state = ScheduledTaskState::Ringing;
                self.scheduled_tasks[index].last_delivery = None;
                self.deliver_task(id, now);
                self.touched();
            }
            changed = true;
        }

        // A ringing alarm restored after a restart has no live session. Retry builtin delivery at
        // a low cadence; the switch treats the task id idempotently, so a lost HTTP request heals
        // without stacking several alarms on the same speaker.
        let retry = self
            .scheduled_tasks
            .iter()
            .filter(|task| {
                task.state == ScheduledTaskState::Ringing
                    && task.media_session.is_none()
                    && task.last_delivery.is_none_or(|last| now - last >= 30)
            })
            .map(|task| task.id)
            .collect::<Vec<_>>();
        for id in retry {
            self.deliver_task(id, now);
        }
        changed
    }

    fn deliver_task(&mut self, id: ScheduledTaskId, now: i64) {
        let Some(task) = self
            .scheduled_tasks
            .iter()
            .find(|task| task.id == id)
            .cloned()
        else {
            return;
        };
        let (sound, volume) = match &task.task {
            ScheduledTaskKind::Alarm { sound, volume, .. }
            | ScheduledTaskKind::Timer { sound, volume } => (sound.clone(), *volume),
            ScheduledTaskKind::Sleep { .. } => return,
        };
        let mut delivered_media = None;
        let mut fallback = false;
        match sound {
            AlarmSound::Media { media } => match self.media_play(&[task.room], media) {
                Ok(started) if started.problems.is_empty() => {
                    delivered_media = Some(started.session);
                }
                Ok(started) => {
                    // `media_play` can establish a session while the provider command itself is
                    // refused. In a one-room alarm every reported problem means nothing audible
                    // was started, so remove that inert session and use the offline alarm.
                    let problems = started.problems.join("; ");
                    let _ = self.media_transport(started.session, "stop");
                    fallback = true;
                    self.record_log(
                        None,
                        "warn",
                        format!("media alarm {id} failed; using classic alarm: {problems}"),
                    );
                }
                Err(error) => {
                    fallback = true;
                    self.record_log(
                        None,
                        "warn",
                        format!("media alarm {id} failed; using classic alarm: {error}"),
                    );
                }
            },
            AlarmSound::BuiltIn { sound } => {
                self.start_builtin_alarm(&task, &sound, volume, MAX_RING_SECONDS as u32);
            }
        }
        if fallback {
            self.start_builtin_alarm(&task, "classic", volume, MAX_RING_SECONDS as u32);
        }
        if let Some(current) = self.scheduled_tasks.iter_mut().find(|task| task.id == id) {
            current.media_session = delivered_media;
            current.last_delivery = Some(now);
        }
    }

    fn voice_binding_in(&self, room: RoomId) -> Option<BindingId> {
        self.project
            .room(room)?
            .bindings
            .iter()
            .copied()
            .find(|binding| {
                self.project
                    .binding(*binding)
                    .is_some_and(|binding| binding.proxy_type == "voice_speaker")
            })
    }

    fn start_builtin_alarm(
        &mut self,
        task: &ScheduledTask,
        sound: &str,
        volume: u8,
        duration_seconds: u32,
    ) {
        let Some(binding) = self.voice_binding_in(task.room) else {
            self.record_log(
                None,
                "warn",
                format!(
                    "scheduled task {} has no voice endpoint in its room",
                    task.id
                ),
            );
            return;
        };
        let mut args = Args::new();
        args.insert("task".into(), json!(task.id));
        args.insert("sound".into(), json!(sound));
        args.insert("volume".into(), json!(volume));
        args.insert("duration_seconds".into(), json!(duration_seconds));
        if let Err(error) = self.command(binding, "alarm", &args) {
            self.record_log(
                None,
                "warn",
                format!("could not start alarm {}: {error}", task.id),
            );
        }
    }

    pub fn preview_alarm_sound(
        &mut self,
        room: RoomId,
        sound: &str,
        volume: u8,
    ) -> Result<(), String> {
        if self.project.room(room).is_none() {
            return Err(format!("no room {room}"));
        }
        if !known_sound(sound) {
            return Err(format!("unknown alarm sound `{sound}`"));
        }
        if volume > 100 {
            return Err("alarm volume must be between 0 and 100".into());
        }
        let task = ScheduledTask {
            id: u32::MAX,
            due: self.now(),
            created_at: self.now(),
            room,
            owner: String::new(),
            label: "Preview".into(),
            state: ScheduledTaskState::Ringing,
            surface: Surface::Ui,
            task: ScheduledTaskKind::Alarm {
                sound: AlarmSound::BuiltIn {
                    sound: sound.into(),
                },
                volume,
                snooze_seconds: DEFAULT_SNOOZE_SECONDS,
            },
            snoozes: 0,
            media_session: None,
            last_delivery: None,
        };
        self.start_builtin_alarm(&task, sound, volume, 5);
        Ok(())
    }

    fn stop_task_output(&mut self, task: &ScheduledTask) {
        if let Some(session) = task.media_session {
            let _ = self.media_transport(session, "stop");
        }
        if let Some(binding) = self.voice_binding_in(task.room) {
            let mut args = Args::new();
            args.insert("task".into(), json!(task.id));
            let _ = self.command(binding, "dismiss_alarm", &args);
        }
    }

    fn run_sleep_timer(&mut self, task: &ScheduledTask, now: i64) -> Vec<String> {
        let ScheduledTaskKind::Sleep { target } = &task.task else {
            return Vec::new();
        };
        let mut commands = Vec::new();
        match target {
            SleepTarget::WholeRoom => {
                commands.push(Command::Room {
                    room: task.room,
                    command: "off".into(),
                    args: Args::new(),
                });
                commands.push(Command::Room {
                    room: task.room,
                    command: "all_lights_off".into(),
                    args: Args::new(),
                });
            }
            SleepTarget::Media => commands.push(Command::Room {
                room: task.room,
                command: "stop".into(),
                args: Args::new(),
            }),
            SleepTarget::Lights => commands.push(Command::Room {
                room: task.room,
                command: "all_lights_off".into(),
                args: Args::new(),
            }),
            SleepTarget::Devices { bindings } => {
                for binding in bindings {
                    // A removed device is intentionally skipped. Remembered selections outlive
                    // hardware replacements; stale ids must not prevent the remaining choices.
                    let Some(contract) = self.contract_of(*binding) else {
                        continue;
                    };
                    let command = if contract.supports("off") {
                        "off"
                    } else if contract.supports("stop") {
                        "stop"
                    } else {
                        continue;
                    };
                    commands.push(Command::Device {
                        binding: *binding,
                        command: command.into(),
                        args: Args::new(),
                    });
                }
            }
        }

        let mut problems = Vec::new();
        for command in commands {
            match Issued::new(command, Cause::Person(task.surface), now).apply(self) {
                Ok(outcome) => {
                    problems.extend(outcome.problems);
                    self.fire(&outcome.events);
                }
                Err(error) => problems.push(error),
            }
        }
        problems
    }
}

fn validate_volume(volume: u8, problems: &mut Vec<String>) {
    if volume > 100 {
        problems.push("alarm volume must be between 0 and 100".into());
    }
}

fn validate_sound(sound: &AlarmSound, problems: &mut Vec<String>) {
    match sound {
        AlarmSound::BuiltIn { sound } if !known_sound(sound) => {
            problems.push(format!("unknown alarm sound `{sound}`"));
        }
        AlarmSound::Media { media } if media.url.trim().is_empty() => {
            problems.push("a media alarm needs a stable media URI or URL".into());
        }
        _ => {}
    }
}

/// The public wire shape clients use for a remembered device selection. Unknown bindings are
/// removed at read time; all other targets remain valid without consulting current hardware.
pub fn sanitize_sleep_target(rt: &Runtime, room: RoomId, target: &SleepTarget) -> SleepTarget {
    match target {
        SleepTarget::Devices { bindings } => SleepTarget::Devices {
            bindings: bindings
                .iter()
                .copied()
                .filter(|binding| {
                    rt.project.room_of(*binding) == Some(room)
                        && rt.contract_of(*binding).is_some_and(|contract| {
                            contract.supports("off") || contract.supports("stop")
                        })
                })
                .collect(),
        },
        other => other.clone(),
    }
}

pub fn source_from_value(value: &Value) -> Result<Source, String> {
    let url = value
        .get("uri")
        .or_else(|| value.get("url"))
        .or_else(|| value.get("id"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string();
    if url.is_empty() {
        return Err("media needs a stable uri, url, or id from search_media".into());
    }
    Ok(Source {
        url,
        title: value
            .get("title")
            .or_else(|| value.get("name"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        artist: value
            .get("artist")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        artwork: value
            .get("artwork")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
    })
}
