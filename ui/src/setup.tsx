import { useEffect, useState } from "react";
import { api, type Candidate, type Driver, type PickRow, type Project,
         type Session } from "./api";

// Runs whatever a driver's setup flow returns.
///
// Knows nothing about Hue, Lutron, or anything else — it renders steps and sends the answers
// back. A driver that wants a link button pressed says so; this just draws it.
export function SetupWizard({ driver, room: presetRoom, roomFixed, project, browseDevice,
                              onDone, onCancel }: {
  driver: Driver; room: string; project: Project;
  /** The room was chosen deliberately — dropped onto it, or added to the selected one — so
   *  asking again at the end is a question that has already been answered. Browsing a bridge
   *  is the other case: its devices are scattered across the house and nothing has been said
   *  about where these ones go, so there the picker stays. */
  roomFixed?: boolean;
  /** Set when browsing a bridge that already exists rather than pairing a new one. */
  browseDevice?: number;
  onDone: () => void; onCancel: () => void;
}) {
  const [session, setSession] = useState<Session | null>(null);
  const [started, setStarted] = useState(false);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const [form, setForm] = useState<Record<string, string>>({});
  const [picked, setPicked] = useState<Set<number>>(new Set());
  const [room, setRoom] = useState(presetRoom);
  // `room` from the hub's own placement — see `Candidate.room`.
  const [added, setAdded] = useState<{ name: string; verified: string; room?: string }[] | null>(null);
  // Its own flag rather than `busy`: a `wait` step polls, and `busy` blinks with every poll —
  // which would grey out Skip exactly on the screen somebody is trying to escape.
  const [skipping, setSkipping] = useState(false);
  /** Automations brought over from the far side. All switched off — see `ImportedRule`. */
  const [imported, setImported] = useState<string[]>([]);
  /** Named arrangements brought over. Live, unlike the rules: a scene waits to be asked for. */
  const [scenes, setScenes] = useState<string[]>([]);

  async function begin(driverId: string) {
    setErr(null); setAdded(null); setImported([]); setScenes([]);
    setBusy(true); setForm({}); setPicked(new Set());
    try {
      const r = browseDevice !== undefined
        ? await api.setupBrowse(browseDevice)
        : await api.setupStart(driverId);
      if (r.error) setErr(r.error); else setSession(r.session ?? null);
    } catch (e) { setErr(String(e)); } finally { setBusy(false); }
  }

  async function advance(input: Record<string, unknown>) {
    if (!session) return;
    setErr(null); setBusy(true);
    try {
      const r = await api.setupAdvance(session, input);
      if (r.error) setErr(r.error);
      else {
        setSession(r.session ?? null);
        setForm({}); setPicked(new Set());
      }
    } catch (e) { setErr(String(e)); } finally { setBusy(false); }
  }

  /** Put the device in the project without finishing setup.
   *
   * Two cases, and they are the same case: a flow that is not going to answer — the hardware
   * is still in a box, the account is not made yet — and a dummy, which has no hardware to
   * find and nothing to ask. Either way the device belongs in the project now and its address
   * can be typed in later; the tree marks it unfinished until it is, which is what makes
   * skipping safe to offer rather than a way to lose track of a device.
   */
  async function addAnyway() {
    const target = room || project.rooms[0]?.title;
    if (!target) { setErr("Make a room first."); return; }
    setSkipping(true); setErr(null);
    try {
      const r = await api.setupAdopt(driver.driver_id, [{
        label: driver.name, kind: "", driver_id: driver.driver_id,
        properties: {}, verified: "nothing was checked — setup was skipped",
      }], target, browseDevice);
      if (r.error) { setErr(r.error); setSkipping(false); }
      else onDone();
    } catch (e) { setErr(String(e)); setSkipping(false); }
  }

  // Begin as soon as the wizard opens — the driver was already chosen by dropping it.
  useEffect(() => {
    if (started) return;
    setStarted(true);
    // A dummy stands in for hardware that is not here, so there is nothing to discover and
    // nothing to ask. Its flow exists only to reach a one-item list with no choice on it —
    // a screen whose only purpose is to be clicked past.
    if (driver.origin === "dummy") addAnyway(); else begin(driver.driver_id);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [started, driver.driver_id]);

  // A `wait` step means the driver is expecting something to happen on the hardware — a link
  // button press. Poll on its own schedule rather than making anyone click.
  useEffect(() => {
    if (session?.step.step !== "wait" || busy) return;
    const ms = session.step.retry_ms || 1000;
    const t = setTimeout(() => advance({}), ms);
    return () => clearTimeout(t);
  }, [session, busy]);

  async function adopt() {
    if (!session || session.step.step !== "done") return;
    setBusy(true); setErr(null);
    try {
      // "" is a decision, not a missing answer: adopt them unplaced and file them later.
      const r = await api.setupAdopt(
        session.driver_id, session.step.devices, room, undefined,
        session.step.rules, session.step.scenes,
      );
      if (r.error) setErr(r.error);
      else {
        setAdded(r.added ?? []);
        setImported(r.imported ?? []);
        setScenes(r.scenes ?? []);
        if (r.problems?.length) setErr(r.problems.join("; "));
        setSession(null);
      }
    } catch (e) { setErr(String(e)); } finally { setBusy(false); }
  }

  // eslint-disable-next-line @typescript-eslint/no-unused-vars
  if (!session) {
    return (
      <>
        <p className="lede">
          {err ?? (driver.origin === "dummy" ? "Adding…" : "Looking…")}
        </p>
        {added && (
          <div className="card">
            <h3>Added<span className="tag on">done</span></h3>
            {added.map((a) => (
              <p key={a.name}>
                {a.name}
                {a.room && <span className="tag">{a.room}</span>} —{" "}
                <span style={{ color: "var(--dim)" }}>{a.verified}</span>
              </p>
            ))}
            {scenes.length > 0 && (
              // Live, unlike the rules — a scene changes nothing until somebody asks for it, so
              // there is nothing to warn about, only somewhere to find them.
              <p style={{ color: "var(--dim)", marginTop: 10 }}>
                Scenes: {scenes.join(", ")}.
              </p>
            )}
            {imported.length > 0 && (
              // Said here because otherwise nobody finds them. They are switched off on purpose:
              // this is what the old system was doing, not what this one has decided to do.
              <p style={{ color: "var(--dim)", marginTop: 10 }}>
                {imported.length} rule{imported.length === 1 ? "" : "s"} came over from it,
                switched off. Look at them on the Automations page before turning any on.
              </p>
            )}
            <div className="row" style={{ marginTop: 12 }}>
              <button className="act primary" onClick={onDone}>Done</button>
            </div>
          </div>
        )}
        {!added && <button className="act" onClick={onCancel}>Cancel</button>}
      </>
    );
  }

  const step = session.step;
  return (
    <>
      {err && <p className="err" style={{ marginTop: 0 }}>{err}</p>}
      <div className="card" style={{ marginBottom: 0, border: 0, padding: 0,
                                     background: "transparent" }}>
        {step.step === "instruct" && (
          <>
            <h3>{step.title}</h3>
            <p>{step.body}</p>
            <div className="row" style={{ marginTop: 12 }}>
              <button className="act primary" disabled={busy} onClick={() => advance({})}>
                {step.continue_label || "Continue"}
              </button>
              <button className="act" onClick={() => onCancel()}>Cancel</button>
            </div>
          </>
        )}

        {step.step === "form" && (
          <>
            <h3>{step.title}</h3>
            <p style={{ marginBottom: 14 }}>{step.body}</p>
            {step.fields.map((f) => (
              <div className="field" key={f.name}>
                <label>{f.label || f.name}</label>
                {f.options.length > 0 ? (
                  <div className="row">
                    <select style={{ minWidth: 260 }}
                            value={form[f.name] ?? String(f.default ?? f.options[0])}
                            onChange={(e) => setForm({ ...form, [f.name]: e.target.value })}>
                      {f.options.map((o) => <option key={o} value={o}>{o}</option>)}
                      {/* Only where the options are a shortlist of something typeable. A
                          `choice` is the whole set of answers there are — offering to type a
                          fifth one under a yes/no is how a form asks a question nobody meant. */}
                      {f.kind !== "choice" && <option value="">Type an address…</option>}
                    </select>
                    {/* Multicast is blocked on plenty of networks, so typing one by hand has
                        to keep working. */}
                    {f.kind !== "choice" && form[f.name] === "" && (
                      <input autoFocus style={{ width: 200 }} placeholder="192.168.1.42"
                             onChange={(e) => setForm({ ...form, [f.name]: e.target.value })} />
                    )}
                  </div>
                ) : (
                  <input type={f.kind === "password" ? "password" : "text"}
                         style={{ width: 320, maxWidth: "100%" }}
                         value={form[f.name] ?? ""} placeholder={f.help}
                         onChange={(e) => setForm({ ...form, [f.name]: e.target.value })} />
                )}
                {f.help && <p style={{ fontSize: 12, marginTop: 4 }}>{f.help}</p>}
              </div>
            ))}
            <div className="row">
              <button className="act primary" disabled={busy} onClick={() => advance(form)}>
                Continue
              </button>
              <button className="act" onClick={() => onCancel()}>Cancel</button>
            </div>
          </>
        )}

        {step.step === "pick" && (
          <PickTable step={step} busy={busy}
                     onPick={(value) => advance({ [step.field]: value })} />
        )}

        {step.step === "wait" && (
          <>
            <h3>{step.title}</h3>
            <p>{step.body}</p>
            <p style={{ marginTop: 10, color: "var(--accent)" }}>Waiting…</p>
            <div className="row" style={{ marginTop: 10 }}>
              <button className="act" onClick={() => onCancel()}>Cancel</button>
            </div>
          </>
        )}

        {step.step === "choose" && (
          <>
            <h3>{step.title}</h3>
            <p style={{ marginBottom: 14 }}>{step.body}</p>
            {/* A bridge's first import is its whole device list, and ticking twelve boxes to
                say "yes, all of them" is the common case, not the exotic one. Hidden for a
                single option, where it would only be a second way to click the one checkbox. */}
            {step.options.length > 1 && (
              <div className="row" style={{ marginBottom: 12 }}>
                <button className="act" disabled={busy}
                        onClick={() => setPicked(picked.size === step.options.length
                          ? new Set()
                          : new Set(step.options.map((_, i) => i)))}>
                  {picked.size === step.options.length ? "Clear" : "Select all"}
                </button>
                <span style={{ color: "var(--dim)", fontSize: 12 }}>
                  {picked.size} of {step.options.length}
                </span>
              </div>
            )}
            {/* A bridge is not a box of bulbs. Nine lights, two dimmers and a motion sensor
                arrive as one list, and in a flat run of checkboxes the three rows somebody
                came for are indistinguishable from the twenty they already have. Split by
                kind — only when there is more than one, so a lights-only bridge is untouched. */}
            {byKind(step.options).map((g, gi, all) => (
              <div key={g.kind} style={{ marginBottom: all.length > 1 ? 14 : 0 }}>
                {all.length > 1 && (
                  <div className="row" style={{ marginBottom: 7, marginTop: gi ? 0 : 4 }}>
                    <span className="tag accent">{g.kind}</span>
                    <span style={{ color: "var(--dim)", fontSize: 12 }}>{g.rows.length}</span>
                    {/* Whole kinds are how these get answered — "the lights, yes; the sensors,
                        not yet" — and that is a worse click than "all" when it means ticking
                        nine boxes to leave two. */}
                    {g.rows.length > 1 && (
                      <button className="act" disabled={busy} onClick={() => {
                        const next = new Set(picked);
                        const on = !g.rows.every((r) => picked.has(r.index));
                        for (const r of g.rows) {
                          if (on) next.add(r.index); else next.delete(r.index);
                        }
                        setPicked(next);
                      }}>
                        {g.rows.every((r) => picked.has(r.index)) ? "Clear" : "All"}
                      </button>
                    )}
                  </div>
                )}
                {g.rows.map(({ candidate: c, index: i }) => (
                  <div className="row" key={i} style={{ marginBottom: 7 }}>
                    <input type="checkbox" checked={picked.has(i)} onChange={(e) => {
                      const next = new Set(picked);
                      if (e.target.checked) next.add(i); else next.delete(i);
                      setPicked(next);
                    }} />
                    <span style={{ minWidth: 220 }}>{c.label}</span>
                    {/* Already said by the heading when there is one. */}
                    {all.length === 1 && <span className="tag">{c.kind}</span>}
                    {/* Where the hub says it lives. Worth its own chip rather than being buried
                        in `verified`: on a bridge full of "Hue color lamp 3" this is the only
                        column that tells one row from another. */}
                    {c.room && <span className="tag">{c.room}</span>}
                    <span style={{ color: "var(--dim)", fontSize: 12 }}>{c.verified}</span>
                  </div>
                ))}
              </div>
            ))}
            <div className="row" style={{ marginTop: 14 }}>
              <button className="act primary" disabled={busy || picked.size === 0}
                      onClick={() => advance({
                        chosen: step.options.filter((_, i) => picked.has(i)),
                      })}>
                Use {picked.size || ""} selected
              </button>
              <button className="act" onClick={() => onCancel()}>Cancel</button>
            </div>
          </>
        )}

        {step.step === "done" && (
          <>
            <h3>Ready to add<span className="tag on">{step.devices.length}</span></h3>
            {step.devices.map((d, i) => (
              <p key={i}>
                {d.label}
                {d.room && <span className="tag">{d.room}</span>} —{" "}
                <span style={{ color: "var(--dim)" }}>{d.verified}</span>
              </p>
            ))}
            {!roomFixed && (
              <div className="field" style={{ marginTop: 14 }}>
                <label>{step.devices.some((d) => d.room) ? "Room for the rest" : "Room"}</label>
                {/* "Assign later" is the honest default for a bridge full of devices: the
                    person holding the phone in the loft knows a Hue bridge was found, not
                    which of the nine lights is the landing one, nor which dimmer is by the
                    back door. Unplaced devices wait in the tree until somebody who knows
                    files them.
                    Anything carrying a room of its own ignores this — a hub that has already
                    been commissioned once knows better than a dropdown. */}
                <select value={room} onChange={(e) => setRoom(e.target.value)}>
                  <option value="">Assign later</option>
                  {project.rooms.map((r) => <option key={r.id} value={r.title}>{r.title}</option>)}
                </select>
              </div>
            )}
            <div className="row" style={{ marginTop: roomFixed ? 14 : 0 }}>
              <button className="act primary" disabled={busy} onClick={adopt}>
                {roomFixed ? `Add to ${room}` : room ? `Add to ${room}` : "Add unplaced"}
              </button>
              <button className="act" onClick={() => onCancel()}>Cancel</button>
            </div>
          </>
        )}

        {step.step === "failed" && (
          <>
            <h3>Could not continue</h3>
            <p className="err">{step.reason}</p>
            <div className="row" style={{ marginTop: 12 }}>
              <button className="act" onClick={() => begin(session.driver_id)}>Try again</button>
              <button className="act" onClick={() => onCancel()}>Cancel</button>
            </div>
          </>
        )}

        {/* Outside the step switch on purpose: every screen before the last one is a screen
            somebody can be stuck on, and a Skip that only appears on some of them is missing
            exactly when it is wanted. Cancel throws the device away; this keeps it. */}
        {step.step !== "done" && (
          <p className="hint" style={{ marginTop: 18 }}>
            <button className="act" disabled={skipping} onClick={addAnyway}>
              {skipping ? "Adding…" : "Skip setup"}
            </button>{" "}
            Adds {driver.name} to {room || project.rooms[0]?.title || "the project"} with its
            settings blank. It is marked unfinished in the tree until they are filled in.
          </p>
        )}
      </div>
    </>
  );
}



/** The offered devices bucketed by kind, in the order the driver listed them, each row keeping
 *  the position it had. Both halves of that matter: `picked` indexes into the original array,
 *  and the order a driver offers things in is a decision it made — a Hue bridge leads with its
 *  lights — not something to re-sort alphabetically here. */
function byKind(options: Candidate[]) {
  const groups: { kind: string; rows: { candidate: Candidate; index: number }[] }[] = [];
  options.forEach((candidate, index) => {
    const group = groups.find((g) => g.kind === candidate.kind);
    if (group) group.rows.push({ candidate, index });
    else groups.push({ kind: candidate.kind, rows: [{ candidate, index }] });
  });
  return groups;
}

/** One row per thing found. A table because two bridges are told apart by their address and
 *  model, and a dropdown can only show one line. */
function PickTable({ step, busy, onPick }: {
  step: { title: string; body: string; columns: string[]; rows: PickRow[];
          field: string; manual: { name: string; label: string; help: string } | null };
  busy: boolean;
  onPick: (value: string) => void;
}) {
  const [manual, setManual] = useState("");
  const [typing, setTyping] = useState(false);

  return (
    <>
      <h3>{step.title}</h3>
      {step.body && <p style={{ marginBottom: 12 }}>{step.body}</p>}

      <table className="pick">
        <thead>
          <tr>{step.columns.map((c) => <th key={c}>{c}</th>)}<th /></tr>
        </thead>
        <tbody>
          {step.rows.map((r) => (
            <tr key={r.value}>
              {r.cells.map((cell, i) => (
                <td key={i}>
                  {cell}
                  {i === 0 && r.note && <div className="note">{r.note}</div>}
                </td>
              ))}
              <td style={{ textAlign: "right" }}>
                <button className="act primary" disabled={busy}
                        onClick={() => onPick(r.value)}>Use</button>
              </td>
            </tr>
          ))}
        </tbody>
      </table>

      {step.manual && (
        <div style={{ marginTop: 14 }}>
          {typing ? (
            <div className="row">
              <input autoFocus style={{ width: 220 }} value={manual}
                     placeholder={step.manual.help}
                     onChange={(e) => setManual(e.target.value)}
                     onKeyDown={(e) => e.key === "Enter" && manual && onPick(manual)} />
              <button className="act" disabled={busy || !manual}
                      onClick={() => onPick(manual)}>Use this</button>
            </div>
          ) : (
            // Multicast is blocked on plenty of networks, so answering by hand cannot be a
            // dead end.
            <button className="act" onClick={() => setTyping(true)}>
              Not listed? Enter an address
            </button>
          )}
        </div>
      )}
    </>
  );
}
