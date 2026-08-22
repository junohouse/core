import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

// Built to a flat `dist` that the `juno-ui` binary serves in production. In development this
// dev server takes its place and proxies to a running controller itself.
export default defineConfig({
  // Served under /ui, so assets must be requested from there too — otherwise index.html asks
  // for /assets/… and gets whatever answers at the root instead.
  base: "/ui/",
  plugins: [react()],
  build: { outDir: "dist", emptyOutDir: true },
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
       "/memory", "/memories", "/people", "/notifications",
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
