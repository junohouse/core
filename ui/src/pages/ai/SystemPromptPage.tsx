import { useEffect, useMemo, useRef, useState } from "react";
import { Braces, Check, Clipboard, Code2, FileText, LoaderCircle, RotateCcw, Save, Search, ShieldCheck, SlidersHorizontal, Wrench } from "lucide-react";
import { toast } from "sonner";
import { api, type AiSystemDocument, type AiSystemField, type AiSystemTool, type Project } from "../../api";

type SystemTab = "active" | "template" | "fields" | "tools";
type ToolDraft = AiSystemTool & { parametersText: string };

const SYSTEM_TABS: { id: SystemTab; label: string; icon: typeof FileText }[] = [
  { id: "active", label: "Active Prompt", icon: FileText },
  { id: "template", label: "Template", icon: Code2 },
  { id: "fields", label: "Fields", icon: Braces },
  { id: "tools", label: "Tools", icon: Wrench },
];

export function SystemPromptPage({ project }: { project: Project }) {
  const [scope, setScope] = useState<"room" | "house">("room");
  const [room, setRoom] = useState(project.rooms[0]?.title ?? "");
  const [daypart, setDaypart] = useState("");
  const [person, setPerson] = useState("");
  const [tab, setTab] = useState<SystemTab>("active");
  const [system, setSystem] = useState<AiSystemDocument | null>(null);
  const [template, setTemplate] = useState("");
  const [tools, setTools] = useState<ToolDraft[]>([]);
  const [selectedTool, setSelectedTool] = useState("");
  const [toolSearch, setToolSearch] = useState("");
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const [dirty, setDirty] = useState(false);
  const [error, setError] = useState("");
  const dirtyRef = useRef(false);
  const requestRef = useRef(0);

  function setChanged() {
    dirtyRef.current = true;
    setDirty(true);
  }

  function adopt(next: AiSystemDocument, resetDraft: boolean) {
    setSystem(next);
    if (resetDraft) {
      setTemplate(next.template);
      const nextTools = next.tools.map((tool) => ({
        ...tool,
        parametersText: JSON.stringify(tool.parameters, null, 2),
      }));
      setTools(nextTools);
      setSelectedTool((current) => nextTools.some((tool) => tool.name === current)
        ? current : nextTools[0]?.name ?? "");
      dirtyRef.current = false;
      setDirty(false);
    }
  }

  async function load(resetDraft: boolean) {
    const request = ++requestRef.current;
    setLoading(true);
    setError("");
    try {
      const next = await api.aiSystem({
        scope,
        room: room || undefined,
        daypart: daypart || undefined,
        person: person.trim() || undefined,
      });
      if (next.error) throw new Error(next.error);
      if (request === requestRef.current) adopt(next, resetDraft);
    } catch (problem) {
      if (request === requestRef.current) setError(problem instanceof Error ? problem.message : String(problem));
    } finally {
      if (request === requestRef.current) setLoading(false);
    }
  }

  useEffect(() => { void load(!dirtyRef.current); }, [scope, room, daypart, person]);

  const rendered = useMemo(() => renderTemplate(template, system?.fields ?? []), [template, system?.fields]);
  const activePrompt = rendered.prompt;
  const enabledTools = tools.filter((tool) => tool.enabled).length;
  const selected = tools.find((tool) => tool.name === selectedTool) ?? null;
  const filteredTools = tools.filter((tool) => `${tool.name} ${tool.description}`.toLowerCase()
    .includes(toolSearch.trim().toLowerCase()));
  const headings = useMemo(() => template.split("\n")
    .map((line, index) => ({ line: index + 1, title: line.trim() }))
    .filter((line) => /^[A-Z][A-Z0-9 &/—-]{2,}$/.test(line.title)), [template]);

  function changeScope(next: "room" | "house") {
    if (next === scope) return;
    if (dirtyRef.current && !window.confirm("Discard unsaved AI configuration changes?")) return;
    dirtyRef.current = false;
    setDirty(false);
    setScope(next);
  }

  function updateTool(name: string, change: Partial<ToolDraft>) {
    setTools((current) => current.map((tool) => tool.name === name ? { ...tool, ...change } : tool));
    setChanged();
  }

  function resetTool(tool: ToolDraft) {
    updateTool(tool.name, {
      enabled: true,
      description: tool.default_description,
      parameters: tool.default_parameters,
      parametersText: JSON.stringify(tool.default_parameters, null, 2),
      customized: false,
    });
  }

  async function save() {
    if (!system || saving) return;
    if (rendered.error) return toast.error(rendered.error);
    let parsedTools: { name: string; enabled: boolean; description: string; parameters: Record<string, unknown> }[];
    try {
      parsedTools = tools.map((tool) => {
        const parameters = JSON.parse(tool.parametersText) as unknown;
        if (!parameters || Array.isArray(parameters) || typeof parameters !== "object") {
          throw new Error(`${tool.name}: parameters must be a JSON object`);
        }
        return { name: tool.name, enabled: tool.enabled, description: tool.description,
          parameters: parameters as Record<string, unknown> };
      });
    } catch (problem) {
      return toast.error(problem instanceof Error ? problem.message : String(problem));
    }
    setSaving(true);
    try {
      const result = await api.saveAiSystem({ scope, template, tools: parsedTools });
      if (result.error) throw new Error(result.error);
      dirtyRef.current = false;
      setDirty(false);
      await load(true);
      toast.success("Active AI system configuration updated");
    } catch (problem) {
      toast.error(problem instanceof Error ? problem.message : String(problem));
    } finally {
      setSaving(false);
    }
  }

  async function resetAll() {
    if (!window.confirm("Restore both prompt templates and every tool definition to Core defaults?")) return;
    setSaving(true);
    try {
      const result = await api.saveAiSystem({ scope, template: "", tools: [], reset_all: true });
      if (result.error) throw new Error(result.error);
      dirtyRef.current = false;
      setDirty(false);
      await load(true);
      toast.success("Restored the complete AI system configuration");
    } catch (problem) {
      toast.error(problem instanceof Error ? problem.message : String(problem));
    } finally {
      setSaving(false);
    }
  }

  return <div className="ai-system-page">
    <header className="ai-system-head">
      <div><span className="ai-system-eyebrow"><ShieldCheck size={13} /> Runtime configuration</span>
        <h1>System Prompt</h1>
        <p>The exact model instructions, live fields, and callable Core tool surface.</p></div>
      <div className="ai-system-actions">
        <button className="act quiet" disabled={saving || loading} onClick={() => void resetAll()}><RotateCcw size={14} /> Reset all</button>
        <button className="act primary" disabled={!dirty || saving || Boolean(rendered.error)} onClick={() => void save()}>
          {saving ? <LoaderCircle className="spin-icon" size={14} /> : <Save size={14} />}
          {saving ? "Saving" : dirty ? "Save changes" : "Saved"}
        </button>
      </div>
    </header>

    <section className="ai-system-context" aria-label="Prompt preview context">
      <div className="ai-system-scope">
        <button className={scope === "room" ? "on" : ""} onClick={() => changeScope("room")}><b>Room model</b><small>Local, detailed procedure</small></button>
        <button className={scope === "house" ? "on" : ""} onClick={() => changeScope("house")}><b>Whole-house model</b><small>Broad reasoning context</small></button>
      </div>
      <label>Microphone room<select value={room} onChange={(event) => setRoom(event.target.value)}>
        {project.rooms.map((candidate) => <option key={candidate.id}>{candidate.title}</option>)}
      </select></label>
      <label>Daypart<select value={daypart} onChange={(event) => setDaypart(event.target.value)}>
        <option value="">Current / automatic</option><option value="morning">Morning</option>
        <option value="afternoon">Afternoon</option><option value="evening">Evening</option><option value="night">Night</option>
      </select></label>
      <label>Recognized speaker<input value={person} placeholder="Unrecognized" onChange={(event) => setPerson(event.target.value)} /></label>
      <div className="ai-system-metrics">
        <span><b>{activePrompt.length.toLocaleString()}</b> characters</span>
        <span><b>≈{Math.ceil(activePrompt.length / 4).toLocaleString()}</b> tokens</span>
        <span><b>{enabledTools}/{tools.length}</b> tools</span>
      </div>
    </section>

    <nav className="ai-system-tabs" aria-label="System prompt configuration">
      {SYSTEM_TABS.map(({ id, label, icon: Icon }) => <button key={id} className={tab === id ? "on" : ""} onClick={() => setTab(id)}>
        <Icon size={14} />{label}{id === "tools" && <i>{enabledTools}</i>}
      </button>)}
      <span>{dirty ? "Unsaved changes" : system?.customized || tools.some((tool) => tool.customized) ? "Customized" : "Core defaults"}</span>
    </nav>

    <main className="ai-system-workspace">
      {loading && !system ? <div className="ai-system-empty"><LoaderCircle className="spin-icon" size={22} /> Loading active configuration</div>
        : error ? <div className="ai-system-empty error">{error}<button className="act" onClick={() => void load(true)}>Try again</button></div>
        : tab === "active" ? <ActivePrompt prompt={activePrompt} error={rendered.error} fields={system?.fields ?? []} headings={headings} />
        : tab === "template" ? <TemplateEditor value={template} defaultValue={system?.default_template ?? ""}
          headings={headings} error={rendered.error} onChange={(value) => { setTemplate(value); setChanged(); }} />
        : tab === "fields" ? <FieldsView fields={system?.fields ?? []} template={template} />
        : <ToolsEditor tools={filteredTools} selected={selected} search={toolSearch}
          onSearch={setToolSearch} onSelect={setSelectedTool} onChange={updateTool} onReset={resetTool} />}
    </main>
  </div>;
}

