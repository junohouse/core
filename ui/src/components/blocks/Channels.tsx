import { Tip } from "../Dialogs";

/**
 * What a thing can be asked to play, as artwork.
 *
 * A channel is something people recognize by its logo rather than read by name, which is why
 * this is tiles and not a dropdown. Where the artwork does not arrive — an HDMI input has no
 * logo, and a box on the LAN can be slow or unreachable — the name underneath is already there
 * and the tile stays legible.
 *
 * `artwork` is a function rather than a list of URLs because the two callers index differently:
 * a box's own channels are asked for by position in that box's list, and a room's are asked for
 * by the catalog's slug. Neither belongs in here.
 */
export function Channels({ apps, send, artwork, playing, why, busy = false, title = "Channels", className = "" }: {
  apps: readonly string[];
  /** The index comes along because two callers need it and neither can get it back from the
   *  name: a television's inputs are ids with names hung on them, and a duplicate spelling in a
   *  box's own list would otherwise resolve to the wrong one. */
  send: (app: string, index: number) => void;
  artwork?: (app: string, index: number) => string | null;
  /** What is on now, drawn as the lit tile. */
  playing?: string | null;
  /** Why a particular tile cannot be pressed, if it cannot. Shown rather than hidden, because
   *  the tile is still true — a television really is on AirPlay and really does list it beside
   *  its HDMI ports; what is missing is a way for the house to *select* it. The string is the
   *  tooltip, so a dead tile explains itself instead of reading as one that is broken. */
  why?: (app: string, index: number) => string | null;
  busy?: boolean;
  title?: string;
  /** Extra classes on the block itself. `wide` makes it span a `.ctl` grid rather than
   *  sitting in one 320px track — for the blocks that need the room. */
  className?: string;
}) {
  if (apps.length === 0) return null;

  return (
    <div className={`ctl-cmd ${className}`.trim()}>
      {title && <label>{title}</label>}
      <div className="tiles">
        {apps.map((app, i) => {
          const src = artwork?.(app, i) ?? null;
          const stuck = why?.(app, i) ?? null;
          return (
            <Tip key={app} text={stuck ?? app}>
              <button className={"tile" + (app === playing ? " on" : "")}
                      disabled={busy || !!stuck} onClick={() => send(app, i)}>
                {src && (
                  <img src={src} alt="" loading="lazy"
                       onError={(e) => { e.currentTarget.style.display = "none"; }} />
                )}
                <span>{app}</span>
              </button>
            </Tip>
          );
        })}
      </div>
    </div>
  );
}
