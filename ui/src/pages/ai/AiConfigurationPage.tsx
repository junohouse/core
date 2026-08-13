import type { Project } from "../../api";
import { CommandTesterPage } from "../commands/CommandTesterPage";
import { AiTestsPage } from "../ai-tests/AiTestsPage";
import { MemoryPage } from "../memory/MemoryPage";
import { AI_CONFIGURATION_PAGES, type AiConfigurationView } from "./model";

export type { AiConfigurationView } from "./model";

export function AiConfigurationPage({
  project,
  refresh,
  page,
  setPage,
  enterTesting,
}: {
  project: Project;
  refresh: () => void;
  page: AiConfigurationView;
  setPage: (page: AiConfigurationView) => void;
  enterTesting: () => Promise<void>;
}) {
  return <section className="ai-configuration">
    <nav className="ai-configuration-nav" aria-label="AI configuration pages">
      <div className="ai-configuration-title">
        <b>AI Configuration</b>
        <span>Inspect commands, validate behavior, and manage durable knowledge.</span>
      </div>
      <div className="ai-configuration-pages">
        {AI_CONFIGURATION_PAGES.map((item) => <button
          key={item.id}
          className={page === item.id ? "on" : ""}
          aria-current={page === item.id ? "page" : undefined}
          onClick={() => setPage(item.id)}
        >{item.label}</button>)}
      </div>
    </nav>
    <div className="ai-configuration-content">
      {page === "commands"
        ? <CommandTesterPage project={project} refresh={refresh} />
        : page === "tests"
        ? <AiTestsPage project={project} refresh={refresh} enterTesting={enterTesting} />
        : <MemoryPage project={project} refresh={refresh} />}
    </div>
  </section>;
}
