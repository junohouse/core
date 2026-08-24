import { useEffect, useMemo, useState } from "react";
import { toast } from "sonner";
import { api, type Project, type WorkingMemory, type MemorySubject } from "../../api";
import { useDialog } from "../../components/Dialogs";

type Draft = {
  id: number; scope: "household" | "person"; person: string; subject: string;
  kind: "fact" | "preference"; key: string; summary: string; value: string;
  applies: string; source: "explicit" | "inferred" | "manual";
};

const subjectKey = (subject: MemorySubject) =>
  subject.kind === "house" ? "house" : `${subject.kind}:${subject.id}`;

const parseSubject = (subject: string): MemorySubject => {
  if (subject === "house") return { kind: "house" };
  const [kind, id] = subject.split(":", 2);
  if (kind === "person") return { kind: "person", id };
  return { kind: kind as "room" | "device" | "scene", id: Number(id) };
};

const toDraft = (memory?: WorkingMemory): Draft => ({
  id: memory?.id ?? 0,
  scope: memory?.scope ?? "household",
  person: memory?.person ?? "",
  subject: memory ? subjectKey(memory.subject) : "house",
  kind: memory?.kind ?? "preference",
  key: memory?.key ?? "",
  summary: memory?.summary ?? "",
  value: JSON.stringify(memory?.value ?? "", null, 2),
  applies: JSON.stringify(memory?.applies_to ?? [], null, 2),
  source: memory?.source ?? "manual",
});

const when = (at: number) => new Date(at * 1_000).toLocaleString();

