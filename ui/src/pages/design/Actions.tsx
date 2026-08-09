import { useCallback, useEffect, useState } from "react";
import { toast } from "sonner";
import { api, type DriverAction, type DriverActionArg } from "../../api";
import { Tip } from "../../components/Dialogs";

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
export function Actions({ device, onRan }: { device: number; onRan?: () => void }) {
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
  if (!actions.length) {
    return <p className="empty">This driver declares nothing beyond its contract.</p>;
  }

  return (
    <>
      {actions.map((a) => (
        <ActionRow key={a.name} device={device} action={a} onRan={onRan} />
      ))}
    </>
  );
}

function ActionRow({ device, action, onRan }: {
  device: number; action: DriverAction; onRan?: () => void;
}) {
  const [args, setArgs] = useState<Record<string, unknown>>(() => defaults(action.arg));
  const [busy, setBusy] = useState(false);

  async function run() {
    // `confirm` is the driver's own flag, so the driver decides what deserves a question
    // rather than this file guessing from the name. `danger` decides how it is worded.
    if (action.confirm) {
      const what = action.danger
        ? `${action.label}\n\n${action.description}\n\nThis cannot be undone.`
        : `${action.label}\n\n${action.description}`;
      if (!window.confirm(what)) return;
    }
    setBusy(true);
    const t = toast.loading(action.label);
    try {
      const r = await api.runAction(device, action.name, args);
      // A driver that refused says why. Reporting it as success because the HTTP call worked
      // is how somebody ends up standing at a sensor waiting for a mesh that never opened.
      if (r.error) toast.error(r.error, { id: t });
      else { toast.success(action.label, { id: t }); onRan?.(); }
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
            <span className="ctl-argname">{p.label || p.name}</span>
            <ArgWidget arg={p} value={args[p.name]}
                       onChange={(v) => setArgs((a) => ({ ...a, [p.name]: v }))} />
          </div>
        ))}
        <span className="grow" />
        <button className={"act " + (action.danger ? "danger" : "primary")}
                disabled={busy} onClick={run}>
          {busy ? "Working…" : action.label}
        </button>
      </div>
    </div>
  );
}

/** Start where the driver said to start, so a form is never submitted empty on someone's
 *  behalf. An action whose argument is optional and unfilled sends nothing for it and lets the
 *  driver apply its own default — which is not the same as sending zero. */
function defaults(args: DriverActionArg[]): Record<string, unknown> {
  const out: Record<string, unknown> = {};
  for (const a of args) if (a.default !== null && a.default !== undefined) out[a.name] = a.default;
  return out;
}

/** The widget follows the declared shape, as it does for command parameters. */
function ArgWidget({ arg, value, onChange }: {
  arg: DriverActionArg; value: unknown; onChange: (v: unknown) => void;
}) {
  if (arg.values.length > 0) {
    return (
      <select value={String(value ?? arg.values[0])} onChange={(e) => onChange(e.target.value)}>
        {arg.values.map((v) => <option key={v} value={v}>{v}</option>)}
      </select>
    );
  }
  if (arg.type === "bool") {
    return (
      <input type="checkbox" checked={Boolean(value)}
             onChange={(e) => onChange(e.target.checked)} />
    );
  }
  if (arg.type === "number") {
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
