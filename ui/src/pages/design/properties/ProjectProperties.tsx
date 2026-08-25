import { Suspense, lazy, useEffect, useState } from "react";
import { toast } from "sonner";
import { api, type AddressMatch, type HouseSettings, type Project } from "../../../api";
import { useDialog } from "../../../components/Dialogs";
import { Tabs, titled } from "../../../components/Tabs";
import { DriversPage } from "../../drivers/DriversPage";
import { Row } from "./PropertyRow";

/** Its own chunk, like every other tab-sized page — the grid underneath it (TanStack Table plus
 *  its virtualizer) is weight nothing else on this panel needs. */
const LogsPage = lazy(() => import("../../logs/LogsPage").then((m) => ({ default: m.LogsPage })));

type Draft = {
  name: string;
  description: string;
  address: string;
  timezone: string;
  latitude: string;
  longitude: string;
};

/** ≈800kB of map, fetched only when Location is opened with coordinates set. */
const LocationMap = lazy(() => import("./LocationMap"));

const TABS = ["properties", "location", "clock", "drivers", "logs", "backup"] as const;
export type ProjectTab = typeof TABS[number];

/** The project itself: what it is called, where it is, what time it is there, and the file that
 *  carries all of it away.
 *
 *  This was a top-level House Settings tab, two clicks from the tree it describes. A house's
 *  name, its coordinates and its backup are properties of the project the same way a room's
 *  name is a property of the room — so they are here, where selecting the project shows them,
 *  and that tab is gone. They are drawn the way a room's and a device's properties are drawn,
 *  and they save the way those do: on blur, no Save button, because a panel where two of the
 *  three selections commit as you type and the third does not is a panel that loses edits.
 *
 *  Core is still the source of truth: this and WebUI both write `/house-settings`, and the
 *  project event stream refreshes the other one immediately. */
