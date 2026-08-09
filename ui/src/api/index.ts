/** The controller, as this app sees it: `api` for the calls, everything else for the shapes
 *  they answer with. Import from here — `import { api, type Device } from "../api"` — so a
 *  file never has to know which half a name lives in. */
export * from "./types";
export { api } from "./client";
