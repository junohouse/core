import { useRef, useState } from "react";
import { toast } from "sonner";
import { api, type Project } from "../../../api";
import { useDialog } from "../../../components/Dialogs";

export function ProjectProperties({ project, refresh }: { project: Project; refresh: () => void }) {
  return (
    <>
      <div className="crumbs"><b>Project</b></div>
      <div className="panel-body">
        <table className="pg">
          <thead><tr><th>Property</th><th>Value</th></tr></thead>
          <tbody>
            <tr><td className="k">Rooms</td><td className="v"><div className="ro">{project.rooms.length}</div></td></tr>
            <tr><td className="k">Devices</td><td className="v"><div className="ro">{project.devices.length}</div></td></tr>
            <tr><td className="k">Drivers installed</td><td className="v"><div className="ro">{project.drivers.length}</div></td></tr>
            <tr><td className="k">Automations</td><td className="v"><div className="ro">{project.automations.length}</div></td></tr>
          </tbody>
        </table>
        <p className="hint" style={{ paddingTop: 14 }}>
          Select a room or a device on the left. Drag a driver from Items onto a room to add
          one, or select both and press Add.
        </p>

        <div className="section">Project file</div>
        <ProjectFile project={project} refresh={refresh} />
      </div>
    </>
  );
}

/** Take the whole house away in one file, and put it back.
 *
 *  This is the backup an installer takes before touching a working system, and the thing that
 *  moves a project onto replacement hardware. */
function ProjectFile({ project, refresh }: { project: Project; refresh: () => void }) {
  const dialog = useDialog();
  const [busy, setBusy] = useState(false);
  const [msg, setMsg] = useState<string | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const file = useRef<HTMLInputElement>(null);

  async function save() {
    setBusy(true); setErr(null); setMsg(null);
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

  async function load(file: File) {
    // Importing replaces everything. There is no undo short of the file they hopefully took
    // first, so the count of what is about to be lost goes in the question.
    if (!await dialog.confirm({
      title: `Replace this project with ${file.name}?`,
      description:
        `${project.rooms.length} rooms, ${project.devices.length} devices and ` +
        `${project.automations.length} automations here now will be discarded.`,
      confirmLabel: "Replace", danger: true,
    })) return;

    setBusy(true); setErr(null); setMsg(null);
    try {
      const r = await api.importProject(file);
      if (r.error) { toast.error(r.error); return; }
      toast.success(
        `Imported ${r.devices ?? 0} devices into ${r.rooms ?? 0} rooms` +
        (r.installed?.length ? `, with ${r.installed.length} driver package(s).` : "."));
      // Drivers this controller has not got. The devices are still here — installing the
      // driver is what fixes them — so this is a to-do, not a failure.
      // Drivers the archive did not carry and this controller has not got.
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
        <button className="act primary" disabled={busy} onClick={save}>Export…</button>
        {/* A real button rather than a styled `label`, which the global label rule would
            turn back into a form caption. */}
        <button className="act" disabled={busy} onClick={() => file.current?.click()}>
          Import…
        </button>
        <input ref={file} type="file" accept=".junoproj,.json,application/zip" hidden
               onChange={(e) => {
                 const f = e.target.files?.[0];
                 // Cleared so choosing the same file twice fires again.
                 e.target.value = "";
                 if (f) load(f);
               }} />
      </div>
      {msg && <p className="hint" style={{ color: "var(--on)" }}>{msg}</p>}
      {err && <p className="err" style={{ padding: "0 14px 12px" }}>{err}</p>}
    </>
  );
}
