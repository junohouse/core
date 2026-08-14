import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import App from "./App";

// Base first — everything else overrides it. Each of the rest belongs to one part of the app,
// named the same way its components are.
import "./styles/base.css";
import "./styles/dialogs.css";
import "./styles/design.css";
import "./styles/graph.css";
import "./styles/rules.css";
import "./styles/controls.css";
import "./styles/world.css";
import "./styles/logs.css";
import "./styles/commands.css";
import "./styles/plan.css";
import "./styles/settings.css";
import "./styles/memory.css";
import "./styles/people.css";
import "./styles/network.css";
import "./styles/ai-tests.css";
import "./styles/ai-configuration.css";
import "./styles/scenes.css";

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <App />
  </StrictMode>,
);
