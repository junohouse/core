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
use crate::driver::DeviceId;
use crate::house::project::{BindingId, Project, RoomId};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

pub type SceneId = u32;

/// Whether Juno owns the scene document and may publish changes to it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SceneAuthority {
    #[default]
    Juno,
    /// Imported from a provider. Core keeps a static preview, but the provider resource remains
    /// read-only and is recalled by id.
    Borrowed,
}

/// Provider identity retained for an imported, read-only scene.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BorrowedScene {
    pub controller: DeviceId,
    pub resource: String,
    #[serde(default)]
    pub dynamic_palette: bool,
}

/// One CIE xy color in a controller-run dynamic palette.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ScenePaletteColor {
    pub x: f64,
    pub y: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brightness: Option<f64>,
}

/// A native effect for the light owning `binding`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SceneEffect {
    pub binding: BindingId,
    pub effect: String,
}

/// Behavior delegated to the bridge/lights. Core never animates this with repeated commands.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SceneAnimation {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub palette: Vec<ScenePaletteColor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed: Option<f64>,
    #[serde(default)]
    pub auto_dynamic: bool,
    #[serde(default)]
    pub effects: Vec<SceneEffect>,
}

/// One device, told one thing.
///
/// # Two rules for anything composing these by hand
///
/// A capture obeys both by construction; a drawing board where somebody sets each fixture has to
/// be told, and the place to write it down is here rather than in the one screen that happens to
/// exist today.
///
/// **Never an `on` step beside a `set_level` step for the same binding.** `on` is `truthy_of =
/// "level"`, so a light at 40% has both, and [`capture_binding`] leaves the derived one out on
/// purpose — see [`derived`]. Two steps deciding one thing race on the way back out, and which
/// wins depends on the order the list happens to be in. A fixture given a level emits `set_level`
/// alone.
///
/// **A fixture explicitly off emits `off` alone.** Not `set_level{0}`, which asks the contract
/// whether zero is off or the dimmest on and gets a different answer per device, and not `off`
/// with a level beside it, which is the first rule again.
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
    /// Existing project files predate this field and are Juno-owned by definition.
    #[serde(default)]
    pub authority: SceneAuthority,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub borrowed: Option<BorrowedScene>,
    #[serde(default)]
    pub animation: SceneAnimation,
}

