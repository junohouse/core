import type { Project } from "../../api";
import { SubNav } from "../../components/Tabs";
import { CommandTesterPage } from "../commands/CommandTesterPage";
import { AiTestsPage } from "../ai-tests/AiTestsPage";
import { MemoryPage } from "../memory/MemoryPage";
import { AI_CONFIGURATION_PAGES, type AiConfigurationView } from "./model";
import { ApiKeySubmit } from "./ApiKeySubmit";
import { SystemPromptPage } from "./SystemPromptPage";

export type { AiConfigurationView } from "./model";

export function AiConfigurationPage({
  project,
  refresh,
  page,
  setPage,
}: {
  project: Project;
  refresh: () => void;
  page: AiConfigurationView;
  setPage: (page: AiConfigurationView) => void;
}) {
  return <section className="subpage">
    <SubNav title="AI Configuration"
      detail="Inspect commands, validate behavior, and manage durable knowledge."
      tabs={AI_CONFIGURATION_PAGES} value={page} onChange={setPage}>
      <ApiKeySubmit />
    </SubNav>
    <div className="subpage-body">
      {page === "system"
        ? <SystemPromptPage project={project} />
        : page === "commands"
        ? <CommandTesterPage project={project} refresh={refresh} onOpenTests={() => setPage("tests")} />
        : page === "tests"
        ? <AiTestsPage project={project} refresh={refresh} />
        : <MemoryPage project={project} refresh={refresh} />}
    </div>
  </section>;
}
