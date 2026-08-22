import { useEffect, useRef, useState } from "react";
import { toast } from "sonner";
import { api, type Project, type Room } from "../../../api";
import { useDialog } from "../../../components/Dialogs";
import { Tabs, titled } from "../../../components/Tabs";
import { ConnectionsGraph } from "../connections/ConnectionsGraph";
import { ContextFields } from "./ContextFields";
import { IconPicker } from "./NewRoom";
import { Row } from "./PropertyRow";

export function RoomProperties({ room, project, refresh, onAddDriver }: {
  room: Room; project: Project; refresh: () => void;
  onAddDriver: (driverId: string, room: Room | null) => void;
}) {
  const dialog = useDialog();
  const [tab, setTab] = useState<"properties" | "apps" | "connections">("properties");
  const devices = project.devices.filter((d) =>
    d.bindings.some((b) => room.bindings.includes(b.id)));

  const save = async (patch: Record<string, unknown>) => {
    const result = await api.updateRoom(room.id, patch);
    if (result.error) toast.error(result.error); else refresh();
  };

  return (
    <>
      <div className="crumbs">Project <span>›</span> <b>{room.title}</b></div>
      <Tabs value={tab} onChange={setTab}
            tabs={(["properties", "apps", "connections"] as const)
              .map((t) => ({ id: t, label: titled(t) }))} />
      {/* What this room offers to watch. Its own tab rather than a row in the table: it is a
          grid of eighty-seven logos with a search box, and a properties table can hold the
          answer but was never going to be a way to give one. */}
      {tab === "apps" && (
        <div className="panel-body">
          <AppShelf room={room} />
        </div>
      )}
      {/* A room is the other question the wiring answers: not "what can this reach" but
          "what is in here, and how is it joined up". */}
      {tab === "connections" && (
        <div className="panel-body">
          <ConnectionsGraph project={project} room={room}
                            onAddDriver={(driverId) => onAddDriver(driverId, room)} />
        </div>
      )}
      <div className="panel-body" hidden={tab !== "properties"}>
        <table className="pg">
          <thead><tr><th>Property</th><th>Value</th></tr></thead>
          <tbody>
            <Row label="Name" value={room.title} onSave={(v) => save({ title: v })} />
            <Row label="Floor" value={room.floor} onSave={(v) => save({ floor: v })} />
            <Row label="Devices" value={String(devices.length)} readOnly />
            {/* Where the room's picture and sound end up. Worked out from what is in the room and
                how it is wired — a receiver in the chain owns the sound, ARC or not — and stated
                here when that guess has a choice to make, which is any room with two televisions. */}
            <SinkRow label="Picture ends at" room={room} project={project} field="video_sink"
                     refresh={refresh} />
            <SinkRow label="Sound ends at" room={room} project={project} field="audio_sink"
                     refresh={refresh} />
            {/* Where the house speaks, which is a different question from where it plays music:
                the answer changes with whether anybody is in the room and whether anything is
                already on. */}
            <VoiceRows room={room} project={project} refresh={refresh} />
            <BackgroundRow room={room} />
            <tr>
              <td className="k">Icon</td>
              <td className="v">
                <IconPicker title={room.title} icon={room.icon ?? ""}
                            onPick={(icon) => save({ icon })} />
              </td>
            </tr>
          </tbody>
        </table>

        <div className="section">Context for the assistant</div>
        <p className="hint">
          What someone would know walking in, that the device names do not say. This is what
          makes "turn on the reading light" find the right lamp.
        </p>
        <ContextFields aliases={room.aliases} description={room.description} onSave={save} />

        <div className="toolbar" style={{ borderTop: 0, background: "transparent" }}>
          <button className="act danger" onClick={async () => {
            if (!await dialog.confirm({
              title: `Remove ${room.title}?`,
              description: "Its devices stay, but end up in no room.",
              confirmLabel: "Remove", danger: true,
            })) return;
            const r = await api.removeRoom(room.id);
            if (r.error) toast.error(`${room.title}: ${r.error}`);
            else toast.success(`Removed ${room.title}`);
            refresh();
          }}>Remove room</button>
        </div>
      </div>
    </>
  );
}

