import { useState } from "react";
import { api, type InitialAutomationSetup, type Suggestion, type Unreviewed } from "../../api";
import { animateAutomation } from "../../lib/simulation";

export type Noticed = {
  suggestions: Suggestion[];
  events: number;
  observed_days: number;
  window_days: number;
  initial_setup_started?: boolean;
};

/** The post-installation pass: reason from the drawing, simulate, then stop at a human gate.
 *
 * The cards are deliberately distinct from history-mined habits. These are design suggestions,
 * not claims about how the residents already behave, and every one needs an explicit installer
 * decision before it can become a live rule.
 */
export function InitialAiSetup({ suggestions, started, onEdit, onChanged, onError }: {
  suggestions: Suggestion[];
  started: boolean;
  onEdit: (suggestion: Suggestion) => void;
  onChanged: () => void;
  onError: (error: string) => void;
}) {
  const [busy, setBusy] = useState<"generate" | number | null>(null);
  const [last, setLast] = useState<InitialAutomationSetup | null>(null);

  async function generate() {
    setBusy("generate");
    onError("");
    try {
      const result = await api.initialAiSetup();
      setLast(result);
      // Core may have staged a verified subset even if the model failed to finish another
      // candidate. Always reload the authoritative queue before surfacing that diagnostic.
      onChanged();
      if (result.error) {
        onError([result.error, result.detail].filter(Boolean).join(" — "));
      }
    } catch (error) {
      onError(String(error));
    } finally {
      setBusy(null);
    }
  }

  async function decide(suggestion: Suggestion, accept: boolean) {
    setBusy(suggestion.id);
    onError("");
    try {
      const result = accept
        ? await api.acceptSuggestion(suggestion.id)
        : await api.dismissSuggestion(suggestion.id);
      if (result.error) onError(result.error);
      else onChanged();
    } catch (error) {
      onError(String(error));
    } finally {
      setBusy(null);
    }
  }

  async function animate(suggestion: Suggestion) {
    setBusy(suggestion.id);
    onError("");
    try {
      const result = await api.verifyAutomation(suggestion.doc);
      if (result.error || !result.verification) {
        onError(result.error ?? "No world-model simulation was returned.");
      } else {
        animateAutomation(suggestion.doc, result.verification.spatial);
      }
    } catch (error) {
      onError(String(error));
    } finally {
      setBusy(null);
    }
  }

  if (suggestions.length === 0) {
    return (
      <div className="card initial-ai-setup">
        <div className="row between initial-ai-head">
          <div>
            <h3>
              Initial AI setup
              <span className={`tag ${started ? "on" : "accent"}`}>
                {started ? "reviewed" : "ready"}
              </span>
            </h3>
            <p>
              {started
                ? "Every floor-plan suggestion has been approved or denied."
                : "Have the AI inspect the completed floor plan, test useful rules in the world model, and prepare an installer review list."}
            </p>
          </div>
          <button className="act primary" disabled={busy !== null} onClick={() => void generate()}>
            {busy === "generate" ? "Analyzing…" : started ? "Analyze again" : "Analyze house"}
          </button>
        </div>
        <p className="initial-ai-safety">No rule or device is changed during analysis.</p>
        {last && !last.error && (
          <p className="initial-ai-meta">
            Checked by the {last.route ?? "AI"} tier
            {last.seconds != null ? ` in ${last.seconds}s` : ""}.
            {last.rejected?.length ? ` ${last.rejected.length} candidate${last.rejected.length === 1 ? " was" : "s were"} rejected by Core.` : ""}
          </p>
        )}
      </div>
    );
  }

  return (
    <section className="initial-ai-review">
      <div className="row between">
        <div>
          <h2>Initial AI setup</h2>
          <p>Preview each rule in the house, ask the AI for a change, or edit it manually before deciding.</p>
        </div>
        <span className="tag accent">{suggestions.length} to review</span>
      </div>
      {suggestions.map((suggestion) => (
        <div className="card initial-ai-proposal" key={suggestion.id}>
          <h3>
            <span>{String(suggestion.doc.name || suggestion.summary)}</span>
            <span className="tag on">simulated</span>
          </h3>
          {suggestion.doc.name && <p className="initial-ai-rule-summary">{suggestion.summary}</p>}
          <p>{suggestion.evidence}</p>
          {suggestion.review_notes && (
            <p className="initial-ai-verification">{suggestion.review_notes}</p>
          )}
          <div className="row suggestion-actions">
            <button className="act" disabled={busy !== null}
                    onClick={() => void animate(suggestion)}>Preview animation</button>
            <AiRevision suggestion={suggestion} disabled={busy !== null}
                        onChanged={onChanged} onError={onError} />
            <button className="act" disabled={busy !== null}
                    onClick={() => onEdit(suggestion)}>Edit manually</button>
            <span className="spread row">
              <button className="act primary" disabled={busy !== null}
                      onClick={() => void decide(suggestion, true)}>Approve</button>
              <button className="act danger" disabled={busy !== null}
                      onClick={() => void decide(suggestion, false)}>Deny</button>
            </span>
          </div>
        </div>
      ))}
      <p className="initial-ai-safety">Nothing becomes active until its Approve button is pressed.</p>
    </section>
  );
}

