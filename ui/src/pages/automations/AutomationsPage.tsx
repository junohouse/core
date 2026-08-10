import { useEffect, useState } from "react";
import { api, type Automation, type AutomationAudit, type Project, type Regret, type Unreviewed } from "../../api";
import { emptyDoc, fromServer, type Doc } from "../../lib/doc";
import { RuleEditor } from "./RuleEditor";
import { AwaitingReview, Noticing, type Noticed } from "./Suggestions";
import { TriggerPicker } from "./TriggerPicker";

/** Every rule in the house: what is running, what the house has noticed, and the editor for
 *  one of them. The rule being edited is a `Doc` — the same document the assistant writes and
 *  the code pane shows — so there is one format and one editor whatever built the rule.
 */

export function AutomationsPage({ project, refresh }: {
  project: Project; refresh: () => void;
}) {
  const [doc, setDoc] = useState<Doc | null>(null);
  /** A new rule starts by finding the thing that sets it off; everything else follows. */
  const [picking, setPicking] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const [noticed, setNoticed] = useState<Noticed | null>(null);
  const [waiting, setWaiting] = useState<Unreviewed[]>([]);
  const [regrets, setRegrets] = useState<Regret[]>([]);
  const [audit, setAudit] = useState<AutomationAudit[]>([]);
  const auditKey = project.automations.map((a) => `${a.id}:${a.enabled}:${a.runs}:${a.last_run ?? ""}`).join("|");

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

  function close() { setDoc(null); setPicking(false); setErr(null); }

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
        <RuleEditor project={project} doc={doc} setDoc={setDoc}
                onAddTrigger={() => setPicking(true)}
                onSaved={() => { close(); refresh(); }} onError={setErr} />
      )}

      {!doc && waiting.length > 0 && <AwaitingReview routines={waiting} />}

      {!doc && (
        <Noticing noticed={noticed}
                  onEdit={(d) => { setErr(null); setDoc(fromServer(d)); }}
                  onChanged={() => {
                    api.suggestions().then((r) => setNoticed(r.error ? null : r)).catch(() => {});
                    api.automationAudit(12).then((r) => setAudit(r.entries ?? [])).catch(() => {});
                    refresh();
                  }}
                  onError={setErr} />
      )}

      {!doc && audit.length > 0 && <AutomationTrail entries={audit} />}

      <div style={{ marginTop: 18 }}>
        {project.automations.length === 0 && !doc ? (
          <div className="card">
            <p className="empty">No rules yet.</p>
            <p style={{ marginTop: 8 }}>
              Build one above, or ask Juno:{" "}
              <em>"when the bedroom sensor sees motion, turn on the bedside lamp"</em>
            </p>
          </div>
        ) : project.automations.map((a) => (
          <div className="card" key={a.id}>
            <h3>
              {a.name}
              <span className={"tag " + (a.enabled ? "on" : "")}>{a.enabled ? "on" : "off"}</span>
              {a.created_by && <span className="tag">{a.created_by}</span>}
              <span className="spread row">
                <button className="act" onClick={() => toggle(a)}>
                  {a.enabled ? "Disable" : "Enable"}
                </button>
                <button className="act" onClick={() => { setErr(null); setDoc(fromServer(a.doc)); }}>Edit</button>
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
      </div>
    </>
  );
}

/** The human-scale record of how a rule got here. Raw state history is deliberately elsewhere;
 * this stays small enough to use while deciding whether a proposal or a live rule is trustworthy. */
function AutomationTrail({ entries }: { entries: AutomationAudit[] }) {
  return (
    <div className="card" style={{ marginTop: 18 }}>
      <h3>Automation activity <span className="tag">logged</span></h3>
      <p>Proposal, verification, review, activation, and each real run are kept here.</p>
      <div style={{ marginTop: 10 }}>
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
    </div>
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
