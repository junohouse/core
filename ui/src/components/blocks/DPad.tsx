import { Tip } from "../Dialogs";
import { label } from "../widgets";

/** Where each key sits on the three-by-three cross. Anything not on it — back, home, menu,
 *  info — falls to the row underneath, which is where those keys are on a real remote too. */
const CROSS: (string | null)[] = [
  null, "up", null,
  "left", "select", "right",
  null, "down", null,
];

const ARROW: Record<string, string> = { up: "▲", down: "▼", left: "◀", right: "▶" };

/**
 * A d-pad, drawn as a d-pad.
 *
 * Here rather than inside one class's panel because there are already three things in this
 * product with the same nine keys — a media player, a navigator, and a room, which forwards
 * them to whichever box it is watching — and three copies of a cross is three places for one
 * to end up as a dropdown with `up`, `down`, `left`, `right` in it. Which is what happened.
 *
 * `keys` is what the thing being driven actually declares, so a player without `info` gets no
 * `info` button rather than a dead one. Pass the contract's own list and nothing else.
 */
export function DPad({ keys, send, busy = false, title = "Navigation", className = "" }: {
  keys: readonly string[];
  send: (key: string) => void;
  busy?: boolean;
  /** Empty draws no heading, for a pane that has already said what this is. */
  title?: string;
  /** Extra classes on the block itself. `wide` makes it span a `.ctl` grid rather than
   *  sitting in one 320px track — for the blocks that need the room. */
  className?: string;
}) {
  if (keys.length === 0) return null;
  const extra = keys.filter((k) => !CROSS.includes(k));

  return (
    <div className={`ctl-cmd ${className}`.trim()}>
      {title && <label>{title}</label>}
      <div className="dpad">
        {CROSS.map((k, i) =>
          k && keys.includes(k) ? (
            <Tip key={i} text={k}>
              <button className={"dpad-key" + (k === "select" ? " mid" : "")}
                      disabled={busy} onClick={() => send(k)}>
                {k === "select" ? "OK" : ARROW[k] ?? k}
              </button>
            </Tip>
          ) : (
            <span key={i} />
          ),
        )}
      </div>
      {extra.length > 0 && (
        <div className="ctl-row wrap">
          {extra.map((k) => (
            <button key={k} className="act" disabled={busy} onClick={() => send(k)}>
              {label(k)}
            </button>
          ))}
        </div>
      )}
    </div>
  );
}
