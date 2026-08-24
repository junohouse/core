import { FormEvent, useEffect, useState } from "react";
import { api } from "../../api";

/** A write-only hosted-model credential control.
 *
 * The saved value is never loaded into this component. The only key React holds is the masked
 * value currently being pasted, and it is cleared as soon as the service accepts it.
 */
export function ApiKeySubmit() {
  const [apiKey, setApiKey] = useState("");
  const [configured, setConfigured] = useState(false);
  const [submitting, setSubmitting] = useState(false);
  const [message, setMessage] = useState("");

  useEffect(() => {
    let active = true;
    api.reasoningHealth()
      .then((health) => { if (active) setConfigured(health.api_key_configured); })
      .catch(() => { /* The submit path will surface a useful connection error if used. */ });
    return () => { active = false; };
  }, []);

  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const pasted = apiKey.trim();
    if (!pasted || submitting) return;
    setSubmitting(true);
    setMessage("");
    try {
      await api.submitAiApiKey(pasted);
      setApiKey("");
      setConfigured(true);
      setMessage("API key saved");
    } catch (error) {
      setMessage(error instanceof Error ? error.message : "API key was not saved");
    } finally {
      setSubmitting(false);
    }
  }

  return <form className="ai-api-key" onSubmit={submit}>
    <label className="sr-only" htmlFor="ai-api-key">Hosted model API key</label>
    <input
      id="ai-api-key"
      name="api_key"
      type="password"
      value={apiKey}
      onChange={(event) => setApiKey(event.target.value)}
      placeholder="Paste API key"
      autoComplete="new-password"
      autoCapitalize="none"
      spellCheck={false}
      aria-describedby="ai-api-key-status"
    />
    <button type="submit" disabled={!apiKey.trim() || submitting}>
      {submitting ? "Submitting…" : "Submit API key"}
    </button>
    <span id="ai-api-key-status" className={message && !configured ? "error" : ""}
      aria-live="polite">{message || (configured ? "Configured" : "Not configured")}</span>
  </form>;
}

