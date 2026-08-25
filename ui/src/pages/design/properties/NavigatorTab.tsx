import { useCallback, useEffect, useRef, useState } from "react";
import { toast } from "sonner";

/**
 * The room, on the screen it will actually appear on.
 *
 * The whole pane is the on-screen display and nothing else — no heading, no instructions, no
 * controls down the side. A room screen is a launcher, and arranging one is a thing you do *to a
 * picture of it*: every control this pane could grow would be a second way to say something the
 * grid already says better, sitting between an installer and the only thing worth looking at.
 *
 * It is the real screen, not a drawing of one. `juno-ui` serves the on-screen display's own build
 * beside the configurator, and this frames it with `arrange=1` on the URL — the same bundle a Pi
 * runs, reading the same house through the same relative paths. Clicking Netflix in here starts
 * Netflix; dragging a tile onto another moves it, and the room remembers. A second implementation
 * of the same grid, drawn here in the configurator's own idiom, would disagree with the
 * television the first time either changed — and the one that matters is the one nobody building
 * it is looking at.
 *
 * # Why the frame is the height of the page rather than the height of a television
 *
 * A 1280×720 frame around a page taller than 720 is a page that scrolls *inside* the frame, and
 * two things go wrong with that. The whole navigator is never visible at once, which is the one
 * thing this pane exists for. And the OSD paints its surface on `body` — deliberately, so a Pi 3
 * composites one layer instead of two — so scrolling a viewport shorter than the document walks
 * off the bottom of the painted area and the background falls away underneath.
 *
 * So the frame is 1280 wide and as tall as the document inside it, measured from the document
 * itself and re-measured when it changes. Nothing scrolls inside it; the pane scrolls, if
 * anything has to.
 */
export function NavigatorTab({ room }: { room: number }) {
  const pane = useRef<HTMLDivElement>(null);
  const frame = useRef<HTMLIFrameElement>(null);
  const [box, setBox] = useState({ w: 0, h: 0 });
  const [full, setFull] = useState(false);
  const [height, setHeight] = useState(HEIGHT);

  const fit = useCallback(() => {
    const at = pane.current;
    if (!at) return;
    setBox({ w: at.clientWidth, h: at.clientHeight });
    setFull(document.fullscreenElement === at);
  }, []);

  useEffect(() => {
    const at = pane.current;
    if (!at) return;
    fit();
    const watch = new ResizeObserver(fit);
    watch.observe(at);
    // Full screen is a state change as much as a size change, and the two do not arrive
    // together: the pane resizes, the observer fires, and `document.fullscreenElement` is read
    // one render too late. Without this the full-screen frame was the properties column's
    // thumbnail with a screen's worth of black around it.
    document.addEventListener("fullscreenchange", fit);
    return () => {
      watch.disconnect();
      document.removeEventListener("fullscreenchange", fit);
    };
  }, [fit]);

  // In the column: fit the width, and let the pane scroll a navigator taller than a television.
  // Fitting both there would hold a two-row room whole at a scale nothing in it could be read
  // at. Full screen has the room to fit both, and fitting both is the whole reason to ask for
  // it — the point is to see the screen, not a wide crop of it.
  const scale = full && height > 0
    ? Math.min(box.w / WIDTH, box.h / height)
    : box.w / WIDTH;

  /**
   * Follow the page inside: it grows a row when a room gains an app, and a card when something
   * starts playing. Same origin, so this is a read rather than a message.
   *
   * `body`, not `documentElement`. The root element's box *is* the viewport — the one thing
   * being set — so observing it only ever reports the height just written.
   *
   * And not until the frame is showing the OSD. A fresh iframe has a perfectly good
   * `contentDocument` that is `about:blank`, whose body is nothing at all; binding to that gets
   * an observer on a document that is about to be thrown away, watching a box that will never
   * change again. `load` is not enough on its own either — a same-origin document out of the
   * disk cache can be there before this effect runs, and then the event never comes. So: try
   * now, try on `load`, and keep trying until the document is the one that was asked for.
   */
  useEffect(() => {
    // Back to a television's worth before measuring the new room: the OSD's own surface fills
    // whatever viewport it is given, so a frame left tall by the last room never shrinks on its
    // own — it just paints more background under nothing.
    setHeight(HEIGHT);

    let seen: ResizeObserver | undefined;
    const bind = () => {
      if (seen) return true;
      const doc = frame.current?.contentDocument;
      if (!doc?.body || doc.URL === "about:blank") return false;
      const tall = () => setHeight(Math.max(HEIGHT, doc.body.scrollHeight));
      tall();
      seen = new ResizeObserver(tall);
      seen.observe(doc.body);
      return true;
    };

    const el = frame.current;
    const waiting = bind() ? undefined : setInterval(() => bind() && clearInterval(waiting), 100);
    el?.addEventListener("load", bind);
    return () => {
      clearInterval(waiting);
      seen?.disconnect();
      el?.removeEventListener("load", bind);
    };
  }, [room]);

  return (
    <div ref={pane} className="osd-pane">
      <div className="osd-frame" style={{ width: WIDTH * scale, height: height * scale }}>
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
          ref={frame}
          // `api=` empty on purpose: the OSD then asks for `/snapshot` rather than
          // `/api/snapshot`, which is the path this origin already forwards to the controller.
          src={`/osd/index.html?api=&room=${room}&arrange=1`}
          title="On-screen display"
          // The frame is the height of its document, so there is never anything to scroll in
          // here — and a scrollbar appearing over the room would be chrome this pane does not
          // otherwise have.
          scrolling="no"
          style={{
            width: WIDTH,
            height,
            transform: `scale(${scale})`,
            visibility: scale > 0 ? "visible" : "hidden",
          }}
        />
      </div>
    </div>
  );
}

/** What a television is, and the least the frame is ever drawn at. The page inside is often
 *  taller — a room with two rows of tiles is — and the frame follows it. */
const WIDTH = 1280;
const HEIGHT = 720;
