/** What a gesture on the canvas writes back.
 *
 *  Drawing a line, cutting one, dropping a gate and finishing one are all edits to the
 *  project, and none of them is about React. Kept out of the canvas component so that what is
 *  left there is state and rendering — and so the rule "cutting the last thing a rule drives
 *  deletes the rule, cutting one of several rewrites it" is written in one place.
 *
 *  Every one of these reports its own failures. The caller only has to say when it is busy.
 */

import type { Connection, Edge, Node } from "@xyflow/react";
import { toast } from "sonner";
import { api, type Command, type Project } from "../../../api";
import type { Gate, Term } from "../../../lib/doc";
import {
  commandsFor, cutLink, newLink, sameSource, sameTarget, sameTerm, saveLink,
  type Link, type Source, type Target,
} from "../../../lib/links";
import type { PendingGate } from "./build";
import { readGateEdge, sourceOfHandle, targetOfHandle } from "./handles";
import { signalEnds, sourceLabel, sourceOf, targetOf, type Socket } from "./sockets";

export type Edits = {
  project: Project;
  /** The button links as they were last read. */
  links: Link[];
  roomCommands: Command[];
  /** Gates drawn but not yet saved — client state, owned by the canvas. */
  setPending: (f: (prev: PendingGate[]) => PendingGate[]) => void;
  /** Read everything back after a write. */
  reload: () => Promise<void>;
};

/** A gate is either still being drawn — client state — or the `condition` of a saved rule.
 *  One place to change either, so a line landing on a gate does not have to know which. */
export async function editGate(ctx: Edits, gateId: string, change: {
  when?: Source; term?: Term; out?: Target; command?: string; op?: Gate["op"];
}) {
  const link = ctx.links.find((l) => `gate:${l.id}` === gateId);
  if (!link) {
    ctx.setPending((prev) => prev.map((p) => p.id !== gateId ? p : {
      ...p,
      op: change.op ?? p.op,
      when: change.when ?? p.when,
      command: change.command ?? p.command,
      terms: change.term && !p.terms.some((t) => sameTerm(t, change.term!))
        ? [...p.terms, change.term] : p.terms,
      outs: change.out && !p.outs.some((t) => sameTarget(t, change.out!))
        ? [...p.outs, change.out] : p.outs,
    }));
    return;
  }
  const gate: Gate = {
    op: change.op ?? link.gate?.op ?? "all",
    terms: change.term && !(link.gate?.terms ?? []).some((t) => sameTerm(t, change.term!))
      ? [...(link.gate?.terms ?? []), change.term] : link.gate?.terms ?? [],
  };
  const targets = change.out && !link.targets.some((t) => sameTarget(t, change.out!))
    ? [...link.targets, change.out] : link.targets;
  try {
    const r = await saveLink({ ...link, gate, targets }, sourceLabel(ctx.project, link.source));
    if (r.error) toast.error(r.error); else await ctx.reload();
  } catch (e) { toast.error(String(e)); }
}

/** A finished gate is a rule. Written the moment it has a trigger, something it drives and
 *  something in it — the three things a condition needs to mean anything.
 *
 *  `at` is where the box currently sits, so the rule it becomes keeps its place. Answers
 *  whether the write went through; a caller that is holding the gate back until it does needs
 *  to know. */
export async function commitGate(
  ctx: Edits, g: PendingGate, at?: { x: number; y: number },
): Promise<boolean> {
  if (!g.when) return false;
  try {
    // Conditions drawn around a line that already exists belong to *that* line, not to a
    // second rule with the same trigger and the same lamp.
    const existing = ctx.links.find((l) => sameSource(l.source, g.when!)
      && l.targets.some((t) => g.outs.some((o) => sameTarget(t, o))));
    const base = existing
      ? { ...existing,
          targets: [...existing.targets,
                    ...g.outs.filter((o) => !existing.targets.some((t) => sameTarget(t, o)))] }
      : { ...newLink(g.when, g.outs[0], commandsFor(ctx.project, [g.outs[0]], ctx.roomCommands)),
          targets: g.outs, ...(g.command ? { command: g.command } : {}) };
    const r = await saveLink({ ...base, gate: { op: g.op, terms: g.terms } },
                             sourceLabel(ctx.project, g.when));
    if (r.error) { toast.error(r.error); return false; }
    // The box keeps the place somebody put it, under the name it has now that it is a rule.
    if (r.automation !== undefined && at) {
      await api.saveLayout({ [`gate:${r.automation}`]: at });
    }
    ctx.setPending((prev) => prev.filter((p) => p.id !== g.id));
    await ctx.reload();
    return true;
  } catch (e) {
    toast.error(String(e));
    return false;
  }
}

