import { useEffect, useRef, useState } from "react";
import { api, type Automation, type AutomationAudit, type Project, type Regret, type Suggestion, type Unreviewed } from "../../api";
import { emptyDoc, fromServer, type Doc } from "../../lib/doc";
import { RuleEditor } from "./RuleEditor";
import { AwaitingReview, InitialAiSetup, Noticing, type Noticed } from "./Suggestions";
import { TriggerPicker } from "./TriggerPicker";
import { animateAutomation } from "../../lib/simulation";

/** Every rule in the house: what is running, what the house has noticed, and the editor for
 *  one of them. The rule being edited is a `Doc` — the same document the assistant writes and
 *  the code pane shows — so there is one format and one editor whatever built the rule.
 */

export function AutomationsPage({ project, refresh }: {
  project: Project; refresh: () => void;
}) {
  const [doc, setDoc] = useState<Doc | null>(null);
  const [editingSuggestion, setEditingSuggestion] = useState<Suggestion | null>(null);
  /** A new rule starts by finding the thing that sets it off; everything else follows. */
  const [picking, setPicking] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const [noticed, setNoticed] = useState<Noticed | null>(null);
  const [waiting, setWaiting] = useState<Unreviewed[]>([]);
  const [regrets, setRegrets] = useState<Regret[]>([]);
  const [audit, setAudit] = useState<AutomationAudit[]>([]);
  const editor = useRef<HTMLDivElement>(null);
  const auditKey = project.automations.map((a) => `${a.id}:${a.enabled}:${a.runs}:${a.last_run ?? ""}`).join("|");
  const editorKey = doc ? editingSuggestion ? `suggestion-${editingSuggestion.id}` : doc.id ?? "new" : null;
  const automations = [...project.automations].sort((a, b) =>
    automationPriority(a) - automationPriority(b));
  const initialSuggestions = noticed?.suggestions.filter((s) => s.kind === "initial_setup") ?? [];
  const learnedSuggestions = noticed
    ? { ...noticed, suggestions: noticed.suggestions.filter((s) => s.kind !== "initial_setup") }
    : null;

  // Rule cards can sit several screens down. Opening their editor inserts it at the top of the
  // pane, so explicitly take the viewport there instead of making Edit appear to do nothing.
  useEffect(() => {
    if (editorKey === null) return;
    const frame = requestAnimationFrame(() => editor.current?.scrollIntoView({ block: "start" }));
    return () => cancelAnimationFrame(frame);
  }, [editorKey]);

  // What the house has noticed, and which existing rules keep being undone. Fetched here
  // rather than folded into `/project`, because mining reads a month of history and the
  // configurator's project poll runs constantly.
  useEffect(() => {
    let live = true;
    api.suggestions()
      .then((r) => live && setNoticed(r.error ? null : r))
      .catch(() => {});
    api.automations()
      .then((r) => live && setRegrets(r.regrets ?? []))
      .catch(() => {});
    api.unreviewed()
      .then((r) => live && setWaiting(r.routines ?? []))
      .catch(() => {});
    api.automationAudit(12)
      .then((r) => live && setAudit(r.entries ?? []))
      .catch(() => {});
    return () => { live = false; };
  }, [project.automations.length, auditKey]);

  async function remove(a: Automation) {
    const r = await api.call("delete_automation", { automation: String(a.id) });
    if (r.error) setErr(String(r.error)); else refresh();
  }

  async function toggle(a: Automation) {
    const r = await api.saveAutomation({ ...a.doc, enabled: !a.enabled });
    if (r.error) setErr(r.error); else refresh();
  }

  async function animate(a: Automation) {
    setErr(null);
    try {
      const result = await api.verifyAutomation(a.doc);
      if (result.error || !result.verification) setErr(result.error ?? "No simulation was returned.");
      else animateAutomation(a.doc, result.verification.spatial);
    } catch (error) { setErr(String(error)); }
  }

  function reloadReview() {
    api.suggestions().then((r) => setNoticed(r.error ? null : r)).catch(() => {});
    api.automationAudit(12).then((r) => setAudit(r.entries ?? [])).catch(() => {});
    refresh();
  }

  function close() {
    setDoc(null); setEditingSuggestion(null); setPicking(false); setErr(null);
  }

  function editSuggestion(suggestion: Suggestion) {
    setErr(null);
    setEditingSuggestion(suggestion);
    setDoc(fromServer({ ...suggestion.doc, id: undefined }));
  }

  if (picking) {
    return (
      <TriggerPicker project={project}
                     onPick={(trigger) => {
                       setDoc({ ...(doc ?? emptyDoc()), trigger: [...(doc?.trigger ?? []), trigger] });
                       setPicking(false);
                     }}
                     onCancel={() => (doc ? setPicking(false) : close())} />
    );
  }

  return (
    <>
      <div className="row between">
        <h1>Automations</h1>
        <button className="act primary" onClick={() => {
          if (doc) return close();
          setErr(null); setDoc(null); setPicking(true);
        }}>
          {doc ? "Cancel" : "New rule"}
        </button>
      </div>
      {err && <p className="err" style={{ marginTop: 10 }}>{err}</p>}

      {doc && (
        <div ref={editor}>
          {editingSuggestion && (
            <div className="card staged-edit-note">
              <strong>Editing a suggestion</strong>
              <p>Saving updates the review item only. It will not run until you approve it.</p>
            </div>
          )}
          <RuleEditor project={project} doc={doc} setDoc={setDoc}
                  onAddTrigger={() => setPicking(true)}
                  saveDocument={editingSuggestion
                    ? (next) => api.reviseSuggestion(
                        editingSuggestion.id, next, "Edited manually by the installer.")
                    : undefined}
                  saveLabel={editingSuggestion ? "Save revision" : undefined}
                  onSaved={() => {
                    const staged = editingSuggestion !== null;
                    close();
                    if (staged) reloadReview(); else refresh();
                  }} onError={setErr} />
        </div>
      )}

      {!doc && noticed && (
        <InitialAiSetup suggestions={initialSuggestions}
                        started={Boolean(noticed.initial_setup_started)}
                        onEdit={editSuggestion}
                        onChanged={reloadReview} onError={setErr} />
      )}

      {!doc && waiting.length > 0 && <AwaitingReview routines={waiting} />}

      {!doc && (
        <Noticing noticed={learnedSuggestions}
                  onEdit={editSuggestion}
                  onChanged={reloadReview}
                  onError={setErr} />
      )}

      {!doc && audit.length > 0 && <AutomationTrail entries={audit} />}

      {!doc && <div style={{ marginTop: 18 }}>
        {automations.length === 0 ? (
          <div className="card">
            <p className="empty">No rules yet.</p>
            <p style={{ marginTop: 8 }}>
              Build one above, or ask Juno:{" "}
              <em>"when the bedroom sensor sees motion, turn on the bedside lamp"</em>
            </p>
          </div>
        ) : automations.map((a) => (
          <div className="card" key={a.id}>
            <h3>
              {a.name}
              <span className={"tag " + (a.enabled ? "on" : "")}>{a.enabled ? "on" : "off"}</span>
              {a.created_by && <span className="tag">{a.created_by}</span>}
              <span className="spread row">
                <button className="act" onClick={() => toggle(a)}>
                  {a.enabled ? "Disable" : "Enable"}
                </button>
                <button className="act" onClick={() => void animate(a)}>Animate</button>
                <button className="act" onClick={() => {
                  setErr(null); setEditingSuggestion(null); setDoc(fromServer(a.doc));
                }}>Edit</button>
                <button className="act danger" onClick={() => remove(a)}>Delete</button>
              </span>
            </h3>
            <p>{a.summary}</p>
            <p style={{ marginTop: 6, fontSize: 12 }}>
              ran {a.runs}×{a.last_run ? ` · last ${a.last_run}` : ""}
            </p>
            {/* A rule whose every firing is reversed by hand is a rule nobody wanted. Shown
                here rather than on a page of its own, because the place you decide to keep a
                rule is the place you are already looking at it. */}
            {regrets.filter((r) => r.automation === a.id).map((r) => (
              <p className="err" key={r.automation} style={{ marginTop: 8, fontSize: 12 }}>
                {r.note}
              </p>
            ))}
          </div>
        ))}
      </div>}
    </>
  );
}