/** Routines the miner found that nothing has reviewed yet.
 *
 *  Shown so a silent house is legible. Without this panel, a controller whose reviewer is not
 *  configured looks exactly like a controller that has noticed nothing — and the difference is a
 *  missing API key rather than a household with no habits. */
export function AwaitingReview({ routines }: { routines: Unreviewed[] }) {
  return (
    <div className="card" style={{ marginTop: 18 }}>
      <h3>
        Waiting to be reviewed
        <span className="tag">{routines.length}</span>
      </h3>
      <p>
        The house has noticed these and is holding them back until they have been checked against
        the rooms they touch. Nobody has been asked about them.
      </p>
      <div style={{ marginTop: 10 }}>
        {routines.map((r) => (
          <p key={r.id} style={{ fontSize: 12, marginTop: 6 }}>
            {r.rule}
            <span className="tag">{r.confidence}%</span>
            <br />
            <span style={{ color: "var(--dim)" }}>because {r.evidence}</span>
          </p>
        ))}
      </div>
    </div>
  );
}

/** What the house has worked out on its own.
 *
 *  Three things it must do, in order of how badly their absence hurts. **Say the evidence** —
 *  a suggestion without it is the controller telling somebody what they do. **Offer Edit as
 *  plainly as Accept** — the whole payoff of one automation format is that the miner's rule
 *  opens in the same editor as a hand-built one. And **explain an empty list**, because for
 *  the first fortnight of a new controller there is genuinely nothing to say, and a bare
 *  heading over blank space reads as broken rather than as patient.
 */
