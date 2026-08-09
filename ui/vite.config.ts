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
      // `juno-ui` forwards anything it does not serve itself, so this list only has to keep up
      // in development. `/device` covers `/device/event` — reporting a press by hand — along
      // with rename, remove and the property writes the tree has always made.
      ["/project", "/snapshot", "/call", "/drivers", "/rooms", "/room", "/automation",
       "/device", "/simulate", "/dev", "/health"]
        // JUNO_CORE points the dev UI at a controller somewhere else — another port while
        // one is already running, or a real box on the LAN.
        .map((p) => [p, {
          target: process.env.JUNO_CORE ?? "http://127.0.0.1:7420", changeOrigin: true,
        }]),
    ),
  },
});
