//! A named state for a room — "Relax", "Reading", "Nightlight".
//!
//! The thing `all_lights_on` cannot say. A room command puts every light to one level, and one
//! level is not what anybody means by an evening: the lamp is warm and low, the downlights are
//! off, the strip behind the television is doing something else entirely. A scene is that
//! arrangement, written down and given a name, so it can be reached from a keypad, a rule, a
//! dashboard or out loud without being described again each time.
//!
//! # It is commands, not readings
//!
//! A scene holds what to *do*, not what things *were*. That distinction is what makes it survive
//! contact with real hardware: a stored reading has to be translated into a command every time it
//! is applied, and the translation is where the disagreements live — is 0% off, or the dimmest
//! on? A scene decides that once, when it is captured, and afterwards is just a short list of
//! ordinary commands that cross exactly the gate every other command crosses.
//!
//! # Deliberately not `Action`
//!
//! The automation engine's [`Action`](crate::house::automation::Action) would have fitted, and is
//! not used, because it can name a *room* — and one of the room commands is `activate_scene`. A
//! scene able to hold that is a scene that can contain itself, and the failure is not a nice one:
//! it is a stack overflow in the middle of somebody's evening rather than an error anybody sees.
//! [`SceneStep`] can only name a binding, so the cycle is unrepresentable instead of merely
//! refused, and no depth guard has to be maintained forever after.

use crate::driver::Args;
use crate::house::project::{BindingId, Project, RoomId};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub type SceneId = u32;

/// One device, told one thing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SceneStep {
    pub binding: BindingId,
    pub command: String,
    #[serde(default)]
    pub args: Args,
}

/// A named arrangement of a room.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Scene {
    pub id: SceneId,
    /// Stable slug, for anything that has to refer to it in writing.
    pub key: String,
    /// What people call it out loud.
    pub title: String,
    /// The rooms it covers. Empty means the whole house.
    ///
    /// A set rather than one room, because houses are not built the way the room tree implies. A
    /// kitchen open to a dining room open to a living room is one space to anybody standing in
    /// it, and an evening in that space is one arrangement of a dozen lights — there is no room
    /// it belongs to, and asking somebody to save it three times, once per room, would be asking
    /// them to lie about their own house.
    ///
    /// Ordinary rooms are the one-element case and stay simple. The whole house is the empty
    /// case, and is a different thing again: "Bedtime" is not a big room, it is everywhere.
    #[serde(default)]
    pub rooms: Vec<RoomId>,
    #[serde(default)]
    pub steps: Vec<SceneStep>,
}

impl Project {
    pub fn scene(&self, id: SceneId) -> Option<&Scene> {
        self.scenes.iter().find(|s| s.id == id)
    }

    /// Every scene reachable from a room: its own, and the ones belonging to no room.
    ///
    /// House-wide scenes are offered everywhere on purpose. "Bedtime" said in the kitchen means
    /// the same thing as "bedtime" said in the hall, and making somebody stand in the right room
    /// to say it would be a rule nobody could guess.
    pub fn scenes_in(&self, room: RoomId) -> impl Iterator<Item = &Scene> {
        self.scenes
            .iter()
            .filter(move |s| s.rooms.is_empty() || s.rooms.contains(&room))
    }

    /// A scene by name, as somebody would say it: the room's own first, then the house's.
    ///
    /// Case-insensitive, and matched against the title and the key both, because "night light",
    /// "Nightlight" and `nightlight` are one scene as far as anybody speaking is concerned.
    pub fn scene_named(&self, room: Option<RoomId>, name: &str) -> Option<SceneId> {
        let wanted = name.trim().to_lowercase();
        let matches = |s: &&Scene| {
            s.title.to_lowercase() == wanted || s.key.to_lowercase() == wanted
        };
        // One naming this room wins a tie. Two scenes called "Bright" — one covering here, one
        // covering the house — is not a mistake, and the nearer one is what somebody standing in
        // the room meant.
        room.and_then(|r| {
            self.scenes
                .iter()
                .find(|s| s.rooms.contains(&r) && matches(s))
        })
        .or_else(|| self.scenes.iter().find(|s| s.rooms.is_empty() && matches(s)))
        .map(|s| s.id)
    }

