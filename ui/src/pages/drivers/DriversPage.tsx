import { useCallback, useEffect, useRef, useState } from "react";
import { Download, Trash2, TriangleAlert, Upload } from "lucide-react";
import { toast } from "sonner";
import { api, type Driver } from "../../api";
import { useDialog } from "../../components/Dialogs";
import { byVendor, withoutPrefix } from "../../lib/vendors";
import { classIcon } from "../../components/icons";
import { goingWith, inUse, list } from "../../lib/drivers";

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
 *
 *  A tab on the Project rather than a page of its own: what a controller has installed is a
 *  property of the project the same way its name and its backup are, and the list of what
 *  could be added — Items, two panels to the right — is the same subject from the other end.
 *  Items links straight here.
 */
export function DriversPage() {
  const [drivers, setDrivers] = useState<Driver[] | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const dialog = useDialog();
  const fileRef = useRef<HTMLInputElement>(null);

  // Upload a hand-built or third-party .junodrv without leaving this page. Same path as the
  // window-wide drop zone: core inspects the package before anything is written, and the
  // third-party warning is said out loud, because a driver runs with the controller's privileges.
  async function upload(file: File) {
    if (!file.name.endsWith(".junodrv")) {
      toast.error(`${file.name} is not a .junodrv package`);
      return;
    }
    let found;
    try {
      found = await api.inspectPackage(file);
    } catch (e) {
      toast.error(String(e));
      return;
    }
    if (found.error) { toast.error(`${file.name}: ${found.error}`); return; }
    if (!await dialog.confirm({
      title: `Install ${found.name}?`,
      description: `${found.manufacturer ? `${found.manufacturer} · ` : ""}v${found.version} — `
        + `${found.drivers.map((d) => d.driver_id).join(", ")}. It will be marked third-party: `
        + "nobody certified this build and the controller will never update it for you. A driver "
        + "runs with the controller's own privileges — install packages you trust.",
      confirmLabel: "Install",
    })) return;
    setBusy("upload");
    const t = toast.loading(`Installing ${found.name}…`);
    try {
      const r = await api.uploadPackage(file);
      if (r.error) toast.error(`${file.name}: ${r.error}`, { id: t });
      else { toast.success(`Installed ${(r.installed ?? []).join(", ")}`, { id: t }); await load(); }
    } catch (e) {
      toast.error(String(e), { id: t });
    } finally {
      setBusy(null);
    }
  }

  const load = useCallback(async () => {
    try {
      // Built-ins are not on this page. They ship inside the controller and arrive when it
      // does — there is no package behind them, nothing in the registry to compare against and
      // no version of one that is not the version of core already running. A page about what
      // this controller has fetched should not list the things it could never fetch.
      const got = (await api.installedDrivers()).drivers ?? [];
      setDrivers(got.filter((d) => !isBuiltIn(d)));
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

  /** Every stale driver, one after another.
   *
   *  Sequentially rather than at once: each one is a download and an install that replaces a
   *  loaded package, and eleven of those in flight against one controller is a way to find out
   *  what it does under load rather than a way to update drivers. The count in the toast is
   *  what makes waiting for it bearable. */
  async function updateAll(stale: Driver[]) {
    setBusy("all");
    const t = toast.loading(`Updating ${stale.length} drivers…`);
    const failed: string[] = [];
    for (const [i, d] of stale.entries()) {
      toast.loading(`Updating ${d.name} — ${i + 1} of ${stale.length}…`, { id: t });
      try {
        const r = await api.installFromRegistry(d.driver_id);
        if (r.error) failed.push(`${d.name}: ${r.error}`);
      } catch (e) {
        failed.push(`${d.name}: ${e}`);
      }
    }
    // Named, not counted. "3 failed" sends somebody back through the list one at a time to
    // find out which three.
    if (failed.length === 0) toast.success(`Updated ${stale.length} drivers`, { id: t });
    else toast.error(failed.join(" · "), { id: t, duration: 12_000 });
    await load();
    setBusy(null);
  }

  async function remove(d: Driver) {
    const going = goingWith(d, drivers ?? []);
    const others = going.filter((x) => x.driver_id !== d.driver_id);
    if (!await dialog.confirm({
      title: `Remove ${d.name}?`,
      // Named, not counted. A dialog offering to remove a bridge that also removes every light
      // behind it, silently, is a dialog that lied — and the count on its own does not say
      // whether the thing about to go is the one holding the house together.
      description: others.length === 0
        ? "The package is unloaded and its file deleted. Adding it again fetches it from the "
          + "catalog."
        : `This also removes ${list(others.map((x) => x.name))}, which ${
            others.length === 1 ? "comes" : "come"} in the same package or cannot work without `
          + "it. Adding it again fetches the lot from the catalog.",
      confirmLabel: "Remove", danger: true,
    })) return;
    setBusy(d.driver_id);
    try {
      const r = await api.removeDriver(d.driver_id);
      if (r.error) toast.error(String(r.error));
      else toast.success(going.length > 1
        ? `Removed ${d.name} and ${going.length - 1} more`
        : `Removed ${d.name}`);
      await load();
    } finally {
      setBusy(null);
    }
  }

  if (err) return <div className="panel-body"><p className="err" style={{ padding: 14 }}>{err}</p></div>;
  if (!drivers) return <div className="panel-body"><p className="empty">Loading…</p></div>;

  const groups = byVendor(drivers, (d) => d.driver_id, (d) => [d.name]);
  // One per package: eleven stale Hue drivers are one download, and installing it eleven times
  // in a row replaces the same loaded package eleven times to reach the state the first one
  // already reached.
  const staleDrivers = drivers.filter(isStale).filter((d, i, all) =>
    !d.package || all.findIndex((x) => x.package === d.package) === i);
  const stale = staleDrivers.length;

  return (
    <>
      <div className="toolbar">
        {/* Only when there is something to update. A permanently disabled button on a page
            where everything is current reads as a feature that is broken. */}
        {staleDrivers.length > 0 && (
          <button className="act primary" disabled={!!busy}
                  onClick={() => void updateAll(staleDrivers)}>
            <Download size={13} strokeWidth={2} /> Update all ({staleDrivers.length})
          </button>
        )}
        <button className="act" disabled={busy === "upload"}
                onClick={() => fileRef.current?.click()}>
          <Upload size={13} strokeWidth={2} /> Upload driver…
        </button>
        <input ref={fileRef} type="file" accept=".junodrv" style={{ display: "none" }}
               onChange={(e) => {
                 const f = e.target.files?.[0];
                 e.target.value = "";
                 if (f) void upload(f);
               }} />
      </div>
      <div className="panel-body">
      <p className="hint">
        What this controller has, and which build. {drivers.length} installed
        {stale > 0 && <> · <b>{stale} with an update</b></>}. Drop a <code>.junodrv</code> anywhere,
        or use Upload.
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
                {/* One fetch per *package*, on the row that speaks for it. The Hue package is a
                    bridge, five kinds of bulb, three controls and a sensor — one file, one
                    version, one download — and a Refetch button on each of the eleven offered
                    eleven ways to do the same thing and implied they could drift apart. A driver
                    with no package behind it is its own, which is right for a sideload. */}
                {speaksFor(d, g.entries) && (
                  <button className={"act" + (isStale(d) ? " primary" : "")}
                          disabled={!!busy}
                          title={siblings(d, g.entries) > 1
                            ? `${siblings(d, g.entries)} drivers, one package`
                            : undefined}
                          onClick={() => void update(d)}>
                    <Download size={13} strokeWidth={2} />
                    {isStale(d) ? "Update" : "Refetch"}
                    {siblings(d, g.entries) > 1 && ` (${siblings(d, g.entries)})`}
                  </button>
                )}
                {/* Refused by core while anything still uses it, which is the right way round —
                    a project full of devices whose driver has gone is not recoverable from
                    here. Disabled rather than hidden, so the count explains why. Counted over
                    everything that would go with it: removing a bridge takes the lights behind
                    it, so a light still in the project refuses the bridge. */}
                <button className="act danger"
                        disabled={busy === d.driver_id || inUse(d, drivers) > 0}
                        title={inUse(d, drivers) > 0
                          ? `${inUse(d, drivers)} device(s) still use this package`
                          : "Remove"}
                        onClick={() => void remove(d)}>
                  <Trash2 size={13} strokeWidth={2} />
                </button>
              </div>
            </div>
          ))}
        </div>
      ))}
      </div>
    </>
  );
}

