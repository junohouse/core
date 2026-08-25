import { useCallback, useEffect, useRef, useState } from "react";
import { toast } from "sonner";
import { api, type HouseSnapshot, type Project, type Room } from "../../../api";
import { useDialog } from "../../../components/Dialogs";
import { Tabs, titled } from "../../../components/Tabs";
import { useHouseEvents } from "../../../lib/ui";
import { DevicePicker } from "../../../components/DevicePicker";
import { Channels, DPad, Transport } from "../../../components/blocks";
import { ConnectionsGraph } from "../connections/ConnectionsGraph";
import { ContextFields } from "./ContextFields";
import { IconPicker } from "./NewRoom";
import { NavigatorTab } from "./NavigatorTab";
import { Field, Row, SelectRow, SwitchRow } from "./PropertyRow";

export function RoomProperties({ room, project, refresh, onAddDriver }: {
  room: Room; project: Project; refresh: () => void;
  onAddDriver: (driverId: string, room: Room | null) => void;
}) {
  const dialog = useDialog();
  const [tab, setTab] =
    useState<"properties" | "controls" | "apps" | "navigator" | "connections">("properties");
  // Only where there is a screen to arrange. A tab that opens an empty frame is a tab that
  // looks broken, and most rooms in most houses have no on-screen display at all.
  const hasNavigator = typeof room.navigator === "number";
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
            tabs={(["properties", "controls", "apps", "navigator", "connections"] as const)
              .filter((t) => t !== "navigator" || hasNavigator)
              .map((t) => ({ id: t, label: titled(t) }))} />
      {/* Driving the room, rather than describing it. A room has had a command surface for as
          long as keypads have — `Runtime::COMMANDS` — and the only ways to reach it were a rule,
          a voice turn, or a button somebody had already wired on the connections canvas. */}
      {tab === "controls" && (
        <div className="panel-body">
          <RoomControls room={room} />
        </div>
      )}
      {/* What this room offers to watch. Its own tab rather than a row in the table: it is a
          grid of eighty-seven logos with a search box, and a properties table can hold the
          answer but was never going to be a way to give one. */}
      {tab === "apps" && (
        <div className="panel-body">
          <AppShelf room={room} />
        </div>
      )}
      {/* The room as it appears on the television in it, and arrangeable there — see
          `NavigatorTab`, which frames the on-screen display's own build rather than drawing a
          second copy of it here. */}
      {tab === "navigator" && hasNavigator && (
        <div className="panel-body osd-body">
          <NavigatorTab room={room.id} />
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
            {/* Which screen draws this room, which is not always one in it: a matrix feeds one
                Pi to four rooms, and then every one of them has a navigator without having one
                standing in it. Beside the other two ends of the room's AV, because it is the
                same kind of fact — where something of this room's ends up. */}
            <NavigatorRow room={room} project={project} refresh={refresh} />
            <BackgroundRow room={room} />
            <Field label="Icon">
              <IconPicker title={room.title} icon={room.icon ?? ""}
                          onPick={(icon) => save({ icon })} />
            </Field>
            {/* A rack cupboard, a plant room, the zone that is really a pair of speakers in a
                corridor. It is a real room with real devices and it belongs here, on the plan,
                in a rule and in a voice turn — it is only the list a resident scrolls with a
                remote that it is noise on. Off is the whole of what it does, so a switch: see
                `SwitchRow`. */}
            <SwitchRow label="On the room list" value={room.hidden !== true}
                       onSave={(on) => void save({ hidden: !on })} />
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
  // A sink is a thing a signal can end at: a screen, or a box that can still set a volume.
  const kinds = field === "video_sink"
    ? []
    : ["receiver", "tv", "media_player"];

  return (
    <Field label={label}>
      <DevicePicker
        project={project}
        kinds={kinds}
        label={label}
        // Only bindings in this room. A sink outside it is a route the signal has no way of
        // completing — core refuses it, and an option that cannot be chosen should not be in
        // the list.
        only={(binding) => room.bindings.includes(binding.id)
          && (field !== "video_sink" || binding.capabilities?.is_video_sink === true)}
        value={room[field] ?? null}
        clearable
        onPick={async (binding) => {
          const r = await api.setRoomEndpoints(room.id, { [field]: binding });
          if (r.error) toast.error(r.error); else refresh();
        }}
      />
    </Field>
  );
}

/** Which output in this room carries spoken replies, and whether one is worth waking it for.
 *
 *  A room-level picker, like its audio endpoint, because one reply coming out of two places is an
 *  echo rather than redundancy. The navigator itself appears here; its companion media output
 *  does not, so distributed audio can leave HDMI media disabled while replies stay on the TV.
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
  const selected = outputs.find(({ binding }) => binding.voice_out != null);

  function defaultMode(binding: typeof outputs[number]["binding"]): "duck" | "pause" {
    return binding.capabilities?.has_mixing === true ? "duck" : "pause";
  }

  async function choose(value: string) {
    const picked = outputs.find(({ binding }) => String(binding.id) === value);
    const r = await api.setRoomVoice(
      room.id,
      room.voice_wake === true,
      picked?.binding.id ?? null,
      picked ? defaultMode(picked.binding) : null,
    );
    if (r.error) toast.error(r.error); else refresh();
  }

  async function mode(value: "duck" | "pause") {
    if (!selected) return;
    const r = await api.setRoomVoice(
      room.id,
      room.voice_wake === true,
      selected.binding.id,
      value,
    );
    if (r.error) toast.error(r.error); else refresh();
  }

  async function wake(on: boolean) {
    const r = await api.setRoomVoice(room.id, on);
    if (r.error) toast.error(r.error); else refresh();
  }

  return (
    <>
      {outputs.length > 0 && (
        <SelectRow label="Voice output" value={String(selected?.binding.id ?? "")}
                   onSave={(v) => void choose(v)}
                   options={[
                     { value: "", label: "Speaker that heard it" },
                     ...outputs.map(({ device, binding }) => ({
                       value: String(binding.id),
                       label: `${device.name}${binding.name === "Navigator" ? "" : ` — ${binding.name}`}`,
                     })),
                   ]} />
      )}
      {selected && (
        <SelectRow label="While media is playing"
                   value={selected.binding.voice_out ?? defaultMode(selected.binding)}
                   onSave={(v) => void mode(v)}
                   options={[
                     ...(selected.binding.capabilities?.has_mixing === true
                       ? [{ value: "duck" as const, label: "Duck it and speak over" }] : []),
                     ...(selected.binding.capabilities?.has_pause === true
                       || selected.binding.capabilities?.has_mixing !== true
                       ? [{ value: "pause" as const, label: "Pause it, then resume" }] : []),
                   ]} />
      )}
      {outputs.length > 0 && (
        <SwitchRow label="Turn the room on to answer"
                   value={room.voice_wake === true} onSave={(on) => void wake(on)} />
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

/** What `Runtime::room_command` forwards. The room takes every key a media player does, because
 *  it hands them to whichever box it is showing — see `route_to_source`. */
const KEYS = ["up", "down", "left", "right", "select", "back", "home", "menu", "info"];
const TRANSPORT = [
  "play", "pause", "play_pause", "stop", "skip_forward", "skip_back",
  "scan_forward", "scan_reverse",
];

interface CatalogApp {
  slug: string;
  name: string;
  aliases?: string[];
  icon: boolean;
}

/** Which on-screen display draws this room.
 *
 *  Every navigator in the house is offered, not only the ones in this room: the whole reason a
 *  room can name one is that it is somewhere else — one Pi in a rack, its picture routed to four
 *  rooms through a matrix. Empty hands it back to "whichever one is in here", which is every
 *  house with a screen behind the television and is what this said before it said anything. */
function NavigatorRow({ room, project, refresh }: {
  room: Room; project: Project; refresh: () => void;
}) {
  const navigators = project.devices.flatMap((d) =>
    d.bindings.filter((b) => b.kind === "navigator").map((b) => ({ device: d, binding: b })));
  if (navigators.length === 0) return null;
  const worked = navigators.find(({ binding }) => binding.id === room.navigator);

  const choose = async (value: string) => {
    const r = await api.updateRoom(room.id, { navigator: value ? Number(value) : null });
    if (r.error) toast.error(r.error); else refresh();
  };

  return (
    <SelectRow
      label="Screen"
      value={String(room.navigator_choice ?? "")}
      options={[
        { value: "", label: worked && !room.navigator_choice
          ? `Work it out — ${worked.device.name}`
          : "Work it out" },
        ...navigators.map(({ device, binding }) => ({
          value: String(binding.id),
          label: `${device.name}${binding.name === "Navigator" ? "" : ` — ${binding.name}`}`,
        })),
      ]}
      onSave={(v) => void choose(v)}
    />
  );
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
    <Field label="Background">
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
    </Field>
  );
}

/* --------------------------------------------------------------------------- the controls */

/**
 * Driving a room from the configurator.
 *
 * Everything here is one `room_command`, which is the same door a keypad, a rule, a voice turn
 * and the assistant go through — so what works here works there, and a key that does nothing
 * here is a key that would do nothing on the wall.
 *
 * Room-level on purpose, and that is the whole point of the pane. Pressing Down is a thought
 * about the room, not about the third Apple TV in a rack: core knows which box the room is
 * watching and sends the key there. Nothing on this screen names a device.
 */
function RoomControls({ room }: { room: Room }) {
  const [snap, setSnap] = useState<HouseSnapshot["rooms"][number] | null>(null);
  const [said, setSaid] = useState<string | null>(null);

  const read = useCallback(async () => {
    try {
      const s = await api.snapshot();
      setSnap(s.rooms.find((r) => r.id === room.id) ?? null);
    } catch {
      // A missed poll is not worth a red box; the footer already says "reconnecting".
    }
  }, [room.id]);

  useEffect(() => { void read(); }, [read]);
  // What the room is on changes when somebody presses something here and when somebody presses
  // something on the wall, and core bumps its revision either way — so this redraws on the
  // controller saying so rather than on a timer that is always either late or wasteful.
  useHouseEvents(read);

  const send = async (command: string, args: Record<string, unknown> = {}) => {
    const r = await api.call("room_command", { room: room.title, command, args }, room.title);
    // Core answers with what it did and what it could not — "nothing this room is showing takes
    // `info`" is the useful half, and swallowing it leaves a button that looks broken.
    const problems = (r.problems as string[] | undefined) ?? [];
    if (r.error) toast.error(String(r.error));
    else if (problems.length) toast.warning(problems.join("; "));
    else setSaid(command);
    void read();
  };

  const inputs = snap?.inputs ?? [];
  const apps = snap?.apps ?? [];
  const on = inputs.find((i) => i.current);
  const hasVideo = typeof snap?.video_sink === "number";

  return (
    // The same wall of cards a device's Controls pane is. `.ctl` tiles its direct children and
    // gives each one a frame, so every block here is a card for free and the two panes read as
    // one product rather than as a room screen somebody laid out by hand.
    <div className="ctl">
      {/* What is plugged in, which is what somebody in the room chooses between: the boxes and
          the house's own screen. Wide, because it is what they came here to press and a row of
          names wraps badly inside one 320px track.
          Core's list, not a filter over the players — a navigator plays nothing and launches
          nothing, so a list built from players offered a television and no way back to Juno. */}
      {hasVideo && <div className="ctl-cmd wide">
        <label>
          Inputs
          <span className="tag">
            {on ? `on ${on.name}${on.app ? ` · ${on.app}` : ""}` : "nothing showing"}
          </span>
        </label>
        {inputs.length === 0
          ? <p className="empty">Nothing in this room can show anything yet.</p>
          : (
            <div className="ctl-row wrap">
              {inputs.map((i) => (
                <button key={i.binding}
                        className={`act${i.current ? " primary" : ""}`}
                        // A box another room is watching is still offered — it is the owner's
                        // house — but it says so, because taking it is visible from that room.
                        title={i.busy ? "another room is watching through this" : undefined}
                        onClick={() => void send("watch", { source: i.binding })}>
                  {i.name}{i.busy ? " ·" : ""}
                </button>
              ))}
            </div>
          )}
      </div>}

      {/* The room's rail, as the same artwork tiles a box's own channels are drawn with. Asked
          for by the path core hands over, which already carries both the catalog's picture and a
          box's own — see `RoomApp.icon`. */}
      {hasVideo && <Channels
        className="wide"
        apps={apps.map((a) => a.name)}
        playing={on?.app ?? null}
        artwork={(name) => apps.find((a) => a.name === name)?.icon || null}
        send={(app) => void send("launch_app", { app })}
      />}

      {/* The same cross and the same row a media player and a navigator get — see
          `components/blocks`. A room forwards them to whichever box it is watching, so drawing
          them differently here would make the same nine keys look like three different things.
          The lists are what core says a room takes, so a command added there appears here. */}
      {hasVideo && <DPad keys={KEYS} send={(key) => void send("dpad", { key })} />}
      {hasVideo && <Transport commands={TRANSPORT} send={(c) => void send(c)} />}

      {/* Not an input, which is why it is not in that card: it is the end of watching rather
          than another thing to watch. */}
      <div className="ctl-cmd">
        <label>Room</label>
        <div className="ctl-row wrap">
          <button className="act" onClick={() => void send("off")}>Everything off</button>
        </div>
      </div>

      <div className="ctl-cmd">
        <label>Volume</label>
        <div className="ctl-row wrap">
          <button className="act" onClick={() => void send("volume_down")}>Volume −</button>
          <button className="act" onClick={() => void send("volume_up")}>Volume +</button>
          <button className="act" onClick={() => void send("set_mute", { mute: true })}>Mute</button>
          <button className="act" onClick={() => void send("set_mute", { mute: false })}>Unmute</button>
        </div>
      </div>

      {said && <p className="hint wide">Sent {said.replace(/_/g, " ")}.</p>}
    </div>
  );
}