/** Every kind of line is drawn the same way, so which one this is comes from the sockets.
 *
 *  Returns the button link it just made, when it made one, so the caller can open it. A cable
 *  and a control binding carry nothing and return nothing — there is no question to ask about
 *  them, which is the difference. */
export async function connect(ctx: Edits, c: Connection): Promise<Link | undefined> {
  if (!c.sourceHandle || !c.targetHandle) return;
  const from = sourceOfHandle(c.sourceHandle);
  // A line into a gate, or out of one: the gate takes it and decides whether that finishes a
  // rule. Nothing is saved until it does — see `commitGate`.
  if (c.targetHandle === "gate-when" && from) {
    // A gate that is already a rule has its trigger; changing it is a different rule.
    if (ctx.links.some((l) => `gate:${l.id}` === c.target)) {
      toast("That gate already has its trigger. Draw a new one to change it.");
      return;
    }
    await editGate(ctx, c.target, { when: from });
    return;
  }
  if (c.targetHandle === "gate-if") {
    if (!from || from.kind !== "state") {
      toast.error("A condition is a state — motion, a contact, a light that is on.");
      return;
    }
    await editGate(ctx, c.target, {
      term: { binding: from.binding, key: from.key, to: from.to },
    });
    return;
  }
  if (c.sourceHandle === "gate-out") {
    const to = targetOfHandle(c.targetHandle);
    if (!to) return;
    await editGate(ctx, c.source, { out: to.target, command: to.command });
    return;
  }

  try {
    let r: { error?: string; automation?: number };
    const to = targetOfHandle(c.targetHandle);
    if (from && to) {
      // A new line toggles, which is what a button does when nobody has said otherwise, and
      // is a guess — so the line is saved and then handed back for its settings to be opened
      // on the spot. Drawing a key onto a lamp is somebody saying "this does something to
      // that"; *what* is the next thing they were going to say, and it used to mean finding
      // the line again and clicking it. A room box says which command it is, so a line into
      // "all lights on" does that rather than whatever the room lists first.
      const fresh = newLink(from, to.target,
                            commandsFor(ctx.project, [to.target], ctx.roomCommands));
      const made = to.command ? { ...fresh, command: to.command } : fresh;
      r = await saveLink(made, sourceLabel(ctx.project, from));
      if (!r.error) {
        await ctx.reload();
        // With the id the save came back with: without one, opening it would write a second
        // rule rather than settle the one just drawn.
        return r.automation === undefined ? undefined : { ...made, id: r.automation };
      }
    } else if (c.sourceHandle.startsWith("port-") && c.targetHandle.startsWith("ctl-")) {
      r = await api.wire(Number(c.target), Number(c.targetHandle.slice(4)),
                         Number(c.sourceHandle.slice(5)));
    } else if (c.sourceHandle.startsWith("sig-out-") && c.targetHandle.startsWith("sig-in-")) {
      r = await api.signalLink({
        from_device: Number(c.source), from_connection: Number(c.sourceHandle.slice(8)),
        to_device: Number(c.target), to_connection: Number(c.targetHandle.slice(7)),
      });
    } else {
      toast.error("A cable runs from an output to an input.");
      return;
    }
    if (r.error) toast.error(r.error); else await ctx.reload();
  } catch (e) { toast.error(String(e)); }
}

/** Join two sockets, or cut the line between them. The picker's half of `connect`. */
export async function joinSockets(ctx: Edits, a: Socket, b: Socket, cut = false) {
  try {
    let r: { error?: string };
    const src = sourceOf(a) ?? sourceOf(b);
    const tgt = targetOf(a) ?? targetOf(b);
    if (src && tgt) {
      // `linkId` when the picker named a line it is already showing; the pair otherwise.
      const named = a.linkId ?? b.linkId;
      const existing = named !== undefined
        ? ctx.links.find((l) => l.id === named)
        : ctx.links.find((l) => l.targets.some((t) => sameTarget(t, tgt)));
      if (cut) {
        if (!existing) return;
        const rest = existing.targets.filter((t) => !sameTarget(t, tgt));
        r = rest.length === 0
          ? await cutLink(existing)
          : await saveLink({ ...existing, targets: rest },
                           sourceLabel(ctx.project, existing.source));
      } else {
        // A room socket carries which command it is; a load has only itself to send to.
        const command = (a.kind === "room" ? a : b.kind === "room" ? b : null)?.cls;
        const fresh = newLink(src, tgt, commandsFor(ctx.project, [tgt], ctx.roomCommands));
        r = await saveLink(command ? { ...fresh, command } : fresh,
                           sourceLabel(ctx.project, src));
      }
    } else if (a.kind === "ctl" || b.kind === "ctl") {
      const [need, port] = a.kind === "ctl" ? [a, b] : [b, a];
      r = await api.wire(need.device, need.id, cut ? null : port.id);
    } else {
      r = await api.signalLink(signalEnds(a, b), cut);
    }
    if (r.error) toast.error(r.error); else await ctx.reload();
  } catch (e) { toast.error(String(e)); }
}

