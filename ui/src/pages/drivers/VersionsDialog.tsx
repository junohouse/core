import * as Dialog from "@radix-ui/react-dialog";
import { useEffect, useState } from "react";
import { Pin, TriangleAlert } from "lucide-react";
import { api, type Driver, type DriverVersions } from "../../api";
import { Markdown } from "../../components/Markdown";

/** Every build of one driver the catalog holds, and the way back to one that worked.
 *
 *  Two jobs in one pane on purpose. Reading what changed and choosing a build are the same
 *  act — an update that waits for a person to say yes has to be able to say why first, and a
 *  rollback is that decision made in the other direction. Splitting them would mean a
 *  changelog popup that cannot install and a version list that cannot explain itself.
 *
 *  Beta has no notes and, usually, no history: a rolling build of `main` has no released
 *  version for a changelog section to be about, and the previous beta's download stops
 *  resolving the moment the next one is built, so the catalog holds exactly one. The pane
 *  says so rather than looking broken.
 */
export function VersionsDialog({ driver, onClose, onInstall, onUnpin }: {
  driver: Driver;
  onClose: () => void;
  onInstall: (version: string) => void;
  onUnpin: () => void;
}) {
  const [found, setFound] = useState<DriverVersions | null>(null);
  const [err, setErr] = useState<string | null>(null);

  useEffect(() => {
    let live = true;
    setFound(null);
    setErr(null);
    api.driverVersions(driver.driver_id)
      .then((r) => { if (live) { if (r.error) setErr(r.error); else setFound(r); } })
      .catch((e) => { if (live) setErr(String(e)); });
    return () => { live = false; };
  }, [driver.driver_id]);

  return (
    <Dialog.Root open onOpenChange={(open) => { if (!open) onClose(); }}>
      <Dialog.Portal>
        <Dialog.Overlay className="dlg-overlay" />
        <Dialog.Content className="dlg drv-versions">
          <Dialog.Title className="dlg-title">{driver.name}</Dialog.Title>
          <Dialog.Description className="dlg-desc">
            {found?.pinned
              ? <>Held at {found.pinned}. It will not follow the catalog until that is cleared.</>
              : <>Every build the {found?.channel ?? "current"} catalog holds. Installing one by
                 name holds this driver there.</>}
          </Dialog.Description>

          {err && <p className="err" style={{ padding: "10px 20px" }}>{err}</p>}
          {!found && !err && <p className="empty" style={{ padding: "10px 20px" }}>Loading…</p>}

          {found && <div className="drv-rels">
            {found.releases.length === 0 &&
              <p className="empty">The catalog lists no builds for this driver.</p>}
            {found.releases.map((r) => (
              <div key={r.version + r.commit} className={"drv-rel" + (r.installed ? " on" : "")}>
                <div className="drv-rel-head">
                  <b>{r.version}</b>
                  {r.commit && <code>{r.commit.slice(0, 7)}</code>}
                  {r.installed && <em>installed</em>}
                  {found.pinned === r.version && <em><Pin size={9} strokeWidth={2.4} /> held</em>}
                  {!r.runs_on && <em className="warn">
                    <TriangleAlert size={9} strokeWidth={2.4} /> needs core {r.needs_core}
                  </em>}
                  {/* Installing is refused rather than hidden for a build this core cannot
                      run: a version that is simply missing from the list reads as a catalog
                      that lost it. */}
                  {!r.installed && r.runs_on && <button className="act"
                          onClick={() => onInstall(r.version)}>
                    {r.update?.kind === "current" ? "Roll back" : "Install"}
                  </button>}
                </div>
                {r.notes
                  ? <Markdown text={r.notes} />
                  : <p className="hint">No release notes.{
                      r.version.includes("-") ? " Beta builds do not carry them." : ""}</p>}
              </div>
            ))}
          </div>}

          <div className="dlg-row">
            {found?.pinned && <button className="act" onClick={onUnpin}>
              Follow the catalog again
            </button>}
            <Dialog.Close asChild><button className="act">Close</button></Dialog.Close>
          </div>
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  );
}