function ActivePrompt({ prompt, error, fields, headings }: {
  prompt: string; error: string; fields: AiSystemField[]; headings: { line: number; title: string }[];
}) {
  return <div className="ai-system-active-layout">
    <section className="ai-system-document">
      <div className="ai-system-panel-head"><div><b>Rendered system message</b><span>Exact preview after resolving the selected context.</span></div>
        <button className="act quiet" disabled={Boolean(error)} onClick={() => void copy(prompt)}><Clipboard size={13} /> Copy</button></div>
      {error ? <p className="ai-system-inline-error">{error}</p> : <pre>{prompt}</pre>}
    </section>
    <aside className="ai-system-overview">
      <div><b>Runtime contract</b><p>The AI receives this system message plus the enabled tool definitions. Tool execution and validation remain owned by Core.</p></div>
      <div><b>Resolved fields</b>{fields.map((field) => <span key={field.name}><code>{`{{${field.name}}}`}</code><small>{field.value ? `${field.value.length.toLocaleString()} chars` : "empty"}</small></span>)}</div>
      <div><b>Behavior outline</b>{headings.length ? headings.map((heading) => <span key={`${heading.line}-${heading.title}`}>{heading.title}<small>line {heading.line}</small></span>) : <p>No uppercase behavior headings found.</p>}</div>
    </aside>
  </div>;
}