/** One end of the room's AV: which binding in it the picture, or the sound, arrives at.
 *
 *  Only bindings actually in this room are offered, because a sink outside it is a route the
 *  signal has no way of completing — core refuses it, and an option that cannot be chosen should
 *  not be in the list. "Work it out" clears the choice and hands the room back to inference. */
function SinkRow({ label, room, project, field, refresh }: {
  label: string;
  room: Room;
  project: Project;
  field: "video_sink" | "audio_sink";
  refresh: () => void;
}) {
  const current = room[field] ?? "";
  // A sink is a thing a signal can end at: a screen, or a box that can still set a volume.
  const wanted = field === "video_sink"
    ? ["tv", "navigator", "media_player"]
    : ["receiver", "tv", "media_player"];
  const options = project.devices
    .flatMap((d) => d.bindings.map((b) => ({ device: d, binding: b })))
    .filter(({ binding }) => room.bindings.includes(binding.id)
      && wanted.includes(binding.kind));

  async function pick(value: string) {
    const r = await api.setRoomEndpoints(room.id, {
      [field]: value === "" ? null : Number(value),
    });
    if (r.error) toast.error(r.error); else refresh();
  }

  return (
    <tr>
      <td className="k">{label}</td>
      <td className="v">
        <select value={current} onChange={(e) => void pick(e.target.value)}>
          <option value="">Work it out</option>
          {options.map(({ device, binding }) => (
            <option key={binding.id} value={binding.id}>
              {options.some((o) => o.device.id !== device.id)
                ? device.name
                : `${device.name} · ${binding.name}`}
            </option>
          ))}
        </select>
      </td>
    </tr>
  );
}

/** Which outputs in this room may carry a spoken reply, and whether one is worth waking it for.
 *
 *  Two settings that only make sense together, so they are drawn together. The tick is per output
 *  because a room can have more than one and they are not equally suitable — the Pi behind the
 *  television is right for an answer while somebody is watching; ceiling speakers a media server
 *  drives are somewhere nobody wants to be spoken to from. The switch below is per room, because
 *  the answer to "is a reply worth turning the television on for" really is per room: yes in a
 *  kitchen with a soundbar that is never off, no in every bedroom in the house.
 *
 *  Ducking is only offered where the output can actually mix. An output with one audio slot has
 *  to stop the music to be heard, and offering a choice it cannot honour would be a setting that
 *  silently does something else. */
function VoiceRows({ room, project, refresh }: {
  room: Room; project: Project; refresh: () => void;
}) {
  const outputs = project.devices
    .flatMap((d) => d.bindings.map((b) => ({ device: d, binding: b })))
    .filter(({ binding }) => room.bindings.includes(binding.id)
      && binding.capabilities?.has_voice === true);

  async function tick(binding: number, value: "duck" | "pause" | "") {
    const r = await api.setBindingVoice(binding, value === "" ? null : value);
    if (r.error) toast.error(r.error); else refresh();
  }

  async function wake(on: boolean) {
    const r = await api.setRoomVoice(room.id, on);
    if (r.error) toast.error(r.error); else refresh();
  }

  return (
    <>
      {outputs.map(({ device, binding }) => (
        <tr key={binding.id}>
          <td className="k">Voice out of {device.name}</td>
          <td className="v">
            <select value={binding.voice_out ?? ""}
                    onChange={(e) => void tick(binding.id, e.target.value as "duck" | "pause" | "")}>
              <option value="">Not used for voice</option>
              {binding.capabilities?.has_mixing === true && (
                <option value="duck">Speak over the music</option>
              )}
              <option value="pause">Pause the music, then speak</option>
            </select>
          </td>
        </tr>
      ))}
      {outputs.length > 0 && (
        <tr>
          <td className="k">When the room is off</td>
          <td className="v">
            <select value={room.voice_wake ? "wake" : "endpoint"}
                    onChange={(e) => void wake(e.target.value === "wake")}>
              <option value="endpoint">Answer from the speaker that heard it</option>
              <option value="wake">Turn the room on to answer</option>
            </select>
          </td>
        </tr>
      )}
    </>
  );
}

