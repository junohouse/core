import { useEffect, useState } from "react";
import { api, type Binding, type Command, type Project } from "../../../api";
import { MediaPlayer } from "./MediaPlayer";
import { Thermostat } from "./Thermostat";
import { Navigator } from "./Navigator";
import { Tv } from "./Tv";
import { CecLink } from "./CecLink";
import { CommandControl, label, primary } from "../../../components/widgets";
import { ColorField, kelvinRange, type Color } from "../../../components/fields";
import { deviceCommandArguments } from "../../../lib/commands";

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
  binding, project, refresh, hiddenCommands = [], showReadings = true, showCommands = true,
}: {
  binding: Binding;
  /** For the color picker: the palette is the project's own — see `projectColors`. */
  project: Project;
  refresh: () => void; hiddenCommands?: string[];
  /** Device panes can place status and controls in separate ordered sections. */
  showReadings?: boolean; showCommands?: boolean;
}) {
  const [err, setErr] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);

  async function send(command: string, args: Record<string, unknown> = {}) {
    setErr(null);
    setBusy(command);
    try {
      const r = await api.call("device_command", {
        ...deviceCommandArguments(binding, command, args),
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
  // DeviceProperties can also render the parts in a deliberate order: status, settings, then a
  // destructive mesh action.
  if (!showCommands || commands.length === 0) {
    return showReadings ? <Readings binding={binding} /> : null;
  }

  // A few classes earn a purpose-built surface: a d-pad is a cross, not a dropdown, and a
  // channel is something you recognize by its logo. Those commands are claimed here and drawn
  // properly; everything else still goes through the generic path, which is what keeps a
  // newly written proxy controllable without anyone touching this file.
  const special = binding.kind === "media_player"
    ? <MediaPlayer binding={binding} busy={busy} send={send} />
    : binding.kind === "tv"
    ? <Tv binding={binding} busy={busy} send={send} />
    : binding.kind === "thermostat"
      ? <Thermostat binding={binding} busy={busy} send={send} />
      : binding.kind === "navigator"
        ? <Navigator binding={binding} busy={busy} send={send} />
        : binding.kind === "cec_link"
          ? <CecLink binding={binding} busy={busy} send={send} />
          : null;
  const claimed = special ? CLAIMED[binding.kind] ?? [] : [];

  const rest = commands.filter((c) => !claimed.includes(c.name));
  // Hue with saturation is a color, not two numbers, and the picker for it already exists —
  // the one the connections editor uses, palette and all. It claims the white command too, so
  // the Color/White choice stays one decision rather than two panels, and a tunable-white-only
  // fitting gets the same painted strip with no color tabs above it.
  const color = rest.find((c) => c.params.some((p) => p.name === "hue"));
  const white = rest.find((c) => c.params.some((p) => p.name === "kelvin"));
  const generic = rest.filter((c) => c !== color && c !== white);
  // Hold-to-dim is one control, not two. Split by whether a command takes arguments, `ramp_stop`
  // landed in the button strip at the top while `ramp_start` sat halfway down the pane as its
  // own card — so the button that stops the dimming was nowhere near the ones that start it.
  // Only the ones that are a button or a short row of them. A ramp command that grew a second
  // parameter would need somewhere to put it, and the generic path already has one.
  const ramp = generic.filter((c) => c.name.startsWith("ramp_")
    && (c.params.length === 0
      || (c.params.length === 1 && c.params[0].values.length > 0)));
  const plain = generic.filter((c) => !ramp.includes(c));
  const bare = plain.filter((c) => c.params.length === 0);
  const withArgs = plain.filter((c) => c.params.length > 0);

  return (
    <div className="ctl">
      {err && <p className="err">{err}</p>}

      {bare.length > 0 && (
        <div className="ctl-row wrap wide">
          {bare.map((c) => (
            <button key={c.name} className={"act" + (primary(c.name) ? " primary" : "")}
                    disabled={busy === c.name} onClick={() => send(c.name)}>
              {label(c.name)}
            </button>
          ))}
        </div>
      )}

      {special}

      {(color || white) && (
        <ColorPicker binding={binding} project={project} color={color} white={white}
                      busy={busy !== null} onSend={send} />
      )}

      {ramp.length > 0 && <Ramp commands={ramp} busy={busy} onSend={send} />}

      {withArgs.map((c) => (
        <CommandControl key={c.name} command={c} binding={binding}
                        busy={busy === c.name} onSend={(a) => send(c.name, a)} />
      ))}

      <Results binding={binding} busy={busy !== null} onPlay={(id) => send("play_item", { id })} />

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

  // Read when it opens *and* when the device under it changes. Loading only on the toggle
  // meant selecting a second device while the panel was already open left the first device's
  // rows on screen — or an empty box saying nothing had been recorded, about a device that had
  // never been asked.
  useEffect(() => {
    if (open) void load();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, binding.id]);

  return (
    <div className="wide col">
      <details open={open}
               onToggle={(e) => setOpen((e.target as HTMLDetailsElement).open)}>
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
    <div className="wide col">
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
/** Commands a purpose-built panel has already drawn, so the generic path does not draw them
 *  again. A name missing from here is a control shown twice; a name here with nothing drawing
 *  it is a control shown nowhere, which is the worse of the two and is why the transport row
 *  is listed for both classes that have one. */
const CLAIMED: Record<string, string[]> = {
  media_player: [
    "dpad", "launch_app",
    "play", "play_pause", "pause", "stop", "skip_forward", "skip_back",
    "scan_forward", "scan_reverse",
  ],
  // `set_volume` and `set_channel` are not here: a level is a slider and a channel number is a
  // box to type in, and the generic path already draws both. What `Tv` claims is what has a
  // better shape than the generic one — a wall of inputs rather than a dropdown, two words
  // rather than a checkbox.
  tv: [
    "on", "off", "power_toggle",
    "volume_up", "volume_down", "mute_toggle", "set_mute",
    "set_input", "pulse_input",
  ],
  thermostat: ["set_mode", "set_heat_setpoint", "set_cool_setpoint"],
  navigator: [
    "dpad",
    "play", "play_pause", "pause", "stop", "skip_forward", "skip_back",
  ],
  cec_link: ["tv_power", "tv_select"],
};

/** Start dimming, and stop dimming, in one card.
 *
 *  Which is the object: a held keypad button ramps until it is let go, and the pair is useless
 *  apart. The buttons come off the commands themselves — `ramp_start`'s direction is a `values`
 *  list, so a proxy that offers a third direction draws a third button without this changing.
 */
function Ramp({ commands, busy, onSend }: {
  commands: Command[]; busy: string | null;
  onSend: (command: string, args?: Record<string, unknown>) => void;
}) {
  return (
    <div className="ctl-cmd">
      <label>Ramp</label>
      <div className="ctl-row wrap">
        {commands.map((c) => {
          const choice = c.params.length === 1 ? c.params[0] : undefined;
          // One parameter that is a short list of names — `up`, `down` — is a button each,
          // because "start dimming, in this direction" is one press and not two.
          if (choice && choice.values.length > 0) {
            return choice.values.map((v) => (
              <button key={`${c.name}:${v}`} className="act" disabled={busy === c.name}
                      onClick={() => onSend(c.name, { [choice.name]: v })}>
                {label(v)}
              </button>
            ));
          }
          return (
            <button key={c.name} className="act" disabled={busy === c.name}
                    onClick={() => onSend(c.name)}>
              {c.name === "ramp_stop" ? "Stop" : c.title || label(c.name)}
            </button>
          );
        })}
      </div>
    </div>
  );
}

/** What color this light is being told to become.
 *
 *  The same picker the connections editor uses — wheel, RGB boxes, kelvin, and the swatches this
 *  house already uses. Two sliders labelled `hue` and `sat` is not how anybody chooses a color,
 *  and a second picker written for this pane would be the one that stopped matching.
 *
 *  Sent on a press rather than as the wheel moves: a drag is a hundred positions, and the bridges
 *  rate-limit long before somebody has settled on an amber. Starts where the light already is, so
 *  a nudge is a nudge and not a jump.
 */
function ColorPicker({ binding, project, color, white, busy, onSend }: {
  binding: Binding; project: Project;
  /** At least one of the two. A fitting may be full color, tunable white, or both. */
  color?: Command; white?: Command; busy: boolean;
  onSend: (command: string, args: Record<string, unknown>) => void;
}) {
  const [draft, setDraft] = useState<Color | null>(null);
  const { hue, sat, kelvin } = binding.values;
  const live: Color = color && typeof hue === "number" && typeof sat === "number"
    ? { mode: "hs", hue, sat }
    : typeof kelvin === "number" && white
      ? { mode: "cct", kelvin }
      : { mode: "hs", hue: 30, sat: 60 };
  const value = draft ?? live;

  return (
    <div className="ctl-cmd">
      <label>{(color ?? white)!.title || label((color ?? white)!.name)}</label>
      <ColorField value={value} project={project} automations={project.automations}
                   hue={!!color} kelvin={kelvinRange(white)} onChange={setDraft} />
      <div className="ctl-row">
        <button className="act primary" disabled={busy}
                onClick={() => value.mode === "cct"
                  ? onSend(white!.name, { kelvin: value.kelvin })
                  : onSend(color!.name, { hue: value.hue, sat: value.sat })}>
          Send
        </button>
      </div>
    </div>
  );
}
