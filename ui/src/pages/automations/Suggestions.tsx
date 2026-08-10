import { useState } from "react";
import { api, type Suggestion, type Unreviewed } from "../../api";
import type { Doc } from "../../lib/doc";

export type Noticed = {
  suggestions: Suggestion[];
  events: number;
  observed_days: number;
  window_days: number;
};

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
  onEdit: (doc: Doc) => void;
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
            <span className="spread row">
              <button className="act primary" disabled={busy === s.id}
                      onClick={() => act(s.id, "accept")}>
                Add this rule
              </button>
              {/* As prominent as Accept on purpose. A mined rule is a starting point, and the
                  delay or the room is exactly the kind of thing somebody will want to nudge
                  before living with it. */}
              <button className="act" disabled={busy === s.id}
                      onClick={() => onEdit({ ...s.doc, id: undefined })}>
                Edit first
              </button>
              <button className="act" disabled={busy === s.id}
                      onClick={() => act(s.id, "snooze")}>Not now</button>
              <button className="act danger" disabled={busy === s.id}
                      onClick={() => act(s.id, "dismiss")}>No</button>
            </span>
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
        </div>
      ))}
    </div>
  );
}