    /// Keep a scene, replacing one of the same name in the same room.
    ///
    /// Replacing rather than adding a second: "save this as Relax" said twice in one room is
    /// somebody adjusting the lamp and saving again, not asking for two scenes with one name.
    pub fn put_scene(&mut self, title: &str, rooms: Vec<RoomId>, steps: Vec<SceneStep>) -> SceneId {
        let key = title.trim().to_lowercase().replace(' ', "_");
        // Matched on the name and the rooms together. "Relax" in the kitchen and "Relax" in the
        // bedroom are two scenes; saving over the kitchen one twice is one.
        if let Some(existing) = self
            .scenes
            .iter_mut()
            .find(|s| s.rooms == rooms && s.key == key)
        {
            existing.title = title.trim().to_string();
            existing.steps = steps;
            return existing.id;
        }
        let id = self.next_scene_id();
        self.scenes.push(Scene {
            id,
            key,
            title: title.trim().to_string(),
            rooms,
            steps,
        });
        id
    }

    pub fn remove_scene(&mut self, id: SceneId) -> bool {
        let before = self.scenes.len();
        self.scenes.retain(|s| s.id != id);
        self.scenes.len() != before
    }
}

/// Whether a state key is one core works out for itself rather than one a device reported.
///
/// `on` is `truthy_of = "level"`, so a light at 40% has both. Capturing it would put `on` in a
/// scene beside `set_level{40}`, and the two would race on the way back out — which is exactly
/// the class of bug the derived-key rule exists to prevent in the first place.
pub fn derived(proxy: &driver_sdk::proxy::Proxy, key: &str) -> bool {
    proxy
        .state
        .get(key)
        .is_some_and(|f| f.truthy_of.is_some() || f.one_of.is_some())
}

/// What one binding is doing now, as the commands that would put it back.
///
/// Read off the contract rather than a table of device classes, and the rule is one sentence: a
/// command belongs in a scene when every argument it needs is something the device is currently
/// reporting. `set_level` needs `level` and a light reports `level`, so it is in. `ramp_start`
/// needs a direction, which is not a thing a light *is*, so it is out — and stays out on hardware
/// nobody has written yet, which a hand-kept list would not.
///
/// Commands taking no arguments are skipped, and that exclusion is doing more work than it looks.
/// `on`, `off` and `toggle` need nothing, so "every argument satisfied" is trivially true of all
/// three at once — a captured scene would say turn on, turn off and toggle, in whatever order the
/// contract happened to list them. What a scene wants is the commands that carry a *value*.
pub fn capture_binding(
    contract: &driver_sdk::proxy::Resolved,
    proxy: &driver_sdk::proxy::Proxy,
    state: &Args,
) -> Vec<(String, Args)> {
    let mut out = Vec::new();
    for command in &contract.commands {
        let Some(signature) = proxy.commands.get(command) else {
            continue;
        };
        if signature.params.is_empty() {
            continue;
        }
        let mut args = Args::new();
        let mut complete = true;
        for (name, param) in &signature.params {
            match state.get(name) {
                Some(value) if !derived(proxy, name) => {
                    args.insert(name.clone(), value.clone());
                }
                // An optional argument the device is not reporting is simply left out; a required
                // one missing means this command is not something we can say about it right now.
                _ if param.optional => {}
                _ => {
                    complete = false;
                    break;
                }
            }
        }
        if complete && !args.is_empty() {
            out.push((command.clone(), args));
        }
    }

    // Nothing carried a value, and the thing might still be on. A non-dimming light and a plain
    // switch are exactly this: their whole state is a boolean, and the only way to say it is a
    // command that takes no arguments — which the rule above had to exclude, or every scene would
    // have said turn on, turn off and toggle at once.
    //
    // "Downlights off" is a real part of an evening, so the exclusion cannot be the last word.
    // `on`/`off` is a naming convention rather than something the contract states, and it is the
    // one convention every switched contract in the set keeps; a device that names its two
    // positions something else contributes nothing here rather than being guessed at.
    if out.is_empty()
        && contract.supports("on")
        && contract.supports("off")
        && let Some(on) = state.get("on").and_then(Value::as_bool)
    {
        out.push(((if on { "on" } else { "off" }).to_string(), Args::new()));
    }
    out
}

/// Whether a value is worth keeping in a scene at all.
///
/// A binding reporting nothing has nothing to save. Kept separate so the caller reads plainly.
pub fn worth_capturing(state: Option<&Args>) -> bool {
    state.is_some_and(|s| !s.is_empty())
}

/// The scene list a room shows, and what the assistant is told about it.
pub fn titles(project: &Project, room: RoomId) -> Vec<String> {
    project.scenes_in(room).map(|s| s.title.clone()).collect()
}

/// A scene as the API and the UI see it.
pub fn to_json(scene: &Scene) -> Value {
    serde_json::json!({
        "id": scene.id,
        "key": scene.key,
        "title": scene.title,
        "rooms": scene.rooms,
        "steps": scene.steps.iter().map(|s| serde_json::json!({
            "binding": s.binding,
            "command": s.command,
            "args": s.args,
        })).collect::<Vec<_>>(),
    })
}
