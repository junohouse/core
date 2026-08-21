import { useState } from "react";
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
  const [tab, setTab] = useState<"properties" | "connections">("properties");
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
            tabs={(["properties", "connections"] as const)
              .map((t) => ({ id: t, label: titled(t) }))} />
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