/* ------------------------------------------------------------------------------ the shelf */

/**
 * What this room offers to watch.
 *
 * A room with no shelf offers everything its players can reach — a Roku's fifty channels, a
 * SmartCast set's whole platform column — which is honest and is a bad menu. Choosing here is
 * what turns that into the six services the household actually has.
 *
 * The whole catalog is shown rather than only what this room can play. A house adds a streamer
 * next month and the shelf should already be right; what it *cannot* open today is dimmed, so
 * nobody picks one and wonders why no tile appeared on the television.
 */
function AppShelf({ room }: { room: Room }) {
  const [apps, setApps] = useState<CatalogApp[] | null>(null);
  const [chosen, setChosen] = useState<string[] | null>(null);
  const [playable, setPlayable] = useState<string[]>([]);
  const [q, setQ] = useState("");
  const [err, setErr] = useState<string | null>(null);

  useEffect(() => {
    let live = true;
    api.appCatalog(room.id)
      .then((r) => {
        if (!live) return;
        setApps(r.apps ?? []);
        setChosen(r.selected ?? null);
        setPlayable(r.playable ?? []);
      })
      .catch((e) => { if (live) setErr(String(e)); });
    return () => { live = false; };
  }, [room.id]);

  /** The same reduction core matches on: case and punctuation are not part of a name. */
  const key = (s: string) => s.toLowerCase().replace(/[^a-z0-9]/g, "");
  const on = (name: string) => (chosen ?? []).some((c) => key(c) === key(name));

  // Every write sends the whole list, because that is what a shelf is — an order, not a set. A
  // per-app endpoint could not express moving one earlier or emptying it.
  const write = async (next: string[] | null) => {
    setChosen(next);
    const r = await api.updateRoom(room.id, { shelf: next });
    if (r.error) toast.error(r.error);
  };

  const toggle = (name: string) => {
    const list = chosen ?? [];
    // Appended rather than inserted: a shelf is in the order somebody built it, and the newest
    // subscription is not automatically the one they reach for first.
    void write(on(name) ? list.filter((c) => key(c) !== key(name)) : [...list, name]);
  };

  const move = (at: number, by: number) => {
    const list = [...(chosen ?? [])];
    const to = at + by;
    if (to < 0 || to >= list.length) return;
    [list[at], list[to]] = [list[to], list[at]];
    void write(list);
  };

  if (err) return <p className="err">{err}</p>;
  if (apps === null) return <p className="empty">Reading the app catalog…</p>;

  const needle = key(q);
  const shown = needle
    ? apps.filter((a) => key(a.name + (a.aliases ?? []).join("")).includes(needle))
    : apps;

  return (
    <>
      <p className="hint">
        {chosen === null
          ? "This room is on automatic: it offers everything its boxes can play. Choose anything "
            + "below and it starts offering only what is chosen."
          : `${chosen.length} chosen. This is the whole of what the room offers, in this order — `
            + "clear it to put the room back on automatic."}
      </p>

      <div className="shelf-bar">
        <input type="search" value={q} placeholder="Search services…" spellCheck={false}
               onChange={(e) => setQ(e.target.value)} />
        {chosen !== null && (
          <button className="act" onClick={() => void write(null)}>Back to automatic</button>
        )}
      </div>

      {/* In the order a screen will draw it, which is the part a grid cannot show. Reordering is
          two buttons rather than a drag: a drag inside a properties pane that scrolls is a fight
          somebody has with the mouse rather than with the list. */}
      {!!chosen?.length && (
        <div className="shelf-chosen">
          {chosen.map((name, i) => {
            const app = apps.find((a) => key(a.name) === key(name));
            return (
              <span className="shelf-chip" key={`${name}-${i}`}>
                {app?.icon && <img src={`/artwork?app=${encodeURIComponent(app.slug)}`} alt="" />}
                <b>{name}</b>
                <button title="Move earlier" onClick={() => move(i, -1)}>‹</button>
                <button title="Move later" onClick={() => move(i, 1)}>›</button>
                <button title="Take off the shelf" className="drop"
                        onClick={() => toggle(name)}>✕</button>
              </span>
            );
          })}
        </div>
      )}

      <div className="shelf-grid">
        {shown.map((app) => (
          <button key={app.slug} title={playable.includes(app.slug) ? app.name
                    : `${app.name} — nothing in this room can open it yet`}
                  className={`shelf-app${on(app.name) ? " on" : ""}`
                    + (playable.includes(app.slug) ? "" : " cannot")}
                  onClick={() => toggle(app.name)}>
            {/* Initials underneath and the picture over them, so a service the catalog has no
                artwork link for leaves something legible rather than an empty rectangle. */}
            <span className="art">
              {app.name.split(/\s+/).slice(0, 2).map((w) => w[0]).join("").toUpperCase()}
              {app.icon && <img src={`/artwork?app=${encodeURIComponent(app.slug)}`} alt=""
                                loading="lazy" />}
            </span>
            <span className="tick">✓</span>
            <span className="nm">{app.name}</span>
          </button>
        ))}
        {shown.length === 0 && (
          <p className="empty">
            Nothing matching “{q}”. Spellings live in junohouse/apps — a service missing from this
            list is a one-line pull request.
          </p>
        )}
      </div>
    </>
  );
}

