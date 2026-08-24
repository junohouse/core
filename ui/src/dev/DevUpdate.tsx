/**
 * Whether this checkout is behind, and the button that fixes it.
 *
 * The whole of the developer surface in the configurator lives in this folder. It is not
 * imported by anything except one line in `App.tsx`, it does not use `api/client.ts` — so no
 * developer-only path joins the contract every pane shares with core — and it draws nothing
 * unless `/dev/status` answers, which only a controller built with `--features devtools` does.
 * A production bundle contains this file and never shows it: the 404 is the switch.
 *
 * What it is for: commits arrive from elsewhere while a controller runs on this desk, and the
 * only way to notice used to be to remember to look. So it sits beside the notification bell and
 * says so, and pressing Update pulls, rebuilds and comes back up — see `src/dev.rs` and the
 * restart loop in `run.sh`.
 *
 * Local work is never touched. Anything uncommitted and the button is not offered at all; the
 * files are listed instead, because a script deciding how to merge somebody's afternoon is the
 * one behavior nobody would ask for.
 */

import * as Popover from "@radix-ui/react-popover";
import { useCallback, useEffect, useState } from "react";
import { GitBranch } from "lucide-react";
import "./dev.css";

type Status = {
  dev: true;
  branch: string;
  upstream: string | null;
  head?: string;
  ahead?: number;
  behind?: number;
  incoming?: string[];
  dirty: string[];
};

/** How often to ask. Core only touches the network once a minute anyway, so asking faster than
 *  that gets the same answer back off the same fetch. */
const EVERY = 60_000;

export function DevUpdate() {
  const [status, setStatus] = useState<Status | null>(null);
  const [open, setOpen] = useState(false);
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const read = useCallback(() => {
    fetch("/dev/status")
      .then((r) => (r.ok ? r.json() : null))
      // A production controller answers 404 and a stopped one answers nothing. Both mean the
      // same thing here — there is no developer surface — and neither is worth a console error.
      .then((s: Status | null) => setStatus(s?.dev ? s : null))
      .catch(() => {});
  }, []);

  useEffect(() => {
    read();
    const timer = window.setInterval(read, EVERY);
    return () => window.clearInterval(timer);
  }, [read]);

  const update = async () => {
    setError(null);
    setBusy("pulling…");
    const said = await fetch("/dev/update", { method: "POST" })
      .then((r) => r.json())
      .catch((e: Error) => ({ error: e.message }));
    if (said.error) {
      setBusy(null);
      setError(said.error);
      read();
      return;
    }
    // The controller is on its way down, and what comes next is a cargo build — a minute or two
    // in which nothing answers. Waiting for it here rather than leaving somebody to guess is the
    // difference between a restart and a crash from this side of the socket.
    setBusy("rebuilding — this takes a minute…");
    // No teardown: the only way out of this is the reload, which takes the timer with it.
    window.setInterval(() => {
      void fetch("/health")
        .then((r) => r.ok && window.location.reload())
        .catch(() => {});
    }, 2000);
  };

  if (!status) return null;

  const behind = status.behind ?? 0;
  const dirty = status.dirty.length;

  return (
    // Radix, and the notification bell's own classes: this is the same object in the same bar,
    // and a second hand-rolled dropdown beside one that already handles Escape, outside-click
    // and focus return would be a worse copy of it.
    <Popover.Root open={open} onOpenChange={(o) => { setOpen(o); if (o) read(); }}>
      <Popover.Trigger asChild>
        <button
          className={`notify-bell dev-badge${behind ? " unread" : ""}${dirty ? " dirty" : ""}`}
          title={`${status.branch}${behind ? ` — ${behind} behind` : " — up to date"}${
            dirty ? `, ${dirty} uncommitted` : ""
          }`}
          aria-label={behind ? `${behind} commits behind` : "Checkout up to date"}
        >
          <GitBranch size={14} />
          {behind > 0 && <span className="notify-count">{behind}</span>}
        </button>
      </Popover.Trigger>

      <Popover.Portal>
        <Popover.Content className="notify-list dev-panel" align="end" sideOffset={6}
                         aria-label="This checkout">
          <div className="notify-item">
            <b>{status.branch}{status.upstream ? ` → ${status.upstream}` : " (no upstream)"}</b>
            <p>
              {status.head}
              {(status.ahead ?? 0) > 0 && ` · ${status.ahead} unpushed`}
            </p>

            {busy ? (
              <p className="dev-busy">{busy}</p>
            ) : dirty > 0 ? (
              <>
                <p>
                  {dirty} uncommitted change{dirty === 1 ? "" : "s"} here. Nothing is pulled until
                  {dirty === 1 ? " it is" : " they are"} dealt with.
                </p>
                <ul className="dev-files">
                  {status.dirty.slice(0, 12).map((file) => <li key={file}>{file}</li>)}
                  {dirty > 12 && <li>…and {dirty - 12} more</li>}
                </ul>
              </>
            ) : behind === 0 ? (
              <p>Running the latest commit.</p>
            ) : (
              <>
                <p>{behind} commit{behind === 1 ? "" : "s"} waiting:</p>
                <ul className="dev-files">
                  {(status.incoming ?? []).map((line) => <li key={line}>{line}</li>)}
                </ul>
                <div className="notify-actions">
                  <button className="primary" onClick={() => void update()}>
                    Pull and restart
                  </button>
                </div>
              </>
            )}

            {error && <p className="dev-error">{error}</p>}
          </div>
        </Popover.Content>
      </Popover.Portal>
    </Popover.Root>
  );
}
