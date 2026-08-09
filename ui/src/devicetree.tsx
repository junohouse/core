import { useMemo, useState } from "react";
import { classIcon } from "./composer";
import { RoomIcon } from "./roomicons";
import type { Device, Project } from "./api";

/** The house as a list of rooms and what is in them — the shape the system tree already has,
 *  without the editing.
 *
 *  Shared on purpose. The tree on the left owns dragging, multi-selection, context menus and
 *  removal; every *other* place that has to say "which device do you mean" wants the same
 *  picture and none of that. Two hand-built trees would drift in ordering, in what counts as a
 *  bridge, and in what an unplaced device looks like — and the answer to "where is that
 *  device" must not depend on which pane is asking.
 */
export function DeviceTree({ project, hide, pick, drag, filter }: {
  project: Project;
  /** Devices to leave out — usually the ones already on the canvas. */
  hide?: Set<number>;
  pick?: (device: Device) => void;
  /** Rows are draggable with the same payload the system tree uses, so a drop target does not
   *  have to care which tree it came from. */
  drag?: (device: Device) => string;
  /** Free text, matched against the device and its room. */
  filter?: string;
}) {
  const needle = (filter ?? "").trim().toLowerCase();

  const groups = useMemo(() => {
    const roomOf = (d: Device) =>
      project.rooms.find((r) => d.bindings.some((b) => r.bindings.includes(b.id)));

    const rows = project.devices
      .filter((d) => !hide?.has(d.id))
      .filter((d) => !needle
        || `${d.name} ${roomOf(d)?.title ?? ""}`.toLowerCase().includes(needle));

    // Rooms in the order the project has them, then whatever belongs to no room — the bridges
    // and rack gear, which is exactly what most of these lines end up joined to.
    const byRoom = project.rooms
      .map((r) => ({ title: r.title, icon: r.icon, rows: rows.filter((d) => roomOf(d) === r) }))
      .filter((g) => g.rows.length > 0);
    const loose = rows.filter((d) => !roomOf(d));
    return loose.length ? [...byRoom, { title: "No room", icon: "", rows: loose }] : byRoom;
  }, [project, hide, needle]);

  if (groups.length === 0) return <p className="hint" style={{ padding: "8px 0" }}>Nothing.</p>;

  return (
    <div className="dtree">
      {groups.map((g) => (
        <div key={g.title}>
          <div className="dtree-room">
            <RoomIcon title={g.title} icon={g.icon} size={12} />
            <span>{g.title}</span>
            <i>{g.rows.length}</i>
          </div>
          {g.rows.map((d) => (
            <button key={d.id} className="dtree-row" type="button"
                    draggable={!!drag}
                    onDragStart={drag
                      ? (e) => {
                          e.dataTransfer.setData("text/plain", drag(d));
                          e.dataTransfer.effectAllowed = "copy";
                        }
                      : undefined}
                    onClick={() => pick?.(d)}>
              {classIcon(d.bindings[0]?.kind ?? "", 13)}
              <span>{d.name}</span>
              <i>{d.bindings[0]?.kind ?? ""}</i>
            </button>
          ))}
        </div>
      ))}
    </div>
  );
}

/** The tree in a popover, for "add one of these". Its own component because the search box and
 *  the empty state belong with it wherever it is used. */
export function DevicePicker({ project, hide, onPick, onPickRoom, onClose, title }: {
  project: Project;
  hide?: Set<number>;
  onPick: (device: Device) => void;
  /** Rooms are things a line can drive too — "everything off", a scene — so they are pickable
   *  here as well. Absent where a room would be meaningless. */
  onPickRoom?: (room: number) => void;
  onClose: () => void;
  title: string;
}) {
  const [q, setQ] = useState("");
  const needle = q.trim().toLowerCase();
  const rooms = onPickRoom
    ? project.rooms.filter((r) => !needle || r.title.toLowerCase().includes(needle))
    : [];

  return (
    <div className="scrim" onMouseDown={onClose}>
      <div className="modal" style={{ width: "min(420px, 100%)" }}
           onMouseDown={(e) => e.stopPropagation()}
           role="dialog" aria-modal="true" aria-label={title}>
        <div className="modal-head">
          <h2>{title}</h2>
          <button aria-label="Close" onClick={onClose}>✕</button>
        </div>
        <div className="wiz">
          <input autoFocus placeholder="Search devices" value={q} style={{ width: "100%" }}
                 onChange={(e) => setQ(e.target.value)} />
          <div className="dtree-scroll">
            {rooms.length > 0 && (
              <>
                <div className="dtree-room"><span>Rooms</span><i>{rooms.length}</i></div>
                {rooms.map((r) => (
                  <button key={r.id} className="dtree-row" type="button"
                          onClick={() => { onPickRoom?.(r.id); onClose(); }}>
                    <RoomIcon title={r.title} icon={r.icon} size={13} />
                    <span>{r.title}</span>
                    <i>room</i>
                  </button>
                ))}
              </>
            )}
            <DeviceTree project={project} hide={hide} filter={q}
                        pick={(d) => { onPick(d); onClose(); }} />
          </div>
          <div className="wiz-foot">
            <button className="act" onClick={onClose}>Close</button>
          </div>
        </div>
      </div>
    </div>
  );
}
