import { useState } from "react";
import { toast } from "sonner";
import { api, type Project, type Room } from "../../../api";
import { useDialog } from "../../../components/Dialogs";
import { Tabs, titled } from "../../../components/Tabs";
import { ConnectionsGraph } from "../connections/ConnectionsGraph";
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

  const save = (patch: Record<string, unknown>) => api.updateRoom(room.id, patch).then(refresh);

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
            <Row label="Also called" value={room.aliases.join(", ")}
                 onSave={(v) => save({ aliases: v.split(",") })} />
            <Row label="Devices" value={String(devices.length)} readOnly />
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
        <table className="pg">
          <tbody>
            <Row label="Description" value={room.description}
                 onSave={(v) => save({ description: v })} />
            <Row label="Notes" value={room.notes.join(" | ")}
                 hint="separate with |"
                 onSave={(v) => save({ notes: v.split("|") })} />
          </tbody>
        </table>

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
