import { useCallback, useEffect, useRef, useState } from "react";
import { Download, GitBranch, History, Pin, Trash2, Upload } from "lucide-react";
import { toast } from "sonner";
import { api, type Driver, type DriverUpdate } from "../../api";
import { VersionsDialog } from "./VersionsDialog";
import { GitHubDialog } from "./GitHubDialog";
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
 *  What counts as an update is not decided here. Core answers it — see `catalog::Update` —
 *  because the check that runs at start *takes* the builds it is allowed to take, and a page
 *  badging a second opinion would be describing a house it is not looking at. Same major
 *  installs itself; a new major waits here, with what changed, for somebody to say yes; a beta
 *  is every build of `main` and is always taken.
 *
 *  A tab on the Project rather than a page of its own: what a controller has installed is a
 *  property of the project the same way its name and its backup are, and the list of what
 *  could be added — Items, two panels to the right — is the same subject from the other end.
 *  Items links straight here.
 */
export function DriversPage() {
  const [drivers, setDrivers] = useState<Driver[] | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  // Which driver's builds are being read. One at a time, and only on request: the list costs
  // a fetch of the catalog per driver.
  const [versionsFor, setVersionsFor] = useState<Driver | null>(null);
  // The selected package, by key rather than by value: the rows are rebuilt from scratch after
  // every install and removal, and a held object would go on describing the list as it was.
  const [pickedKey, setPickedKey] = useState<string | null>(null);
  const [github, setGithub] = useState(false);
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

  /** Fetch and install, optionally a named version — which is what a rollback is, and what
   *  taking a new major after reading its notes is. Core pins anything taken by name. */
  async function update(d: Driver, version?: string) {
    setBusy(d.driver_id);
    const t = toast.loading(`${version ? `Installing ${d.name} ${version}` : `Updating ${d.name}`}…`);
    try {
      const r = await api.installFromRegistry(d.driver_id, undefined, version);
      if (r.error) toast.error(`${d.name}: ${r.error}`, { id: t });
      else toast.success(version ? `${d.name} is on ${version}` : `${d.name} updated`, { id: t });
      await load();
    } catch (e) {
      toast.error(String(e), { id: t });
    } finally {
      setBusy(null);
    }
  }

  /** Every driver with an update waiting, one after another.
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
  // Blocked rows are not in here: nothing this button does can install a build that needs a
  // newer core, and an Update All that silently skips half of what it counted is worse than
  // one that counts what it can do. Nor is a held one — somebody rolled that back deliberately,
  // and a bulk button is not where that decision gets reversed. Its own row still can.
  const staleRows = rows.filter((row) => installable(row.update) && !row.pinned);
  const picked = rows.find((row) => row.key === pickedKey);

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
        <button className="act" onClick={() => setGithub(true)}
                title="Install and update drivers from GitHub repositories">
          <GitBranch size={13} strokeWidth={2} /> GitHub…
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

      {github && <GitHubDialog onClose={() => setGithub(false)} onChanged={() => void load()} />}

      {versionsFor && <VersionsDialog
        driver={versionsFor}
        onClose={() => setVersionsFor(null)}
        onInstall={async (version) => { setVersionsFor(null); await update(versionsFor, version); }}
        onUnpin={async () => {
          await api.pinDriver(versionsFor.driver_id);
          setVersionsFor(null);
          await load();
        }} />}

      <DataGrid rows={rows} columns={columns(busy, update, remove, setVersionsFor)} rowHeight={25}
        getRowId={(row) => row.key}
        empty="No drivers installed. Drop a .junodrv anywhere, or use Upload."
        rowClass={(row) => installable(row.update) ? "drv-stale" : undefined}
        onSelect={(row) => setPickedKey(row?.key ?? null)} />

      {/* What is in the selected package, under the sheet rather than in the bar above it.
          A package is a product line — the Hue one is a bridge, five kinds of bulb, three
          controls and a sensor — and eleven of those wrapped into a 46px strip was a list
          nobody could read: names and ids ran together on one line, and the count of what is
          in use, which is the thing that decides whether a package can be removed, was the
          first thing to wrap out of sight. */}
      {picked && <div className="drv-card">
        <div className="drv-card-head">
          <b>{picked.name}</b>
          <span>{picked.drivers.length} driver{picked.drivers.length === 1 ? "" : "s"}
            {picked.devices > 0 && <> · {picked.devices} in use</>}
            {picked.origin !== "package" && <> · {picked.origin}</>}
          </span>
          {/* The archive it came out of. The version is in it, and it is the name to look for
              in the controller's drivers directory. */}
          {picked.key.endsWith(".junodrv") && <code>{picked.key}</code>}
        </div>
        <div className="drv-card-list">
          {picked.drivers.map((d) => <div className="drv-card-row" key={d.driver_id}>
            <i>{classIcon(d.proxies[0] ?? "")}</i>
            <b>{withoutPrefix(d.name, picked.name)}</b>
            <code>{d.driver_id}</code>
            {/* Every class it provides, not just the one the icon is for: a television is a
                display and a launcher, and which of them a house is using is the question
                somebody has this panel open to answer. */}
            <span className="drv-card-proxies">{d.proxies.join(" · ")}</span>
            {d.devices > 0
              ? <em>{d.devices} in use</em>
              : <em className="dim">not used</em>}
          </div>)}
        </div>
      </div>}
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
      // Every driver in a package shares its build, so the first one with something on offer
      // speaks for the row.
      row.update ??= offered(d);
    } else {
      out.set(key, {
        key,
        // Filled in below, once every member is known: a package of one is called what its
        // driver is called, and a package of several is what their names agree on. Taking the
        // manufacturer instead gave eighteen single-driver packages one label between them —
        // eighteen rows all reading "Juno", which is a list that answers nothing.
        name: d.name,
        origin: d.origin,
        github: d.github ?? "",
        build: build(d),
        devices: d.devices,
        update: offered(d),
        pinned: d.pinned ?? "",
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
  /** The repository it follows, when it came from a GitHub link. */
  github: string;
  build: string;
  devices: number;
  /** What the catalog is offering, when it is offering anything. */
  update?: Offered;
  /** The version this package is held at by hand, if any. */
  pinned: string;
  /** The driver the fetch is addressed to. Fetching any one of a package's drivers fetches
   *  the package, so this is simply the first one seen. */
  lead: Driver;
  drivers: Driver[];
};

const column = gridColumns<Pkg>();

function columns(
  busy: string | null,
  update: (d: Driver, version?: string) => void,
  remove: (d: Driver) => void,
  versions: (d: Driver) => void,
): GridColumns<Pkg> {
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
        {/* Where its next build comes from, when that is not the registry. Certified is a
            claim about provenance, and a repository somebody linked makes none. */}
        {info.row.original.github &&
          <em className="gh" title={`Follows github.com/${info.row.original.github}`}>github</em>}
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
    column.accessor("build", {
      header: "Version", size: 168,
      cell: (info) => <span className="drv-build">
        {info.getValue()}
        {/* Held by hand. Said on the row rather than only in the version pane, because a
            driver that is not following the catalog looks exactly like one that is up to
            date until somebody goes looking for why it never moves. */}
        {info.row.original.pinned && <em title={`Held at ${info.row.original.pinned}`}>
          <Pin size={9} strokeWidth={2.4} /> held
        </em>}
      </span>,
    }),
    column.display({
      id: "actions", header: "", size: 124,
      cell: (info) => {
        const row = info.row.original;
        const update_ = row.update;
        // Three different acts wearing one button. Taking a build that installs itself anyway
        // needs no ceremony; a new major is a decision, so it goes through the pane that can
        // say what changed; and a build this core cannot run is not an offer at all.
        const blocked = update_?.kind === "blocked" ? update_ : undefined;
        return <span className="drv-acts">
          <button className={"act" + (installable(update_) ? " primary" : "")}
                  disabled={!!busy || !!blocked}
                  title={blocked
                    ? `${blocked.version} needs core ${blocked.needs_core}`
                    : row.drivers.length > 1
                      ? `${row.drivers.length} drivers, one package` : undefined}
                  onClick={(event) => {
                    event.stopPropagation();
                    if (update_?.kind === "manual") versions(row.lead);
                    else update(row.lead);
                  }}>
            <Download size={11} strokeWidth={2} />
            {update_?.kind === "manual" ? "Update…" : installable(update_) ? "Update" : "Refetch"}
          </button>
          {/* Everything the catalog holds for this driver, and the way back to a build that
              worked. Its own button rather than a menu: rolling back is the thing somebody is
              looking for at the worst moment, and it should not be hidden behind a right
              click. */}
          <button className="act icon" disabled={!!busy} title="Versions and release notes"
                  onClick={(event) => { event.stopPropagation(); versions(row.lead); }}>
            <History size={11} strokeWidth={2} />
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

/** What the catalog is offering for this driver, if anything.
 *
 *  Core's answer, not a second one worked out here — see `DriverUpdate`. Absent means the
 *  registry could not be reached or has never heard of this driver, and unknown is not stale:
 *  badging a sideload as out of date would be telling somebody to fix something nobody can see.
 */
function offered(d: Driver): Offered | undefined {
  if (isBuiltIn(d) || !d.update || d.update.kind === "current") return undefined;
  return d.update;
}

/** An update that exists — the same type minus the case that means there is nothing. */
type Offered = Exclude<DriverUpdate, { kind: "current" }>;

/** Whether pressing Update can actually install it, right now, without a conversation. */
function installable(update?: Offered): boolean {
  return update?.kind === "automatic";
}

/** Shipped inside the controller rather than fetched.
 *
 *  A built-in has no package behind it and no registry entry to compare against, so it is never
 *  stale and there is nothing to refetch: it changes when core does.
 *
 *  `bundled` is the same thing wearing a package. Zigbee, Z-Wave and Media Core ship inside the
 *  controller — see `--bundled-drivers` — so there is nothing here to update, nothing to remove,
 *  and a row offering both is three rows of buttons that all refuse. This page is what somebody
 *  *manages*; a stack that arrives with the controller is not managed, it is part of it. */
function isBuiltIn(d: Driver): boolean {
  return d.origin === "built-in" || d.origin === "bundled";
}

/** The build, short enough to read and long enough to tell two apart.
 *
 *  By version where a version means something, and by commit where it does not. On beta every
 *  build of an unreleased version reads `1.0.0-beta.n` of the same `1.0.0`, and the manifest
 *  the house installed reads plain `1.0.0` — so on that channel the only thing that separates
 *  two builds is the commit, and it is the commit that gets shown. */
function build(d: Driver): string {
  const to = offered(d)?.version ?? "";
  const rolling = [d.version, d.latest_version ?? ""].some((v) => v.includes("-"));
  if (rolling && d.commit) {
    const short = d.commit.slice(0, 7);
    return d.latest_commit && d.latest_commit !== d.commit
      ? `${short} → ${d.latest_commit.slice(0, 7)}`
      : short;
  }
  return to ? `${d.version} → ${to}` : d.version;
}