/** Assistant-authored rules are the ones being actively reviewed and edited. Imported Hue rules
 * remain visible, but below local UI/other rules instead of occupying the entire first screen. */
function automationPriority(automation: Automation) {
  const author = automation.created_by.toLowerCase();
  if (author === "ai") return 0;
  if (author.includes("hue")) return 2;
  return 1;
}

/** The human-scale record of how a rule got here. Raw state history is deliberately elsewhere;
 * this stays small enough to use while deciding whether a proposal or a live rule is trustworthy. */
function AutomationTrail({ entries }: { entries: AutomationAudit[] }) {
  return (
    <details className="card automation-trail">
      <summary>
        <span className="automation-trail-title">Automation activity <span className="tag">logged</span></span>
        <span className="automation-trail-count">{entries.length} {entries.length === 1 ? "entry" : "entries"}</span>
      </summary>
      <div className="automation-trail-body">
        <p>Proposal, verification, review, activation, and each real run are kept here.</p>
        {entries.map((entry) => (
          <p key={entry.id} style={{ fontSize: 12, marginTop: 7 }}>
            <strong>{entry.name || (entry.suggestion ? `Suggestion ${entry.suggestion}` : "Automation")}</strong>
            {" · "}{entry.phase.replace(/_/g, " ")}
            <span className={"tag " + (entry.outcome === "ok" || entry.outcome === "verified" ? "on" : "")}>{entry.outcome}</span>
            <br />
            <span style={{ color: "var(--dim)" }}>
              {new Date(entry.at * 1000).toLocaleString()} · {entry.source}
              {auditDetail(entry) ? ` · ${auditDetail(entry)}` : ""}
            </span>
          </p>
        ))}
      </div>
    </details>
  );
}

function auditDetail(entry: AutomationAudit) {
  const detail = entry.detail ?? {};
  if (typeof detail.error === "string") return detail.error;
  if (typeof detail.evidence === "string") return detail.evidence;
  if (typeof detail.summary === "string") return detail.summary;
  const verification = detail.verification as { warnings?: unknown; problems?: unknown } | undefined;
  if (Array.isArray(verification?.problems) && verification.problems[0]) return String(verification.problems[0]);
  if (Array.isArray(verification?.warnings) && verification.warnings[0]) return String(verification.warnings[0]);
  return "";
}