interface CatalogApp {
  slug: string;
  name: string;
  aliases?: string[];
  icon: boolean;
}

/* ------------------------------------------------------------------------- the background */

/**
 * A photograph of the room, drawn behind it on the screens people live with.
 *
 * Not on the plan and not an icon: this is what makes the bedroom's screen feel like the
 * bedroom's rather than a dark rectangle with the word Bedroom on it.
 *
 * Whether one exists is never stored on the room — see the `room_background` table. This asks
 * for the picture and shows what came back, so there is no flag that can be right about a house
 * whose config was restored without its images.
 */
function BackgroundRow({ room }: { room: Room }) {
  const file = useRef<HTMLInputElement>(null);
  // Bumped after every write, to get past the browser's cache — the URL does not change when
  // the picture behind it does.
  const [version, setVersion] = useState(0);
  const [has, setHas] = useState<boolean | null>(null);
  const [busy, setBusy] = useState(false);

  const src = `/room/background?room=${room.id}&v=${version}`;

  const pick = async (chosen: File | undefined) => {
    if (!chosen) return;
    setBusy(true);
    const r = await api.setRoomBackground(room.id, chosen).catch((e) => ({ error: String(e) }));
    setBusy(false);
    if ("error" in r && r.error) { toast.error(r.error); return; }
    setVersion((v) => v + 1);
    setHas(true);
  };

  return (
    <tr>
      <td className="k">Background</td>
      <td className="v">
        <div className="room-bg">
          <img src={src} alt="" className={has === false ? "gone" : ""}
               onLoad={() => setHas(true)} onError={() => setHas(false)} />
          <div>
            <input ref={file} type="file" accept="image/png,image/jpeg" hidden
                   onChange={(e) => void pick(e.target.files?.[0])} />
            <button className="act" disabled={busy} onClick={() => file.current?.click()}>
              {busy ? "Sending…" : has ? "Replace" : "Choose a picture"}
            </button>
            {has && (
              <button className="act" onClick={async () => {
                const r = await api.clearRoomBackground(room.id);
                if (r.error) { toast.error(r.error); return; }
                setHas(false);
                setVersion((v) => v + 1);
              }}>Remove</button>
            )}
            <p className="hint">
              PNG or JPEG, up to 4 MB. Shown behind this room on the wall panels and the
              on-screen display.
            </p>
          </div>
        </div>
      </td>
    </tr>
  );
}
