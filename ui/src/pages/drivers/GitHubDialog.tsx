import * as Dialog from "@radix-ui/react-dialog";
import { useCallback, useEffect, useState } from "react";
import { Download, KeyRound, Lock, RefreshCw, Unlink } from "lucide-react";
import { toast } from "sonner";
import { api, type GitHubLink, type GitHubRepo, type GitHubState } from "../../api";
import { useDialog } from "../../components/Dialogs";

/** Driver repositories this house follows on GitHub.
 *
 *  What a link does is small on purpose. `driver-ci` already builds and validates a driver and
 *  attaches the `.junodrv` to the repository's own releases; a link reads those, installs what
 *  it finds, and from then on the driver is a row on the Drivers page like any other — updated,
 *  pinned and rolled back by the same buttons, under the same rule, because core turns a
 *  repository's releases into ordinary catalog entries. So there is nothing here about versions.
 *  This pane is only where links are made, looked into and ended.
 *
 *  Unlinking removes nothing. A driver the house is running stays and stops updating; taking it
 *  out is the Drivers page's Remove, which is also what stops a link from installing it again.
 */
export function GitHubDialog({ onClose, onChanged }: { onClose: () => void; onChanged: () => void }) {
  const [state, setState] = useState<GitHubState | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  // The form. `target` takes `owner` or `owner/repo`; core splits it the same way.
  const [target, setTarget] = useState("");
  const [token, setToken] = useState("");
  const [beta, setBeta] = useState(false);
  const [auto, setAuto] = useState(true);
  const dialog = useDialog();

  const load = useCallback(async () => {
    try {
      const s = await api.github();
      if (s.error) setErr(s.error); else { setState(s); setErr(null); }
    } catch (e) {
      setErr(String(e));
    }
  }, []);
  useEffect(() => { void load(); }, [load]);

  /** Every job here ends the same way: say what was installed, reread, tell the page. */
  async function run(label: string, work: () => Promise<{ installed?: string[]; error?: string }>) {
    setBusy(true);
    const t = toast.loading(label);
    try {
      const r = await work();
      if (r.error) toast.error(r.error, { id: t, duration: 12_000 });
      else if (r.installed?.length) toast.success(`Installed ${r.installed.join(", ")}`, { id: t });
      else toast.success("Nothing new", { id: t });
      await load();
      onChanged();
    } catch (e) {
      toast.error(String(e), { id: t });
    } finally {
      setBusy(false);
    }
  }

  async function link() {
    const owner = target.trim().replace(/^https?:\/\/github\.com\//, "").replace(/\/$/, "");
    if (!owner) return;
    await run(`Linking ${owner}…`, () => api.githubLink({ owner, beta, auto, token: token.trim() || undefined }));
    setTarget("");
    setToken("");
  }

  async function unlink(l: GitHubLink) {
    const name = l.repo ? `${l.owner}/${l.repo}` : l.owner;
    if (!await dialog.confirm({
      title: `Unlink ${name}?`,
      description: "Drivers installed from it stay installed and keep running. They stop being "
        + "updated from GitHub.",
      confirmLabel: "Unlink",
    })) return;
    const r = await api.githubUnlink(l.owner, l.repo);
    if (r.error) toast.error(r.error);
    await load();
    onChanged();
  }

  async function setTokenFor(l: GitHubLink) {
    const value = await dialog.ask({
      title: `Token for ${l.owner}`,
      description: "A fine-grained personal access token with read-only Contents on the "
        + "repositories to follow. Only needed for private ones. Leave empty to forget the one "
        + "kept now — it is never shown again either way.",
      placeholder: "github_pat_…",
      secret: true,
      confirmLabel: "Save",
    });
    if (value === null) return;
    const r = await api.githubToken(l.owner, value);
    if (r.error) toast.error(r.error);
    else toast.success(r.token ? `Token kept for ${l.owner}` : `Token for ${l.owner} forgotten`);
    await load();
  }

  return (
    <Dialog.Root open onOpenChange={(open) => { if (!open) onClose(); }}>
      <Dialog.Portal>
        <Dialog.Overlay className="dlg-overlay" />
        <Dialog.Content className="dlg gh-dlg">
          <Dialog.Title className="dlg-title">GitHub</Dialog.Title>
          <Dialog.Description className="dlg-desc">
            Follow driver repositories. What driver-ci publishes to their releases is installed
            here, checked against GitHub's own digest, and kept current hourly. An account link
            finds repositories with the <code>{state?.topic ?? "juno-driver"}</code> topic; a
            repository linked by name needs none.
          </Dialog.Description>

          <div className="gh-form">
            <input className="dlg-input" placeholder="account, or owner/repository" value={target}
                   onChange={(e) => setTarget(e.target.value)}
                   onKeyDown={(e) => { if (e.key === "Enter") void link(); }} />
            <input className="dlg-input" type="password" autoComplete="off" value={token}
                   placeholder="token — only for private repositories"
                   onChange={(e) => setToken(e.target.value)} />
            <label><input type="checkbox" checked={auto} onChange={(e) => setAuto(e.target.checked)} />
              Install what it finds</label>
            <label><input type="checkbox" checked={beta} onChange={(e) => setBeta(e.target.checked)} />
              Take beta builds</label>
            <button className="act primary" disabled={busy || !target.trim()} onClick={() => void link()}>
              Link
            </button>
          </div>

          {err && <p className="err" style={{ padding: "10px 20px" }}>{err}</p>}
          {!state && !err && <p className="empty" style={{ padding: "10px 20px" }}>Loading…</p>}

          {state && <div className="gh-links">
            {state.links.length === 0 && <p className="empty">Nothing linked.</p>}
            {state.links.map((l) => <LinkRow key={`${l.owner}/${l.repo ?? ""}`} link={l} busy={busy}
              onUnlink={() => void unlink(l)}
              onToken={() => void setTokenFor(l)}
              onInstall={(repo, pkg) => void run(`Installing ${pkg}…`, () => api.githubInstall(repo, pkg))} />)}
          </div>}

          <div className="dlg-row">
            {!!state?.links.length && <button className="act" disabled={busy}
                    onClick={() => void run("Looking at linked repositories…", api.githubSync)}>
              <RefreshCw size={12} strokeWidth={2} /> Check now
            </button>}
            <Dialog.Close asChild><button className="act">Close</button></Dialog.Close>
          </div>
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  );
}

/** One link, and — on request, since it is a fetch per repository — what it finds. */
function LinkRow({ link, busy, onUnlink, onToken, onInstall }: {
  link: GitHubLink;
  busy: boolean;
  onUnlink: () => void;
  onToken: () => void;
  onInstall: (repo: string, pkg: string) => void;
}) {
  const [repos, setRepos] = useState<GitHubRepo[] | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [open, setOpen] = useState(false);

  useEffect(() => {
    if (!open) return;
    let live = true;
    api.githubRepos(link.owner, link.repo)
      .then((r) => { if (live) { if (r.error) setErr(r.error); else setRepos(r.repos ?? []); } })
      .catch((e) => { if (live) setErr(String(e)); });
    return () => { live = false; };
    // Reread after an install: `busy` going false is the end of one.
  }, [open, busy, link.owner, link.repo]);

  return <div className="gh-link">
    <div className="gh-link-head">
      <button className="gh-link-name" onClick={() => setOpen(!open)} title="What it finds">
        {link.repo ? `${link.owner}/${link.repo}` : `${link.owner} (account)`}
      </button>
      {link.beta && <em>beta</em>}
      <em className="dim">{link.auto ? "installs" : "offers"}</em>
      <button className="act icon" title={link.token ? "Token kept — replace or forget" : "Add a token"}
              onClick={onToken}>
        <KeyRound size={11} strokeWidth={2} className={link.token ? "on" : undefined} />
      </button>
      <button className="act icon" title="Unlink" onClick={onUnlink}>
        <Unlink size={11} strokeWidth={2} />
      </button>
    </div>
    {open && <div className="gh-repos">
      {err && <p className="err">{err}</p>}
      {!repos && !err && <p className="empty">Looking…</p>}
      {repos?.length === 0 && <p className="hint">No repositories found. Give one the topic, or
        link it by name.</p>}
      {repos?.map((r) => <div key={r.full_name} className="gh-repo">
        <div className="gh-repo-head">
          <b>{r.full_name}</b>
          {r.private && <Lock size={10} strokeWidth={2} />}
          {r.description && <span className="sub">{r.description}</span>}
        </div>
        {r.error && <p className="err">{r.error}</p>}
        {!r.error && r.packages.length === 0 && <p className="hint">No .junodrv in its releases yet.</p>}
        {r.packages.map((p) => <div key={p.package} className="gh-pkg">
          <code>{p.package}</code>
          <span>{p.version ?? (link.beta ? "no builds" : "betas only")}</span>
          {p.installed.length > 0
            ? <em className="on">installed · {p.installed.join(", ")}</em>
            : p.version && <button className="act" disabled={busy}
                                   title={p.declined ? "Removed by hand — install it again" : undefined}
                                   onClick={() => onInstall(r.full_name, p.package)}>
                <Download size={11} strokeWidth={2} /> {p.declined ? "Install again" : "Install"}
              </button>}
        </div>)}
      </div>)}
    </div>}
  </div>;
}
