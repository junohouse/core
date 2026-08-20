import { useCallback, useEffect, useState } from "react";
import { Download, Trash2, TriangleAlert } from "lucide-react";
import { toast } from "sonner";
import { api, type Driver } from "../../api";
import { useDialog } from "../../components/Dialogs";
import { byVendor, withoutPrefix } from "../../lib/vendors";
import { classIcon } from "../../components/icons";

/** What is installed, and whether it is current.
 *
 *  Drivers were only ever visible as things to *add*: the Items list offers what a house could
 *  have, and nothing said what it already had, which build, or how to be rid of one. So an
 *  update was a thing you did and then could not confirm — the case this was asked for is a
 *  television still asking for an address after the change that stopped it doing so had
 *  shipped, with no way to see that the copy in the house was older than the fix.
 *
 *  Current is judged by commit and not by version. Nothing here is released and every driver
 *  tracks `main`, so `version` reads `1.0.0` on every build a house could be running — see
 *  `Release::commit`.
 */
export function DriversPage() {
  const [drivers, setDrivers] = useState<Driver[] | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const dialog = useDialog();

  const load = useCallback(async () => {
    try {
      setDrivers((await api.installedDrivers()).drivers ?? []);
      setErr(null);
    } catch (e) {
      setErr(String(e));
    }
  }, []);
  useEffect(() => { void load(); }, [load]);

  async function update(d: Driver) {
    setBusy(d.driver_id);
    const t = toast.loading(`Updating ${d.name}…`);
    try {
      const r = await api.installFromRegistry(d.driver_id);
      if (r.error) toast.error(`${d.name}: ${r.error}`, { id: t });
      else toast.success(`${d.name} updated`, { id: t });
      await load();
    } catch (e) {
      toast.error(String(e), { id: t });
    } finally {
      setBusy(null);
    }
  }

  async function remove(d: Driver) {
    if (!await dialog.confirm({
      title: `Remove ${d.name}?`,
      description: "The package is unloaded. Anything it drives has to be removed first, and "
        + "adding it again fetches it from the catalog.",
      confirmLabel: "Remove", danger: true,
    })) return;
    setBusy(d.driver_id);
    try {
      const r = await api.removeDriver(d.driver_id);
      if (r.error) toast.error(String(r.error));
      else toast.success(`Removed ${d.name}`);
      await load();
    } finally {
      setBusy(null);
    }
  }

  if (err) return <div className="pane"><h1>Drivers</h1><p className="err">{err}</p></div>;
  if (!drivers) return <div className="pane"><p className="empty">Loading…</p></div>;

  const groups = byVendor(drivers, (d) => d.driver_id, (d) => [d.name]);
  const stale = drivers.filter(isStale).length;

  return (
    <div className="pane">
      <h1>Drivers</h1>
      <p className="lede">
        What this controller has, and which build. {drivers.length} installed
        {stale > 0 && <> · <b>{stale} with an update</b></>}.
      </p>

      {groups.map((g) => (
        <div className="card" key={g.vendor}>
          <h3>{g.label}</h3>
          {g.entries.map((d) => (
            <div className="drv" key={d.driver_id}>
              <span className="drv-ic">{classIcon(d.proxies[0] ?? "")}</span>
              <div className="drv-main">
                <b>{g.entries.length > 1 ? withoutPrefix(d.name, g.label) : d.name}</b>
                <span className="sub">{d.driver_id}</span>
              </div>
              <div className="drv-meta">
                <span className="tag">{d.origin}</span>
                {d.devices > 0 && <span className="tag accent">{d.devices} in use</span>}
                {!!d.findings?.length && (
                  <span className="tag warn" title={d.findings[0].says}>
                    <TriangleAlert size={10} strokeWidth={2.2} /> {d.findings.length}
                  </span>
                )}
                <span className="sub drv-build">{build(d)}</span>
              </div>
              <div className="drv-acts">
                <button className={"act" + (isStale(d) ? " primary" : "")}
                        disabled={busy === d.driver_id}
                        onClick={() => void update(d)}>
                  <Download size={13} strokeWidth={2} />
                  {isStale(d) ? "Update" : "Refetch"}
                </button>
                {/* Refused by core while anything still uses it, which is the right way round —
                    a project full of devices whose driver has gone is not recoverable from
                    here. Disabled rather than hidden, so the count explains why. */}
                <button className="act danger" disabled={busy === d.driver_id || d.devices > 0}
                        title={d.devices > 0 ? `${d.devices} device(s) still use it` : "Remove"}
                        onClick={() => void remove(d)}>
                  <Trash2 size={13} strokeWidth={2} />
                </button>
              </div>
            </div>
          ))}
        </div>
      ))}
    </div>
  );
}

/** Whether the catalog is offering a different build from the one installed.
 *
 *  Both halves have to be known. An unreachable registry, a sideloaded driver, a package built
 *  by hand: any of those leaves one side empty, and "unknown" is not "stale" — badging those as
 *  out of date would be telling somebody to fix something nobody can see. */
function isStale(d: Driver): boolean {
  return !!d.commit && !!d.latest_commit && d.commit !== d.latest_commit;
}

/** The build, short enough to read and long enough to tell two apart. */
function build(d: Driver): string {
  if (!d.commit) return `v${d.version}`;
  const short = d.commit.slice(0, 7);
  return isStale(d) ? `${short} → ${d.latest_commit!.slice(0, 7)}` : short;
}
