import { useCallback, useEffect, useRef, useState } from "react";
import { Download, Trash2, TriangleAlert, Upload } from "lucide-react";
import { toast } from "sonner";
import { api, type Driver } from "../../api";
import { DataGrid, gridColumns, type GridColumns } from "../../components/DataGrid";
import { useDialog } from "../../components/Dialogs";
import { sharedName, withoutPrefix } from "../../lib/vendors";
import { classIcon } from "../../components/icons";
import { goingWith, list } from "../../lib/drivers";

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

  const rows = packages(drivers);
  const staleRows = rows.filter((row) => row.stale);

  return (
    <>
      <div className="toolbar">
        {/* Only when there is something to update. A permanently disabled button on a page
            where everything is current reads as a feature that is broken. */}
        {staleRows.length > 0 && (
          <button className="act primary" disabled={!!busy}
                  onClick={() => void updateAll(staleRows.map((row) => row.lead))}>
            <Download size={13} strokeWidth={2} /> Update all ({staleRows.length})
          </button>
        )}
        <button className="act" disabled={busy === "upload"}
                onClick={() => fileRef.current?.click()}>
          <Upload size={13} strokeWidth={2} /> Upload…
        </button>
        <span className="sub" style={{ marginLeft: "auto" }}>
          {rows.length} package{rows.length === 1 ? "" : "s"} · {drivers.length} drivers
          {staleRows.length > 0 && <> · <b>{staleRows.length} to update</b></>}
        </span>
        <input ref={fileRef} type="file" accept=".junodrv" style={{ display: "none" }}
               onChange={(e) => {
                 const f = e.target.files?.[0];
                 e.target.value = "";
                 if (f) void upload(f);
               }} />
      </div>

      <DataGrid rows={rows} columns={columns(busy, update, remove)} rowHeight={25}
        getRowId={(row) => row.key}
        empty="No drivers installed. Drop a .junodrv anywhere, or use Upload."
        rowClass={(row) => row.stale ? "drv-stale" : undefined}
        detail={(row) => <>
          <span className="grid-formula-key">{row.name} · {row.origin}
            {row.key.endsWith(".junodrv") && <><br />{row.key}</>}</span>
          <div className="drv-detail">
            {row.drivers.map((d) => <span key={d.driver_id}>
              <i>{classIcon(d.proxies[0] ?? "")}</i>
              <b>{withoutPrefix(d.name, row.name)}</b>
              <code>{d.driver_id}</code>
              {d.devices > 0 && <em>{d.devices} in use</em>}
              {d.findings?.map((f, i) => <u key={i} title={f.fix}>
                <TriangleAlert size={10} strokeWidth={2.2} /> {f.says}
              </u>)}
            </span>)}
          </div>
        </>} />
    </>
  );
}

/** One row per `.junodrv`, not per driver.
 *
 *  A package is a product line — the Hue one is a bridge, five kinds of bulb, three controls
 *  and a sensor — and it is installed, updated and removed whole. Eleven rows with eleven
 *  Refetch buttons offered eleven ways to do one thing and implied they could drift apart.
 *  What is inside a package is a question, and the answer is in the bar above the sheet when
 *  a row is selected rather than in eleven rows nobody was reading.
 *
 *  A driver with no package behind it is its own row, which is what a sideload is. */
function packages(drivers: Driver[]): Pkg[] {
  const out = new Map<string, Pkg>();
  for (const d of drivers) {
    const key = d.package || d.driver_id;
    const row = out.get(key);
    if (row) {
      row.drivers.push(d);
      row.devices += d.devices;
      row.findings += d.findings?.length ?? 0;
      row.stale ||= isStale(d);
    } else {
      out.set(key, {
        key,
        // Filled in below, once every member is known: a package of one is called what its
        // driver is called, and a package of several is what their names agree on. Taking the
        // manufacturer instead gave eighteen single-driver packages one label between them —
        // eighteen rows all reading "Juno", which is a list that answers nothing.
        name: d.name,
        origin: d.origin,
        build: build(d),
        devices: d.devices,
        findings: d.findings?.length ?? 0,
        stale: isStale(d),
        lead: d,
        drivers: [d],
      });
    }
  }
  for (const row of out.values()) {
    if (row.drivers.length > 1) {
      row.name = sharedName(row.drivers.map((d) => d.name)) || row.lead.manufacturer || row.name;
    }
  }
  return [...out.values()].sort((a, b) => a.name.localeCompare(b.name));
}

type Pkg = {
  key: string;
  name: string;
  origin: string;
  build: string;
  devices: number;
  findings: number;
  stale: boolean;
  /** The driver the fetch is addressed to. Fetching any one of a package's drivers fetches
   *  the package, so this is simply the first one seen. */
  lead: Driver;
  drivers: Driver[];
};

const column = gridColumns<Pkg>();

function columns(busy: string | null, update: (d: Driver) => void, remove: (d: Driver) => void)
: GridColumns<Pkg> {
  return [
    column.accessor("name", {
      header: "Package", size: 220,
      // Where it came from, marked only when it is not the ordinary answer. Everything on this
      // page was fetched from the catalog except a sideload, and a column reading "package" on
      // every row but one is a column that hides the one.
      cell: (info) => <span className="drv-name">
        {info.getValue()}
        {info.row.original.origin !== "package" &&
          <em title={`Origin: ${info.row.original.origin}`}>{info.row.original.origin}</em>}
      </span>,
    }),
    column.accessor((row) => row.drivers.length, {
      id: "drivers", header: "Drivers", size: 58,
      cell: (info) => <span className="drv-n">{info.getValue()}</span>,
    }),
    column.accessor("devices", {
      id: "devices", header: "In use", size: 58,
      cell: (info) => info.getValue() > 0
        ? <span className="drv-n on">{info.getValue()}</span>
        : <span className="drv-n dim">—</span>,
    }),
    column.accessor("build", { header: "Build", size: 140 }),
    column.accessor("findings", {
      header: "Lint", size: 48,
      cell: (info) => info.getValue() > 0
        ? <span className="drv-n warn"><TriangleAlert size={10} strokeWidth={2.2} />
            {info.getValue()}</span>
        : <span className="drv-n dim">—</span>,
    }),
    column.display({
      id: "actions", header: "", size: 124,
      cell: (info) => {
        const row = info.row.original;
        return <span className="drv-acts">
          <button className={"act" + (row.stale ? " primary" : "")} disabled={!!busy}
                  title={row.drivers.length > 1
                    ? `${row.drivers.length} drivers, one package` : undefined}
                  onClick={(event) => { event.stopPropagation(); update(row.lead); }}>
            <Download size={11} strokeWidth={2} />{row.stale ? "Update" : "Refetch"}
          </button>
          {/* Refused by core while anything still uses it, which is the right way round — a
              project full of devices whose driver has gone is not recoverable from here.
              Disabled rather than hidden, so the count explains why. */}
          <button className="act icon danger" disabled={!!busy || row.devices > 0}
                  title={row.devices > 0
                    ? `${row.devices} device(s) still use this package`
                    : "Remove"}
                  onClick={(event) => { event.stopPropagation(); remove(row.lead); }}>
            <Trash2 size={11} strokeWidth={2} />
          </button>
        </span>;
      },
    }),
  ];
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
