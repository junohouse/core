export const AI_CONFIGURATION_PAGES = [
  { id: "system", label: "System Prompt" },
  { id: "commands", label: "Command Tester" },
  { id: "tests", label: "AI Tests" },
  { id: "memory", label: "Memory" },
] as const;

export type AiConfigurationView = typeof AI_CONFIGURATION_PAGES[number]["id"];
