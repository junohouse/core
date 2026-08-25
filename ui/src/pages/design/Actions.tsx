import { useCallback, useEffect, useState } from "react";
import { toast } from "sonner";
import { api, type DriverAction, type DriverActionArg } from "../../api";
import { Tip, useDialog } from "../../components/Dialogs";
import { Select } from "../../components/Select";
import { Switch } from "../../components/Switch";

/** What a device's driver can be asked to do beyond its proxy contract.
 *
 *  Generated from the manifest, never written per driver — the same bargain `Controls` makes
 *  with proxy contracts, and for the same reason: a driver that declares an action tomorrow is
 *  reachable tomorrow, without anybody editing this file.
 *
 *  Until this existed none of them were reachable at all. Core has had `GET /device/actions`
 *  and `POST /device/action` the whole time and the configurator never called either, so a
 *  Zigbee coordinator could not be put into pairing mode and an occupancy sensor could not be
 *  told to hold presence for longer than the fifteen seconds it ships with. Both were one curl
 *  away and no clicks away, which is the worst place for a feature to be: it looks finished
 *  from the API and missing from the product.
 *
 *  ponytail: the list is the *driver's*, not this device's, so a Zigbee coordinator also offers
 *  "Hold presence for" and a sensor behind it also offers "Allow devices to join". Harmless —
 *  the driver refuses what does not apply, with a reason — but it is clutter, and on a mesh
 *  with several device types it will get worse. Fixing it properly needs the per-node answer
 *  the adapter already computes: `core-zigbee` sends a `settings` list on every node and the
 *  SDK's `Node` has no field for it, so core drops it on the floor. Add `Node.settings`, keep
 *  it on the device at adopt time, and filter here.
 */
export function Actions({ device, settings, mode = "all", only, onRan, onRemoved }: {
  device: number; settings?: Record<string, unknown>; onRan?: () => void; onRemoved?: () => void;
  /** Mesh removal is deliberately last, after everyday settings and test events. */
  mode?: "all" | "regular" | "destructive";
  /** Just these, in this order. A declared pane names the buttons it wants — see `DeclaredPane`
   *  — because which one somebody reaches for first is a judgement the driver made, and every
   *  action the device has is not the answer on a pane about one thing. */
  only?: string[];
}) {
  const [actions, setActions] = useState<DriverAction[] | null>(null);
  const [err, setErr] = useState<string | null>(null);

  const read = useCallback(async () => {
    try {
      const r = await api.deviceActions(device);
      if (r.error) { setErr(r.error); setActions([]); }
      else { setErr(null); setActions(r.actions ?? []); }
    } catch (e) {
      setErr(String(e));
      setActions([]);
    }
  }, [device]);

  useEffect(() => { read(); }, [read]);

  if (actions === null) return <p className="empty">Reading…</p>;
  if (err) return <p className="err">{err}</p>;
  // A named subset keeps the driver's order, not the manifest's: `only` is a list of buttons
  // somebody arranged, and re-sorting it here would undo the arranging.
  const visible = only
    ? only.map((name) => actions.find((a) => a.name === name)).filter((a) => a !== undefined)
    : actions.filter((action) => mode === "all"
      ? true
      : mode === "destructive"
        ? action.name === "remove_node"
        : action.name !== "remove_node");

  if (!visible.length) {
    return <p className="empty">This driver declares nothing beyond its contract.</p>;
  }

  return (
    <>
      {visible.map((a) => (
        <ActionRow key={a.name} device={device} action={a} settings={settings}
                   onRan={onRan} onRemoved={onRemoved} />
      ))}
    </>
  );
}

