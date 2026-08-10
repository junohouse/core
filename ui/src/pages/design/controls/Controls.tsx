import { useState } from "react";
import { api, type Binding } from "../../../api";
import { MediaPlayer } from "./MediaPlayer";
import { Thermostat } from "./Thermostat";
import { CommandControl, Widget, label, primary } from "../../../components/widgets";

/** Controls are generated from the proxy contract, never written per device class.
 *
 *  A contract already says everything a control needs to know: `set_level` takes a `level`
 *  between 0 and 100, `set_mute` takes a bool, `launch_app` takes one of the channels this
 *  box reported. Hand-writing a panel for each of the sixteen classes would be sixteen places
 *  to forget a parameter, and a seventeenth proxy would arrive with no way to drive it. So the
 *  widget follows from the parameter's shape, and a new proxy is controllable the day it is
 *  written.
 *
 *  ponytail: widget choice is by param shape alone, so a `u8` named `level` and one named
 *  `transition` both draw a slider. Add a `ui` hint to the contract if that stops being good
 *  enough.
 */
export function Controls({
  binding, refresh, hiddenCommands = [], showReadings = true, showCommands = true,
  showReports = true,
}: {
  binding: Binding; refresh: () => void; hiddenCommands?: string[];
  /** Device panes can place status, controls, and test events in separate ordered sections. */
  showReadings?: boolean; showCommands?: boolean; showReports?: boolean;
}) {
  const [err, setErr] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);

  async function send(command: string, args: Record<string, unknown> = {}) {
    setErr(null);
    setBusy(command);
    try {
      const r = await api.call("device_command", {
        device: binding.name,
        command,
        args,
      });
      // Core reports a driver that only warned as a failure — surface it rather than
      // flashing success at someone whose light did not move.
      if (r.error) setErr(String(r.error));
      else refresh();
    } catch (e) {
      setErr(String(e));
    } finally {
      setBusy(null);
    }
  }

  const commands = binding.commands.filter((c) => !hiddenCommands.includes(c.name));

  // A binding that only reports still has something to show, and showing nothing is how a
  // freshly paired sensor looks identical to a broken one. Its readings are the whole surface.
  // DeviceProperties can also render the three parts in a deliberate order: status, settings,
  // event test, then a destructive mesh action.
  if (!showCommands || commands.length === 0) {
    return (
      <>
        {showReadings && <Readings binding={binding} />}
        {showReports && <Report binding={binding} />}
      </>
    );
  }

  // A few classes earn a purpose-built surface: a d-pad is a cross, not a dropdown, and a
  // channel is something you recognise by its logo. Those commands are claimed here and drawn
  // properly; everything else still goes through the generic path, which is what keeps a
  // newly written proxy controllable without anyone touching this file.
  const special = binding.kind === "media_player"
    ? <MediaPlayer binding={binding} busy={busy} send={send} />
    : binding.kind === "thermostat"
      ? <Thermostat binding={binding} busy={busy} send={send} />
      : null;
  const claimed = special ? CLAIMED[binding.kind] ?? [] : [];

  const rest = commands.filter((c) => !claimed.includes(c.name));
  const bare = rest.filter((c) => c.params.length === 0);
  const withArgs = rest.filter((c) => c.params.length > 0);

  return (
    <div className="ctl">
      {err && <p className="err">{err}</p>}

      {bare.length > 0 && (
        <div className="ctl-row wrap">
          {bare.map((c) => (
            <button key={c.name} className={"act" + (primary(c.name) ? " primary" : "")}
                    disabled={busy === c.name} onClick={() => send(c.name)}>
              {label(c.name)}
            </button>
          ))}
        </div>
      )}

      {special}

      {withArgs.map((c) => (
        <CommandControl key={c.name} command={c} binding={binding}
                        busy={busy === c.name} onSend={(a) => send(c.name, a)} />
      ))}

      <Results binding={binding} busy={busy !== null} onPlay={(id) => send("play_item", { id })} />

      {showReports && <Report binding={binding} />}

      <Activity binding={binding} />
    </div>
  );
}

/** What a device that only reports has to say.
 *
 *  The keys come from the contract, so every reporting class gets this and no class needs a
 *  panel written for it. A key the device has not sent yet reads "not reported yet" rather
 *  than being hidden: for a battery sensor that is the normal state for hours after pairing,
 *  and an empty pane makes a working device look like a failed one — which is exactly the
 *  question somebody standing next to it is trying to answer.
 */
