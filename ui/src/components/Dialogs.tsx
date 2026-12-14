import * as AlertDialog from "@radix-ui/react-alert-dialog";
import * as Dialog from "@radix-ui/react-dialog";
import * as Tooltip from "@radix-ui/react-tooltip";
import { createContext, useCallback, useContext, useMemo, useRef, useState } from "react";

/** A hint that appears while you are still moving.
 *
 *  The browser's own `title` takes about a second of holding still before it shows anything,
 *  which is longer than anyone waits over a row they are dragging — so the explanation of what
 *  a drag does was, in practice, invisible. This shows in 120ms, is styled like the rest of
 *  this UI rather than like the OS, and keeps the keyboard and screen-reader wiring that
 *  `title` gives away when you replace it with a div.
 *
 *      <Tip text="Drag onto a room"><div className="item">…</div></Tip>
 */
export function Tip({ text, children, side = "top" }: {
  text: React.ReactNode; children: React.ReactNode;
  side?: "top" | "right" | "bottom" | "left";
}) {
  if (!text) return <>{children}</>;
  return (
    <Tooltip.Root>
      <Tooltip.Trigger asChild>{children}</Tooltip.Trigger>
      <Tooltip.Portal>
        <Tooltip.Content className="tip" side={side} sideOffset={6} collisionPadding={8}>
          {text}
          <Tooltip.Arrow className="tip-arrow" width={9} height={5} />
        </Tooltip.Content>
      </Tooltip.Portal>
    </Tooltip.Root>
  );
}

/** `prompt()` and `confirm()`, as dialogs that belong to this application.
 *
 * The browser's own are unstyleable, look like a phishing attempt in a dark UI, and on some
 * platforms are suppressed entirely — a "Remove?" that silently answers no is worse than one
 * that looks wrong. Radix does the parts worth not writing again: focus trapping, restoring
 * focus on close, Escape, scroll locking, and the aria wiring.
 *
 * The API is the one they replace, so a call site reads the same:
 *
 *   const { ask, confirm } = useDialog();
 *   const name = await ask({ title: "Room name" });
 *   if (await confirm({ title: "Remove Kitchen?", danger: true })) …
 */
type AskOpts = {
  title: string;
  description?: string;
  placeholder?: string;
  initial?: string;
  confirmLabel?: string;
  /** A credential: masked as it is typed, and kept out of the browser's autofill. */
  secret?: boolean;
  /** Turns the field into a combo box: type to filter, click or arrow-and-Enter to take one.
   *  A name that matches nothing is still returned — the caller decides whether that means
   *  "no" or "make it", because only the caller knows what the name is for. */
  options?: string[];
};

type ConfirmOpts = {
  title: string;
  description?: string;
  confirmLabel?: string;
  /** A destructive action, styled as one. */
  danger?: boolean;
};

/** Something to read rather than answer: what a device announced, what a driver is.
 *
 *  Here rather than built where it is needed, because a popup somebody assembles locally is
 *  a popup that looks like itself — which is how there came to be two dialog surfaces before
 *  this was one API. */
type ChooseOpts = {
  title: string;
  description?: string;
  options: { id: string; label: string; detail?: string }[];
};

type InfoOpts = {
  title: string;
  /** One line under the title. The plain-language part. */
  summary?: string;
  /** Label and value, in order. Values are shown monospaced: they are identifiers. */
  rows?: [string, string][];
};

type Api = {
  ask: (o: AskOpts) => Promise<string | null>;
  confirm: (o: ConfirmOpts) => Promise<boolean>;
  /** One of a short, known set — resolves to the chosen `id`, or `null` if it was dismissed.
   *
   *  Not `ask` with `options`: that is a text field that suggests, and what it returns is
   *  whatever was typed. This is a real fork with consequences on both sides — which way a
   *  device is reached, say — so each answer is a button carrying its own line of what it
   *  means, and there is nothing to type. */
  choose: (o: ChooseOpts) => Promise<string | null>;
  info: (o: InfoOpts) => void;
};

const Ctx = createContext<Api>({
  ask: async () => null,
  confirm: async () => false,
  choose: async () => null,
  info: () => {},
});

export function useDialog() {
  return useContext(Ctx);
}

type AskState = AskOpts & { resolve: (v: string | null) => void };
type ChooseState = ChooseOpts & { resolve: (v: string | null) => void };
type ConfirmState = ConfirmOpts & { resolve: (v: boolean) => void };

