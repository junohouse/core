import { useMemo, useState } from "react";
import * as Dialog from "@radix-ui/react-dialog";
import type { Binding, Device, Project } from "../api";
import { classIcon } from "./icons";
import { titled } from "./Tabs";
import { roomOf } from "../lib/project";

/** "media_player" read out loud, matching how everything else in this picker is said. */
const kindTitle = (kind: string) => titled(kind.replace(/_/g, " "));

/** What one row says.
 *
 *  A device with one binding is one row and says the device's name: "Ceiling Light", not
 *  "Ceiling Light · Ceiling Light". With several, the binding is the thing being picked and has
 *  to say which — except where it already does. A multi-proxy device names its bindings
 *  `{device} {proxy}` at adoption, so prefixing again gave `Navigator 45AA · Navigator 45AA
 *  Screen`, which is the device's name three times in a row nobody can read. */
function bindingLabel(device: Device, binding: Binding): string {
  if (device.bindings.length === 1 || binding.name === device.name) return device.name;
  return binding.name.startsWith(device.name)
    ? binding.name
    : `${device.name} · ${binding.name}`;
}

/**
 * Pick a binding out of the house, from the tree somebody already knows.
 *
 * A `<select>` was doing this: one line of every option's name, flattened, with no room headings,
 * no icons and no way to tell a television from the player inside it. That is fine for a choice
 * between two things and wrong for a choice made out of a house — and the house is already drawn
 * as a tree three feet to the left, which is the shape people navigate it in.
 *
 * # Built to be used everywhere
 *
 * The filter is what makes this general. `kinds` is a list of proxy types, and everything that is
 * not one of them is gone — not greyed, gone, because a picker that offers what it will refuse is
 * a question with wrong answers in it. Everything else follows from the project: rooms in their
 * own order, devices in theirs, and a device's bindings only where it has more than one, because
 * a light with a single binding is one row and not two.
 *
 * So a caller says what shape of thing it wants and gets a picker for it:
 *
 * ```tsx
 * <DevicePicker project={project} kinds={["tv", "navigator", "media_player"]}
 *               value={room.video_sink} onPick={(binding) => save({ video_sink: binding })} />
 * ```
 *
 * `null` is offered when `clearable` — "work it out", "none", whichever the caller calls it — and
 * is a real answer rather than the absence of one: a room with no stated sink is inferred, and
 * that is different from a room with the wrong one.
 */
