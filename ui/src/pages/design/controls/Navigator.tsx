import type { Binding } from "../../../api";
import { Tip } from "../../../components/Dialogs";
import { DPad, Transport } from "../../../components/blocks";

/** A Juno screen. Two surfaces on one device, and they drive different things.
 *
 *  Everything above the line goes to the *page*: a d-pad press moves the cursor on the screen
 *  somebody is looking at, and Play plays what that screen is showing. Everything below it goes
 *  out over HDMI-CEC to the *television the screen is plugged into* — a different piece of
 *  hardware, reached over a different wire, by a different process on the Pi.
 *
 *  They were one undifferentiated list of buttons, which made `tv_power` look like a way to turn
 *  the screen off. It is not; it is the set.
 */
export function Navigator({ binding, busy, send }: {
  binding: Binding; busy: string | null;
  send: (command: string, args?: Record<string, unknown>) => void;
}) {
  // Whether the CEC half is the control path, and why not when it is not. Core's answer rather
  // than a guess from here: it depends on what else is in the room, which this pane is not
  // looking at.
  const cec = binding.cec;
  const stood_down = cec ? !cec.in_use : false;
  const names = binding.commands.map((c) => c.name);
  const keys = binding.commands.find((c) => c.name === "dpad")
    ?.params.find((p) => p.name === "key")?.values ?? [];
  // `tv_power` takes an on/off; `tv_select` takes nothing. Drawn as the three buttons somebody
  // would press rather than as a command with a checkbox beside it.
  const television: { label: string; command: string; args: Record<string, unknown> }[] = [
    ...(names.includes("tv_power")
      ? [{ label: "Television on", command: "tv_power", args: { on: true } },
         { label: "Television off", command: "tv_power", args: { on: false } }]
      : []),
    ...(names.includes("tv_select")
      ? [{ label: "Switch to this screen", command: "tv_select", args: {} }]
      : []),
  ];

  return (
    <>
      <DPad keys={keys} busy={busy === "dpad"} send={(key) => send("dpad", { key })}
            title="Navigate this screen" />
      <Transport commands={names} busy={busy} send={(c) => send(c)}
                 title="Playing on this screen" />

      {television.length > 0 && (
        <div className={"ctl-cmd" + (stood_down ? " struck" : "")}>
          <label>
            The television over CEC
            {stood_down && cec && (
              <Tip text={cec.why}>
                <span className="tag">not in use</span>
              </Tip>
            )}
          </label>
          <div className="ctl-row wrap">
            {television.map((t) => (
              // Still pressable while struck out. The switch says what drives the set normally;
              // it does not mean the wire has stopped working, and somebody testing a CEC link
              // needs to be able to send one press without turning the whole thing back on.
              <Tip key={t.label} text={stood_down && cec ? cec.why : ""}>
                <button className="act" disabled={busy === t.command}
                        onClick={() => send(t.command, t.args)}>
                  {t.label}
                </button>
              </Tip>
            ))}
          </div>
        </div>
      )}
    </>
  );
}
