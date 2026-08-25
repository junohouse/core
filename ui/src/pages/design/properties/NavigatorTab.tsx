import { useEffect, useRef, useState } from "react";
import { toast } from "sonner";

/**
 * The room, on the screen it will actually appear on.
 *
 * The whole pane is the on-screen display and nothing else — no heading, no instructions, no
 * dropdowns down the side. A room screen is a launcher now, and arranging one is a thing you do
 * *to a picture of it*: every control this pane could grow would be a second way to say
 * something the grid already says better, sitting between an installer and the only thing on the
 * page worth looking at.
 *
 * It is the real screen, not a drawing of one. `juno-ui` serves the on-screen display's own
 * build beside the configurator, and this frames it with `arrange=1` on the URL — the same
 * bundle a Pi runs, reading the same house through the same relative paths. Same origin, so
 * nothing has to be configured for it, and what somebody drags in it is written straight to the
 * room. A second implementation of the same grid, drawn here in the configurator's own idiom,
 * would disagree with the television the first time either changed — and the one that matters is
 * the one nobody building it is looking at.
 *
 * Fixed 1280×720 scaled to fit, rather than a small viewport. The OSD is drawn for two metres
 * away in fixed pixels; squeezing it into the panel's width would show a screen nobody will ever
 * see, with the type wrong and the grid a different shape.
 */
export function NavigatorTab({ room }: { room: number }) {
  const pane = useRef<HTMLDivElement>(null);
  const [scale, setScale] = useState(0);

  useEffect(() => {
    const at = pane.current;
    if (!at) return;
    // Whichever of the two runs out first, so the screen is whole rather than cropped. The pane
    // centres what comes out, so a television is never parked in the corner of a tall panel
    // looking like a frame that failed to load the rest of itself.
    const fit = () => setScale(Math.min(at.clientWidth / WIDTH, at.clientHeight / HEIGHT));
    fit();
    const watch = new ResizeObserver(fit);
    watch.observe(at);
    return () => watch.disconnect();
  }, []);

  return (
    <div ref={pane} className="osd-pane">
      <div className="osd-frame" style={{ width: WIDTH * scale, height: HEIGHT * scale }}>
        {/* The one piece of chrome, and it earns its place: a properties panel is a column down
            one side of the configurator, and arranging a ten-foot screen inside a column is
            arranging it at a third of the size it will be looked at. Full screen is the same
            frame with the room to be itself. Escape comes back — the browser's own, not ours. */}
        <button
          className="osd-full"
          title="Full screen"
          // Reported rather than swallowed: a browser that refuses full screen — an embedded
          // frame without the permission, a kiosk — otherwise looks like a dead button.
          onClick={() => void (document.fullscreenElement
            ? document.exitFullscreen()
            : pane.current?.requestFullscreen().catch((e) => toast.error(String(e))))}
        >
          ⛶
        </button>
        <iframe
          // `api=` empty on purpose: the OSD then asks for `/snapshot` rather than
          // `/api/snapshot`, which is the path this origin already forwards to the controller.
          src={`/osd/index.html?api=&room=${room}&arrange=1`}
          title="On-screen display"
          style={{
            width: WIDTH,
            height: HEIGHT,
            transform: `scale(${scale})`,
            visibility: scale > 0 ? "visible" : "hidden",
          }}
        />
      </div>
    </div>
  );
}

/** What a television is. Not a guess: the OSD is drawn in fixed pixels for this viewport. */
const WIDTH = 1280;
const HEIGHT = 720;