function Readings({ binding }: { binding: Binding }) {
  const readings = binding.states.filter((s) => usefulReading(binding, s.key));
  const illumination = binding.values.illumination;
  const hasIllumination = binding.kind === "sensor" && illumination !== undefined && illumination !== null;
  if (!readings.length) {
    return <p className="hint">This one only reports, and its contract declares no readings.</p>;
  }
  return (
    <div className="ctl">
      {binding.kind === "sensor" && <SensorStatus binding={binding} />}
      <table className="pg">
        <tbody>
          {readings.map((s) => {
            const v = binding.values[s.key];
            const missing = v === undefined || v === null;
            return (
              <tr key={s.key}>
                <td className="k">{s.title}</td>
                <td className={missing ? "sub" : undefined}>
                  {missing ? "not reported yet" : show(v)}
                </td>
              </tr>
            );
          })}
          {hasIllumination && (
            <tr>
              <td className="k">Illumination</td>
              <td>{show(illumination)}</td>
            </tr>
          )}
        </tbody>
      </table>
    </div>
  );
}

/** Do not call a mains-powered presence sensor's absent battery or numeric reading an error. */
function usefulReading(binding: Binding, key: string) {
  const caps = binding.capabilities ?? {};
  if (key === "battery") return caps.has_battery === true;
  if (key === "value") return caps.is_boolean !== true;
  if (key === "hold_seconds") return caps.has_adjustable_hold === true;
  return true;
}

/** The practical answer beside a presence sensor: is the controller hearing it right now? */
function SensorStatus({ binding }: { binding: Binding }) {
  const online = binding.values.online;
  const detected = binding.values.detected;
  const checkedAt = Number(binding.values.last_check_at);
  const contactedAt = Number(binding.values.last_contact_at);
  const reportedAt = Number(binding.values.last_report_at);
  const hasCheck = Number.isFinite(checkedAt) && checkedAt > 0;
  const hasContact = Number.isFinite(contactedAt) && contactedAt > 0;
  const hasReport = Number.isFinite(reportedAt) && reportedAt > 0;
  const checkFailed = binding.values.last_check_failed === true;
  const live = online === true;
  const status = live ? "Online" : "Checking sensor";
  const activity = !hasContact && checkFailed && hasCheck ? `${ago(checkedAt)} · no response to status check`
    : !hasContact ? "Awaiting a successful status check"
    : !hasReport ? `${ago(contactedAt)} · awaiting a detection report`
      : `${detected === true ? "Presence detected" : detected === false ? "Clear" : "Status received"} · ${ago(reportedAt)}`;

  return (
    <div className="ctl-row" role="status" style={{ gap: 8, marginBottom: 8 }}>
      <span className={"dot " + (live ? "near" : "")} />
      <b>{status}</b>
      <span className="sub">{activity}</span>
    </div>
  );
}

function ago(seconds: number) {
  const elapsed = Math.max(0, Math.floor(Date.now() / 1000) - seconds);
  if (elapsed < 5) return "updated just now";
  if (elapsed < 60) return `updated ${elapsed}s ago`;
  const minutes = Math.floor(elapsed / 60);
  return `updated ${minutes}m ago`;
}

function show(v: unknown) {
  if (typeof v === "boolean") return v ? "yes" : "no";
  return String(v);
}

/** What this device has actually said, newest first.
 *
 *  The question a driver bring-up asks over and over — did anything come back — and the answer
 *  lived only in the log the controller prints. The readings above show where a value ended up;
 *  this shows that it moved, and when, and what else happened around it. A driver that reports
 *  the same level four times looks identical to one that reported once, until you look here.
 *
 *  Collapsed, because it is the third thing somebody wants and the panel is already long. Read
 *  on open and on demand rather than polled: history that is seconds stale is still history, and
 *  a request per second per open device is a real cost for a screen nobody is reading.
 */