/** Deleting, whatever was selected.
 *
 *  One handler for boxes and lines together rather than one each, because a box takes its
 *  lines with it: deleting a gate deletes the line feeding its trigger, and handled separately
 *  that line said "cut the rule" — so taking a condition off a rule deleted the rule. Seeing
 *  both at once is the only way to tell the two apart. */
export async function deleteSelection(
  ctx: Edits, { nodes: goneNodes, edges: gone }: { nodes: Node[]; edges: Edge[] },
) {
  try {
    // The gates going away in this same gesture. Their lines go with them, and mean nothing
    // on their own.
    const dropped = new Set(goneNodes.filter((n) => n.type === "gate").map((n) => n.id));
    ctx.setPending((prev) => prev.filter((p) => !dropped.has(p.id)));
    for (const id of dropped) {
      const l = ctx.links.find((x) => `gate:${x.id}` === id);
      if (!l) continue;
      // The rule stays and keeps doing what it did; it simply stops being conditional.
      const r = await saveLink({ ...l, gate: undefined }, sourceLabel(ctx.project, l.source));
      if (r.error) toast.error(r.error);
    }

    for (const e of gone) {
      if (dropped.has(readGateEdge(e.id)?.gate ?? "")) continue;
      // The three lines around a gate — see `gateEdgeId`. Cutting a condition takes it out of
      // the rule; cutting the trigger or the last thing it drives leaves a rule that cannot
      // fire, so that cuts the rule and leaves the box to be drawn again.
      const g = readGateEdge(e.id);
      if (g) {
        const l = ctx.links.find((x) => `gate:${x.id}` === g.gate);
        if (!l) {
          // Still being drawn: nothing is saved, so this is only a change of mind.
          ctx.setPending((prev) => prev.map((p) => p.id !== g.gate ? p : {
            ...p,
            when: g.part === "when" ? undefined : p.when,
            terms: g.term ? p.terms.filter((t) => !sameTerm(t, g.term!)) : p.terms,
            outs: g.out ? p.outs.filter((t) => !sameTarget(t, g.out!)) : p.outs,
          }));
          continue;
        }
        let r: { error?: string };
        if (g.term) {
          const terms = (l.gate?.terms ?? []).filter((t) => !sameTerm(t, g.term!));
          r = await saveLink({ ...l, gate: { op: l.gate?.op ?? "all", terms } },
                             sourceLabel(ctx.project, l.source));
        } else if (g.out) {
          const rest = l.targets.filter((t) => !sameTarget(t, g.out!));
          r = rest.length === 0
            ? await cutLink(l)
            : await saveLink({ ...l, targets: rest }, sourceLabel(ctx.project, l.source));
        } else {
          r = await cutLink(l);
        }
        if (r.error) toast.error(r.error);
        continue;
      }
      const p = e.id.split(":");
      // A button line names its rule and the one load it draws. Cutting the last load cuts the
      // rule; cutting one of several rewrites it without that load, so the other lines stay
      // exactly as they were.
      if (p[0] === "b") {
        const l = ctx.links.find((x) => x.id === Number(p[1]));
        if (!l) continue;
        const target: Target = p[2].startsWith("r")
          ? { kind: "room", id: Number(p[2].slice(1)) }
          : { kind: "binding", id: Number(p[2]) };
        const rest = l.targets.filter((t) => !sameTarget(t, target));
        const r = rest.length === 0
          ? await cutLink(l)
          : await saveLink({ ...l, targets: rest }, sourceLabel(ctx.project, l.source));
        if (r.error) toast.error(r.error);
        continue;
      }
      const r = p[0] === "s"
        ? await api.signalLink({
            from_device: Number(p[1]), from_connection: Number(p[2]),
            to_device: Number(p[3]), to_connection: Number(p[4]),
          }, true)
        : await api.wire(Number(p[1]), Number(p[2]), null);
      if (r.error) toast.error(r.error);
    }
    await ctx.reload();
  } catch (e) { toast.error(String(e)); }
}
