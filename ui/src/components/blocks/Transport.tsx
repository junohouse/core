import { label } from "../widgets";

/** The order a transport row is drawn in everywhere: rewind, back, the play cluster, forward.
 *  A row that followed the contract's own order would put Stop between Play and Pause on one
 *  device and not on another, which is the kind of difference somebody's thumb notices. */
const ORDER = [
  // `resume` sits with the play cluster rather than at the end: on a media output it *is* play —
  // the contract keeps them apart because starting something needs a URL and carrying on does
  // not, and that distinction is the driver's, not the thumb's.
  "scan_reverse", "skip_back", "play", "play_pause", "resume", "pause", "stop",
  "skip_forward", "scan_forward",
] as const;

const GLYPH: Record<string, string> = {
  scan_reverse: "◀◀", skip_back: "|◀", skip_forward: "▶|", scan_forward: "▶▶",
};

/**
 * Play, pause and the skips, in one order wherever they appear.
 *
 * `commands` is what the thing being driven declares — a set-top box with no scan keys gets no
 * scan buttons, rather than two that do nothing.
 */
export function Transport({ commands, send, busy = null, title = "Transport", className = "" }: {
  commands: readonly string[];
  send: (command: string) => void;
  /** The command currently in flight, so only its own button greys out. */
  busy?: string | null;
  title?: string;
  /** Extra classes on the block itself. `wide` makes it span a `.ctl` grid rather than
   *  sitting in one 320px track — for the blocks that need the room. */
  className?: string;
}) {
  const shown = ORDER.filter((c) => commands.includes(c));
  if (shown.length === 0) return null;

  return (
    <div className={`ctl-cmd ${className}`.trim()}>
      {title && <label>{title}</label>}
      <div className="ctl-row wrap">
        {shown.map((c) => (
          <button key={c} className="act" disabled={busy === c} onClick={() => send(c)}>
            {GLYPH[c] ?? label(c)}
          </button>
        ))}
      </div>
    </div>
  );
}
