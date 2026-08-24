import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

// Built to a flat `dist` that the `juno-ui` binary serves in production. In development this
// dev server takes its place and proxies to a running controller itself.
export default defineConfig({
  // Served under /ui, so assets must be requested from there too — otherwise index.html asks
  // for /assets/… and gets whatever answers at the root instead.
  base: "/ui/",
  plugins: [react()],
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
       "/log-levels",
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