function Activity({ binding }: { binding: Binding }) {
  const [rows, setRows] = useState<Awaited<ReturnType<typeof api.activity>>["activity"]>([]);
  const [open, setOpen] = useState(false);
  const [err, setErr] = useState<string | null>(null);

  async function load() {
    setErr(null);
    try {
      setRows((await api.activity(binding.id)).activity ?? []);
    } catch (e) {
      setErr(String(e));
    }
  }

  return (
    <div className="ctl" style={{ marginTop: 14 }}>
      <details onToggle={(e) => {
        const isOpen = (e.target as HTMLDetailsElement).open;
        setOpen(isOpen);
        if (isOpen) load();
      }}>
        <summary className="section" style={{ marginTop: 0, cursor: "pointer" }}>
          Recent activity
        </summary>

        {err && <p className="err">{err}</p>}

        <div className="ctl-row" style={{ marginTop: 6 }}>
          <button className="act" onClick={load} disabled={!open}>Refresh</button>
        </div>

        {/* Never having said anything is a real answer, and the one a driver that is not
            working gives. Saying so beats an empty box that could equally mean "still loading". */}
        {rows.length === 0
          ? <p className="hint">Nothing recorded for this one yet.</p>
          : (
            <table className="pg" style={{ marginTop: 6 }}>
              <tbody>
                {rows.map((r, i) => (
                  <tr key={`${r.at}-${i}`}>
                    <td className="sub" style={{ whiteSpace: "nowrap" }}>
                      {new Date(r.at * 1000).toLocaleTimeString()}
                    </td>
                    <td className="sub">{r.kind}</td>
                    <td className="k">{r.name}</td>
                    <td>{r.value === null || r.value === undefined
                      ? <i className="sub">—</i>
                      : typeof r.value === "object"
                        ? JSON.stringify(r.value)
                        : String(r.value)}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          )}
      </details>
    </div>
  );
}

/** What came back from the last browse or search.
 *
 *  The half of `browse` that no other control can show. A command cannot return anything, so
 *  the page arrives later as a notification — and without somewhere for it to land, pressing
 *  Browse looks exactly like pressing a button that does nothing. Bringing up a media driver is
 *  mostly finding out whether anything came back and whether the ids are usable.
 *
 *  Every item plays with the id the driver gave it, which is also the check that matters: an id
 *  that does not round-trip through `play_item` is a driver bug, and this is where it shows.
 */
function Results({ binding, busy, onPlay }: {
  binding: Binding; busy: boolean; onPlay: (id: string) => void;
}) {
  const page = binding.results;
  if (!page) return null;

  const items = page.items ?? [];
  return (
    <div className="ctl" style={{ marginTop: 14 }}>
      <div className="section" style={{ marginTop: 0 }}>
        {page.searched ? "Search results" : "Browse results"}
        {page.total !== null && page.total > items.length && (
          <i style={{ fontWeight: 400 }}> — {items.length} of {page.total}</i>
        )}
      </div>

      {/* A driver that answered with nothing has still answered, and saying so is the whole
          difference between "no results" and "the command never arrived". */}
      {items.length === 0 && <p className="hint">Answered, with nothing in it.</p>}

      {items.map((item, i) => (
        <div className="ctl-row" key={`${item.id}-${i}`} style={{ marginBottom: 4 }}>
          {item.art
            ? <img src={item.art} alt="" width={28} height={28}
                   style={{ borderRadius: 3, objectFit: "cover" }} />
            : <span style={{ width: 28 }} />}
          <span style={{ flex: 1, minWidth: 0 }}>
            <span style={{ display: "block", overflow: "hidden", textOverflow: "ellipsis" }}>
              {item.name || <i>unnamed</i>}
            </span>
            {item.subtitle && <span className="sub">{item.subtitle}</span>}
          </span>
          {item.container && <span className="sub">container</span>}
          <button className="act" disabled={busy || item.playable === false}
                  onClick={() => onPlay(item.id)}>
            Play
          </button>
        </div>
      ))}

      {/* The ids are the part worth reading when something is wrong — a name looks fine while
          the id it plays with is empty. */}
      <details style={{ marginTop: 6 }}>
        <summary className="sub">Raw</summary>
        <pre className="sub" style={{ overflowX: "auto", maxHeight: 200 }}>
          {JSON.stringify(items, null, 2)}
        </pre>
      </details>
    </div>
  );
}

/** Commands a bespoke surface draws itself, so the generic renderer leaves them alone. */
const CLAIMED: Record<string, string[]> = {
  media_player: ["dpad", "launch_app"],
  thermostat: ["set_mode", "set_heat_setpoint", "set_cool_setpoint"],
};

/** Fire one of the things this device reports, as though it had reported it.
 *
 *  Commissioning. A rule that starts with a press cannot be tried without pressing, which means
 *  walking to the keypad — and for the four-button dimmer at the top of the stairs, walking to
 *  it four times. The engine runs for real: the rule fires, the lights move, the journal
 *  records it.
 *
 *  Recorded as a person at a screen rather than as the device, so a fortnight of testing never
 *  teaches the habit miner a routine nobody has.
 *
 *  It cannot reach the far side of a hub. A Hue bridge runs its own behaviours off the radio and
 *  offers no way in — its `button` resource refuses a written `last_event`, silently ignores a
 *  written `button_report`, and answers "the instance doesn't support triggers" to a behaviour.
 *  A rule living on the bridge has to be tried by hand, or imported and tried here.
 */
function Report({ binding }: { binding: Binding }) {
  const [err, setErr] = useState<string | null>(null);
  const [said, setSaid] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  if (binding.events.length === 0) return null;

  async function fire(name: string, params: Record<string, unknown>, what: string) {
    setErr(null);
    setBusy(true);
    try {
      const r = await api.reportEvent(binding.id, name, params);
      if (r.error) setErr(String(r.error));
      else {
        // What it set off, not just that it went. "Nothing" is the answer somebody testing a
        // rule most needs, and the one a success tick hides.
        const n = r.fired ?? 0;
        setSaid(`${what} — ${n === 0 ? "no rule ran" : `${n} rule${n === 1 ? "" : "s"} ran`}`);
        setTimeout(() => setSaid(null), 4000);
      }
    } catch (e) { setErr(String(e)); } finally { setBusy(false); }
  }

  // How many keys, and what is printed on them. Both come off the resolved contract, so a
  // one-button smart button draws one and a Tap Dial draws four with their real names.
  const caps = binding.capabilities ?? {};
  const count = Math.max(1, Number(caps.key_count ?? 1));
  const labels = String(caps.key_labels ?? "")
    .split(",").map((s) => s.trim()).filter(Boolean);
  const keyed = binding.events.filter((e) => e.params.some((p) => p.name === "key"));
  const rest = binding.events.filter((e) => !e.params.some((p) => p.name === "key"));

  return (
    <div className="ctl" style={{ marginTop: 14 }}>
      <div className="section" style={{ marginTop: 0 }}>Report an event</div>
      <p className="hint" style={{ marginTop: 0 }}>
        Fires it as though the device had, so rules here run for real. A rule that lives on a
        hub is not reached — only this controller's own.
      </p>
      {err && <p className="err">{err}</p>}
      {said && <p className="hint" style={{ color: "var(--on)" }}>{said}</p>}

      {/* One row per key, because that is the object: four rows of the same three verbs beats
          twelve buttons in a heap, and the labels are what is printed on the wall. */}
      {keyed.length > 0 && Array.from({ length: count }, (_, i) => i + 1).map((key) => (
        <div className="ctl-row wrap" key={key} style={{ marginBottom: 6 }}>
          <span style={{ minWidth: 90, color: "var(--dim)", fontSize: 12 }}>
            {labels[key - 1] ?? `Key ${key}`}
          </span>
          {keyed.map((e) => (
            <button key={e.name} className="act" disabled={busy}
                    onClick={() => fire(e.name, { key },
                      `${labels[key - 1] ?? `Key ${key}`} ${label(e.name).toLowerCase()}`)}>
              {e.title || label(e.name)}
            </button>
          ))}
        </div>
      ))}

      {/* Everything else it can say — a battery reading, going offline, a dial turning. */}
      {rest.map((e) => (
        <ReportOther key={e.name} event={e} binding={binding} busy={busy}
                     onFire={(params) => fire(e.name, params, e.title || label(e.name))} />
      ))}
    </div>
  );
}

/** An event that is not about a key: collect whatever it does take, then send. */
function ReportOther(
  { event, binding, busy, onFire }: {
    event: Binding["events"][number];
    binding: Binding;
    busy: boolean;
    onFire: (params: Record<string, unknown>) => void;
  },
) {
  const [args, setArgs] = useState<Record<string, unknown>>({});
  const needed = event.params.filter((p) => !p.optional);

  return (
    <div className="ctl-row wrap" style={{ marginBottom: 6 }}>
      <span style={{ minWidth: 90, color: "var(--dim)", fontSize: 12 }}>
        {event.title || label(event.name)}
      </span>
      {needed.map((p) => (
        <Widget key={p.name} param={p} binding={binding} busy={busy}
                value={args[p.name]}
                onCommit={(v) => setArgs({ ...args, [p.name]: v })} />
      ))}
      <button className="act" disabled={busy || needed.some((p) => args[p.name] === undefined)}
              onClick={() => onFire(args)}>
        Report
      </button>
    </div>
  );
}
