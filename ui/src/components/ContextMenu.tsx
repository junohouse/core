import { useEffect, useRef, useState } from "react";

export type MenuItem = {
  label: string;
  icon?: React.ReactNode;
  onSelect?: () => void;
  danger?: boolean;
  disabled?: boolean;
  /** A separator: give it no label. */
  divider?: boolean;
};

/** A right-click menu, positioned where the click happened.
 *
 *  Installers expect one — it is how every tool of this shape works, and it keeps the
 *  common actions out of the property pane where they compete for attention. */
export function ContextMenu({ x, y, items, onClose }: {
  x: number; y: number; items: MenuItem[]; onClose: () => void;
}) {
  const ref = useRef<HTMLDivElement>(null);
  const [pos, setPos] = useState({ x, y });

  useEffect(() => {
    // Keep it on screen: a menu opened near the bottom edge should flip up, not be cut off.
    const el = ref.current;
    if (!el) return;
    const r = el.getBoundingClientRect();
    setPos({
      x: Math.min(x, window.innerWidth - r.width - 6),
      y: Math.min(y, window.innerHeight - r.height - 6),
    });
  }, [x, y]);

  useEffect(() => {
    // Dismiss on a click *outside* the menu. Closing on any mousedown looks equivalent and
    // is not: this listener runs in the capture phase, so it unmounts the button before its
    // own click event is dispatched, and every menu item silently does nothing.
    const maybeClose = (e: MouseEvent) => {
      if (!ref.current?.contains(e.target as Node)) onClose();
    };
    const key = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    window.addEventListener("mousedown", maybeClose, true);
    window.addEventListener("keydown", key);
    window.addEventListener("resize", onClose);
    return () => {
      window.removeEventListener("mousedown", maybeClose, true);
      window.removeEventListener("keydown", key);
      window.removeEventListener("resize", onClose);
    };
  }, [onClose]);

  return (
    <div ref={ref} className="ctx" style={{ left: pos.x, top: pos.y }} role="menu">
      {items.map((it, i) =>
        it.divider ? (
          <div className="ctx-div" key={i} />
        ) : (
          <button key={i} role="menuitem" disabled={it.disabled}
                  className={it.danger ? "danger" : ""}
                  onClick={() => { it.onSelect?.(); onClose(); }}>
            <span className="ctx-ic">{it.icon}</span>
            {it.label}
          </button>
        ),
      )}
    </div>
  );
}

/** Track where a context menu should open, and what it should contain. */
export function useContextMenu<T>() {
  const [open, setOpen] = useState<{ x: number; y: number; target: T } | null>(null);
  const show = (e: React.MouseEvent, target: T) => {
    e.preventDefault();
    e.stopPropagation();
    setOpen({ x: e.clientX, y: e.clientY, target });
  };
  return { open, show, close: () => setOpen(null) };
}
