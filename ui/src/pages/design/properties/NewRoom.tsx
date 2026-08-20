import { useState } from "react";
import { ROOM_ICONS, roomIcon } from "../../../components/icons";
import { Tip } from "../../../components/Dialogs";

/** Naming a room, and choosing its icon if the name does not settle it.
 *
 *  Its own dialog rather than the plain text prompt, because the icon is worth choosing while
 *  the name is being typed — the picker follows what you type until you disagree with it, and
 *  most of the time you never will.
 */
export function NewRoom({ onAdd, onClose }: {
  onAdd: (title: string, icon: string) => void; onClose: () => void;
}) {
  const [title, setTitle] = useState("");
  const [icon, setIcon] = useState("");

  return (
    // No dismiss-on-scrim: a half-typed room lost to a stray click beside the dialog is the
    // same annoyance as a half-finished pairing.
    <div className="scrim">
      <div className="modal" style={{ width: "min(460px, 100%)" }}
           role="dialog" aria-modal="true" aria-label="New room">
        <div className="modal-head">
          <h2>New room</h2>
          <button aria-label="Close" onClick={onClose}>✕</button>
        </div>
        <form className="wiz" onSubmit={(e) => { e.preventDefault(); if (title.trim()) onAdd(title.trim(), icon); }}>
          <div className="field">
            <label htmlFor="room-name">Name</label>
            <input id="room-name" autoFocus value={title} placeholder="Kitchen"
                   style={{ width: "100%" }}
                   onChange={(e) => setTitle(e.target.value)} />
          </div>
          <div className="field">
            <label>Or pick one</label>
            {/* The rooms most houses have, named. Typing still infers the icon — this is for
                the far more common case where somebody is adding the kitchen and would rather
                press "Kitchen" than type it and hope the guess lands. */}
            <div className="roomkinds">
              {SAMPLES.map(({ name }) => {
                const Icon = roomIcon(name);
                return (
                  <button type="button" key={name} className={title === name ? "on" : ""}
                          aria-pressed={title === name}
                          // Name and icon in one press. The icon is left to inference rather
                          // than pinned, so renaming "Kitchen" to "Back Kitchen" keeps it.
                          onClick={() => { setTitle(name); setIcon(""); }}>
                    <Icon size={15} strokeWidth={1.8} />
                    <span>{name}</span>
                  </button>
                );
              })}
            </div>
          </div>
          <div className="field">
            <label>Icon</label>
            <IconPicker title={title} icon={icon} onPick={setIcon} />
          </div>
          <div className="wiz-foot">
            <button type="button" className="act" onClick={onClose}>Cancel</button>
            <button type="submit" className="act primary" disabled={!title.trim()}>Add</button>
          </div>
        </form>
      </div>
    </div>
  );
}

/** The rooms a house usually has, in the order somebody would walk them.
 *
 *  Deliberately not every entry in `ROOM_ICONS`: this is a shortcut for the common ones, not a
 *  taxonomy to choose from. Anything else is typed, and the icon follows the name.
 */
const SAMPLES = [
  { name: "Kitchen" }, { name: "Dining Room" }, { name: "Living Room" }, { name: "Bedroom" },
  { name: "Bathroom" }, { name: "Office" }, { name: "Media Room" }, { name: "Games Room" },
  { name: "Gym" }, { name: "Laundry" }, { name: "Garage" }, { name: "Hallway" },
  { name: "Outside" },
];

/** The icons a room can be given, with the one its name implies marked.
 *
 *  Picking is the exception, not the rule: a room called Kitchen already draws a chef's hat,
 *  and the picker exists for the one called Zone 3 — or the study somebody uses as a nursery.
 */
export function IconPicker({ title, icon, onPick }: {
  title: string; icon: string; onPick: (icon: string) => void;
}) {
  const inferred = roomIcon(title);
  return (
    <div className="iconpick">
      {Object.entries(ROOM_ICONS).map(([name, Icon]) => {
        const on = icon ? icon === name : ROOM_ICONS[name] === inferred;
        return (
          <Tip key={name} text={icon || name !== "plain" ? name : "no icon"}>
            <button type="button" className={on ? "on" : ""} aria-pressed={on}
                    aria-label={name}
                    // Picking the one it already guessed clears the choice rather than
                    // freezing it: the room should keep following its name unless somebody
                    // means to override it.
                    onClick={() => onPick(on && icon ? "" : name)}>
              <Icon size={15} strokeWidth={1.8} />
            </button>
          </Tip>
        );
      })}
    </div>
  );
}
