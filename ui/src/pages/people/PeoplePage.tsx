import { useCallback, useEffect, useRef, useState } from "react";
import { Check, Mic, Play, RefreshCw, ShieldCheck, Square, UserPlus, Users } from "lucide-react";
import { toast } from "sonner";
import { api, type AiHealth, type Person, type VoicePosition } from "../../api";
import { ENROLMENT_PHRASES, hasVoice } from "../../lib/people";
import { AccessCodesPanel } from "./AccessCodesPanel";

const emptyClips = (): (Blob | null)[] => ENROLMENT_PHRASES.map(() => null);

export function PeoplePage() {
  const [people, setPeople] = useState<Person[]>([]);
  const [roles, setRoles] = useState<Person["role"][]>(["owner", "resident", "guest"]);
  const [ai, setAi] = useState<AiHealth | null>(null);
  const [aiProblem, setAiProblem] = useState<string | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [adding, setAdding] = useState(false);
  const [selectedId, setSelectedId] = useState<number | null>(null);
  const [name, setName] = useState("");
  const [email, setEmail] = useState("");
  const [role, setRole] = useState<Person["role"]>("owner");
  const [clips, setClips] = useState<(Blob | null)[]>(emptyClips);
  const [microphone, setMicrophone] = useState("");
  const [recording, setRecording] = useState<number | null>(null);
  const [playing, setPlaying] = useState<number | null>(null);
  const [testingVoice, setTestingVoice] = useState(false);
  const [testResult, setTestResult] = useState<{
    recognized: boolean; result: string; position?: VoicePosition;
  } | null>(null);
  const [seconds, setSeconds] = useState(0);
  const [enrolling, setEnrolling] = useState(false);
  const audioRef = useRef<HTMLAudioElement | null>(null);
  const playbackUrlRef = useRef("");

  const stopPlayback = useCallback((updateState = true) => {
    const audio = audioRef.current;
    if (audio) {
      audio.onended = null;
      audio.onerror = null;
      audio.pause();
      audio.currentTime = 0;
      audioRef.current = null;
    }
    if (playbackUrlRef.current) {
      URL.revokeObjectURL(playbackUrlRef.current);
      playbackUrlRef.current = "";
    }
    if (updateState) setPlaying(null);
  }, []);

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
  useEffect(() => () => stopPlayback(false), [stopPlayback]);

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
  const registered = selected ? hasVoice(ai?.voices ?? [], selected.name) : false;
  const respeakers = ai?.respeakers ?? [];
  const selectedMicrophone = respeakers.find((device) => device.device === microphone)
    ?? respeakers[0] ?? null;

  useEffect(() => {
    if (selectedMicrophone && selectedMicrophone.device !== microphone) {
      setMicrophone(selectedMicrophone.device);
    }
  }, [microphone, selectedMicrophone]);

  useEffect(() => {
    stopPlayback();
    setClips(emptyClips());
    setRecording(null);
  }, [selectedId, stopPlayback]);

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

  async function record(index: number) {
    if (!selectedMicrophone) {
      toast.error("Connect the Seeed ReSpeaker to the Juno AI service first");
      return;
    }

    stopPlayback();
    setRecording(index);
    setSeconds(5);
    let interval = 0;
    try {
      interval = window.setInterval(() => setSeconds((left) => Math.max(0, left - 1)), 1_000);
      const clip = await api.recordReSpeaker(selectedMicrophone.device, 5);
      setClips((current) => current.map((value, i) => i === index ? clip : value));
      toast.success(`Sample ${index + 1} recorded on ${selectedMicrophone.device}`);
    } catch (error) {
      toast.error(String(error));
    } finally {
      if (interval) window.clearInterval(interval);
      setRecording(null);
      setSeconds(0);
    }
  }

  async function play(index: number) {
    const clip = clips[index];
    if (!clip) return;
    if (playing === index) {
      stopPlayback();
      return;
    }

    stopPlayback();
    const url = URL.createObjectURL(clip);
    const audio = new Audio(url);
    playbackUrlRef.current = url;
    audioRef.current = audio;
    audio.onended = () => {
      if (audioRef.current === audio) stopPlayback();
    };
    audio.onerror = () => {
      if (audioRef.current === audio) {
        stopPlayback();
        toast.error(`Sample ${index + 1} could not be played`);
      }
    };
    setPlaying(index);
    try {
      await audio.play();
    } catch (error) {
      if (audioRef.current === audio) {
        stopPlayback();
        toast.error(`Playback failed: ${String(error)}`);
      }
    }
  }

  async function enrol() {
    if (!selected) return;
    const samples = clips.filter((clip): clip is Blob => clip !== null);
    if (samples.length !== ENROLMENT_PHRASES.length) return;
    setEnrolling(true);
    try {
      const answer = await api.enrolVoice(selected.name, samples);
      if (answer.error || !answer.ok) throw new Error(answer.error || "Voice enrollment failed");
      stopPlayback();
      setAi((current) => current ? { ...current, voices: answer.voices } : current);
      setClips(emptyClips());
      setTestResult(null);
      toast.success(`${selected.name}'s voice is registered`);
    } catch (error) {
      toast.error(String(error));
    } finally {
      setEnrolling(false);
    }
  }

  async function testRecognition() {
    if (!selectedMicrophone) {
      toast.error("Connect the Seeed ReSpeaker to the Juno AI service first");
      return;
    }

    stopPlayback();
    setTestingVoice(true);
    setTestResult(null);
    setSeconds(5);
    let interval = 0;
    try {
      interval = window.setInterval(() => setSeconds((left) => Math.max(0, left - 1)), 1_000);
      const answer = await api.identifyReSpeaker(selectedMicrophone.device, 5);
      setTestResult({ recognized: answer.recognized, result: answer.result, position: answer.position });
      if (answer.recognized) toast.success(`Recognized ${answer.person}`);
      else toast.info("Voice not recognized");
    } catch (error) {
      toast.error(String(error));
    } finally {
      if (interval) window.clearInterval(interval);
      setTestingVoice(false);
      setSeconds(0);
    }
  }

  if (loading) return <div className="people-page pane"><p className="empty">Loading people…</p></div>;

  return <div className="people-page pane">
    <div className="people-head">
      <div>
        <h1>People</h1>
        <p className="lede">Household identity, roles, and optional voice recognition. A voice
          identifies context such as whose music to play. It is never authentication.</p>
      </div>
      <button className="act" onClick={() => void refresh()}><RefreshCw size={14} /> Refresh</button>
    </div>

    <div className="people-metrics">
      <div><Users size={15} /><span>Household</span><b>{people.length}</b></div>
      <div><Mic size={15} /><span>Voices</span><b>{ai?.voices.length ?? 0}</b></div>
      <div className={ai?.speaker_model ? "ready" : "warn"}><ShieldCheck size={15} />
        <span>Recognition</span><b>{ai?.speaker_model ? "Ready" : "Unavailable"}</b></div>
    </div>

    {problem && <p className="people-problem">{problem}</p>}

    <section className="people-voice-test">
      <Mic size={18} />
      <div><b>Test voice recognition</b><span>{selectedMicrophone
        ? `Speak naturally for five seconds using ${selectedMicrophone.device}.`
        : "Connect a Seeed ReSpeaker to test a voice."}</span></div>
      {testResult && <div className="voice-position-result">
        <output className={testResult.recognized ? "recognized" : "unknown"}>{testResult.result}</output>
        {testResult.position && <span>{Math.round(testResult.position.angleDegrees)}° from the array
          {testResult.position.distanceMeters !== null
            ? ` · approximately ${testResult.position.distanceMeters.toFixed(1)} m`
            : " · distance needs a one-meter calibration"}</span>}
      </div>}
      <button className="act" disabled={recording !== null || enrolling || testingVoice
        || !ai?.speaker_model || !selectedMicrophone} onClick={() => void testRecognition()}>
        {testingVoice ? `Listening… ${seconds}s` : "Test voice"}
      </button>
    </section>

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

      <section className="people-panel voice-panel">
        <div className="people-panel-title">
          <div><h2>Voice registration</h2><p>Three varied samples make one averaged voiceprint.</p></div>
          <Mic size={18} />
        </div>

        {!selected && <div className="voice-empty"><Mic size={26} /><p>Add or select a person to
          record their voice.</p></div>}

        {selected && <>
          <div className="voice-person">
            <div><span>Registering</span><b>{selected.name}</b></div>
            <span className={registered ? "voice-badge on" : "voice-badge"}>
              {registered ? <><Check size={13} /> Voice registered</> : "No voiceprint yet"}
            </span>
          </div>

          {aiProblem && <div className="voice-warning"><b>AI server unavailable</b><span>{aiProblem}</span></div>}
          {ai && !ai.speaker_model && <div className="voice-warning"><b>Speaker model unavailable</b>
            <span>{ai.speaker_detail}</span></div>}

          <div className={selectedMicrophone ? "respeaker-status on" : "respeaker-status"}>
            <Mic size={15} />
            <div><b>{selectedMicrophone ? "Seeed microphone connected" : "Waiting for Seeed microphone"}</b>
              <span>{selectedMicrophone
                ? `${selectedMicrophone.device} · beamformed/AEC · ${selectedMicrophone.rate / 1000} kHz`
                : "Start Juno AI on this network, then the ReSpeaker connects automatically."}</span></div>
            {respeakers.length > 1 && <select value={selectedMicrophone?.device ?? ""}
              onChange={(event) => setMicrophone(event.target.value)}>
              {respeakers.map((device) => <option key={device.device} value={device.device}>{device.device}</option>)}
            </select>}
          </div>

          <ol className="voice-samples">
            {ENROLMENT_PHRASES.map((phrase, index) => {
              const done = clips[index] !== null;
              const active = recording === index;
              return <li key={phrase} className={done ? "done" : active ? "recording" : ""}>
                <span className="sample-number">{done ? <Check size={14} /> : index + 1}</span>
                <div><q>{phrase}</q><small>{active ? `Recording… ${seconds}s` : done
                  ? "Sample ready. Record again to replace it." : "Speak normally from your usual position."}</small></div>
                <div className="sample-buttons">
                  {done && <button className="act sample-play" disabled={recording !== null || enrolling || testingVoice}
                    aria-label={`${playing === index ? "Stop" : "Play"} sample ${index + 1}`}
                    onClick={() => void play(index)}>{playing === index
                      ? <><Square size={12} /> Stop</> : <><Play size={12} /> Play</>}</button>}
                  <button className="act" disabled={recording !== null || enrolling || testingVoice || !ai?.speaker_model
                    || !selectedMicrophone}
                    onClick={() => void record(index)}>{active ? "Recording…" : done ? "Re-record" : "Record 5s"}</button>
                </div>
              </li>;
            })}
          </ol>

          <div className="voice-actions">
            <p>Samples come from the ReSpeaker's beamformed, echo-cancelled microphone. Only the averaged voiceprint is retained.</p>
            <button className="act primary" disabled={enrolling || testingVoice || clips.some((clip) => clip === null)
              || !ai?.speaker_model} onClick={() => void enrol()}>
              {enrolling ? "Registering…" : registered ? "Replace voiceprint" : "Register voice"}
            </button>
          </div>
        </>}
      </section>
    </div>
    <AccessCodesPanel people={people} selected={selected} />
  </div>;
}
