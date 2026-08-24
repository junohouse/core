import { useCallback, useEffect, useMemo, useState } from "react";
import { Plus, RefreshCw, Search, Trash2, UserPlus } from "lucide-react";
import { toast } from "sonner";
import { api, type AiHealth, type Person } from "../../api";
import { hasVoice } from "../../lib/people";
import { useDialog } from "../../components/Dialogs";
import { AccessCodesPanel } from "./AccessCodesPanel";
import { AppsPanel } from "./AppsPanel";
import { VoicePanel } from "./VoicePanel";

/** The household, as an address book.
 *
 *  Everything here is about one person — their voiceprint, their alarm codes, the phone in
 *  their pocket — so the page is the shape that fact implies: a directory down the left, and
 *  whoever is picked in it filling the right. It was tabs across the top for a while, which
 *  made "set up Sam" three separate destinations you had to remember to visit, and left the
 *  panel for whichever tab you were on describing a person you had selected somewhere else.
 *
 *  Core owns the directory; the voiceprints live in the replaceable AI service beside it. */
export function PeoplePage() {
  const dialog = useDialog();
  const [people, setPeople] = useState<Person[]>([]);
  const [roles, setRoles] = useState<Person["role"][]>(["owner", "resident", "guest"]);
  const [ai, setAi] = useState<AiHealth | null>(null);
  const [aiProblem, setAiProblem] = useState<string | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [find, setFind] = useState("");
  // Alphabetical, or gathered under owner/resident/guest. Both are "where is Sam" questions —
  // one when you know the name, one when you are checking who can do what.
  const [by, setBy] = useState<"name" | "role">("name");
  const [adding, setAdding] = useState(false);
  const [selectedId, setSelectedId] = useState<number | null>(null);

  const refresh = useCallback(async () => {
    const directory = await api.people().catch((error): Awaited<ReturnType<typeof api.people>> => ({
      people: [], roles: [], error: String(error),
    }));
    if (directory.error) setProblem(directory.error);
    else {
      setProblem(null);
      setPeople(directory.people);
      setRoles(directory.roles.length ? directory.roles : ["owner", "resident", "guest"]);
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

  // Sorted and cut into initial-letter groups, the way an address book is. Sorted here rather
  // than by the controller: `/people` is insertion order, which is the order somebody was added
  // in and is no use for finding one.
  const groups = useMemo(() => {
    const wanted = find.trim().toLocaleLowerCase();
    const matching = people
      .filter((person) => !wanted
        || person.name.toLocaleLowerCase().includes(wanted)
        || person.email.toLocaleLowerCase().includes(wanted)
        || person.role.toLocaleLowerCase().includes(wanted))
      .sort((a, b) => a.name.localeCompare(b.name, undefined, { sensitivity: "base" }));

    // By role, the headings are the roles in their own order — owner, resident, guest — rather
    // than alphabetical, because that order is the amount of the house each one can reach.
    if (by === "role") {
      return roles
        .map((role) => ({ letter: role, people: matching.filter((person) => person.role === role) }))
        .filter((group) => group.people.length > 0);
    }

    const out: { letter: string; people: Person[] }[] = [];
    for (const person of matching) {
      const letter = (person.name.trim()[0] ?? "#").toLocaleUpperCase();
      const last = out.at(-1);
      if (last?.letter === letter) last.people.push(person);
      else out.push({ letter, people: [person] });
    }
    return out;
  }, [by, find, people, roles]);

  async function remove(person: Person) {
    if (!await dialog.confirm({
      title: `Remove ${person.name}?`,
      description: "Their voiceprint, access codes and paired devices go with them.",
      confirmLabel: "Remove", danger: true,
    })) return;
    try {
      const answer = await api.removePerson(person.id);
      if (answer.error) throw new Error(answer.error);
      setSelectedId(null);
      await refresh();
      toast.success(`${person.name} removed`);
    } catch (error) {
      toast.error(String(error));
    }
  }

  if (loading) return <div className="people-page"><p className="empty">Loading people…</p></div>;

  return <div className="people-page">
    <aside className="contacts">
      <div className="contacts-head">
        <label className="contacts-find">
          <Search size={13} />
          <input value={find} placeholder="Search people" aria-label="Search people"
                 onChange={(event) => setFind(event.target.value)} />
        </label>
        <button className="act icon" title="Add someone" aria-label="Add someone"
                onClick={() => setAdding(true)}><Plus size={15} /></button>
        <button className="act icon" title="Refresh" aria-label="Refresh"
                onClick={() => void refresh()}><RefreshCw size={13} /></button>
      </div>

      <div className="contacts-sort">
        <span>Sort</span>
        <button className={by === "name" ? "on" : ""} onClick={() => setBy("name")}>Name</button>
        <button className={by === "role" ? "on" : ""} onClick={() => setBy("role")}>Role</button>
      </div>

      {problem && <p className="people-problem">{problem}</p>}

      <div className="contacts-list">
        {groups.length === 0 && <p className="empty">
          {people.length === 0 ? "Nobody lives here yet." : "No one by that name."}
        </p>}
        {groups.map((group) => <section key={group.letter}>
          <h3>{group.letter}</h3>
          {group.people.map((person) => {
            const voiced = hasVoice(ai?.voices ?? [], person.name);
            return <button key={person.id} className={selectedId === person.id ? "contact on" : "contact"}
                           onClick={() => setSelectedId(person.id)}>
              <span className="person-avatar">{person.name.slice(0, 1).toUpperCase()}</span>
              <span className="person-copy">
                <b>{person.name}</b>
                <small>{person.email || "Local household member"}</small>
              </span>
              <span className="person-meta">
                {by === "name" && <i>{person.role}</i>}
                {voiced && <i className="voice on">voice</i>}
              </span>
            </button>;
          })}
        </section>)}
      </div>

      <div className="contacts-foot">
        <span>{people.length === 1 ? "1 person" : `${people.length} people`}</span>
        <span>{ai?.voices.length ?? 0} voice{(ai?.voices.length ?? 0) === 1 ? "" : "s"}</span>
        <span className={ai?.speaker_model ? "ready" : "warn"}>
          Recognition {ai?.speaker_model ? "ready" : "unavailable"}
        </span>
      </div>
    </aside>

    <div className="contact-detail">
      {adding && <NewPerson roles={roles} first={people.length === 0}
        onClose={() => setAdding(false)}
        onAdded={async (person) => { setAdding(false); await refresh(); setSelectedId(person.id); }} />}

      {!adding && !selected && <div className="contact-empty">
        <UserPlus size={30} />
        <p>Pick somebody on the left, or add the first person who lives here.</p>
        <button className="act primary" onClick={() => setAdding(true)}>Add someone</button>
      </div>}

      {!adding && selected && <>
        <Identity person={selected} roles={roles} refresh={refresh}
                  onRemove={() => void remove(selected)} />
        <AppsPanel person={selected} refresh={refresh} />
        <AccessCodesPanel people={people} selected={selected} />
        <VoicePanel person={selected} ai={ai} aiProblem={aiProblem}
                    onVoices={(voices) => setAi((current) => current ? { ...current, voices } : current)} />
      </>}
    </div>
  </div>;
}

/** Who this person is: the card at the top of their page, and the only place their name, their
 *  address and their role are edited. Saves on blur, like every other properties surface here. */
function Identity({ person, roles, refresh, onRemove }: {
  person: Person; roles: Person["role"][]; refresh: () => Promise<void>; onRemove: () => void;
}) {
  const [busy, setBusy] = useState(false);

  const save = async (patch: Partial<Pick<Person, "name" | "email" | "role">>) => {
    const next = { id: person.id, name: person.name, email: person.email, role: person.role, ...patch };
    if (next.name.trim() === person.name && next.email.trim() === person.email
        && next.role === person.role) return;
    setBusy(true);
    try {
      const answer = await api.updatePerson({ ...next, name: next.name.trim(), email: next.email.trim() });
      if (answer.error) throw new Error(answer.error);
      await refresh();
    } catch (error) {
      toast.error(String(error));
      // Core refused — its copy is still the truth, so put it back rather than leave the field
      // showing something that was never saved.
      await refresh();
    } finally {
      setBusy(false);
    }
  };

  return <section className="contact-head">
    <span className="person-avatar big">{person.name.slice(0, 1).toUpperCase()}</span>
    <div className="contact-fields">
      <Editable value={person.name} className="contact-name" placeholder="Name" busy={busy}
                onSave={(name) => void save({ name })} />
      <Editable value={person.email} className="contact-email" placeholder="Add an email address"
                busy={busy} onSave={(email) => void save({ email })} />
    </div>
    <select aria-label="Role" value={person.role} disabled={busy}
            onChange={(event) => void save({ role: event.target.value as Person["role"] })}>
      {roles.map((role) => <option key={role} value={role}>{role}</option>)}
    </select>
    <button className="act icon remove" title={`Remove ${person.name}`} disabled={busy}
            onClick={onRemove}><Trash2 size={14} /></button>
  </section>;
}

/** A field that looks like text until it is clicked. What a contacts card does, and what keeps
 *  the header a name rather than a form. */
function Editable({ value, className, placeholder, busy, onSave }: {
  value: string; className: string; placeholder: string; busy: boolean;
  onSave: (value: string) => void;
}) {
  const [draft, setDraft] = useState(value);
  const [editing, setEditing] = useState(false);
  useEffect(() => { if (!editing) setDraft(value); }, [editing, value]);
  return <input className={className} value={editing ? draft : value} placeholder={placeholder}
                disabled={busy}
                onFocus={() => { setDraft(value); setEditing(true); }}
                onChange={(event) => setDraft(event.target.value)}
                onBlur={() => { setEditing(false); if (draft !== value) onSave(draft); }}
                onKeyDown={(event) => { if (event.key === "Enter") event.currentTarget.blur(); }} />;
}

/** Adding somebody. In the detail column rather than a dialog, because it is the same card
 *  they are about to have — and because the first person added to a house is an owner whether
 *  anybody picks that or not. */
function NewPerson({ roles, first, onClose, onAdded }: {
  roles: Person["role"][]; first: boolean;
  onClose: () => void; onAdded: (person: Person) => Promise<void>;
}) {
  const [name, setName] = useState("");
  const [email, setEmail] = useState("");
  const [role, setRole] = useState<Person["role"]>(first ? "owner" : "resident");
  const [busy, setBusy] = useState(false);

  async function add() {
    const clean = name.trim();
    if (!clean) return;
    setBusy(true);
    try {
      const answer = await api.addPerson({ name: clean, email: email.trim(), role });
      if (answer.error || !answer.person) throw new Error(answer.error || "The person was not saved");
      toast.success(`${answer.person.name} added. Record their voice next.`);
      await onAdded(answer.person);
    } catch (error) {
      toast.error(String(error));
    } finally {
      setBusy(false);
    }
  }

  return <section className="people-panel contact-new">
    <div className="people-panel-title">
      <div><h2>New person</h2><p>A name is enough. An address is only needed to sign in from
        outside the house.</p></div>
      <UserPlus size={18} />
    </div>
    <div className="people-form">
      <label><span>Name</span><input value={name} maxLength={80} placeholder="Sam" autoFocus
        onChange={(event) => setName(event.target.value)}
        onKeyDown={(event) => { if (event.key === "Enter") void add(); }} /></label>
      <label><span>Email <small>optional</small></span><input value={email} type="email"
        placeholder="sam@example.com" onChange={(event) => setEmail(event.target.value)} /></label>
      <label><span>Role</span><select value={role}
        onChange={(event) => setRole(event.target.value as Person["role"])}>
        {roles.map((value) => <option key={value} value={value}>{value}</option>)}
      </select></label>
      <div className="contact-new-acts">
        <button className="act primary" disabled={busy || !name.trim()}
                onClick={() => void add()}>{busy ? "Adding…" : "Add person"}</button>
        <button className="act" disabled={busy} onClick={onClose}>Cancel</button>
      </div>
    </div>
  </section>;
}
