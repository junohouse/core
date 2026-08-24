import { useCallback, useEffect, useState } from "react";
import { Mic, RefreshCw, ShieldCheck, UserPlus, Users } from "lucide-react";
import { toast } from "sonner";
import { api, type AiHealth, type Person } from "../../api";
import { hasVoice } from "../../lib/people";
import { SubNav } from "../../components/Tabs";
import { AccessCodesPanel } from "./AccessCodesPanel";
import { AppsPanel } from "./AppsPanel";
import { VoicePanel } from "./VoicePanel";

/** The three things a household member has, which are three different jobs. This page was all
 *  of them stacked: a voice enrolment flow, a credential editor and a panel assignment matrix,
 *  scrolling past each other. The household list stays put beside them, because every one of
 *  the three is about whoever is selected in it. */
const PAGES = [
  { id: "security", label: "Security" },
  { id: "apps", label: "Apps" },
  { id: "voice", label: "Voice" },
] as const;

type PeopleView = typeof PAGES[number]["id"];

export function PeoplePage() {
  const [people, setPeople] = useState<Person[]>([]);
  const [roles, setRoles] = useState<Person["role"][]>(["owner", "resident", "guest"]);
  const [ai, setAi] = useState<AiHealth | null>(null);
  const [aiProblem, setAiProblem] = useState<string | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [adding, setAdding] = useState(false);
  const [tab, setTab] = useState<PeopleView>("security");
  const [selectedId, setSelectedId] = useState<number | null>(null);
  const [name, setName] = useState("");
  const [email, setEmail] = useState("");
  const [role, setRole] = useState<Person["role"]>("owner");

  const refresh = useCallback(async () => {
    const directory = await api.people().catch((error): Awaited<ReturnType<typeof api.people>> => ({
      people: [], roles: [], error: String(error),
    }));
    if (directory.error) setProblem(directory.error);
    else {
      setProblem(null);
      setPeople(directory.people);
      setRoles(directory.roles.length ? directory.roles : ["owner", "resident", "guest"]);
      setRole((current) => directory.people.length === 0 ? "owner"
        : current === "owner" ? "resident" : current);
    }

    try {
      setAi(await api.voiceHealth());
      setAiProblem(null);
    } catch (error) {
      setAi(null);
      setAiProblem(String(error));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => { void refresh(); }, [refresh]);

  // The device may join a few seconds after the AI service advertises itself. Keep this one small
  // status surface live without repeatedly reloading the Core-owned household directory.
  useEffect(() => {
    const interval = window.setInterval(() => {
      void api.voiceHealth().then((health) => {
        setAi(health);
        setAiProblem(null);
      }).catch((error) => setAiProblem(String(error)));
    }, 3_000);
    return () => window.clearInterval(interval);
  }, []);

  const selected = people.find((person) => person.id === selectedId) ?? null;

  async function addPerson() {
    const cleanName = name.trim();
    if (!cleanName) return;
    if (people.some((person) => person.name.toLocaleLowerCase() === cleanName.toLocaleLowerCase())) {
      toast.error("Use a distinct name so voice recognition can tell household members apart");
      return;
    }
    setAdding(true);
    try {
      const answer = await api.addPerson({ name: cleanName, email: email.trim(), role });
      if (answer.error || !answer.person) throw new Error(answer.error || "The person was not saved");
      setName("");
      setEmail("");
      await refresh();
      setSelectedId(answer.person.id);
      toast.success(`${answer.person.name} added. Record their voice next.`);
    } catch (error) {
      toast.error(String(error));
    } finally {
      setAdding(false);
    }
  }

  if (loading) return <div className="people-page pane"><p className="empty">Loading people…</p></div>;

  return <section className="subpage">
    <SubNav title="People"
      detail="Household identity, roles, and optional voice recognition."
      tabs={PAGES} value={tab} onChange={setTab}>
      <button className="act" style={{ marginLeft: "auto" }} onClick={() => void refresh()}>
        <RefreshCw size={14} /> Refresh
      </button>
    </SubNav>

    <div className="subpage-body">
      <div className="people-page pane">
        <div className="people-metrics">
          <div><Users size={15} /><span>Household</span><b>{people.length}</b></div>
          <div><Mic size={15} /><span>Voices</span><b>{ai?.voices.length ?? 0}</b></div>
          <div className={ai?.speaker_model ? "ready" : "warn"}><ShieldCheck size={15} />
            <span>Recognition</span><b>{ai?.speaker_model ? "Ready" : "Unavailable"}</b></div>
        </div>

        {problem && <p className="people-problem">{problem}</p>}

        <div className="people-grid">
          <section className="people-panel">
            <div className="people-panel-title">
              <div><h2>Household</h2><p>Add the people who can live in or use this home.</p></div>
              <UserPlus size={18} />
            </div>

            <div className="people-form">
              <label><span>Name</span><input value={name} maxLength={80} placeholder="Sam"
                onChange={(event) => setName(event.target.value)} /></label>
              <label><span>Email <small>optional</small></span><input value={email} type="email"
                placeholder="sam@example.com" onChange={(event) => setEmail(event.target.value)} /></label>
              <label><span>Role</span><select value={role} onChange={(event) => setRole(event.target.value as Person["role"])}>
                {roles.map((value) => <option key={value} value={value}>{value}</option>)}
              </select></label>
              <button className="act primary" disabled={adding || !name.trim()}
                onClick={() => void addPerson()}>{adding ? "Adding…" : "Add person"}</button>
            </div>

            <div className="people-list">
              {people.length === 0 && <p className="empty">No people are registered yet.</p>}
              {people.map((person) => {
                const voiced = hasVoice(ai?.voices ?? [], person.name);
                return <button key={person.id} className={selectedId === person.id ? "person on" : "person"}
                  onClick={() => setSelectedId(person.id)}>
                  <span className="person-avatar">{person.name.slice(0, 1).toUpperCase()}</span>
                  <span className="person-copy"><b>{person.name}</b>
                    <small>{person.email || "Local household member"}</small></span>
                  <span className="person-meta"><i>{person.role}</i>
                    <i className={voiced ? "voice on" : "voice"}>{voiced ? "voice ready" : "no voice"}</i></span>
                </button>;
              })}
            </div>
          </section>

          <div className="people-tab-panel">
            {tab === "security"
              ? <AccessCodesPanel people={people} selected={selected} />
              : tab === "apps"
              ? <AppsPanel person={selected} refresh={refresh} />
              : <VoicePanel person={selected} ai={ai} aiProblem={aiProblem}
                  onVoices={(voices) => setAi((current) => current ? { ...current, voices } : current)} />}
          </div>
        </div>
      </div>
    </div>
  </section>;
}
