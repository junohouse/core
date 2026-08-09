import { CalendarClock, Sunset } from "lucide-react";
import type { Project } from "../../api";
import type { Trigger } from "../../lib/doc";
import { allBindings } from "../../lib/project";
import { defaultKey, typeOf } from "./bindings";
import { DeviceTree } from "./DeviceTree";

/** Step one: what sets this rule off. Everything the house can report, in one place, because
 *  choosing the trigger is the decision the whole rule hangs from. */
export function TriggerPicker({ project, onPick, onCancel }: {
  project: Project; onPick: (t: Trigger) => void; onCancel: () => void;
}) {
  const bindings = allBindings(project);
  const bindingOf = (id: number) => bindings.find((b) => b.id === id);

  function pick(payload: string) {
    const [what, rawId, name] = payload.split(":");
    if (what === "schedule") return onPick({ kind: "time", at: "07:00" });
    if (what === "sun") return onPick({ kind: "sun", event: "sunset", offset: 0 });
    const b = bindingOf(Number(rawId));
    if (!b) return;
    if (what === "event") return onPick({ kind: "event", binding: b.id, name });
    const key = name || defaultKey(b);
    return onPick({
      kind: "state", binding: b.id, key,
      to: typeOf(b, key) === "bool" ? true : undefined,
    });
  }

  return (
    <>
      <div className="row between">
        <h1>What starts this rule?</h1>
        <button className="act" onClick={onCancel}>Cancel</button>
      </div>

      <div style={{ maxWidth: 620, marginTop: 14 }}>
        <div className="tw" style={{ marginBottom: 14 }}>
          <div className="tw-row" onClick={() => pick("schedule")} style={{ padding: "7px 0" }}>
            <span className="tw-tw" />
            <span className="tw-ic"><CalendarClock size={13} strokeWidth={1.8} /></span>
            <span className="tw-label">A time of day</span>
            <span className="tw-meta">schedule</span>
          </div>
          {/* Offered beside the clock, not buried behind it. Nearly every rule somebody means
              to write about the evening is really about dusk, and dusk is not a time. */}
          <div className="tw-row" onClick={() => pick("sun")} style={{ padding: "7px 0" }}>
            <span className="tw-tw" />
            <span className="tw-ic"><Sunset size={13} strokeWidth={1.8} /></span>
            <span className="tw-label">Sunset or sunrise</span>
            <span className="tw-meta">moves through the year</span>
          </div>
        </div>

        {/* Only what the house can report — a command is not something that happens to you. */}
        <DeviceTree project={project} reportsOnly onPick={pick} />
      </div>
    </>
  );
}
