import type { ReactNode } from "react";

/** A row of tabs, one of them on.
 *
 *  Four panes had written this out for themselves, which is four places for the selected
 *  class, the `aria-pressed` and the capitalisation to disagree. The class name stays a prop
 *  because the strips are styled differently — a detail pane's tabs are not a palette's — and
 *  that is a stylesheet decision rather than a different component.
 */
export function Tabs<T extends string>({ tabs, value, onChange, className = "detail-tabs",
                                         children }: {
  tabs: readonly { id: T; label: ReactNode }[];
  value: T;
  onChange: (id: T) => void;
  className?: string;
  /** Anything that belongs on the strip beside the tabs — a close button, a spacer. */
  children?: ReactNode;
}) {
  return (
    <div className={className}>
      {tabs.map((t) => (
        <button key={t.id} className={value === t.id ? "on" : ""}
                aria-pressed={value === t.id}
                onClick={() => onChange(t.id)}>
          {t.label}
        </button>
      ))}
      {children}
    </div>
  );
}

/** `properties` → `Properties`. What every tab strip here was doing inline. */
export const titled = (s: string) => s[0].toUpperCase() + s.slice(1);
