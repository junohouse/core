import { useCallback, useEffect, useRef, useState } from "react";
import { Check, Mic, Play, Square } from "lucide-react";
import { toast } from "sonner";
import { api, type AiHealth, type Person, type VoicePosition } from "../../api";
import { ENROLMENT_PHRASES, hasVoice } from "../../lib/people";

const emptyClips = (): (Blob | null)[] => ENROLMENT_PHRASES.map(() => null);

/** Recording a household member's voice, and checking the result.
 *
 *  Lifted out of `PeoplePage` when that page became three tabs: all of this state — three
 *  clips, a countdown, an audio element that has to be revoked — belongs to one tab and was
 *  keeping the other two mounted with it. The health poll stays up in the page, because the
 *  household list and the metric row read it too. */
export function VoicePanel({ person, ai, aiProblem, onVoices }: {
  person: Person | null;
  ai: AiHealth | null;
  aiProblem: string | null;
  /** A fresh voice list after a successful enrolment, so the page's badges follow. */
  onVoices: (voices: string[]) => void;
}) {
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

  useEffect(() => () => stopPlayback(false), [stopPlayback]);

  const registered = person ? hasVoice(ai?.voices ?? [], person.name) : false;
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
  }, [person?.id, stopPlayback]);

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
    if (!person) return;
    const samples = clips.filter((clip): clip is Blob => clip !== null);
    if (samples.length !== ENROLMENT_PHRASES.length) return;
    setEnrolling(true);
    try {
      const answer = await api.enrolVoice(person.name, samples);
      if (answer.error || !answer.ok) throw new Error(answer.error || "Voice enrollment failed");
      stopPlayback();
      onVoices(answer.voices);
      setClips(emptyClips());
      setTestResult(null);
      toast.success(`${person.name}'s voice is registered`);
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

  return <>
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

    <section className="people-panel voice-panel">
      <div className="people-panel-title">
        <div><h2>Voice registration</h2><p>Three varied samples make one averaged voiceprint.</p></div>
        <Mic size={18} />
      </div>

      {!person && <div className="voice-empty"><Mic size={26} /><p>Add or select a person to
        record their voice.</p></div>}

      {person && <>
        <div className="voice-person">
          <div><span>Registering</span><b>{person.name}</b></div>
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
  </>;
}