export function Dialogs({ children }: { children: React.ReactNode }) {
  const [ask, setAsk] = useState<AskState | null>(null);
  const [confirmState, setConfirm] = useState<ConfirmState | null>(null);
  const [chooseState, setChoose] = useState<ChooseState | null>(null);
  const [infoState, setInfo] = useState<InfoOpts | null>(null);
  const [value, setValue] = useState("");
  // Which suggestion the arrow keys are on; -1 is the text field itself.
  const [highlight, setHighlight] = useState(-1);
  // Held so the resolver still runs when Radix closes the dialog itself — Escape, the overlay,
  // or the close button. A promise nobody resolves leaves the caller waiting for ever.
  const pending = useRef<(() => void) | null>(null);

  const api = useMemo<Api>(() => ({
    ask: (o) =>
      new Promise((resolve) => {
        setValue(o.initial ?? "");
        setHighlight(-1);
        pending.current = () => resolve(null);
        setAsk({ ...o, resolve });
      }),
    confirm: (o) =>
      new Promise((resolve) => {
        pending.current = () => resolve(false);
        setConfirm({ ...o, resolve });
      }),
    choose: (o) =>
      new Promise((resolve) => {
        pending.current = () => resolve(null);
        setChoose({ ...o, resolve });
      }),
    // Nothing to resolve: there is no answer, only a Close.
    info: (o) => setInfo(o),
  }), []);

  // Substring rather than prefix: "kitchen" should find "Upstairs Kitchen", which is how
  // anyone who names rooms by floor would look for it.
  const matches = useMemo(() => {
    const all = ask?.options ?? [];
    const q = value.trim().toLowerCase();
    return q ? all.filter((o) => o.toLowerCase().includes(q)) : all;
  }, [ask, value]);

  const closeAsk = useCallback((submit: boolean) => {
    setAsk((cur) => {
      if (cur) {
        pending.current = null;
        const text = value.trim();
        cur.resolve(submit && text ? text : null);
      }
      return null;
    });
  }, [value]);

  return (
    <Ctx.Provider value={api}>
      {/* One provider for every `Tip` below it: 120ms to the first, then instant while the
          pointer keeps moving between them, which is what makes a toolbar readable. */}
      <Tooltip.Provider delayDuration={120} skipDelayDuration={400}>
        {children}
      </Tooltip.Provider>

      <Dialog.Root
        open={!!ask}
        onOpenChange={(open) => {
          if (!open) {
            // Radix closed it — Escape, the overlay, or the X. Answer the caller.
            pending.current?.();
            pending.current = null;
            setAsk(null);
          }
        }}
      >
        <Dialog.Portal>
          <Dialog.Overlay className="dlg-overlay" />
          <Dialog.Content className="dlg" onOpenAutoFocus={(e) => {
            // Focus the field, not the first button, so typing works immediately.
            e.preventDefault();
            const root = e.currentTarget as HTMLElement | null;
            root?.querySelector("input")?.focus();
          }}>
            <Dialog.Title className="dlg-title">{ask?.title}</Dialog.Title>
            {ask?.description
              ? <Dialog.Description className="dlg-desc">{ask.description}</Dialog.Description>
              // Radix warns without one, and an empty description is better than a fake
              // sentence read aloud to someone using a screen reader.
              : <Dialog.Description className="sr-only">{ask?.title}</Dialog.Description>}

            <form onSubmit={(e) => { e.preventDefault(); closeAsk(true); }}>
              <input
                className="dlg-input"
                value={value}
                type={ask?.secret ? "password" : undefined}
                autoComplete={ask?.secret ? "off" : undefined}
                placeholder={ask?.placeholder}
                role={ask?.options ? "combobox" : undefined}
                aria-expanded={ask?.options ? matches.length > 0 : undefined}
                aria-autocomplete={ask?.options ? "list" : undefined}
                onChange={(e) => { setValue(e.target.value); setHighlight(-1); }}
                onKeyDown={(e) => {
                  if (!ask?.options || matches.length === 0) return;
                  if (e.key === "ArrowDown") {
                    e.preventDefault();
                    setHighlight((h) => Math.min(h + 1, matches.length - 1));
                  } else if (e.key === "ArrowUp") {
                    // -1 is "back in the text field", so typing a new name is one key away.
                    e.preventDefault();
                    setHighlight((h) => Math.max(h - 1, -1));
                  } else if (e.key === "Enter" && highlight >= 0) {
                    // Enter takes the highlighted row rather than submitting what was typed,
                    // which is half a room name at that point.
                    e.preventDefault();
                    setValue(matches[highlight]!);
                    setHighlight(-1);
                  }
                }}
              />
              {ask?.options && matches.length > 0 && (
                <ul className="dlg-opts" role="listbox">
                  {matches.map((o, i) => (
                    <li key={o} role="option" aria-selected={i === highlight}
                        className={i === highlight ? "on" : ""}
                        // mousedown, not click: the input blurs first otherwise and the list
                        // is gone before the click lands.
                        onMouseDown={(e) => { e.preventDefault(); setValue(o); setHighlight(-1); }}>
                      {o}
                    </li>
                  ))}
                </ul>
              )}
              <div className="dlg-row">
                <button type="button" className="act" onClick={() => closeAsk(false)}>
                  Cancel
                </button>
                <button type="submit" className="act primary" disabled={!value.trim()}>
                  {ask?.confirmLabel ?? "OK"}
                </button>
              </div>
            </form>
          </Dialog.Content>
        </Dialog.Portal>
      </Dialog.Root>

      <AlertDialog.Root
        open={!!confirmState}
        onOpenChange={(open) => {
          if (!open) {
            pending.current?.();
            pending.current = null;
            setConfirm(null);
          }
        }}
      >
        <AlertDialog.Portal>
          <AlertDialog.Overlay className="dlg-overlay" />
          <AlertDialog.Content className="dlg">
            <AlertDialog.Title className="dlg-title">{confirmState?.title}</AlertDialog.Title>
            <AlertDialog.Description className={confirmState?.description ? "dlg-desc" : "sr-only"}>
              {confirmState?.description ?? confirmState?.title}
            </AlertDialog.Description>
            <div className="dlg-row">
              <AlertDialog.Cancel asChild>
                <button className="act" onClick={() => {
                  pending.current = null;
                  confirmState?.resolve(false);
                }}>Cancel</button>
              </AlertDialog.Cancel>
              <AlertDialog.Action asChild>
                <button
                  className={"act " + (confirmState?.danger ? "danger" : "primary")}
                  onClick={() => {
                    pending.current = null;
                    confirmState?.resolve(true);
                  }}
                >
                  {confirmState?.confirmLabel ?? "Confirm"}
                </button>
              </AlertDialog.Action>
            </div>
          </AlertDialog.Content>
        </AlertDialog.Portal>
      </AlertDialog.Root>

      {/* A fork. Every answer is on screen at once with its consequence beside it, because
          the point of asking is that the two are not interchangeable. */}
      <Dialog.Root
        open={!!chooseState}
        onOpenChange={(open) => {
          if (!open) {
            pending.current?.();
            pending.current = null;
            setChoose(null);
          }
        }}
      >
        <Dialog.Portal>
          <Dialog.Overlay className="dlg-overlay" />
          <Dialog.Content className="dlg">
            <Dialog.Title className="dlg-title">{chooseState?.title}</Dialog.Title>
            <Dialog.Description className={chooseState?.description ? "dlg-desc" : "sr-only"}>
              {chooseState?.description ?? chooseState?.title}
            </Dialog.Description>
            <div className="dlg-choices">
              {chooseState?.options.map((o) => (
                <button key={o.id} className="dlg-choice" onClick={() => {
                  pending.current = null;
                  chooseState.resolve(o.id);
                  setChoose(null);
                }}>
                  <span className="label">{o.label}</span>
                  {o.detail && <span className="sub">{o.detail}</span>}
                </button>
              ))}
            </div>
          </Dialog.Content>
        </Dialog.Portal>
      </Dialog.Root>

      {/* A dialog with nothing to decide. `AlertDialog` is the wrong primitive for that — it
          exists to interrupt — so this is the ordinary one, with the same head bar the setup
          wizard uses so a titled popup is a titled popup wherever you meet it. */}
      <Dialog.Root open={!!infoState} onOpenChange={(open) => !open && setInfo(null)}>
        <Dialog.Portal>
          <Dialog.Overlay className="dlg-overlay" />
          <Dialog.Content className="dlg">
            <div className="modal-head">
              <Dialog.Title asChild><h2>{infoState?.title}</h2></Dialog.Title>
              <Dialog.Close aria-label="Close">✕</Dialog.Close>
            </div>
            <Dialog.Description className="sr-only">
              {infoState?.summary ?? infoState?.title}
            </Dialog.Description>
            <div className="dlg-info">
              {infoState?.summary && <span className="sub">{infoState.summary}</span>}
              {!!infoState?.rows?.length && (
                <table>
                  <tbody>
                    {infoState.rows.map(([label, value]) => (
                      <tr key={label}><td>{label}</td><td>{value}</td></tr>
                    ))}
                  </tbody>
                </table>
              )}
            </div>
          </Dialog.Content>
        </Dialog.Portal>
      </Dialog.Root>
    </Ctx.Provider>
  );
}
