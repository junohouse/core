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

/** The bar under the app's own tabs: what this section is, the pages inside it, and whatever
 *  else belongs on the strip.
 *
 *  A top-level tab that is really several pages gets one of these rather than inventing its
 *  own — AI Configuration had the only one, spelled out in its own markup and its own
 *  stylesheet, and People needed the same thing the week after. Styled by `.subnav` in
 *  `base.css`, beside `.tabs`, because this is app chrome rather than any one page's layout.
 */
export function SubNav<T extends string>({ title, detail, tabs, value, onChange, children }: {
  title: string;
  detail?: string;
  tabs: readonly { id: T; label: ReactNode }[];
  value: T;
  onChange: (id: T) => void;
  /** Anything that belongs on the right of the strip — a key field, a refresh button. */
  children?: ReactNode;
}) {
  return (
    <nav className="subnav" aria-label={`${title} pages`}>
      <div className="subnav-title"><b>{title}</b>{detail && <span>{detail}</span>}</div>
      <div className="subnav-tabs">
        {tabs.map((t) => (
          <button key={t.id} className={value === t.id ? "on" : ""}
                  aria-current={value === t.id ? "page" : undefined}
                  onClick={() => onChange(t.id)}>
            {t.label}
          </button>
        ))}
      </div>
      {children}
    </nav>
  );
}
