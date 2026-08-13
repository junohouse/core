import type { SpatialPreview } from "../api";
import type { Doc } from "./doc";

export const WORLD_SIMULATION_EVENT = "juno:world-simulation";
export type WorldSimulationRequest = { doc: Doc; preview: SpatialPreview };

/** Open the world model on the exact no-change trace Core produced for this draft. */
export function animateAutomation(doc: Doc, preview: SpatialPreview) {
  window.dispatchEvent(new CustomEvent<WorldSimulationRequest>(WORLD_SIMULATION_EVENT, {
    detail: { doc, preview },
  }));
}
