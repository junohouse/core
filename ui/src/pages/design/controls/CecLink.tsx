import type { Binding } from "../../../api";
import { Tip } from "../../../components/Dialogs";

/** A screen's HDMI-CEC line to its television.
 *
 *  Three buttons rather than the generic path's `tv_power` with a checkbox beside it: nobody
 *  thinks "power, true", they think "on". Which is the whole reason this is its own device — on
 *  the screen these read as ways to turn the *screen* off.
 *
 *  Struck out when core says the link is not the control path, and still pressable, because the
 *  wire has not gone anywhere and sending one press is how you test it.
 */
export function CecLink({ binding, busy, send }: {
  binding: Binding; busy: string | null;
  send: (command: string, args?: Record<string, unknown>) => void;
}) {
  const names = binding.commands.map((c) => c.name);
  const cec = binding.cec;
  const stoodDown = cec ? !cec.in_use : false;

  const buttons: { label: string; command: string; args: Record<string, unknown> }[] = [
    ...(names.includes("tv_power")
      ? [{ label: "Television on", command: "tv_power", args: { on: true } },
         { label: "Television off", command: "tv_power", args: { on: false } }]
      : []),
    ...(names.includes("tv_select")
      ? [{ label: "Switch to this screen", command: "tv_select", args: {} }]
      : []),
  ];
  if (buttons.length === 0) return null;

  return (
    <div className={"ctl-cmd" + (stoodDown ? " struck" : "")}>
      <label>
        Over CEC
        {stoodDown && cec && (
          <Tip text={cec.why}><span className="tag">not in use</span></Tip>
        )}
      </label>
      <div className="ctl-row wrap">
        {buttons.map((b) => (
          <Tip key={b.label} text={stoodDown && cec ? cec.why : ""}>
            <button className="act" disabled={busy === b.command}
                    onClick={() => send(b.command, b.args)}>
              {b.label}
            </button>
          </Tip>
        ))}
      </div>
      <p className="hint">
        {stoodDown
          ? "Left here because the wire has not gone anywhere — one press is how you test it."
          : "One-way. CEC can wake the set and switch its input, and cannot tell you whether "
            + "either happened."}
      </p>
    </div>
  );
}