/** Whether the catalog is offering a different build from the one installed.
 *
 *  Both halves have to be known. An unreachable registry, a sideloaded driver, a package built
 *  by hand: any of those leaves one side empty, and "unknown" is not "stale" — badging those as
 *  out of date would be telling somebody to fix something nobody can see. */
function isStale(d: Driver): boolean {
  if (isBuiltIn(d)) return false;
  return !!d.commit && !!d.latest_commit && d.commit !== d.latest_commit;
}

/** Whether this row carries the fetch action for the package it came out of.
 *
 *  A package is installed and removed whole — see `Available.package` — so fetching it from any
 *  one of its drivers fetches all of them. The first row of a package is the one that says so.
 *  A driver with no package speaks for itself, which is what a sideload is. */
function speaksFor(d: Driver, group: Driver[]): boolean {
  if (!d.package) return true;
  return group.find((x) => x.package === d.package)?.driver_id === d.driver_id;
}

/** How many drivers in this group came out of the same package, this one included. */
function siblings(d: Driver, group: Driver[]): number {
  return d.package ? group.filter((x) => x.package === d.package).length : 1;
}

/** Shipped inside the controller rather than fetched.
 *
 *  A built-in has no package behind it and no registry entry to compare against, so it is never
 *  stale and there is nothing to refetch: it changes when core does. */
function isBuiltIn(d: Driver): boolean {
  return d.origin === "built-in";
}

/** The build, short enough to read and long enough to tell two apart. */
function build(d: Driver): string {
  if (!d.commit) return `v${d.version}`;
  const short = d.commit.slice(0, 7);
  return isStale(d) ? `${short} → ${d.latest_commit!.slice(0, 7)}` : short;
}