export function ProjectProperties({ project, refresh, tab: opened, onTab }: {
  project: Project; refresh: () => void;
  /** Which tab to show. Handed down so Items' "Manage drivers" can open this pane *on* the
   *  drivers tab — selecting the project and landing on Properties would leave somebody
   *  hunting for the thing the link promised. */
  tab: ProjectTab;
  onTab: (tab: ProjectTab) => void;
}) {
  const tab = opened;
  const setTab = onTab;
  const [details, setDetails] = useState(project.house);
  const [draft, setDraft] = useState<Draft>(() => fromSettings(project.house));
  const [busy, setBusy] = useState(false);
  const [matches, setMatches] = useState<AddressMatch[]>([]);
  const timezoneHere = Intl.DateTimeFormat().resolvedOptions().timeZone;
  // What is actually saved, not what is being typed: a half-finished latitude would otherwise
  // fly the map to the middle of the ocean between keystrokes.
  const position = details.position;

  useEffect(() => {
    setDetails(project.house);
    setDraft(fromSettings(project.house));
  }, [project.house]);

  /** Write the whole document with `patch` applied. `/house-settings` takes the identity, the
   *  timezone and the position together, so there is no such thing as saving one field: what a
   *  row's blur means is "this document, with my line changed". */
  const save = async (patch: Partial<Draft>) => {
    const next = { ...draft, ...patch };
    setDraft(next);
    const latitude = next.latitude.trim();
    const longitude = next.longitude.trim();
    // Half a coordinate is not a place. Refused rather than written, and the row keeps what was
    // typed so the other half can be filled in.
    if ((latitude === "") !== (longitude === "")) {
      toast.error("Latitude and longitude are set together");
      return;
    }
    setBusy(true);
    try {
      const result = await api.saveHouseSettings({
        name: next.name.trim(),
        description: next.description.trim(),
        address: next.address.trim(),
        timezone: next.timezone.trim(),
        ...(latitude === "" ? { clear_position: true } : {
          latitude: Number(latitude), longitude: Number(longitude),
        }),
      });
      if (result.error) throw new Error(result.error);
      setDetails(result);
      setDraft(fromSettings(result));
      setMatches([]);
      refresh();
    } catch (error) {
      toast.error(String(error));
    } finally {
      setBusy(false);
    }
  };

  const findAddress = async () => {
    const address = draft.address.trim();
    if (address.length < 5) {
      toast.error("Enter a complete U.S. street address");
      return;
    }
    setBusy(true);
    setMatches([]);
    try {
      const result = await api.geocodeAddress(address);
      if (result.error) throw new Error(result.error);
      const found = result.matches ?? [];
      if (!found.length) throw new Error("The U.S. Census could not match that address");
      setMatches(found);
    } catch (error) {
      toast.error(String(error));
    } finally {
      setBusy(false);
    }
  };

  const locate = () => {
    if (!navigator.geolocation) {
      toast.error("This browser cannot provide a location");
      return;
    }
    setBusy(true);
    navigator.geolocation.getCurrentPosition((position) => {
      setBusy(false);
      void save({
        address: "",
        latitude: position.coords.latitude.toFixed(6),
        longitude: position.coords.longitude.toFixed(6),
      });
    }, (error) => {
      setBusy(false);
      toast.error(error.message || "Location permission was not granted");
    }, { enableHighAccuracy: false, timeout: 10_000, maximumAge: 300_000 });
  };

  return (
    <>
      <div className="crumbs"><b>Project</b></div>
      <Tabs value={tab} onChange={setTab} tabs={TABS.map((t) => ({ id: t, label: titled(t) }))} />

      {tab === "properties" && <div className="panel-body">
        <table className="pg">
          <thead><tr><th>Property</th><th>Value</th></tr></thead>
          <tbody>
            <Row label="House name" value={draft.name} onSave={(v) => void save({ name: v })} />
            <Row label="Rooms" value={String(project.rooms.length)} readOnly />
            <Row label="Devices" value={String(project.devices.length)} readOnly />
            <Row label="Drivers installed" value={String(project.drivers.length)} readOnly />
            <Row label="Automations" value={String(project.automations.length)} readOnly />
            <Row label="Scenes" value={String(details.counts.scenes)} readOnly />
          </tbody>
        </table>

        <div className="section">Context for the assistant</div>
        <p className="hint">
          What someone would know walking in, that the room and device names do not say. Injected
          once as whole-house context — a room's own description stays on the room.
        </p>
        <div className="context-fields">
          <Note value={draft.description} onSave={(v) => void save({ description: v })} />
        </div>

        <p className="hint" style={{ paddingTop: 14 }}>
          Select a room or a device on the left. Drag a driver from Items onto a room to add one,
          or select both and press Add.
        </p>
      </div>}

      {tab === "location" && <div className="panel-body">
        <p className="hint">
          Coordinates stay on the controller and are what sunrise and sunset triggers are
          calculated from.{position && " Drag the pin to move the house."}
        </p>
        <table className="pg">
          <thead><tr><th>Property</th><th>Value</th></tr></thead>
          <tbody>
            <Row label="U.S. street address" value={draft.address}
                 onSave={(v) => void save({ address: v })} />
            <Row label="Latitude" value={draft.latitude} onSave={(v) => void save({ latitude: v })} />
            <Row label="Longitude" value={draft.longitude} onSave={(v) => void save({ longitude: v })} />
          </tbody>
        </table>

        <div className="toolbar" style={{ borderTop: 0, background: "transparent" }}>
          <button className="act" disabled={busy || !draft.address.trim()}
                  onClick={() => void findAddress()}>Find address…</button>
          <button className="act" disabled={busy} onClick={locate}>Use this device's location</button>
        </div>

        {position && <Suspense fallback={<div className="location-map" />}>
          <LocationMap latitude={position.latitude} longitude={position.longitude}
                       onMove={(latitude, longitude) => void save({
                         // The address the pin was dropped away from is no longer this house's
                         // address, and a stale one is worse than none: the next Find address
                         // would move the pin straight back. `locate` clears it for the same
                         // reason.
                         address: "",
                         latitude: latitude.toFixed(6), longitude: longitude.toFixed(6),
                       })} />
        </Suspense>}

        {matches.length > 0 && <>
          <div className="section">{matches.length === 1 ? "One match" : `${matches.length} matches`}</div>
          <div className="geo-matches">
            {matches.map((match) => <button key={`${match.latitude}:${match.longitude}`}
              onClick={() => void save({
                address: match.address,
                latitude: match.latitude.toFixed(6),
                longitude: match.longitude.toFixed(6),
              })}>
              <span>{match.address}</span>
              <small>{match.latitude.toFixed(6)}, {match.longitude.toFixed(6)}</small>
            </button>)}
          </div>
        </>}

        <p className="hint">
          Find address sends what is typed above to the U.S. Census, and only when pressed.
        </p>
      </div>}

      {tab === "clock" && <div className="panel-body">
        <p className="hint">
          Schedules run on an IANA timezone and follow daylight saving time on their own.
        </p>
        <table className="pg">
          <thead><tr><th>Property</th><th>Value</th></tr></thead>
          <tbody>
            <Row label="Time zone" value={draft.timezone} onSave={(v) => void save({ timezone: v })} />
            <Row label="Local time" value={details.local_time || "—"} readOnly />
            <Row label="Sunrise" value={details.sunrise ?? "No location set"} readOnly />
            <Row label="Sunset" value={details.sunset ?? "No location set"} readOnly />
          </tbody>
        </table>

        <div className="toolbar" style={{ borderTop: 0, background: "transparent" }}>
          <button className="act" disabled={busy || !timezoneHere}
                  onClick={() => void save({ timezone: timezoneHere })}>
            Use this device's time zone
          </button>
        </div>

        {!details.timezone_configured &&
          <p className="hint" style={{ color: "var(--warn)" }}>
            Running on the controller's own default until a timezone is set here.
          </p>}
      </div>}

      {tab === "drivers" && <DriversPage />}

      {tab === "logs" && (
        <Suspense fallback={<div className="panel-body"><p className="empty">Loading…</p></div>}>
          <LogsPage project={project} />
        </Suspense>
      )}

      {tab === "backup" && <div className="panel-body">
        <table className="pg">
          <thead><tr><th>Property</th><th>Value</th></tr></thead>
          <tbody>
            <Row label="Rooms" value={String(details.counts.rooms)} readOnly />
            <Row label="Devices" value={String(details.counts.devices)} readOnly />
            <Row label="Automations" value={String(details.counts.automations)} readOnly />
            <Row label="Scenes" value={String(details.counts.scenes)} readOnly />
          </tbody>
        </table>
        <div className="section">Project file</div>
        <ProjectFile project={project} refresh={refresh} />
      </div>}
    </>
  );
}