function TemplateEditor({ value, defaultValue, headings, error, onChange }: {
  value: string; defaultValue: string; headings: { line: number; title: string }[];
  error: string; onChange: (value: string) => void;
}) {
  return <div className="ai-system-template-layout">
    <section className="ai-system-editor-panel">
      <div className="ai-system-panel-head"><div><b>Prompt template</b><span>Plain text with double-brace runtime fields.</span></div>
        <button className="act quiet" disabled={value === defaultValue} onClick={() => onChange(defaultValue)}><RotateCcw size={13} /> Reset this template</button></div>
      {error && <p className="ai-system-inline-error">{error}</p>}
      <textarea spellCheck={false} value={value} onChange={(event) => onChange(event.target.value)} aria-label="System prompt template" />
    </section>
    <aside className="ai-system-outline">
      <b>Expected behavior</b><p>These headings are inferred from the template so the overview stays useful even after a full rewrite.</p>
      {headings.map((heading) => <button key={`${heading.line}-${heading.title}`} onClick={() => focusTemplateLine(heading.line)}><span>{heading.title}</span><small>Line {heading.line}</small></button>)}
      <div className="ai-system-template-note"><SlidersHorizontal size={14} /><span><b>Dynamic state stays live</b><small>Keep <code>{"{{runtime_context}}"}</code> unless you intentionally replace it with individual fields.</small></span></div>
    </aside>
  </div>;
}

