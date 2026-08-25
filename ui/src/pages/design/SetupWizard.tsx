import { useEffect, useRef, useState } from "react";
import { classIcon } from "../../components/icons";
import { withDefaults } from "../../lib/setupform";
import { api, type Candidate, type Driver, type PickRow, type Project,
         type Session } from "../../api";

// Runs whatever a driver's setup flow returns.
///
// Knows nothing about Hue, Lutron, or anything else — it renders steps and sends the answers
// back. A driver that wants a link button pressed says so; this just draws it.
export function SetupWizard({ driver, room: presetRoom, roomFixed, project, browseDevice, foundAt,
                              applyTo, connection, onDone, onCancel }: {
  driver: Driver; room: string; project: Project;
  /** The room was chosen deliberately — dropped onto it, or added to the selected one — so
   *  asking again at the end is a question that has already been answered. Browsing a bridge
   *  is the other case: its devices are scattered across the house and nothing has been said
   *  about where these ones go, so there the picker stays. */
  roomFixed?: boolean;
  /** Set when browsing a bridge that already exists rather than pairing a new one. */
  browseDevice?: number;
  /** Where the device is, when this was opened from Discovery — see `api.setupStart`. */
  foundAt?: string;
  /** Which of the driver's connections the installer chose, when it offers more than one.
   *  Recorded on whatever is adopted; nothing in the flow itself reads it. */
  connection?: number;
  /** Finish onto a device that is already in the project rather than adding one.
   *
   *  Pairing later has to fill *that* device in. Adopting would leave the first one sitting
   *  there, unfinished, next to a working duplicate. */
  applyTo?: number;
  onDone: (browse?: number) => void; onCancel: () => void;
}) {
  const [session, setSession] = useState<Session | null>(null);
  const [started, setStarted] = useState(false);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const [form, setForm] = useState<Record<string, string>>({});
  const [picked, setPicked] = useState<Set<number>>(new Set());
  const [room, setRoom] = useState(presetRoom);
  // `room` from the hub's own placement — see `Candidate.room`.
  const [added, setAdded] = useState<{
    device: number; name: string; verified: string; room?: string;
  }[] | null>(null);
  const [browseAfter, setBrowseAfter] = useState<number | undefined>();
  /** Automations brought over from the far side. All switched off — see `ImportedRule`. */
  const [imported, setImported] = useState<string[]>([]);
  /** Named arrangements brought over. Live, unlike the rules: a scene waits to be asked for. */
  const [scenes, setScenes] = useState<string[]>([]);

  async function begin(driverId: string) {
    setErr(null); setAdded(null); setImported([]); setScenes([]);
    // Back to the opening screen, not sitting on the last one. Trying again re-runs the whole
    // flow — the scan included — and a failure that stays on screen while it does reads as a
    // button that did nothing, right up until the same message reappears.
    setSession(null);
    setBusy(true); setForm({}); setPicked(new Set());
    try {
      const r = browseDevice !== undefined
        ? await api.setupBrowse(browseDevice)
        : await api.setupStart(driverId, foundAt, connection);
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

  // Begin as soon as the wizard opens — the driver was already chosen by dropping it.
  useEffect(() => {
    if (started) return;
    setStarted(true);
    begin(driver.driver_id);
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

  // A field's default is an answer the driver already has — the address a VIZIO was found at,
  // say. It has to be in `form` and not only on screen: what gets submitted is `form`, so a
  // default that was merely displayed arrived at the driver as nothing, and the flow asked
  // again for something it had just been handed.
  //
  // Above the early returns further down, and it has to stay there. Hooks run in order, and
  // this sat under `if (!session) return`: the wizard rendered one fewer hook while it was
  // opening than it did a moment later, and React refuses that — at exactly the moment
  // somebody adds a device.
  useEffect(() => {
    if (session?.step.step !== "form") return;
    const fields = session.step.fields;
    setForm((current) => withDefaults(fields, current));
  }, [session]);

  // Nothing left to decide, so stop asking.
  //
  // A pairing that ends in one device, on a driver that was dropped onto a room, has had every
  // question answered already: which device (there is one), where it goes (the room it was
  // dropped on), whether to add it (they pressed Add, watched a code come up on the set, and
  // typed it in). It still drew a screen listing that one device with an Add button, and then
  // a second screen saying it had been added — four screens after the code, for a flow with
  // nothing in it.
  //
  // Deliberately narrow. Several devices is a real choice; an unsettled room is a real
  // question; rules and scenes brought over from a hub are somebody else's automations and
  // must be seen. Any of those and the screens stay.
  // Everything being added is a hub, so there is no room to ask about.
  //
  // Core already ignores the answer — a bridge lives in a cupboard and serves the whole house,
  // so filing it under whichever room happened to be selected says something untrue, and
  // `adopt_under` drops it. That made this a question with no consequence, put in front of
  // somebody with no way to know that. `kind` is the candidate's proxy contract, which core
  // fills in from the manifest where the driver did not say.
  const infrastructure = session?.step.step === "done"
    && session.step.devices.length > 0
    && session.step.devices.every((d) => d.kind === "bridge");

  const settled = session?.step.step === "done"
    && session.step.devices.length === 1
    && (roomFixed || infrastructure || !!session.step.devices[0].room)
    && !session.step.rules?.length
    && !session.step.scenes?.length
    && applyTo === undefined;
  const adopting = useRef(false);
  useEffect(() => {
    if (!settled || adopting.current) return;
    adopting.current = true;
    void adopt(true);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [settled]);

  async function adopt(quietly = false) {
    if (!session || session.step.step !== "done") return;
    setBusy(true); setErr(null);
    try {
      // Pairing an existing device: what the flow found is a set of answers, and they belong
      // on the device already in the tree. Written through the ordinary property endpoint, so
      // this is the same write as typing the address in by hand.
      if (applyTo !== undefined) {
        const found = session.step.devices;
        if (found.length === 0) { setErr("Setup finished without finding it."); return; }
        for (const [k, v] of Object.entries(found[0].properties ?? {})) {
          const r = await api.setProperty(applyTo, k, v);
          if (r.error) { setErr(r.error); return; }
        }
        if (found.length > 1) {
          setErr(`Setup found ${found.length}; used ${found[0].label}.`);
        }
        onDone();
        return;
      }
      // "" is a decision, not a missing answer: adopt them unplaced and file them later.
      const r = await api.setupAdopt(
        session.driver_id, session.step.devices, room, undefined,
        session.step.rules, session.step.scenes, connection,
      );
      if (r.error) setErr(r.error);
      // `?? undefined` on both, because the controller is not the only thing that can put a
      // `null` here and `browse === undefined` is the test this file makes of it — an older
      // controller still sends `"browse": null` for every device that is not a bridge, and
      // reading that as a device to browse ends the wizard by asking to set up device `null`.
      else if (quietly && !r.problems?.length) {
        onDone(r.browse ?? undefined);
      } else {
        setAdded(r.added ?? []);
        setBrowseAfter(r.browse ?? undefined);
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
      <div className="wiz">
        {!added && (
          err ? <p className="err" style={{ marginTop: 0 }}>{err}</p>
              : <p className="wiz-wait">
                  <i className="spin" />
                  Looking for it on the network…
                </p>
        )}
        {added && (
          <>
            <h3>Added {added.length}</h3>
            <div className="wiz-list">
              {added.map((a) => (
                <div className="wiz-dev" key={a.name}>
                  <span className="wiz-dev-name">{a.name}</span>
                  {a.room && <span className="tag">{a.room}</span>}
                  <span className="wiz-dev-note">{a.verified}</span>
                </div>
              ))}
            </div>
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
          </>
        )}
        <div className="wiz-foot">
          {added
            ? <button className="act primary" onClick={() => onDone(browseAfter)}>
                {browseAfter === undefined ? "Done" : "Continue to devices"}
              </button>
            : <button className="act" onClick={onCancel}>Cancel</button>}
        </div>
      </div>
    );
  }

  const step = session.step;

  return (
    <>
      {err && <p className="err" style={{ marginTop: 0 }}>{err}</p>}
      <div className="wiz">
        {step.step === "instruct" && (
          <>
            <h3>{step.title}</h3>
            <p>{step.body}</p>
            <div className="wiz-foot">
              <button className="act" onClick={() => onCancel()}>Cancel</button>
              <button className="act primary" disabled={busy} onClick={() => advance({})}>
                {busy ? <><i className="spin" />Working…</> : (step.continue_label || "Continue")}
              </button>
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
                         value={form[f.name] ?? String(f.default ?? "")} placeholder={f.help}
                         onChange={(e) => setForm({ ...form, [f.name]: e.target.value })} />
                )}
                {/* The text input already shows this as its placeholder — printing it again
                    underneath was the same sentence twice. */}
                {f.help && f.options.length > 0 &&
                  <p style={{ fontSize: 12, marginTop: 4 }}>{f.help}</p>}
              </div>
            ))}
            <div className="wiz-foot">
              <button className="act" onClick={() => onCancel()}>Cancel</button>
              <button className="act primary" disabled={busy} onClick={() => advance(form)}>
                {busy ? <><i className="spin" />Working…</> : "Continue"}
              </button>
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
            <p className="wiz-wait"><i className="spin" />Waiting for the hardware…</p>
            <div className="wiz-foot">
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
                {/* The project's tree rows, because this is the same list a moment before it
                    becomes that tree. It was a run of checkboxes with a kind chip and a
                    sentence of prose per row: three lamps that differ only in name were three
                    lines of "COLOR LIGHT — bridge reports it on", which is a column of
                    identical text either side of the one word that matters. */}
                {g.rows.map(({ candidate: c, index: i }) => (
                  <label className={"tw-row" + (picked.has(i) ? " sel" : "")} key={i}>
                    <input type="checkbox" checked={picked.has(i)} onChange={(e) => {
                      const next = new Set(picked);
                      if (e.target.checked) next.add(i); else next.delete(i);
                      setPicked(next);
                    }} />
                    <span className="tw-ic">{classIcon(c.kind)}</span>
                    <span className="tw-label">{c.label}</span>
                    {/* Where the hub says it lives — the only thing telling one row from
                        another on a bridge full of "Hue color lamp 3". */}
                    {c.room && <span className="tw-meta">{c.room}</span>}
                  </label>
                ))}
              </div>
            ))}
            <div className="wiz-foot">
              <button className="act" onClick={() => onCancel()}>Cancel</button>
              <button className="act primary" disabled={busy || picked.size === 0}
                      onClick={() => advance({
                        chosen: step.options.filter((_, i) => picked.has(i)),
                      })}>
                {busy ? <><i className="spin" />Working…</> : `Add ${picked.size || ""} selected`}
              </button>
            </div>
          </>
        )}

        {step.step === "done" && (
          <>
            {/* Nothing is being added when the answers are going onto a device already in the
                tree — the same flow, ending somewhere else. Saying "Ready to add 1" over a
                television that has been in the house for a month reads as a duplicate about to
                appear, which is the one thing this path is careful not to do. */}
            <h3>
              {applyTo !== undefined
                ? (step.devices.length === 0 ? "Nothing came back" : "Paired")
                : step.devices.length === 0 ? "Nothing to add"
                  : `Ready to add ${step.devices.length}`}
            </h3>
            {/* A flow can finish having found nothing — the hardware answered and had no
                devices behind it. That is an answer, not a blank screen with a button. */}
            {step.devices.length === 0 && (
              <p>
                {applyTo === undefined
                  ? "The driver finished without offering anything to add."
                  : "The driver finished without anything to write onto this device."}
              </p>
            )}
            {applyTo !== undefined && step.devices.length > 0 && (
              <p>What it found goes onto the device already in the tree. Nothing is added.</p>
            )}
            <div className="wiz-list">
              {step.devices.map((d, i) => (
                <div className="tw-row" key={i}>
                  <span className="tw-ic">{classIcon(d.kind)}</span>
                  <span className="tw-label">{d.label}</span>
                  {d.room && <span className="tw-meta">{d.room}</span>}
                </div>
              ))}
            </div>
            {/* Not when the answers are going onto a device that is already in the tree. It has
                a room, and it is not moving — pairing it again is a credential, not a
                placement. */}
            {!roomFixed && !infrastructure && applyTo === undefined && (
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
            <div className="wiz-foot">
              <button className="act" onClick={() => onCancel()}>Cancel</button>
              <button className="act primary" disabled={busy || step.devices.length === 0}
                      onClick={() => void adopt()}>
                {busy
                  ? <><i className="spin" />{applyTo === undefined ? "Adding…" : "Saving…"}</>
                  : applyTo !== undefined ? "Save"
                  : infrastructure ? "Add" : (room ? `Add to ${room}` : "Add unplaced")}
              </button>
            </div>
          </>
        )}

        {step.step === "failed" && (
          <>
            <h3>Could not continue</h3>
            <p className="err">{step.reason}</p>
            <div className="wiz-foot">
              <button className="act" onClick={() => onCancel()}>Cancel</button>
              <button className="act primary" onClick={() => begin(session.driver_id)}>
                Try again
              </button>
            </div>
          </>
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
                        onClick={() => onPick(r.value)}>
                  {busy ? <i className="spin" /> : "Use"}
                </button>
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