/** The house's own description. `ContextFields` is the room-and-device shape — a description
 *  and a list of spoken names — and a house has no aliases, so this borrows its one field
 *  rather than growing that component a mode. */
function Note({ value, onSave }: { value: string; onSave: (v: string) => void }) {
  const [draft, setDraft] = useState(value);
  const [editing, setEditing] = useState(false);
  useEffect(() => { if (!editing) setDraft(value); }, [value, editing]);
  return (
    <label className="context-field">
      <span className="context-label">About this home</span>
      <textarea rows={5} value={draft} maxLength={2000}
                placeholder="Layout, household preferences, or anything the assistant should know everywhere"
                onFocus={() => setEditing(true)}
                onChange={(e) => setDraft(e.target.value)}
                onBlur={() => { setEditing(false); if (draft.trim() !== value) onSave(draft.trim()); }} />
    </label>
  );
}

function fromSettings(settings: HouseSettings): Draft {
  return {
    name: settings.name,
    description: settings.description,
    address: settings.address,
    timezone: settings.timezone,
    latitude: settings.position?.latitude.toString() ?? "",
    longitude: settings.position?.longitude.toString() ?? "",
  };
}

/** Take the whole house away in one file, and put it back.
 *
 *  This is the backup an installer takes before touching a working system, and the thing that
 *  moves a project onto replacement hardware. */
function ProjectFile({ project, refresh }: { project: Project; refresh: () => void }) {
  const dialog = useDialog();
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const [file, setFile] = useState<HTMLInputElement | null>(null);

  async function download() {
    setBusy(true); setErr(null);
    try {
      const doc = await api.exportProject();
      const stamp = new Date().toISOString().slice(0, 10);
      const a = document.createElement("a");
      a.href = URL.createObjectURL(doc);
      a.download = `juno-${stamp}.junoproj`;
      a.click();
      URL.revokeObjectURL(a.href);
      const mb = (doc.size / 1024 / 1024).toFixed(1);
      toast.success(
        `Saved ${project.devices.length} devices, ${project.rooms.length} rooms ` +
        `and their drivers (${mb} MB).`);
    } catch (e) { setErr(String(e)); } finally { setBusy(false); }
  }

  async function load(chosen: File) {
    // Importing replaces everything. There is no undo short of the file they hopefully took
    // first, so the count of what is about to be lost goes in the question.
    if (!await dialog.confirm({
      title: `Replace this project with ${chosen.name}?`,
      description:
        `${project.rooms.length} rooms, ${project.devices.length} devices and ` +
        `${project.automations.length} automations here now will be discarded.`,
      confirmLabel: "Replace", danger: true,
    })) return;

    setBusy(true); setErr(null);
    try {
      const r = await api.importProject(chosen);
      if (r.error) { toast.error(r.error); return; }
      toast.success(
        `Imported ${r.devices ?? 0} devices into ${r.rooms ?? 0} rooms` +
        (r.installed?.length ? `, with ${r.installed.length} driver package(s).` : "."));
      // Drivers the archive did not carry and this controller has not got. The devices are
      // still here — installing the driver is what fixes them — so this is a to-do, not a
      // failure.
      if (r.problems?.length) {
        toast.error(`Install these drivers to finish: ${r.problems.join("; ")}`);
      }
      refresh();
    } catch (e) { setErr(String(e)); } finally { setBusy(false); }
  }

  return (
    <>
      <p className="hint">
        Everything: rooms, devices, wiring, rules — and the keys and certificates your bridges
        issued, which no wizard can re-issue. Keep the file somewhere you would keep a password.
      </p>
      <div className="toolbar" style={{ borderTop: 0, background: "transparent" }}>
        <button className="act primary" disabled={busy} onClick={() => void download()}>Export…</button>
        {/* A real button rather than a styled `label`, which the global label rule would
            turn back into a form caption. */}
        <button className="act" disabled={busy} onClick={() => file?.click()}>Import…</button>
        <input ref={setFile} type="file" accept=".junoproj,.json,application/zip" hidden
               onChange={(e) => {
                 const chosen = e.target.files?.[0];
                 // Cleared so choosing the same file twice fires again.
                 e.target.value = "";
                 if (chosen) void load(chosen);
               }} />
      </div>
      {err && <p className="err" style={{ padding: "0 14px 12px" }}>{err}</p>}
    </>
  );
}
