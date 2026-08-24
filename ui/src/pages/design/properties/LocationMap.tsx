import { useEffect, useRef, useState } from "react";
import * as maplibregl from "maplibre-gl";
import "maplibre-gl/dist/maplibre-gl.css";

/** Where the house is, on a map.
 *
 *  CARTO's Dark Matter basemap: free, **no API key** — nothing to provision or rotate on a
 *  controller — and dark enough to sit in this UI without being the brightest thing on screen.
 *  Raster rather than CARTO's vector style, which loads and then has every tile request blocked
 *  by CORS; the failure is silent and leaves a black rectangle. Same style object as the
 *  portal's `SiteMap`, for the same reasons.
 *
 *  This module is the only thing that pulls in maplibre-gl (≈800kB with its CSS), so it is
 *  imported lazily by `ProjectProperties` and fetched the first time somebody opens Location
 *  with coordinates set — never on the way to the first panel. */
const DARK: maplibregl.StyleSpecification = {
  version: 8,
  sources: {
    carto: {
      type: "raster",
      tiles: ["a", "b", "c", "d"].map(
        (host) => `https://${host}.basemaps.cartocdn.com/dark_all/{z}/{x}/{y}{ratio}.png`,
      ),
      tileSize: 256,
      attribution:
        '© <a href="https://carto.com/attributions">CARTO</a>, © <a href="https://www.openstreetmap.org/copyright">OpenStreetMap</a> contributors',
    },
  },
  layers: [{ id: "carto", type: "raster", source: "carto" }],
};

export default function LocationMap({ latitude, longitude, onMove }: {
  latitude: number; longitude: number;
  /** Dropped where the pin was let go of. Saved by the panel, the same way a typed
   *  coordinate is — the map has no opinion about what happens next. */
  onMove: (latitude: number, longitude: number) => void;
}) {
  const container = useRef<HTMLDivElement>(null);
  const map = useRef<maplibregl.Map | null>(null);
  const marker = useRef<maplibregl.Marker | null>(null);
  const [offline, setOffline] = useState(false);
  // The handler is a fresh closure on every render of a panel that re-renders on each
  // keystroke; the marker is built once. A ref keeps the listener pointing at the current
  // `onMove` without tearing the marker down and losing a drag in progress.
  const moved = useRef(onMove);
  moved.current = onMove;

  // Built once: a map rebuilt on every render loses the pan and zoom, and the panel re-renders
  // on every keystroke in the rows above it.
  useEffect(() => {
    if (!container.current || map.current) return;
    const live = new maplibregl.Map({
      container: container.current,
      style: DARK,
      center: [longitude, latitude],
      zoom: 16,
      attributionControl: { compact: true },
    });
    map.current = live;
    live.addControl(new maplibregl.NavigationControl({ showCompass: false }), "top-right");
    // MapLibre swallows tile and style failures — the map just stays black, which on a
    // controller with no route to the internet reads as "these coordinates are wrong".
    live.on("error", (event) => { console.error("map:", event.error ?? event); setOffline(true); });
    // MapLibre measures its container once, at construction, and the panel has not been laid
    // out yet at that point. Without this the canvas keeps whatever width it found first.
    const watch = new ResizeObserver(() => live.resize());
    watch.observe(container.current);
    return () => {
      watch.disconnect();
      live.remove();
      map.current = null;
      marker.current = null;
    };
    // Coordinates are the *initial* view here; the effect below follows them after that.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    const live = map.current;
    if (!live) return;
    const at: [number, number] = [longitude, latitude];
    if (marker.current) marker.current.setLngLat(at);
    else {
      const pin = new maplibregl.Marker({ color: "#6ea8ff", draggable: true })
        .setLngLat(at)
        .addTo(live);
      // On drop, not on every frame of the drag: `/house-settings` writes the whole document,
      // and a hundred of those on the way across a street is a hundred project events.
      pin.on("dragend", () => {
        const to = pin.getLngLat();
        moved.current(to.lat, to.lng);
      });
      marker.current = pin;
    }
    live.easeTo({ center: at, duration: 500 });
  }, [latitude, longitude]);

  return (
    <div className="location-map">
      <div ref={container} />
      {offline && <p>Map tiles could not be loaded — this controller may have no internet route.</p>}
    </div>
  );
}
