import { readFileSync, statSync } from "node:fs";
import { join, resolve } from "node:path";
import { defineConfig, type Plugin } from "vite";
import react from "@vitejs/plugin-react";

/**
 * The on-screen display, served here the way `juno-ui` serves it in production.
 *
 * The Navigator pane frames the OSD so a room's launcher can be arranged in front of the screen
 * it will appear on, and the frame asks for `/osd/…`. In a container that is a directory
 * `juno-ui` has; in development this stands in for it, out of the sibling checkout's build.
 *
 * Its *build*, not its dev server. A dev server cannot be proxied under a path — vite injects
 * its client and module graph at root-absolute URLs, so `/osd/index.html` comes back asking this
 * server for `/src/main.tsx` and gets the configurator's. Serving the bundle is also what
 * production does, so the pane is the same thing in both places. `npm run dev` runs
 * `fetch-osd.sh` first; run it again by hand to pick up a change to the OSD.
 */
function osd(): Plugin {
  // Inside this repo, never beside it: `fetch-osd.sh` clones the OSD into `build/` and builds
  // it there, and the container does the same thing into its image. Resolved against this
  // server's own directory, which is `core/ui`.
  const root = resolve(process.env.JUNO_OSD ?? "../build/osd/dist");
  const types: Record<string, string> = {
    html: "text/html", js: "text/javascript", css: "text/css", svg: "image/svg+xml",
    json: "application/json", png: "image/png", woff2: "font/woff2",
  };
  return {
    name: "juno-osd",
    configureServer(server) {
      server.middlewares.use("/osd", (request, response, next) => {
        // Only ever inside the build directory, whatever the URL says.
        const asked = decodeURIComponent((request.url ?? "/").split("?")[0]);
        const file = resolve(join(root, asked));
        const path = file.startsWith(root) && statSync(file, { throwIfNoEntry: false })?.isFile()
          ? file
          : join(root, "index.html");
        try {
          const body = readFileSync(path);
          response.setHeader("content-type", types[path.split(".").pop() ?? ""] ?? "text/plain");
          response.end(body);
        } catch {
          next();
        }
      });
    },
  };
}

// Built to a flat `dist` that the `juno-ui` binary serves in production. In development this
// dev server takes its place and proxies to a running controller itself.
export default defineConfig({
  // Served under /ui, so assets must be requested from there too — otherwise index.html asks
  // for /assets/… and gets whatever answers at the root instead.
  base: "/ui/",
  plugins: [react(), osd()],
  build: {
    outDir: "dist",
    emptyOutDir: true,
    // Every tab is its own chunk (see `App.tsx`), so the only thing left over the default
    // 500kB is Monaco, at 2.6MB. It is already behind a dynamic import and is fetched the
    // first time somebody opens a rule as text — never on the way to the first panel — and
    // there is nothing to split off it: the barrel is already bypassed for the editor core
    // and one language. The limit sits just above it so a chunk that grows past Monaco is
    // still a warning, rather than the warning being switched off.
    chunkSizeWarningLimit: 2_700,
  },
  server: {
    port: 5173,
    proxy: Object.fromEntries(
      // Every prefix `api.ts` calls. A missing one is not a build error — it is a 404 in a
      // panel that works in the container, which is how Discovery and the setup wizard came
      // to be untestable in dev without anyone noticing.
      ["/project", "/snapshot", "/call", "/drivers", "/rooms", "/room", "/automation",
       "/automations", "/simulate", "/dev", "/health", "/discover", "/catalog", "/setup",
       "/adapter", "/adapters", "/device", "/group", "/scene", "/position", "/suggestions",
       "/export", "/import", "/job", "/artwork", "/apps", "/connections", "/floorplan",
       "/world-model", "/house-settings", "/testing-mode", "/geocode", "/events", "/logs",
       "/log-levels", "/history",
       "/memory", "/memories", "/notifications",
       // The People page: the household, its credentials, and the phones paired to it.
       // `/access-codes` was missing until the page was split into tabs and somebody looked
       // at Security in dev — exactly the 404-that-works-in-the-container above.
       "/people", "/access-codes", "/peers", "/pair",
       // The Network panel. `netmon` and `sysmon` answer through core, so these are ordinary
       // controller paths — but a prefix missing from this list is a 404 in a panel that works
       // perfectly in the container, which is exactly what the note above is about.
       "/agents", "/inventory", "/system", "/terminal"]
        // JUNO_CORE points the dev UI at a controller somewhere else — another port while
        // one is already running, or a real box on the LAN.
        // `ws` on every entry rather than just `/terminal`: it costs nothing on a prefix that
        // never upgrades, and a websocket route added later would otherwise fail here with a
        // handshake that looks like the controller refusing.
        .map((p) => [p, {
          target: process.env.JUNO_CORE ?? "http://127.0.0.1:7420", changeOrigin: true, ws: true,
        }]),
    ),
  },
});
