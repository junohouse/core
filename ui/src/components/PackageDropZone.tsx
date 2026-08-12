import { useCallback, useEffect, useState } from "react";
import { toast } from "sonner";
import { api, type InspectedPackage } from "../api";

/** Drop a `.junodrv` anywhere on the configurator to install it.
 *
 * Nothing installs on the drop. The file is read by the controller first — which validates it
 * against the proxy contracts before it is written anywhere — and what it found is shown
 * before anything happens. A package is code that will run with the controller's privileges;
 * "are you sure" is not enough of a question when the answer could be "I thought that was a
 * photo".
 *
 * Listening on the window rather than a panel because a drop target you have to find is one
 * people miss. The overlay only appears once something is actually being dragged in.
 */
export function PackageDropZone({ refresh }: { refresh: () => void }) {
  const [over, setOver] = useState(false);
  const [pending, setPending] = useState<{ file: File; found: InspectedPackage } | null>(null);
  const [busy, setBusy] = useState(false);

  const isPackage = (e: DragEvent) =>
    Array.from(e.dataTransfer?.items ?? []).some((i) => i.kind === "file");

  const inspect = useCallback(async (file: File) => {
    if (!file.name.endsWith(".junodrv")) {
      toast.error(`${file.name} is not a .junodrv package`);
      return;
    }
    try {
      const found = await api.inspectPackage(file);
      if (found.error) toast.error(`${file.name}: ${found.error}`);
      else setPending({ file, found });
    } catch (e) {
      toast.error(String(e));
    }
  }, []);

  useEffect(() => {
    // `dragover` has to be prevented or the browser navigates to the file instead, which
    // looks exactly like the app crashing.
    const onOver = (e: DragEvent) => {
      // Somewhere in the app already said yes to this drag. Both of these listen on the window so
      // that a package may be dropped anywhere at all, and that means they also see every drop
      // meant for something else — a scan let go on the drawing board, a DXF, an image dropped on a
      // pane that wants one. `defaultPrevented` is how the browser already says "claimed": the
      // canvas prevents it on both events, its handler runs first because it is nearer the target,
      // and without this test the overlay offers to install a PNG while the plan is reading it.
      if (e.defaultPrevented || !isPackage(e)) return;
      e.preventDefault();
      setOver(true);
    };
    const onLeave = (e: DragEvent) => {
      if (e.relatedTarget === null) setOver(false);
    };
    const onDrop = (e: DragEvent) => {
      // Claimed already — see `onOver`. Without it, dropping a scan on the drawing board both
      // imports it and says "that is not a .junodrv package", which is two answers to one gesture
      // and the wrong one is the one in red.
      if (e.defaultPrevented || !isPackage(e)) return;
      e.preventDefault();
      setOver(false);
      const file = e.dataTransfer?.files?.[0];
      if (file) inspect(file);
    };
    window.addEventListener("dragover", onOver);
    window.addEventListener("dragleave", onLeave);
    window.addEventListener("drop", onDrop);
    return () => {
      window.removeEventListener("dragover", onOver);
      window.removeEventListener("dragleave", onLeave);
      window.removeEventListener("drop", onDrop);
    };
  }, [inspect]);

  async function install() {
    if (!pending) return;
    setBusy(true);
    try {
      const r = await api.uploadPackage(pending.file);
      if (r.error) toast.error(`${pending.file.name}: ${r.error}`);
      else {
        toast.success(`Installed ${(r.installed ?? []).join(", ")}`);
        refresh();
      }
      setPending(null);
    } catch (e) {
      toast.error(String(e));
    } finally {
      setBusy(false);
    }
  }

  return (
    <>
      {over && (
        <div className="dropzone">
          <div>
            <strong>Drop to install</strong>
            <p>A .junodrv package. You will be shown what is in it first.</p>
          </div>
        </div>
      )}

      {pending && (
        <div className="modal-back" onClick={() => !busy && setPending(null)}>
          <div className="modal" onClick={(e) => e.stopPropagation()}>
            <h3>Install {pending.found.name}?</h3>
            <p className="mono">
              {pending.found.manufacturer && `${pending.found.manufacturer} · `}
              v{pending.found.version} · {Math.round(pending.found.size / 1024)} KB
            </p>

            <p style={{ marginTop: 10 }}>
              {pending.found.drivers.length === 1
                ? "This package provides one driver:"
                : `This package provides ${pending.found.drivers.length} drivers:`}
            </p>
            <ul style={{ margin: "6px 0 0 18px" }}>
              {pending.found.drivers.map((d) => (
                <li key={d.driver_id}>
                  <span className="mono">{d.driver_id}</span> — {d.proxies.join(", ")}
                  {/* Replacing something already installed is the surprise worth naming. */}
                  {d.replaces && <span className="tag accent">replaces installed</span>}
                </li>
              ))}
            </ul>

            <p className="hint" style={{ marginTop: 12 }}>
              It will be marked <strong>third-party</strong>: nobody certified this build, and
              the controller will never update it for you. A driver runs with the controller's
              own privileges — install packages you trust.
            </p>

            <div className="row" style={{ marginTop: 14, justifyContent: "flex-end" }}>
              <button className="act" disabled={busy} onClick={() => setPending(null)}>
                Cancel
              </button>
              <button className="act primary" disabled={busy} onClick={install}>
                {busy ? "Installing…" : "Install"}
              </button>
            </div>
          </div>
        </div>
      )}
    </>
  );
}
