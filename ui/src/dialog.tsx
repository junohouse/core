import * as AlertDialog from "@radix-ui/react-alert-dialog";
import * as Dialog from "@radix-ui/react-dialog";
import { createContext, useCallback, useContext, useMemo, useRef, useState } from "react";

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
};

type ConfirmOpts = {
  title: string;
  description?: string;
  confirmLabel?: string;
  /** A destructive action, styled as one. */
  danger?: boolean;
};

type Api = {
  ask: (o: AskOpts) => Promise<string | null>;
  confirm: (o: ConfirmOpts) => Promise<boolean>;
};

const Ctx = createContext<Api>({
  ask: async () => null,
  confirm: async () => false,
});

export function useDialog() {
  return useContext(Ctx);
}

type AskState = AskOpts & { resolve: (v: string | null) => void };
type ConfirmState = ConfirmOpts & { resolve: (v: boolean) => void };

export function Dialogs({ children }: { children: React.ReactNode }) {
  const [ask, setAsk] = useState<AskState | null>(null);
  const [confirmState, setConfirm] = useState<ConfirmState | null>(null);
  const [value, setValue] = useState("");
  // Held so the resolver still runs when Radix closes the dialog itself — Escape, the overlay,
  // or the close button. A promise nobody resolves leaves the caller waiting for ever.
  const pending = useRef<(() => void) | null>(null);

  const api = useMemo<Api>(() => ({
    ask: (o) =>
      new Promise((resolve) => {
        setValue(o.initial ?? "");
        pending.current = () => resolve(null);
        setAsk({ ...o, resolve });
      }),
    confirm: (o) =>
      new Promise((resolve) => {
        pending.current = () => resolve(false);
        setConfirm({ ...o, resolve });
      }),
  }), []);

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
      {children}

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
                placeholder={ask?.placeholder}
                onChange={(e) => setValue(e.target.value)}
              />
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
    </Ctx.Provider>
  );
}
