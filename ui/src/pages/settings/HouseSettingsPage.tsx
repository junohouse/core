import { useEffect, useState, type ReactNode } from "react";
import { Clock3, DatabaseBackup, Home, MapPin, TestTube2 } from "lucide-react";
import { toast } from "sonner";
import { api, type AddressMatch, type HouseSettings, type Project } from "../../api";

type Draft = {
  name: string;
  description: string;
  address: string;
  timezone: string;
  latitude: string;
  longitude: string;
};

/** Installer view of the same document WebUI edits. Core is the source of truth: both panels
 * write `/house-settings`, and the project event stream refreshes the other one immediately. */
export function HouseSettingsPage({ project, refresh }: {
  project: Project;
  refresh: () => Promise<void>;
}) {
  const [details, setDetails] = useState(project.house);
  const [draft, setDraft] = useState<Draft>(() => fromSettings(project.house));
  const [saving, setSaving] = useState(false);
  const [locating, setLocating] = useState(false);
  const [geocoding, setGeocoding] = useState(false);
  const [matches, setMatches] = useState<AddressMatch[]>([]);
  const timezoneHere = Intl.DateTimeFormat().resolvedOptions().timeZone;

  useEffect(() => {
    setDetails(project.house);
    setDraft(fromSettings(project.house));
  }, [project.house]);

  const replace = (patch: Partial<Draft>) => setDraft((current) => ({ ...current, ...patch }));
  const commit = async (patch: Parameters<typeof api.saveHouseSettings>[0], message: string) => {
    setSaving(true);
    try {
      const result = await api.saveHouseSettings(patch);
      if (result.error) throw new Error(result.error);
      setDetails(result);
      setDraft(fromSettings(result));
      setMatches([]);
      toast.success(message);
      await refresh();
    } catch (error) {
      toast.error(String(error));
    } finally {
      setSaving(false);
    }
  };

  const save = async () => {
    const latitude = draft.latitude.trim();
    const longitude = draft.longitude.trim();
    if ((latitude === "") !== (longitude === "")) {
      toast.error("Latitude and longitude must be set together");
      return;
    }
    await commit({
      name: draft.name.trim(),
      description: draft.description.trim(),
      address: draft.address.trim(),
      timezone: draft.timezone.trim(),
      ...(latitude === "" ? { clear_position: true } : {
        latitude: Number(latitude), longitude: Number(longitude),
      }),
    }, "House settings saved");
  };

  const findAddress = async () => {
    const address = draft.address.trim();
    if (address.length < 5) {
      toast.error("Enter a complete U.S. street address");
      return;
    }
    setGeocoding(true);
    setMatches([]);
    try {
      const result = await api.geocodeAddress(address);
      if (result.error) throw new Error(result.error);
      const found = result.matches ?? [];
      if (!found.length) throw new Error("The U.S. Census could not match that address");
      setMatches(found);
      toast.message(found.length === 1 ? "Confirm the matched address" : `Choose from ${found.length} matches`);
    } catch (error) {
      toast.error(String(error));
    } finally {
      setGeocoding(false);
    }
  };

  const chooseAddress = (match: AddressMatch) => {
    replace({
      address: match.address,
      latitude: match.latitude.toFixed(6),
      longitude: match.longitude.toFixed(6),
    });
    setMatches([]);
    toast.message("Address and coordinates ready to save");
  };

  const locate = () => {
    if (!navigator.geolocation) {
      toast.error("This browser cannot provide a location");
      return;
    }
    setLocating(true);
    navigator.geolocation.getCurrentPosition((position) => {
      replace({
        address: "",
        latitude: position.coords.latitude.toFixed(6),
        longitude: position.coords.longitude.toFixed(6),
      });
      setMatches([]);
      setLocating(false);
      toast.message("Location ready to save");
    }, (error) => {
      setLocating(false);
      toast.error(error.message || "Location permission was not granted");
    }, { enableHighAccuracy: false, timeout: 10_000, maximumAge: 300_000 });
  };

  return <div className="settings-page pane">
    <div className="settings-head">
      <div><h1>House Settings</h1><p className="lede">Identity, global AI context, local time,
        daylight calculations, simulation, and backups for this controller.</p></div>
      <button className="act primary" disabled={saving || !draft.name.trim()}
        onClick={() => void save()}>{saving ? "Saving…" : "Save changes"}</button>
    </div>

    <div className="settings-grid">
      <SettingsCard icon={<Home size={17} />} title="Identity"
        detail="Travels with the project and appears in both control surfaces.">
        <Field label="House name"><input maxLength={80} value={draft.name}
          onChange={(event) => replace({ name: event.target.value })} /></Field>
        <Field label="About this home"><textarea maxLength={2000} value={draft.description}
          onChange={(event) => replace({ description: event.target.value })}
          placeholder="Layout, household preferences, or anything the AI should know globally…" /></Field>
        <p className="settings-help">Room- and device-specific descriptions remain in System Design.
          This text is injected once as whole-house context.</p>
      </SettingsCard>

      <SettingsCard icon={<Clock3 size={17} />} title="Clock & daylight"
        detail="Schedules use an IANA timezone and automatically follow daylight saving time.">
        <Field label="Time zone"><div className="settings-inline"><input value={draft.timezone}
          onChange={(event) => replace({ timezone: event.target.value })}
          placeholder="America/Los_Angeles" /><button className="act" disabled={!timezoneHere}
          onClick={() => replace({ timezone: timezoneHere })}>Use installer device</button></div></Field>
        <div className="settings-metrics">
          <Metric label="Local time" value={details.local_time || "—"} />
          <Metric label="Sunrise" value={details.sunrise ?? "No location"} />
          <Metric label="Sunset" value={details.sunset ?? "No location"} />
        </div>
        {!details.timezone_configured && <p className="settings-help warn">Using the controller
          default until this page is saved.</p>}
      </SettingsCard>

      <SettingsCard icon={<MapPin size={17} />} title="Position"
        detail="Coordinates stay on Core and are used to calculate solar triggers.">
        <Field label="U.S. street address"><div className="settings-inline">
          <input maxLength={100} autoComplete="street-address" value={draft.address}
            onChange={(event) => { replace({ address: event.target.value }); setMatches([]); }}
            onKeyDown={(event) => {
              if (event.key === "Enter") { event.preventDefault(); void findAddress(); }
            }} placeholder="4600 Silver Hill Rd, Washington, DC 20233" />
          <button className="act" disabled={geocoding || !draft.address.trim()}
            onClick={() => void findAddress()}>{geocoding ? "Finding…" : "Find address"}</button>
        </div></Field>
        {matches.length > 0 && <div className="settings-address-matches" aria-label="Address matches">
          {matches.map((match) => <button key={`${match.latitude}:${match.longitude}`}
            onClick={() => chooseAddress(match)}><span>{match.address}</span>
            <small>{match.latitude.toFixed(6)}, {match.longitude.toFixed(6)}</small></button>)}
        </div>}
        <div className="settings-coordinate-grid">
          <Field label="Latitude"><input inputMode="decimal" value={draft.latitude}
            onChange={(event) => replace({ latitude: event.target.value })} /></Field>
          <Field label="Longitude"><input inputMode="decimal" value={draft.longitude}
            onChange={(event) => replace({ longitude: event.target.value })} /></Field>
        </div>
        <button className="act" disabled={locating} onClick={locate}>
          {locating ? "Locating…" : "Use installer device location"}</button>
        <p className="settings-help">Find address sends that address to the U.S. Census only
          when pressed. The selected address and coordinates are stored by Core.</p>
      </SettingsCard>

      <SettingsCard className={details.testing_mode ? "testing active" : "testing"}
        icon={<TestTube2 size={17} />} title="Testing Mode"
        detail="Test automations and the world model without commanding physical bridges.">
        <div className="settings-mode-row"><div><b>{details.testing_mode ? "Simulation active" : "Live house"}</b>
          <span>{details.testing_mode ? "All configured bindings use temporary simulators." :
            "Configured devices use their physical drivers."}</span></div>
          <button className="act" disabled={saving} onClick={() => void commit(
            { testing_mode: !details.testing_mode }, details.testing_mode ? "Live house restored" : "Testing Mode enabled")}>{details.testing_mode ? "Return to live" : "Enable testing"}</button>
        </div>
      </SettingsCard>

      <SettingsCard className="backup" icon={<DatabaseBackup size={17} />} title="Project backup"
        detail="Includes live credentials, persistent memories, and their linked audit excerpts. Store it like the controller itself.">
        <div className="settings-metrics four">
          <Metric label="Rooms" value={String(details.counts.rooms)} />
          <Metric label="Devices" value={String(details.counts.devices)} />
          <Metric label="Automations" value={String(details.counts.automations)} />
          <Metric label="Scenes" value={String(details.counts.scenes)} />
        </div>
        <a className="act settings-download" href="/export">Download project backup</a>
      </SettingsCard>
    </div>
  </div>;
}

function SettingsCard({ icon, title, detail, className = "", children }: {
  icon: ReactNode; title: string; detail: string; className?: string; children: ReactNode;
}) {
  return <section className={`settings-card ${className}`}><div className="settings-card-head"><i>{icon}</i>
    <div><h2>{title}</h2><p>{detail}</p></div></div>{children}</section>;
}

function Field({ label, children }: { label: string; children: ReactNode }) {
  return <label className="settings-field"><span>{label}</span>{children}</label>;
}

function Metric({ label, value }: { label: string; value: string }) {
  return <div className="settings-metric"><span>{label}</span><b>{value}</b></div>;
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