function FieldsView({ fields, template }: { fields: AiSystemField[]; template: string }) {
  return <div className="ai-system-fields">
    <div className="ai-system-intro"><b>Runtime fields</b><span>Fields are resolved for the preview context above. Empty values are valid and remain empty at runtime.</span></div>
    <div className="ai-system-field-grid">{fields.map((field) => {
      const token = `{{${field.name}}}`;
      const used = template.includes(token);
      return <article key={field.name} className={used ? "used" : ""}>
        <header><code>{token}</code><span>{used ? <><Check size={11} /> Used</> : "Available"}</span></header>
        <p>{field.description}</p><small>{field.source}</small>
        <pre>{field.value || "Empty in this context"}</pre>
        <button className="act quiet" onClick={() => void copy(token)}><Clipboard size={12} /> Copy field</button>
      </article>;
    })}</div>
  </div>;
}

function ToolsEditor({ tools, selected, search, onSearch, onSelect, onChange, onReset }: {
  tools: ToolDraft[]; selected: ToolDraft | null; search: string; onSearch: (value: string) => void;
  onSelect: (name: string) => void; onChange: (name: string, change: Partial<ToolDraft>) => void;
  onReset: (tool: ToolDraft) => void;
}) {
  return <div className="ai-system-tools-layout">
    <aside className="ai-system-tool-list">
      <label><Search size={14} /><input value={search} placeholder="Find a tool" onChange={(event) => onSearch(event.target.value)} /></label>
      <div>{tools.map((tool) => <button key={tool.name} className={`${selected?.name === tool.name ? "on" : ""}${tool.enabled ? "" : " disabled"}`} onClick={() => onSelect(tool.name)}>
        <span><b>{tool.name}</b><small>{tool.mode} · {tool.customized ? "custom" : "default"}</small></span><i>{tool.enabled ? "On" : "Off"}</i>
      </button>)}</div>
    </aside>
    {selected ? <section className="ai-system-tool-editor">
      <div className="ai-system-panel-head"><div><span className={`ai-system-tool-mode ${selected.mode}`}>{selected.mode}</span><b>{selected.name}</b></div>
        <button className="act quiet" disabled={!selected.customized && selected.enabled} onClick={() => onReset(selected)}><RotateCcw size={13} /> Reset tool</button></div>
      <label className="ai-system-tool-toggle"><input type="checkbox" checked={selected.enabled}
        onChange={(event) => onChange(selected.name, { enabled: event.target.checked, customized: true })} />
        <span><b>Expose this tool to the model</b><small>Disabling it removes the definition from every AI tier; Core’s implementation remains intact.</small></span></label>
      <label>Model-facing description<textarea rows={6} value={selected.description}
        onChange={(event) => onChange(selected.name, { description: event.target.value, customized: true })} /></label>
      <label className="ai-system-schema-label"><span><b>Parameter schema</b><small>JSON Schema · the execution contract stays fixed in Core</small></span>
        <textarea spellCheck={false} value={selected.parametersText}
          onChange={(event) => onChange(selected.name, { parametersText: event.target.value, customized: true })} /></label>
    </section> : <div className="ai-system-empty">No tools match this search.</div>}
  </div>;
}

function renderTemplate(template: string, fields: AiSystemField[]) {
  let prompt = template;
  for (const field of fields) prompt = prompt.replaceAll(`{{${field.name}}}`, field.value);
  let error = "";
  if (!template.trim()) error = "The prompt template cannot be empty";
  else if (template.length > 250_000) error = "The prompt template cannot exceed 250,000 characters";
  else if (prompt.includes("{{")) {
    const tail = prompt.slice(prompt.indexOf("{{") + 2);
    const end = tail.indexOf("}}");
    const name = end >= 0 ? tail.slice(0, end).trim() || "unclosed field" : "unclosed field";
    error = `Unknown prompt field {{${name}}}`;
  }
  return { prompt, error };
}

async function copy(value: string) {
  try {
    await navigator.clipboard.writeText(value);
    toast.success("Copied");
  } catch {
    toast.error("Could not copy to the clipboard");
  }
}

function focusTemplateLine(line: number) {
  const editor = document.querySelector<HTMLTextAreaElement>('textarea[aria-label="System prompt template"]');
  if (!editor) return;
  const starts = editor.value.split("\n").slice(0, Math.max(0, line - 1));
  const position = starts.reduce((total, value) => total + value.length + 1, 0);
  editor.focus();
  editor.setSelectionRange(position, position);
}