export function Noticing({ noticed, onEdit, onChanged, onError }: {
  noticed: Noticed | null;
  onEdit: (suggestion: Suggestion) => void;
  onChanged: () => void;
  onError: (e: string) => void;
}) {
  const [busy, setBusy] = useState<number | null>(null);

  // No store, or the endpoint is not there. Nothing to say, and nothing worth an error.
  if (!noticed) return null;

  async function act(id: number, what: "accept" | "dismiss" | "snooze") {
    setBusy(id);
    try {
      const r = what === "accept"
        ? await api.acceptSuggestion(id)
        : await api.dismissSuggestion(id, what === "snooze" ? 30 : undefined);
      if (r.error) onError(String(r.error));
      else onChanged();
    } finally {
      setBusy(null);
    }
  }

  async function animate(suggestion: Suggestion) {
    setBusy(suggestion.id);
    onError("");
    try {
      const result = await api.verifyAutomation(suggestion.doc);
      if (result.error || !result.verification) {
        onError(result.error ?? "No world-model simulation was returned.");
      } else {
        animateAutomation(suggestion.doc, result.verification.spatial);
      }
    } catch (error) {
      onError(String(error));
    } finally {
      setBusy(null);
    }
  }

  if (noticed.suggestions.length === 0) {
    // Watched long enough to have an opinion, and has none. Say so rather than showing nothing.
    if (noticed.observed_days < 7 || noticed.events < 100) {
      return (
        <div className="card" style={{ marginTop: 18 }}>
          <h3>Still learning this house</h3>
          <p>
            Juno watches what people do and offers rules they already follow by hand.
            {noticed.observed_days > 0
              ? ` It has ${noticed.observed_days} day${noticed.observed_days === 1 ? "" : "s"} of history so far`
              : " It has no history yet"}
              {" "}— about a fortnight is enough for the first suggestions.
          </p>
        </div>
      );
    }
    return null;
  }

  return (
    <div style={{ marginTop: 18 }}>
      <div className="row between">
        <h2>Noticed in this house</h2>
        <button className="act" onClick={() => {
          api.refreshSuggestions().then(onChanged).catch(() => {});
        }}>Look again</button>
      </div>
      {noticed.suggestions.map((s) => (
        <div className="card" key={s.id}>
          <h3>
            {s.summary}
            <span className="tag">{s.confidence}% of the time</span>
          </h3>
          {/* The reason it is being offered. Without this the panel is a machine issuing
              instructions; with it, it is showing its working. */}
          <p>Because {s.evidence}.</p>
          {/* What the reviewer made of it, and — when it amended something — the fact that what
              is on offer is not quite what the arithmetic produced. Worth showing: an installer
              debugging a detector wants to know which half made this decision. */}
          {s.review_notes && (
            <p style={{ marginTop: 6, fontSize: 12, color: "var(--dim)" }}>
              Reviewed{s.review === "amended" ? " and adjusted" : ""}: {s.review_notes}
            </p>
          )}
          {s.spoken && (
            <p style={{ marginTop: 6, fontSize: 12, color: "var(--dim)" }}>
              Out loud: <em>&ldquo;{s.spoken}&rdquo;</em>
            </p>
          )}
          <p style={{ marginTop: 6, fontSize: 12 }}>
            seen {s.support}× across {s.days} day{s.days === 1 ? "" : "s"} · {s.kind.replace(/_/g, " ")}
          </p>
          {s.replay && <p style={{ marginTop: 6, fontSize: 12, color: "var(--dim)" }}>
            Replay: {s.replay.summary}
            {s.replay.self_affecting ? " (upper bound: it changes state it also reads)" : ""}
          </p>}
          <div className="row suggestion-actions">
            <button className="act" disabled={busy === s.id}
                    onClick={() => void animate(s)}>Preview animation</button>
            <AiRevision suggestion={s} disabled={busy === s.id}
                        onChanged={onChanged} onError={onError} />
            {/* A mined rule remains a staged suggestion after manual editing. */}
            <button className="act" disabled={busy === s.id} onClick={() => onEdit(s)}>
              Edit manually
            </button>
            <span className="spread row">
              <button className="act primary" disabled={busy === s.id}
                      onClick={() => void act(s.id, "accept")}>Add this rule</button>
              <button className="act" disabled={busy === s.id}
                      onClick={() => void act(s.id, "snooze")}>Not now</button>
              <button className="act danger" disabled={busy === s.id}
                      onClick={() => void act(s.id, "dismiss")}>No</button>
            </span>
          </div>
        </div>
      ))}
    </div>
  );
}

/** Inline change request for either kind of staged proposal. The dedicated AI endpoint exposes
 * no control or activation tools, and this closes only after Core has stored the verified edit. */
function AiRevision({ suggestion, disabled, onChanged, onError }: {
  suggestion: Suggestion;
  disabled: boolean;
  onChanged: () => void;
  onError: (error: string) => void;
}) {
  const [open, setOpen] = useState(false);
  const [request, setRequest] = useState("");
  const [busy, setBusy] = useState(false);

  async function submit(event: React.FormEvent) {
    event.preventDefault();
    if (!request.trim()) return;
    setBusy(true);
    onError("");
    try {
      const result = await api.reviseSuggestionWithAi(suggestion.id, request.trim());
      if (result.error) {
        onError([result.error, result.detail].filter(Boolean).join(" — "));
      } else {
        setOpen(false);
        setRequest("");
        onChanged();
      }
    } catch (error) {
      onError(String(error));
    } finally {
      setBusy(false);
    }
  }

  return (
    <>
      <button className="act" disabled={disabled || busy}
              onClick={() => setOpen((shown) => !shown)}>
        Ask AI to change
      </button>
      {open && (
        <form className="suggestion-revision" onSubmit={(event) => void submit(event)}>
          <input autoFocus value={request}
                 placeholder="What should the AI change?"
                 onChange={(event) => setRequest(event.target.value)} />
          <button className="act primary" disabled={busy || !request.trim()} type="submit">
            {busy ? "Revising…" : "Revise"}
          </button>
          <button className="act" disabled={busy} type="button" onClick={() => setOpen(false)}>
            Cancel
          </button>
          <span className="suggestion-revision-note">Verified and kept pending</span>
        </form>
      )}
    </>
  );
}