export function DevicePicker({
  project, kinds, value, onPick, label, clearable, clearLabel = "Work it out", disabled, only,
}: {
  project: Project;
  /** Proxy types worth offering. Empty offers everything, which is almost never what is wanted. */
  kinds: readonly string[];
  /** A second filter for the things a kind alone cannot express — a room's sink has to be *in*
   *  that room, because a signal has no way of completing a route to somewhere else. Applied
   *  after `kinds`, so a caller writes the narrow half and not the whole rule. */
  only?: (binding: Binding, device: Device) => boolean;
  /** The binding chosen now, or null. */
  value: number | null;
  onPick: (binding: number | null) => void;
  /** What the button says when nothing is chosen. */
  label?: string;
  clearable?: boolean;
  clearLabel?: string;
  disabled?: boolean;
}) {
  const [open, setOpen] = useState(false);
  const [q, setQ] = useState("");
  // Which row arrow keys are on, into the flat list built below — reset whenever the list
  // itself changes shape, so a stale index from a wider search doesn't land on the wrong row.
  const [focus, setFocus] = useState(0);

  // Every binding worth offering, with the device and room it belongs to. Built once per open
  // rather than per row: a house with four hundred bindings is a list a filter runs over, not a
  // lookup done four hundred times.
  const rows = useMemo(() => {
    const wanted = (kind: string) => kinds.length === 0 || kinds.includes(kind);
    return project.devices.flatMap((device) =>
      device.bindings.filter((b) => wanted(b.kind) && (!only || only(b, device))).map((binding) => ({
        binding,
        device,
        room: roomOf(project, device)?.title ?? null,
        name: bindingLabel(device, binding),
      })),
    );
  }, [project, kinds, only]);

  const needle = q.trim().toLowerCase();
  const shown = needle
    ? rows.filter((r) =>
      `${r.name} ${r.room ?? ""} ${r.binding.kind}`.toLowerCase().includes(needle))
    : rows;

  // Rooms in the project's own order, then whatever is in none — the same order the system tree
  // walks, so the two read as one house rather than as two lists of the same devices.
  const grouped = [
    ...project.rooms.map((r) => ({ room: r.title, rows: shown.filter((x) => x.room === r.title) })),
    { room: "Not in a room", rows: shown.filter((x) => x.room === null) },
  ].filter((g) => g.rows.length > 0);

  const chosen = rows.find((r) => r.binding.id === value);

  // Arrow keys move over this, Enter picks whatever it lands on — the same flattening the
  // room headings already do, plus the clear row at the front when there is one. Built fresh
  // each render rather than memoized: a house big enough for this to matter is a house big
  // enough that `rows` above already recomputed too.
  const flat = [...(clearable ? [null] : []), ...grouped.flatMap((g) => g.rows)];
  const focusedIndex = Math.min(focus, Math.max(flat.length - 1, 0));
  const isFocused = (entry: (typeof flat)[number]) => flat[focusedIndex] === entry;

  const pick = (entry: (typeof flat)[number]) => {
    onPick(entry ? entry.binding.id : null);
    setOpen(false);
  };

  return (
    <Dialog.Root open={open} onOpenChange={setOpen}>
      <Dialog.Trigger asChild>
        <button className="act picker-value" disabled={disabled}>
          {chosen
            ? <>{classIcon(chosen.binding.kind, 13)} {chosen.name}</>
            : <span className="dim">{label ?? clearLabel}</span>}
        </button>
      </Dialog.Trigger>
      <Dialog.Portal>
        <Dialog.Overlay className="dlg-overlay" />
        <Dialog.Content className="dlg picker" onOpenAutoFocus={(e) => {
          // The search box, not the first row: a house with forty devices is faster to type at
          // than to scroll, and a picker that opens focused on a row moves the selection when
          // somebody starts typing.
          e.preventDefault();
          (e.currentTarget as HTMLElement).querySelector("input")?.focus();
          setFocus(0);
        }}>
          <Dialog.Title className="dlg-title">{label ?? "Choose a device"}</Dialog.Title>
          <input className="picker-search" type="search" value={q} spellCheck={false}
                 placeholder="Search devices…"
                 onChange={(e) => { setQ(e.target.value); setFocus(0); }}
                 onKeyDown={(e) => {
                   if (e.key === "ArrowDown") {
                     e.preventDefault();
                     setFocus((f) => Math.min(f + 1, flat.length - 1));
                   } else if (e.key === "ArrowUp") {
                     e.preventDefault();
                     setFocus((f) => Math.max(f - 1, 0));
                   } else if (e.key === "Enter" && flat.length > 0) {
                     e.preventDefault();
                     pick(flat[focusedIndex]);
                   }
                 }} />

          <div className="picker-list">
            {clearable && (
              <button className={`picker-row${value === null ? " on" : ""}${isFocused(null) ? " focused" : ""}`}
                      ref={(el) => { if (isFocused(null)) el?.scrollIntoView({ block: "nearest" }); }}
                      onClick={() => pick(null)}>
                <span className="picker-name dim">{clearLabel}</span>
              </button>
            )}
            {grouped.map((g) => (
              <div key={g.room}>
                <div className="picker-room">{g.room}</div>
                {g.rows.map((r) => (
                  <button key={r.binding.id}
                          className={`picker-row${r.binding.id === value ? " on" : ""}${isFocused(r) ? " focused" : ""}`}
                          ref={(el) => { if (isFocused(r)) el?.scrollIntoView({ block: "nearest" }); }}
                          onClick={() => pick(r)}>
                    <span className="picker-ic">{classIcon(r.binding.kind, 13)}</span>
                    <span className="picker-name">{r.name}</span>
                    {/* What it is, and what it last said, together — the kind is why it is in
                        this list at all, and the state is how somebody tells two identical
                        televisions apart without walking into the room. */}
                    <span className="picker-meta">
                      {kindTitle(r.binding.kind)}{r.binding.state ? ` · ${r.binding.state}` : ""}
                    </span>
                  </button>
                ))}
              </div>
            ))}
            {grouped.length === 0 && (
              <p className="empty">
                {needle
                  ? `Nothing matching “${q}”.`
                  : `Nothing here is a ${kinds.join(" or a ")}.`}
              </p>
            )}
          </div>
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  );
}
