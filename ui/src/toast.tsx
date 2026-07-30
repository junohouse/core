import { createContext, useCallback, useContext, useMemo, useState } from "react";

/** A short-lived message. Failures stay until dismissed; successes go on their own.
 *
 * Something that failed is something someone has to read. A remove that was refused because a
 * bridge still has lights behind it is the whole answer to "why is it still there", and
 * putting that in a line of state that the next render clears is how it gets missed.
 */
type Toast = { id: number; kind: "ok" | "err"; text: string };

const Ctx = createContext<(kind: "ok" | "err", text: string) => void>(() => {});

/** `const toast = useToast(); toast("err", "…")` */
export function useToast() {
  return useContext(Ctx);
}

export function Toasts({ children }: { children: React.ReactNode }) {
  const [items, setItems] = useState<Toast[]>([]);

  const push = useCallback((kind: "ok" | "err", text: string) => {
    const id = Date.now() + Math.random();
    setItems((prev) => [...prev, { id, kind, text }]);
    // Errors are not dismissed for you. A message that removes itself before it has been read
    // is the same as no message.
    if (kind === "ok") {
      setTimeout(() => setItems((prev) => prev.filter((t) => t.id !== id)), 3000);
    }
  }, []);

  const value = useMemo(() => push, [push]);

  return (
    <Ctx.Provider value={value}>
      {children}
      <div className="toasts">
        {items.map((t) => (
          <div key={t.id} className={"toast " + t.kind} onClick={() =>
            setItems((prev) => prev.filter((x) => x.id !== t.id))}>
            <span>{t.text}</span>
            <button aria-label="Dismiss">×</button>
          </div>
        ))}
      </div>
    </Ctx.Provider>
  );
}