export function MemoryPage({ project, refresh }: { project: Project; refresh: () => void }) {
  const dialog = useDialog();
  const [memories, setMemories] = useState<WorkingMemory[]>([]);
  const [draft, setDraft] = useState<Draft | null>(null);
  const [query, setQuery] = useState("");
  const [scope, setScope] = useState("all");
  const [person, setPerson] = useState("all");
  const [subject, setSubject] = useState("all");
  const [kind, setKind] = useState("all");
  const [source, setSource] = useState("all");
  const [busy, setBusy] = useState(false);

  const load = async () => {
    const result = await api.memories();
    setMemories(result.memories);
  };
  useEffect(() => { void load().catch((error) => toast.error(String(error))); }, []);

  const subjects = useMemo(() => [
    { value: "house", label: project.house.name || "House" },
    ...project.rooms.map((room) => ({ value: `room:${room.id}`, label: `Room · ${room.title}` })),
    ...project.devices.map((device) => ({ value: `device:${device.id}`, label: `Device · ${device.name}` })),
    ...project.scenes.map((scene) => ({ value: `scene:${scene.id}`, label: `Scene · ${scene.title}` })),
  ], [project]);
  const subjectLabel = (memory: WorkingMemory) => {
    const found = subjects.find((item) => item.value === subjectKey(memory.subject));
    return found?.label ?? (memory.subject.kind === "person" ? `Person · ${memory.subject.id}` : subjectKey(memory.subject));
  };
  const people = [...new Set(memories.map((memory) => memory.person).filter((name): name is string => !!name))]
    .sort((a, b) => a.localeCompare(b));
  const subjectFilters = [...subjects];
  for (const memory of memories) {
    if (memory.subject.kind !== "person") continue;
    const value = subjectKey(memory.subject);
    if (!subjectFilters.some((item) => item.value === value)) {
      subjectFilters.push({ value, label: `Person · ${memory.subject.id}` });
    }
  }
  const shown = memories.filter((memory) => {
    const text = `${memory.summary} ${memory.key} ${subjectLabel(memory)} ${memory.person ?? ""}`.toLowerCase();
    return (!query || text.includes(query.toLowerCase()))
      && (scope === "all" || memory.scope === scope)
      && (person === "all" || memory.person === person)
      && (subject === "all" || subjectKey(memory.subject) === subject)
      && (kind === "all" || memory.kind === kind)
      && (source === "all" || memory.source === source);
  });

  const save = async () => {
    if (!draft) return;
    let value: unknown;
    let applies: WorkingMemory["applies_to"];
    try {
      value = JSON.parse(draft.value);
      applies = JSON.parse(draft.applies);
      if (!Array.isArray(applies)) throw new Error("Applicability must be a JSON list");
    } catch (error) {
      toast.error(String(error)); return;
    }
    setBusy(true);
    try {
      const result = await api.saveMemory({
        id: draft.id, scope: draft.scope, person: draft.scope === "person" ? draft.person : undefined,
        subject: parseSubject(draft.subject), kind: draft.kind, key: draft.key, value,
        summary: draft.summary, applies_to: applies, source: draft.source,
      });
      if (result.error) throw new Error(result.error);
      setDraft(null); await load(); refresh();
    } catch (error) { toast.error(String(error)); }
    finally { setBusy(false); }
  };

  const forget = async (memory: WorkingMemory) => {
    if (!await dialog.confirm({
      title: "Forget this?",
      description: `“${memory.summary}” and its audit evidence.`,
      confirmLabel: "Forget", danger: true,
    })) return;
    const result = await api.forgetMemory(memory.id);
    if (result.error) return toast.error(result.error);
    await load(); refresh();
  };

  return <div className="pane memory-page">
    <div className="row between memory-title">
      <div><h1>Memory</h1><p className="lede">Short facts and preferences that remain true beyond one room or conversation.</p></div>
      <button className="act primary" onClick={() => setDraft(toDraft())}>Add memory</button>
    </div>
    <div className="memory-filters">
      <input aria-label="Search memories" placeholder="Search memory…" value={query} onChange={(e) => setQuery(e.target.value)} />
      <select aria-label="Scope" value={scope} onChange={(e) => setScope(e.target.value)}>
        <option value="all">All scopes</option><option value="household">Household</option><option value="person">Personal</option>
      </select>
      <select aria-label="Person" value={person} onChange={(e) => setPerson(e.target.value)}>
        <option value="all">All people</option>{people.map((name) => <option key={name} value={name}>{name}</option>)}
      </select>
      <select aria-label="Subject" value={subject} onChange={(e) => setSubject(e.target.value)}>
        <option value="all">All subjects</option>{subjectFilters.map((item) => <option key={item.value} value={item.value}>{item.label}</option>)}
      </select>
      <select aria-label="Kind" value={kind} onChange={(e) => setKind(e.target.value)}>
        <option value="all">Facts + preferences</option><option value="fact">Facts</option><option value="preference">Preferences</option>
      </select>
      <select aria-label="Source" value={source} onChange={(e) => setSource(e.target.value)}>
        <option value="all">All sources</option><option value="explicit">Explicit</option><option value="inferred">Inferred</option><option value="manual">Manual</option>
      </select>
    </div>

    {draft && <div className="card memory-editor">
      <h3>{draft.id ? "Edit memory" : "New memory"}</h3>
      <div className="memory-grid">
        <div><label htmlFor="memory-edit-scope">Scope</label><select id="memory-edit-scope" value={draft.scope} onChange={(e) => setDraft({ ...draft, scope: e.target.value as Draft["scope"] })}>
          <option value="household">Household</option><option value="person">Personal</option>
        </select></div>
        {draft.scope === "person" && <div><label htmlFor="memory-edit-person">Person</label><input id="memory-edit-person" value={draft.person} onChange={(e) => setDraft({ ...draft, person: e.target.value })} /></div>}
        <div><label htmlFor="memory-edit-subject">Subject</label><select id="memory-edit-subject" value={draft.subject} onChange={(e) => setDraft({ ...draft, subject: e.target.value })}>
          {subjects.map((item) => <option key={item.value} value={item.value}>{item.label}</option>)}
          {draft.person && <option value={`person:${draft.person}`}>Person · {draft.person}</option>}
        </select></div>
        <div><label htmlFor="memory-edit-kind">Kind</label><select id="memory-edit-kind" value={draft.kind} onChange={(e) => setDraft({ ...draft, kind: e.target.value as Draft["kind"] })}>
          <option value="fact">Fact</option><option value="preference">Preference</option>
        </select></div>
        <div><label htmlFor="memory-edit-key">Semantic key</label><input id="memory-edit-key" value={draft.key} placeholder="lighting.night_level" onChange={(e) => setDraft({ ...draft, key: e.target.value })} /></div>
      </div>
      <div className="field"><label htmlFor="memory-edit-summary">Short standalone description</label><input id="memory-edit-summary" maxLength={240} value={draft.summary} onChange={(e) => setDraft({ ...draft, summary: e.target.value })} /></div>
      <div className="memory-grid two">
        <div><label htmlFor="memory-edit-value">Value · JSON</label><textarea id="memory-edit-value" rows={5} value={draft.value} onChange={(e) => setDraft({ ...draft, value: e.target.value })} /></div>
        <div><label htmlFor="memory-edit-applies">Applicability · JSON list</label><textarea id="memory-edit-applies" rows={5} value={draft.applies} onChange={(e) => setDraft({ ...draft, applies: e.target.value })} /></div>
      </div>
      <div className="row"><button className="act primary" disabled={busy} onClick={() => void save()}>Save</button><button className="act" onClick={() => setDraft(null)}>Cancel</button></div>
    </div>}

    {!shown.length && <p className="empty">No memories match.</p>}
    {shown.map((memory) => <article className="card memory-card" key={memory.id}>
      <div className="row between"><div className="memory-heading"><span className={`tag ${memory.scope === "person" ? "accent" : ""}`}>{memory.scope === "person" ? memory.person : "household"}</span><span className="tag">{memory.kind}</span><strong>{memory.summary}</strong></div>
        <div className="row"><button className="act quiet" onClick={() => setDraft(toDraft(memory))}>Edit</button><button className="act quiet danger" onClick={() => void forget(memory)}>Forget</button></div></div>
      <div className="memory-meta"><code>{memory.key}</code><span>{subjectLabel(memory)}</span><span>{memory.source}</span><span>Updated {when(memory.updated_at)}</span></div>
      <pre>{JSON.stringify(memory.value, null, 2)}</pre>
      {!!memory.applies_to.length && <p>Applies to {memory.applies_to.map((item) => [item.tool, item.command, ...(item.dayparts ?? []), item.time_range?.join("–")].filter(Boolean).join(" · ")).join(", ")}</p>}
      {!!memory.evidence.length && <details><summary>{memory.evidence.length} audit revision{memory.evidence.length === 1 ? "" : "s"}</summary>
        {memory.evidence.slice().reverse().map((evidence, index) => <div className="memory-evidence" key={`${evidence.at}-${index}`}>
          <small>{when(evidence.at)} · {evidence.surface}{evidence.person ? ` · ${evidence.person}` : ""}{evidence.room ? ` · ${evidence.room}` : ""}</small>
          {evidence.messages.map((message, i) => <p key={i}><b>{message.role === "user" ? "User" : "Juno"}</b> {message.content}</p>)}
        </div>)}
      </details>}
    </article>)}
  </div>;
}
