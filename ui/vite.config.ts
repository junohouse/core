import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

// The configurator is served by core in production, so it is built to a flat `dist` that
// core embeds. In development it proxies to a running controller instead.
export default defineConfig({
  // Core serves the configurator under /ui, so assets must be requested from there too —
  // otherwise index.html asks for /assets/… and gets the API's 404 JSON instead.
  base: "/ui/",
  plugins: [react()],
  build: { outDir: "dist", emptyOutDir: true },
  server: {
    port: 5173,
    proxy: Object.fromEntries(
      ["/project", "/snapshot", "/call", "/drivers", "/rooms", "/room", "/automation",
       "/simulate", "/dev", "/health"]
        // JUNO_CORE points the dev UI at a controller somewhere else — another port while
        // one is already running, or a real box on the LAN.
        .map((p) => [p, {
          target: process.env.JUNO_CORE ?? "http://127.0.0.1:7420", changeOrigin: true,
        }]),
    ),
  },
});
