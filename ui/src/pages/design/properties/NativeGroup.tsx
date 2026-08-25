import { useCallback, useEffect, useMemo, useState } from "react";
import { toast } from "sonner";
import { api, type Device, type NativeGroupResponse } from "../../../api";
import { Row, SelectRow } from "./PropertyRow";

/** Optional bridge-native acceleration for a logical group.
 *
 * The wording is intentionally explicit about ownership. Selecting an existing Hue zone grants
 * state control only; Juno never turns that into permission to rename it or change membership.
 */
export function NativeGroup({ device }: { device: Device }) {
  const [answer, setAnswer] = useState<NativeGroupResponse | null>(null);
  const [selected, setSelected] = useState("");
  const [busy, setBusy] = useState(false);

  const load = useCallback(async () => {
    try {
      const next = await api.groupNative(device.id);
      setAnswer(next);
      const exact = next.status?.zones.find((zone) => zone.exact_match && zone.controllable);
      setSelected((current) => current || exact?.resource || "");
    } catch {
      setAnswer({ supported: false });
    }
  }, [device.id]);

  useEffect(() => { void load(); }, [load]);

  const run = async (
    mode: "existing" | "create" | "synchronize" | "detach",
    resource?: string,
  ) => {
    setBusy(true);
    try {
      const result = await api.configureGroupNative(device.id, mode, resource);
      if (result.error || result.problem || result.ok === false) {
        toast.error(result.error || result.problem || "Hue refused the change");
      } else {
        toast.success(mode === "existing" ? "Using the existing Hue zone" : "Hue group updated");
      }
      await load();
    } catch (error) {
      toast.error(String(error));
    } finally {
      setBusy(false);
    }
  };

  const status = answer?.status;
  const zones = status?.zones ?? [];
  const selectable = useMemo(
    () => zones.filter((zone) => zone.exact_match && zone.controllable),
    [zones],
  );
  if (!answer || answer.supported === false || !status) return null;

  return (
    <>
      <div className="section">Hue grouped control</div>
      <p className="hint">
        Sends one bridge command for this group. Existing Hue zones remain Hue-owned: Juno can
        control their lights but cannot rename them or change which lights they contain.
      </p>

      {status.linked ? (
        <>
          <table className="pg">
            <tbody>
              <Row label="Hue zone" value={status.linked.name} readOnly />
              <Row label="Ownership" readOnly
                   value={status.linked.ownership === "juno" ? "Created by Juno" : "Existing Hue zone"} />
              <Row label="Native control" readOnly
                   value={status.linked.valid ? "Active" : "Membership changed — using individual lights"} />
            </tbody>
          </table>
          <div className="toolbar" style={{ borderTop: 0, background: "transparent" }}>
            {status.linked.ownership === "juno" && (
              <button className="act" disabled={busy}
                      onClick={() => void run("synchronize")}>Sync name and members</button>
            )}
            <button className="act" disabled={busy}
                    onClick={() => void run("detach")}>Use individual lights</button>
          </div>
        </>
      ) : (
        <>
          {zones.length > 0 && (
            <table className="pg">
              <tbody>
                <SelectRow label="Existing zone" value={selected} onSave={setSelected}
                           options={[
                             {
                               value: "", disabled: true,
                               label: selectable.length ? "Choose an exact match" : "No exact match",
                             },
                             ...zones.map((zone) => ({
                               value: zone.resource,
                               disabled: !zone.exact_match || !zone.controllable,
                               label: zone.name + (zone.exact_match ? ""
                                 : ` (${zone.members.length} lights — not an exact match)`),
                             })),
                           ]} />
              </tbody>
            </table>
          )}
          <div className="toolbar" style={{ borderTop: 0, background: "transparent" }}>
            <button className="act" disabled={busy || !selected}
                    onClick={() => void run("existing", selected)}>Use existing zone</button>
            <button className="act primary" disabled={busy || !status.bridge_ready}
                    onClick={() => void run("create")}>Create Juno Hue zone</button>
          </div>
          {!status.bridge_ready && (
            <p className="hint">Waiting for the Hue bridge identity before enabling writes.</p>
          )}
        </>
      )}
      {(status.problem || answer.problem) && (
        <p className="err" style={{ padding: "10px 14px" }}>{status.problem || answer.problem}</p>
      )}
    </>
  );
}
