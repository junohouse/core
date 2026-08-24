import { useCallback, useEffect, useState } from "react";
import { Globe, KeyRound, Smartphone, Trash2 } from "lucide-react";
import { toast } from "sonner";
import { api, type Peer, type Person } from "../../api";
import { useDialog } from "../../components/Dialogs";

/** Who a phone belongs to, and what it may do once it is in.
 *
 *  Two halves that only look separate: pairing is how a person's app gets a key this
 *  controller trusts, and the role and the remote flag are what that key is allowed to reach.
 *  Both were already in Core — `/pair/begin`, `/peers`, `/people/update`, `/people/remote` —
 *  and nothing in the configurator had ever asked for them, so a household could add a person
 *  and then had no way to get their app onto the house. */
export function AppsPanel({ person, refresh }: {
  person: Person | null;
  /** Re-read the household after a role or remote-access change; the page owns that list. */
  refresh: () => Promise<void>;
}) {
  const dialog = useDialog();
  const [peers, setPeers] = useState<Peer[]>([]);
  const [problem, setProblem] = useState("");
  const [loading, setLoading] = useState(true);
  const [busy, setBusy] = useState<string | "pair" | "role" | "remote" | null>(null);
  const [label, setLabel] = useState("");
  const [pairing, setPairing] = useState<{ pin: string; expires: number } | null>(null);
  // Ticks the countdown below. The expiry is Core's; this only decides how it reads.
  const [now, setNow] = useState(() => Math.floor(Date.now() / 1_000));

  const read = useCallback(async () => {
    try {
      const answer = await api.peers();
      if (answer.error) throw new Error(answer.error);
      setPeers(answer.peers ?? []);
      setProblem("");
    } catch (error) {
      setProblem(String(error));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => { void read(); }, [read]);

  // Only while a PIN is on screen. A window is five minutes and nothing else here is
  // time-dependent, so there is no clock running on a page somebody left open.
  useEffect(() => {
    if (!pairing) return;
    const tick = window.setInterval(() => setNow(Math.floor(Date.now() / 1_000)), 1_000);
    return () => window.clearInterval(tick);
  }, [pairing]);

  const left = pairing ? pairing.expires - now : 0;
  useEffect(() => {
    if (pairing && left <= 0) {
      setPairing(null);
      // The phone may well have used it. Re-reading is how this pane finds out.
      void read();
    }
  }, [left, pairing, read]);

  const mine = person ? peers.filter((peer) => peer.person === person.id) : [];

  async function pair() {
    if (!person) return;
    setBusy("pair");
    try {
      const answer = await api.beginPairing(person.id, label.trim() || `${person.name}'s phone`);
      if (answer.error || !answer.pin) throw new Error(answer.error || "No pairing window opened");
      setPairing({ pin: answer.pin, expires: answer.expires ?? 0 });
      setNow(Math.floor(Date.now() / 1_000));
      setLabel("");
    } catch (error) {
      toast.error(String(error));
    } finally {
      setBusy(null);
    }
  }

  async function forget(peer: Peer) {
    if (!await dialog.confirm({
      title: `Unpair ${peer.label}?`,
      description: "It loses access immediately, not at the end of its session. Pairing it "
        + "again means another PIN.",
      confirmLabel: "Unpair", danger: true,
    })) return;
    setBusy(peer.fingerprint);
    try {
      const answer = await api.forgetPeer(peer.fingerprint);
      if (answer.error) throw new Error(answer.error);
      await read();
      toast.success(`${peer.label} unpaired`);
    } catch (error) {
      toast.error(String(error));
    } finally {
      setBusy(null);
    }
  }

  async function setRole(role: Person["role"]) {
    if (!person) return;
    setBusy("role");
    try {
      const answer = await api.updatePerson({ ...person, role });
      if (answer.error) throw new Error(answer.error);
      await refresh();
      toast.success(`${person.name} is now ${role === "owner" ? "an" : "a"} ${role}`);
    } catch (error) {
      toast.error(String(error));
    } finally {
      setBusy(null);
    }
  }

  async function setRemote(allowed: boolean) {
    if (!person) return;
    setBusy("remote");
    try {
      const answer = await api.setRemoteAccess(person.id, allowed);
      if (answer.error) throw new Error(answer.error);
      await refresh();
      toast.success(allowed
        ? `${person.name} may reach this house from outside it`
        : `${person.name}'s remote access is revoked`);
    } catch (error) {
      toast.error(String(error));
    } finally {
      setBusy(null);
    }
  }

  return <section className="people-panel apps-panel">
    <div className="people-panel-title">
      <div><h2>Apps &amp; permissions</h2><p>The phones signed in as this person, and what they
        are allowed to reach.</p></div>
      <Smartphone size={18} />
    </div>

    {problem && <p className="people-problem access-problem">{problem}</p>}
    {!person && <div className="access-empty"><Smartphone size={27} />
      <p>Add or select a person to pair their phone.</p></div>}

    {person && <>
      <div className="apps-permissions">
        <label><span>Role</span>
          <select value={person.role} disabled={busy !== null}
            onChange={(event) => void setRole(event.target.value as Person["role"])}>
            <option value="owner">Owner</option>
            <option value="resident">Resident</option>
            <option value="guest">Guest</option>
          </select>
          <small>{person.role === "owner"
            ? "May pair devices, manage people, and let dealers in."
            : person.role === "resident"
            ? "May drive the house. Cannot pair devices or change who lives here."
            : "May drive whatever an owner scoped for them."}</small>
        </label>

        <label className="apps-remote">
          <span>Remote access</span>
          <div>
            <input type="checkbox" checked={person.remote === "active"} disabled={busy !== null}
              onChange={(event) => void setRemote(event.target.checked)} />
            <Globe size={14} />
            <b>{person.remote === "active" ? "Allowed from outside the house" : "LAN only"}</b>
          </div>
          <small>{person.remote === "revoked" && person.remote_at
            ? `Revoked ${new Date(person.remote_at * 1_000).toLocaleDateString()}.`
            : "Their app reaches the house over the link when this is on, and only on the local network when it is off."}</small>
        </label>
      </div>

      <div className="apps-pair">
        {pairing
          ? <div className="apps-pin" role="status">
              <div><span>Enter this in the Juno app on {person.name}'s phone</span>
                <b><code>{pairing.pin}</code></b></div>
              <span className="apps-pin-left">Expires in {Math.floor(left / 60)}:
                {String(Math.max(0, left % 60)).padStart(2, "0")}</span>
              <button className="act" onClick={() => { setPairing(null); void read(); }}>Done</button>
            </div>
          : <>
              <label><span>Device name</span><input value={label} maxLength={80}
                placeholder={`${person.name}'s phone`}
                onChange={(event) => setLabel(event.target.value)} /></label>
              <button className="act primary" disabled={busy !== null}
                onClick={() => void pair()}>{busy === "pair" ? "Opening…" : "Pair a device"}</button>
            </>}
      </div>

      <div className="access-list">
        {loading && <p className="empty">Loading paired devices…</p>}
        {!loading && mine.length === 0 && <p className="empty">No device is paired to {person.name} yet.</p>}
        {mine.map((peer) => <article className="access-code" key={peer.fingerprint}>
          <div className="access-code-head">
            <div><b>{peer.label}</b><span>Paired {new Date(peer.paired * 1_000).toLocaleDateString()}
              {peer.last_seen
                ? ` · last seen ${new Date(peer.last_seen * 1_000).toLocaleString()}`
                : " · never seen since"}</span></div>
            <code className="apps-fingerprint" title={peer.fingerprint}>{peer.fingerprint.slice(0, 12)}</code>
            <button className="act icon remove" title="Unpair this device"
              disabled={busy !== null} onClick={() => void forget(peer)}><Trash2 size={13} /></button>
          </div>
        </article>)}
      </div>

      {/* Not a control, because there is nothing behind it yet: Core has no per-person
          "ask for a PIN before this" flag, and a switch that stores a preference nothing
          enforces is worse than no switch. The codes themselves are real and live one tab
          across. */}
      <p className="apps-note"><KeyRound size={14} /> Requiring a PIN for individual actions is
        not something the controller enforces yet. Codes on the Security tab are what a panel
        checks.</p>
    </>}
  </section>;
}
