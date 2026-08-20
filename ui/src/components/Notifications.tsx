/**
 * What the house has to say, in the top bar.
 *
 * The first of these is a hub reporting that something was paired to it in the vendor's own
 * app — a bulb screwed in and set up in the Hue app, which the bridge knows about and Juno
 * does not. It is deliberately not adopted on its arrival: a coordinator listing hardware is
 * not consent to put it in somebody's house, and a flatmate pairing their own lamp to the same
 * bridge should not silently gain a device here. So it is a sentence with two buttons.
 *
 * There is no notification socket. The list is a view like every other one, and the
 * controller's revision stream already says when to re-read it.
 */

import { useCallback, useEffect, useRef, useState } from "react";
import { Bell } from "lucide-react";
import { api, type Notification } from "../api";
import { useHouseEvents } from "../lib/ui";

/** Somebody pressed Adopt. System Design owns the wizard, so it is asked to open one. */
export const ADOPT_FROM_HUB_EVENT = "juno:adopt-from-hub";

export function adoptFromHub(device: number) {
  window.dispatchEvent(new CustomEvent<number>(ADOPT_FROM_HUB_EVENT, { detail: device }));
}

/** Somebody pressed Show on a thing the controller found on the network. */
export const SHOW_DISCOVERY_EVENT = "juno:show-discovery";

export function showDiscovery() {
  window.dispatchEvent(new Event(SHOW_DISCOVERY_EVENT));
}

export function Notifications() {
  const [items, setItems] = useState<Notification[]>([]);
  const [open, setOpen] = useState(false);
  const box = useRef<HTMLDivElement>(null);

  const read = useCallback(() => {
    void api.notifications().then((r) => setItems(r.notifications ?? [])).catch(() => {});
  }, []);
  useEffect(read, [read]);
  useHouseEvents(read);

  // Clicking anywhere else closes it. A panel that only closes by pressing the same button
  // again is the kind of thing you end up with three of.
  useEffect(() => {
    if (!open) return;
    const away = (e: MouseEvent) => {
      if (!box.current?.contains(e.target as Node)) setOpen(false);
    };
    window.addEventListener("mousedown", away);
    return () => window.removeEventListener("mousedown", away);
  }, [open]);

  const dismiss = async (id?: number) => {
    await api.dismissNotification(id);
    read();
  };

  return (
    <div className="notify" ref={box}>
      <button
        className={`notify-bell${items.length ? " unread" : ""}`}
        onClick={() => setOpen((o) => !o)}
        title={items.length ? `${items.length} unread` : "Nothing new"}
        aria-label={items.length ? `${items.length} unread notifications` : "Notifications"}
      >
        <Bell size={14} />
        {items.length > 0 && <span className="notify-count">{items.length}</span>}
      </button>

      {open && (
        <div className="notify-list" role="dialog" aria-label="Notifications">
          {items.length === 0 ? (
            <p className="empty">Nothing new.</p>
          ) : (
            <>
              {items.map((n) => (
                <div key={n.id} className="notify-item">
                  <b>{n.title}</b>
                  <p>{n.body}</p>
                  <div className="notify-actions">
                    {/* Adopting is the existing wizard, seeded with the hub. Dismissing first
                        so the prompt does not sit there unread behind the dialog it opened. */}
                    {/* The controller found something on the network. Both the Install and
                        the Add buttons for it already exist on the Discovery pane and the row
                        is right there, so this opens that rather than growing a second, worse
                        copy of them in a dropdown. */}
                    {n.kind === "device_found" && (
                      <button
                        className="primary"
                        onClick={() => {
                          void dismiss(n.id);
                          setOpen(false);
                          showDiscovery();
                        }}
                      >
                        Show…
                      </button>
                    )}
                    {n.kind === "device_added" && n.device !== undefined && (
                      <button
                        className="primary"
                        onClick={() => {
                          const hub = n.device!;
                          void dismiss(n.id);
                          setOpen(false);
                          adoptFromHub(hub);
                        }}
                      >
                        Adopt…
                      </button>
                    )}
                    <button onClick={() => void dismiss(n.id)}>Dismiss</button>
                  </div>
                </div>
              ))}
              <button className="notify-clear" onClick={() => void dismiss()}>
                Clear all
              </button>
            </>
          )}
        </div>
      )}
    </div>
  );
}