function ActionRow({ device, action, settings = {}, onRan, onRemoved }: {
  device: number; action: DriverAction; settings?: Record<string, unknown>;
  onRan?: () => void; onRemoved?: () => void;
}) {
  const [args, setArgs] = useState<Record<string, unknown>>(
    () => defaults(action, settings),
  );
  // An arriving report should update an untouched form, but never move a slider out from under
  // someone choosing a new value. Once they edit a field, their draft remains authoritative
  // until they leave or send it.
  const [changed, setChanged] = useState<Set<string>>(new Set());
  const [busy, setBusy] = useState(false);
  const dialog = useDialog();

  useEffect(() => {
    const current = defaults(action, settings);
    setArgs((previous) => {
      const next = { ...previous };
      for (const arg of action.arg) {
        if (!changed.has(arg.name)) next[arg.name] = current[arg.name];
      }
      return sameArgs(previous, next) ? previous : next;
    });
  }, [action, settings, changed]);

  function setArg(name: string, value: unknown) {
    setChanged((was) => new Set(was).add(name));
    setArgs((was) => ({ ...was, [name]: value }));
  }

  async function run() {
    // `confirm` is the driver's own flag, so the driver decides what deserves a question
    // rather than this file guessing from the name. `danger` decides how it is worded.
    //
    // The application's dialog rather than the browser's: `window.confirm` is unstyleable, on
    // some platforms suppressed outright — a question that silently answers no — and the one
    // remaining place in this UI that looked like it belonged to something else.
    if (action.confirm && !await dialog.confirm({
      title: action.label,
      description: action.danger
        ? `${action.description} This cannot be undone.`
        : action.description,
      confirmLabel: action.label,
      danger: action.danger,
    })) return;
    setBusy(true);
    const t = toast.loading(action.label);
    try {
      const r = await api.runAction(device, action.name, args);
      // A driver that refused says why. Reporting it as success because the HTTP call worked
      // is how somebody ends up standing at a sensor waiting for a mesh that never opened.
      if (r.error) {
        toast.error(r.error, { id: t });
      } else if (action.name === "remove_node") {
        // This is deliberately one user action: asking a mesh to forget a node but leaving the
        // local device behind produces a dead, still-configured card. The manifest's confirmation
        // already explains that this is destructive, so remove the project device immediately
        // after the request has been accepted by its adapter.
        const removed = await api.removeDevice(device);
        if (removed.error) {
          toast.error(`Mesh removal requested, but configurator removal failed: ${removed.error}`, { id: t });
          onRan?.();
        } else {
          toast.success("Removed from mesh and configurator", { id: t });
          onRemoved?.();
          onRan?.();
        }
      } else {
        toast.success(action.label, { id: t });
        onRan?.();
      }
    } catch (e) {
      toast.error(String(e), { id: t });
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="ctl-cmd">
      <Tip text={action.description}>
        <label>{action.label}</label>
      </Tip>
      <div className="ctl-row wrap" style={{ gap: 8, alignItems: "center" }}>
        {action.arg.map((p) => (
          <div key={p.name} className="ctl-arg">
            <Tip text={p.tooltip}>
              <span className="ctl-argname">{p.label || p.name}</span>
            </Tip>
            <ArgWidget arg={p} value={args[p.name]}
                       onChange={(v) => setArg(p.name, v)} />
          </div>
        ))}
        <span className="grow" />
        <button className={"act " + (action.danger ? "danger" : "primary")}
                disabled={busy} onClick={run}>
          {busy ? "Sending…" : action.arg.length ? "Send" : action.label}
        </button>
      </div>
    </div>
  );
}

/** Start where the driver said to start, so a form is never submitted empty on someone's
 *  behalf. An action whose argument is optional and unfilled sends nothing for it and lets the
 *  driver apply its own default — which is not the same as sending zero. */
function defaults(action: DriverAction, settings: Record<string, unknown>): Record<string, unknown> {
  const out: Record<string, unknown> = {};
  for (const arg of action.arg) {
    const current = settingFor(action.name, arg.name, settings);
    if (current !== undefined && current !== null) out[arg.name] = current;
    else if (arg.default !== null && arg.default !== undefined) out[arg.name] = arg.default;
  }
  return out;
}

/** Action argument names describe the request; state names describe the device. Most match, and
 * these two Zigbee settings are intentionally translated so every adapter need not expose its
 * raw protocol property in a control label. */
function settingFor(action: string, arg: string, settings: Record<string, unknown>) {
  const names = action === "set_presence_hold" && arg === "seconds"
    ? ["hold_seconds", "occupancy_timeout", "motion_timeout"]
    : action === "set_presence_sensitivity" && arg === "sensitivity"
      ? ["sensitivity", "occupancy_sensitivity"]
      : [arg];
  return names.map((name) => settings[name]).find((value) => value !== undefined && value !== null);
}

function sameArgs(a: Record<string, unknown>, b: Record<string, unknown>) {
  const keys = new Set([...Object.keys(a), ...Object.keys(b)]);
  return [...keys].every((key) => a[key] === b[key]);
}

/** The widget follows the declared shape, as it does for command parameters. */
function ArgWidget({ arg, value, onChange }: {
  arg: DriverActionArg; value: unknown; onChange: (v: unknown) => void;
}) {
  if (arg.values.length > 0) {
    // Three sensitivity levels are choices someone reaches for, not a select hidden behind a
    // click. The selected one is explicit, and the normal Send button still makes the write a
    // deliberate action rather than changing hardware while a choice is being considered.
    if (arg.values.length <= 4) {
      const selected = String(value ?? arg.values[0]);
      return (
        <div className="ctl-row wrap" role="radiogroup" aria-label={arg.label || arg.name}>
          {arg.values.map((option) => (
            <button key={option} type="button"
                    className={"act" + (selected === option ? " primary" : "")}
                    aria-pressed={selected === option}
                    onClick={() => onChange(option)}>
              {option}
            </button>
          ))}
        </div>
      );
    }
    return (
      <Select value={String(value ?? arg.values[0])} onValueChange={onChange}
              label={arg.label || arg.name}
              options={arg.values.map((v) => ({ value: v, label: v }))} />
    );
  }
  if (arg.type === "bool") {
    return (
      <Switch checked={Boolean(value)} onCheckedChange={onChange} label={arg.label || arg.name} />
    );
  }
  if (arg.type === "number") {
    if (arg.min !== null && arg.max !== null) {
      return <ActionSlider arg={arg} value={value} onChange={onChange} />;
    }
    return (
      <input type="number" value={value === undefined ? "" : String(value)}
             min={arg.min ?? undefined} max={arg.max ?? undefined}
             style={{ width: 90 }}
             // Empty is "say nothing and let the driver decide", not zero.
             onChange={(e) => onChange(e.target.value === "" ? undefined : Number(e.target.value))} />
    );
  }
  return (
    <input type="text" value={value === undefined ? "" : String(value)}
           onChange={(e) => onChange(e.target.value || undefined)} />
  );
}

/** A driver action with bounded numeric input is a setting, not free-form text. */
function ActionSlider({ arg, value, onChange }: {
  arg: DriverActionArg; value: unknown; onChange: (v: number) => void;
}) {
  const min = arg.min ?? 0;
  const max = arg.max ?? 100;
  const initial = typeof value === "number" ? value : Number(arg.default ?? min);
  const [draft, setDraft] = useState(() => Math.max(min, Math.min(max, initial)));

  useEffect(() => {
    if (typeof value !== "number") return;
    setDraft(Math.max(min, Math.min(max, value)));
  }, [value, min, max]);

  const suffix = arg.name === "seconds" ? " s" : "";
  return (
    <div className="ctl-row" style={{ gap: 8 }}>
      <input type="range" min={min} max={max} step={1} value={draft}
             aria-label={arg.label || arg.name}
             onChange={(e) => {
               const next = Number(e.target.value);
               setDraft(next);
               onChange(next);
             }} />
      <output className="ctl-val ctl-num">{draft}{suffix}</output>
    </div>
  );
}
