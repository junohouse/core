import { useCallback, useEffect, useState } from "react";
import { api, type DriverLogLevel } from "../../api";
import { Picker } from "../../components/fields";

const LEVELS = ["error", "warn", "info", "debug", "trace"] as const;

/** What each level is for, so the choice is not five words with no shape.
 *
 *  On the dropdown rather than in a paragraph above it: a hint beside the option is read at the
 *  moment somebody is choosing, and a legend is read never. This is what [`Picker`] exists for
 *  and a native `select` cannot do. */
const MEANS: Record<(typeof LEVELS)[number], string> = {
  error: "only what failed",
  warn: "and what looks wrong",
  info: "and what it did",
  debug: "and how it decided",
  trace: "everything, frame by frame",
};

/** Where a driver's level actually lives.
 *
 *  Core's, not this page's: `POST /log-levels` writes it through to the store the moment it is
 *  set, and a controller restarted mid-investigation comes back at the level somebody was
 *  watching at. Which is what makes it safe to offer the same control in two places — the
 *  popup here and a device's own Logs tab are two views of one value, not two settings that
 *  can disagree.
 */
export function useDriverLevels() {
  const [drivers, setDrivers] = useState<DriverLogLevel[]>([]);
  // Not on the house's event stream: a level changes a few times an hour at the very most, and
  // re-reading the list on every sensor report would be a request per frame for an answer that
  // has not moved.
  const reload = useCallback(async () => {
    const result = await api.logLevels();
    if (!result.error) setDrivers(result.drivers);
  }, []);
  useEffect(() => { void reload(); }, [reload]);
  return { drivers, reload };
}

/** One driver's level, wherever somebody is looking at that driver.
 *
 *  Only a driver that declared a level in its manifest gets the dropdown. The rest are shown at
 *  the level they sit at and left alone: a menu that silently changes nothing is worse than no
 *  menu, and the honest thing to say is that this driver never offered the choice. */
export function DriverLevelPicker({ driver, onChange }: {
  driver: DriverLogLevel;
  onChange: () => Promise<void>;
}) {
  const [saving, setSaving] = useState(false);
  const [failed, setFailed] = useState<string | null>(null);

  const set = async (level: string | null) => {
    setSaving(true);
    setFailed(null);
    try {
      const result = await api.setLogLevel(driver.driver_id, level);
      if (result.error) setFailed(result.error);
      await onChange();
    } catch (e) {
      setFailed(String(e));
    } finally {
      setSaving(false);
    }
  };

  if (!driver.adjustable) {
    return <span className="small dim log-level-fixed"
                 title="This driver's manifest does not declare a log level">
      {driver.level} · fixed
    </span>;
  }

  return <>
    <Picker value={driver.level} disabled={saving} width={132}
            onChange={(level) => void set(level)}
            options={LEVELS.map((level) => ({
              id: level as string, label: level, hint: MEANS[level],
            }))} />
    {/* Only when there is something to undo. Clearing hands the driver back to its manifest
        rather than pinning that value as a choice somebody made. */}
    <button className="link" disabled={!driver.chosen || saving} onClick={() => void set(null)}>
      {driver.chosen ? "Reset" : "Default"}
    </button>
    {failed && <span className="log-levels-failed">{failed}</span>}
  </>;
}

/** Every driver's level, as a page of its own.
 *
 *  It was a strip that unfolded under the filter bar and pushed the log down the screen, which
 *  is the one thing somebody setting a level is watching. A dialog leaves the sheet where it
 *  is, and gives the list room to be read: a name, how many devices are behind it, and what it
 *  is allowed to say.
 */
export function DriverLevelsDialog({ drivers, onChange, onClose }: {
  drivers: DriverLogLevel[];
  onChange: () => Promise<void>;
  onClose: () => void;
}) {
  return <div className="scrim" onMouseDown={onClose}>
    <div className="modal log-levels-modal" onMouseDown={(e) => e.stopPropagation()}
         role="dialog" aria-modal="true" aria-label="Driver log levels">
      <div className="modal-head">
        <h2>Driver log levels</h2>
        <span className="sub">what each driver is allowed to say</span>
        <button aria-label="Close" onClick={onClose}>✕</button>
      </div>

      <div className="log-levels">
        <p className="small dim">
          Anything a driver prints rather than logs is taken as <b>debug</b> and held to this
          too. Core's own account of a device — that it stopped answering, that a command
          failed — is not a driver's line and is always kept.
        </p>
        {drivers.length === 0
          ? <p className="empty">No drivers installed.</p>
          : <div className="log-levels-rows">
              {drivers.map((driver) => <div key={driver.driver_id} className="log-level-row">
                <span className="log-level-name" title={driver.driver_id}>{driver.name}</span>
                <span className="small dim">
                  {driver.devices === 1 ? "1 device" : `${driver.devices} devices`}
                </span>
                <DriverLevelPicker driver={driver} onChange={onChange} />
              </div>)}
            </div>}
      </div>
    </div>
  </div>;
}
