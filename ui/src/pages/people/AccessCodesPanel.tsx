import { useCallback, useEffect, useState } from "react";
import { Check, Clipboard, KeyRound, RefreshCw, RotateCw, ShieldAlert, Trash2 } from "lucide-react";
import { toast } from "sonner";
import { api, type AccessCode, type AccessCodes, type Person } from "../../api";
import { useDialog } from "../../components/Dialogs";

type Props = {
  people: Person[];
  selected: Person | null;
};

const emptyDirectory = (): AccessCodes => ({ codes: [], assignments: [], panels: [], kinds: [] });

function describePolicy(code: AccessCode): string {
  if (code.kind === "temporary") {
    return `Expires ${new Date(code.valid_until * 1_000).toLocaleString()}`;
  }
  if (code.kind === "rotating") {
    return `Rotation due ${new Date(code.rotate_at * 1_000).toLocaleDateString()} · every ${code.rotation_days} day${code.rotation_days === 1 ? "" : "s"}`;
  }
  return "No automatic expiry";
}

export function AccessCodesPanel({ people, selected }: Props) {
  const dialog = useDialog();
  const [directory, setDirectory] = useState<AccessCodes>(emptyDirectory);
  const [problem, setProblem] = useState("");
  const [loading, setLoading] = useState(true);
  const [busy, setBusy] = useState<number | "create" | "reconcile" | null>(null);
  const [label, setLabel] = useState("Alarm code");
  const [pin, setPin] = useState("");
  const [digits, setDigits] = useState<4 | 6>(4);
  const [kind, setKind] = useState<AccessCode["kind"]>("permanent");
  const [expires, setExpires] = useState("");
  const [rotationDays, setRotationDays] = useState(30);
  const [revealed, setRevealed] = useState<{ label: string; code: string } | null>(null);

  const refresh = useCallback(async () => {
    try {
      const answer = await api.accessCodes();
      if (answer.error) throw new Error(answer.error);
      setDirectory(answer);
      setProblem("");
    } catch (error) {
      setProblem(String(error));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => { void refresh(); }, [refresh]);

  const codes = selected
    ? directory.codes.filter((code) => code.person === selected.id)
    : [];

  async function create() {
    if (!selected) return;
    const until = kind === "temporary" && expires
      ? Math.floor(new Date(expires).getTime() / 1_000)
      : 0;
    setBusy("create");
    try {
      const answer = await api.addAccessCode({
        person: selected.id,
        label: label.trim(),
        code: pin.trim(),
        digits,
        kind,
        valid_from: 0,
        valid_until: until,
        rotation_days: kind === "rotating" ? rotationDays : 0,
      });
      if (answer.error || !answer.access_code) throw new Error(answer.error || "The code was not saved");
      if (answer.generated_code) setRevealed({ label: answer.access_code.label, code: answer.generated_code });
      setPin("");
      await refresh();
      toast.success(`${answer.access_code.label} saved for ${selected.name}`);
    } catch (error) {
      toast.error(String(error));
    } finally {
      setBusy(null);
    }
  }

  async function assign(code: AccessCode, panel: number, desired: boolean) {
    const assigned = new Set(directory.assignments
      .filter((assignment) => assignment.code === code.id && assignment.desired)
      .map((assignment) => assignment.panel));
    if (desired) assigned.add(panel);
    else assigned.delete(panel);
    setBusy(code.id);
    try {
      const answer = await api.assignAccessCode(code.id, [...assigned]);
      if (answer.error) throw new Error(answer.error);
      await refresh();
    } catch (error) {
      toast.error(String(error));
    } finally {
      setBusy(null);
    }
  }

  async function rotate(code: AccessCode) {
    setBusy(code.id);
    try {
      const answer = await api.rotateAccessCode(code.id);
      if (answer.error || !answer.generated_code) throw new Error(answer.error || "The code was not rotated");
      setRevealed({ label: code.label, code: answer.generated_code });
      await refresh();
      toast.success(`${code.label} rotated and reassigned`);
    } catch (error) {
      toast.error(String(error));
    } finally {
      setBusy(null);
    }
  }

  async function remove(code: AccessCode) {
    if (!await dialog.confirm({
      title: `Remove ${code.label}?`,
      description: `From ${selected?.name ?? "this person"}. They will not be able to use it again.`,
      confirmLabel: "Remove", danger: true,
    })) return;
    setBusy(code.id);
    try {
      const answer = await api.removeAccessCode(code.id);
      if (answer.error) throw new Error(answer.error);
      await refresh();
      toast.success(`${code.label} removed`);
    } catch (error) {
      toast.error(String(error));
    } finally {
      setBusy(null);
    }
  }

  async function reconcile() {
    setBusy("reconcile");
    try {
      const answer = await api.reconcileAccessCodes();
      if (answer.error) throw new Error(answer.error);
      await refresh();
      toast.success(`${answer.checked ?? 0} panel assignment${answer.checked === 1 ? "" : "s"} checked`);
    } catch (error) {
      toast.error(String(error));
    } finally {
      setBusy(null);
    }
  }

  async function copyRevealed() {
    if (!revealed) return;
    await navigator.clipboard.writeText(revealed.code);
    toast.success("Code copied");
  }

  return <section className="people-panel access-panel">
    <div className="people-panel-title">
      <div><h2>Access codes</h2><p>Codes belong to a person, then Juno assigns them to selected security panels.</p></div>
      <div className="access-title-actions">
        <button className="act" disabled={busy !== null} onClick={() => void reconcile()}>
          <RefreshCw size={13} /> Reconcile panels
        </button>
        <KeyRound size={18} />
      </div>
    </div>

    {problem && <p className="people-problem access-problem">{problem}</p>}
    {!selected && <div className="access-empty"><KeyRound size={27} />
      <p>Add or select a person to manage their access codes.</p></div>}

    {selected && <>
      <div className="access-person"><span>Managing access for</span><b>{selected.name}</b>
        <small>{people.length} household identit{people.length === 1 ? "y" : "ies"} in Core</small></div>

      {revealed && <div className="access-reveal" role="status">
        <Check size={17} />
        <div><b>{revealed.label}: <code>{revealed.code}</code></b>
          <span>Shown once. Store it in the person’s trusted app or password manager now.</span></div>
        <button className="act" onClick={() => void copyRevealed()}><Clipboard size={13} /> Copy</button>
        <button className="act" onClick={() => setRevealed(null)}>Done</button>
      </div>}

      <div className="access-create">
        <label><span>Label</span><input value={label} maxLength={80}
          onChange={(event) => setLabel(event.target.value)} /></label>
        <label><span>PIN <small>blank = generate</small></span><input value={pin} type="password"
          inputMode="numeric" autoComplete="new-password" placeholder={`${digits} digits`}
          maxLength={digits} onChange={(event) => setPin(event.target.value.replace(/\D/g, ""))} /></label>
        <label><span>Length</span><select value={digits}
          onChange={(event) => setDigits(Number(event.target.value) as 4 | 6)}>
          <option value={4}>4 digits</option><option value={6}>6 digits</option>
        </select></label>
        <label><span>Policy</span><select value={kind}
          onChange={(event) => setKind(event.target.value as AccessCode["kind"])}>
          <option value="permanent">Permanent</option>
          <option value="temporary">Temporary</option>
          <option value="rotating">Rotating</option>
        </select></label>
        {kind === "temporary" && <label className="access-policy-field"><span>Expires</span>
          <input type="datetime-local" value={expires} onChange={(event) => setExpires(event.target.value)} /></label>}
        {kind === "rotating" && <label className="access-policy-field"><span>Every</span>
          <div className="access-days"><input type="number" min={1} max={365} value={rotationDays}
            onChange={(event) => setRotationDays(Number(event.target.value))} /><span>days</span></div></label>}
        <button className="act primary" disabled={busy !== null || !label.trim()
          || (pin.length > 0 && pin.length !== digits) || (kind === "temporary" && !expires)}
          onClick={() => void create()}>{busy === "create" ? "Saving…" : "Create code"}</button>
      </div>

      <div className="access-list">
        {loading && <p className="empty">Loading access codes…</p>}
        {!loading && codes.length === 0 && <p className="empty">No access codes for {selected.name} yet.</p>}
        {codes.map((code) => {
          const assignments = directory.assignments.filter((assignment) => assignment.code === code.id);
          return <article className="access-code" key={code.id}>
            <div className="access-code-head">
              <div><b>{code.label}</b><span>{code.digits}-digit · {describePolicy(code)}</span></div>
              <span className={`access-kind ${code.kind}`}>{code.kind}</span>
              <button className="act icon" title="Generate a new value" disabled={busy !== null}
                onClick={() => void rotate(code)}><RotateCw size={13} /></button>
              <button className="act icon remove" title="Remove code" disabled={busy !== null || assignments.length > 0}
                onClick={() => void remove(code)}><Trash2 size={13} /></button>
            </div>
            <div className="access-panels">
              {directory.panels.length === 0 && <p><ShieldAlert size={14} /> Add a security panel to assign this code.</p>}
              {directory.panels.map((panel) => {
                const assignment = assignments.find((item) => item.panel === panel.id);
                return <label key={panel.id} className={assignment?.desired ? "assigned" : ""}>
                  <input type="checkbox" checked={assignment?.desired ?? false} disabled={busy !== null}
                    onChange={(event) => void assign(code, panel.id, event.target.checked)} />
                  <span><b>{panel.name}</b><small>{assignment?.detail || panel.detail}</small></span>
                  <i className={assignment?.status ?? (panel.can_program ? "ready" : "unsupported")}>
                    {assignment?.status ?? (panel.can_program ? "ready" : "not programmable")}
                  </i>
                </label>;
              })}
            </div>
          </article>;
        })}
      </div>
    </>}
  </section>;
}