/// One Core scene split into the controller-sized pieces a bridge adapter can eventually
/// publish natively.
///
/// This is intentionally a plan, not a second stored scene format. Core remains authoritative;
/// a future Hue, Lutron, or other adapter can consume its own target and return the provider's
/// scene id without the editor having to know any vendor vocabulary. Until then activation keeps
/// using the ordinary Core commands and building this value performs no device I/O.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SceneDeploymentPlan {
    pub scene: SceneId,
    pub title: String,
    pub write_mode: &'static str,
    pub targets: Vec<SceneDeploymentTarget>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SceneDeploymentTarget {
    /// The bridge/coordinator, or the device itself for a directly connected light.
    pub controller: DeviceId,
    pub controller_name: String,
    pub driver_id: String,
    /// `bridge_scene` may eventually be stored by an adapter. `device_commands` remains a Core
    /// fan-out because there is no parent controller on which to keep a native scene.
    pub strategy: &'static str,
    pub steps: Vec<TranslatedSceneStep>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TranslatedSceneStep {
    pub binding: BindingId,
    pub device: DeviceId,
    pub local: u32,
    pub command: String,
    pub args: Args,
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
        let matches =
            |s: &&Scene| s.title.to_lowercase() == wanted || s.key.to_lowercase() == wanted;
        // One naming this room wins a tie. Within the same scope, a Juno-owned scene wins over a
        // borrowed provider scene of the same spoken name. That is the portable override path:
        // adjusting a Hue/Lutron/etc. scene creates a Core scene without mutating the provider,
        // and subsequent spoken activation must recall the adjusted local version.
        room.and_then(|r| {
            self.scenes
                .iter()
                .find(|s| {
                    s.rooms.contains(&r) && matches(s) && s.authority == SceneAuthority::Juno
                })
                .or_else(|| self.scenes.iter().find(|s| s.rooms.contains(&r) && matches(s)))
        })
        .or_else(|| {
            self.scenes
                .iter()
                .find(|s| {
                    s.rooms.is_empty() && matches(s) && s.authority == SceneAuthority::Juno
                })
                .or_else(|| self.scenes.iter().find(|s| s.rooms.is_empty() && matches(s)))
        })
        .map(|s| s.id)
    }

    /// Keep a scene, replacing one of the same name over any of the same rooms.
    ///
    /// Replacing rather than adding a second: "save this as Relax" said twice in one room is
    /// somebody adjusting the lamp and saving again, not asking for two scenes with one name.
    pub fn put_scene(
        &mut self,
        title: &str,
        mut rooms: Vec<RoomId>,
        steps: Vec<SceneStep>,
    ) -> SceneId {
        // Ordered and deduplicated here rather than at each caller, because the three callers
        // build this list three different ways: a capture takes it from open-space order, an
        // adopted import takes it from whatever a foreign file listed, and a drawing board takes
        // it from the order somebody clicked the rooms. It is one list however it was arrived at,
        // and what gets stored should not record which route it came by. Sorting one caller would
        // only move the disagreement to the other two.
        rooms.sort_unstable();
        rooms.dedup();
        let key = title.trim().to_lowercase().replace(' ', "_");
        // Matched on the name and an *overlap* in the rooms, not on the exact list. "Relax" in
        // the kitchen and "Relax" in the bedroom are two scenes and stay two. But "Evening" over
        // the kitchen and "Evening" over the kitchen and the living room are one scene somebody
        // widened, and exact equality leaves the house holding both: `scenes_in` offers each of
        // them in the kitchen and `scene_named` picks between them by array position, so which
        // one a keypad reaches is which one happens to be earlier in the file.
        //
        // Nobody types that room list. A capture derives it from the open space and the drawing
        // board derives it from which fixtures were touched, so adding one more bulb to a
        // composition and saving the same name again is the ordinary way to arrive at a second
        // set — the sort above settles the order of a list, and only this settles its membership.
        //
        // The whole set is then replaced by the incoming one, which is also what brings a scene
        // stored before the sort existed (`open_space_of` answers in plan order, so an open-plan
        // capture stored [2, 1]) into the settled order rather than leaving it unmatchable.
        if let Some(existing) = self.scenes.iter_mut().find(|s| {
            s.authority == SceneAuthority::Juno
                && s.key == key
                && (s.rooms == rooms || s.rooms.iter().any(|r| rooms.contains(r)))
        }) {
            existing.title = title.trim().to_string();
            existing.rooms = rooms;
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
            authority: SceneAuthority::Juno,
            borrowed: None,
            animation: SceneAnimation::default(),
        });
        id
    }

    /// Import a provider scene without ever granting Core authority to modify it.
    pub fn put_borrowed_scene(
        &mut self,
        title: &str,
        mut rooms: Vec<RoomId>,
        steps: Vec<SceneStep>,
        borrowed: BorrowedScene,
    ) -> SceneId {
        rooms.sort_unstable();
        rooms.dedup();
        if let Some(existing) = self.scenes.iter_mut().find(|scene| {
            scene.authority == SceneAuthority::Borrowed
                && scene.borrowed.as_ref().is_some_and(|source| {
                    source.controller == borrowed.controller && source.resource == borrowed.resource
                })
        }) {
            existing.title = title.trim().to_string();
            existing.rooms = rooms;
            existing.steps = steps;
            existing.borrowed = Some(borrowed);
            return existing.id;
        }
        let id = self.next_scene_id();
        let resource_suffix: String = borrowed.resource.chars().take(8).collect();
        self.scenes.push(Scene {
            id,
            key: format!("{}_hue_{}", scene_key(title), resource_suffix),
            title: title.trim().to_string(),
            rooms,
            steps,
            authority: SceneAuthority::Borrowed,
            borrowed: Some(borrowed),
            animation: SceneAnimation::default(),
        });
        id
    }

    /// Edit one exact scene while preserving the id used by keypads and automations.
    ///
    /// `put_scene` is deliberately fuzzy because capture has no id and saving "Relax" again is
    /// naturally an update. An editor *does* have an id. Using it prevents a rename from leaving
    /// the old scene behind, and refusing a collision prevents two indistinguishable scene names
    /// from being offered in the same room.
    pub fn update_scene(
        &mut self,
        id: SceneId,
        title: &str,
        mut rooms: Vec<RoomId>,
        steps: Vec<SceneStep>,
    ) -> Result<SceneId, String> {
        rooms.sort_unstable();
        rooms.dedup();
        let key = scene_key(title);
        if self.scenes.iter().any(|scene| {
            scene.id != id
                && scene.key == key
                && (scene.rooms == rooms || scene.rooms.iter().any(|room| rooms.contains(room)))
        }) {
            return Err(format!(
                "another `{}` scene already covers one of those rooms",
                title.trim()
            ));
        }
        let Some(scene) = self.scenes.iter_mut().find(|scene| scene.id == id) else {
            return Err(format!("no scene {id}"));
        };
        if scene.authority == SceneAuthority::Borrowed {
            return Err("borrowed provider scenes are read-only in Juno".into());
        }
        scene.key = key;
        scene.title = title.trim().to_string();
        scene.rooms = rooms;
        scene.steps = steps;
        Ok(id)
    }

    /// Compile a vendor-neutral scene into one target per physical controller.
    ///
    /// No adapter is called here. That separation is the safety boundary requested for the
    /// first implementation: scenes can be designed, simulated and activated from Core today,
    /// while a later push endpoint can explicitly hand each target to Hue/Lutron/etc. without
    /// changing the persisted document or accidentally writing a bridge during an edit.
    pub fn scene_deployment(&self, scene: &Scene) -> SceneDeploymentPlan {
        let mut groups: BTreeMap<DeviceId, SceneDeploymentTarget> = BTreeMap::new();
        for step in &scene.steps {
            let Some(binding) = self.binding(step.binding) else {
                continue;
            };
            let Some(device) = self.device(binding.device) else {
                continue;
            };
            let controller = self.scene_controller(device.id);
            let Some(root) = self.device(controller) else {
                continue;
            };
            let driver_id = root
                .simulation
                .as_ref()
                .map(|simulation| simulation.source_driver.clone())
                .unwrap_or_else(|| root.driver_id.clone());
            let target = groups
                .entry(controller)
                .or_insert_with(|| SceneDeploymentTarget {
                    controller,
                    controller_name: root.name.clone(),
                    driver_id,
                    strategy: if controller == device.id {
                        "device_commands"
                    } else {
                        "bridge_scene"
                    },
                    steps: Vec::new(),
                });
            target.steps.push(TranslatedSceneStep {
                binding: binding.id,
                device: device.id,
                local: binding.local,
                command: step.command.clone(),
                args: step.args.clone(),
            });
        }
        SceneDeploymentPlan {
            scene: scene.id,
            title: scene.title.clone(),
            write_mode: match scene.authority {
                SceneAuthority::Borrowed => "borrowed_read_only",
                SceneAuthority::Juno if scene.animation.enabled => "explicit_native",
                SceneAuthority::Juno => "plan_only",
            },
            targets: groups.into_values().collect(),
        }
    }

    pub(crate) fn scene_controller(&self, device: DeviceId) -> DeviceId {
        let mut current = device;
        // A corrupt parent cycle must not turn opening the scene editor into an infinite loop.
        for _ in 0..self.devices.len() {
            match self.device(current).and_then(|candidate| candidate.parent) {
                Some(parent) if parent != current => current = parent,
                _ => break,
            }
        }
        current
    }

    pub fn remove_scene(&mut self, id: SceneId) -> Result<bool, String> {
        if self
            .scene(id)
            .is_some_and(|scene| scene.authority == SceneAuthority::Borrowed)
        {
            return Err("borrowed provider scenes cannot be deleted from Juno".into());
        }
        let before = self.scenes.len();
        self.scenes.retain(|s| s.id != id);
        Ok(self.scenes.len() != before)
    }
}

fn scene_key(title: &str) -> String {
    title.trim().to_lowercase().replace(' ', "_")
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
        "authority": scene.authority,
        "borrowed": scene.borrowed,
        "animation": scene.animation,
        "steps": scene.steps.iter().map(|s| serde_json::json!({
            "binding": s.binding,
            "command": s.command,
            "args": s.args,
        })).collect::<Vec<_>>(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_local_adjustment_overrides_a_same_named_provider_scene() {
        let mut project = Project::default();
        let borrowed = project.put_borrowed_scene(
            "Tabletop",
            vec![7],
            Vec::new(),
            BorrowedScene {
                controller: 11,
                resource: "provider-scene".into(),
                dynamic_palette: false,
            },
        );
        let local = project.put_scene("Tabletop", vec![7], Vec::new());

        assert_ne!(borrowed, local);
        assert_eq!(project.scene_named(Some(7), "Tabletop"), Some(local));
        assert_eq!(project.scene(local).unwrap().authority, SceneAuthority::Juno);
        assert_eq!(project.scene(borrowed).unwrap().authority, SceneAuthority::Borrowed);
    }
}
