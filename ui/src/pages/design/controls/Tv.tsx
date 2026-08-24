import type { Binding } from "../../../api";
import { Channels } from "../../../components/blocks";

/** A row of buttons in one fixed order, drawn from what the set declares.
 *
 *  The same idea as `Transport`, which does this for play and the skips, and for the same
 *  reason: a row that followed the contract's own order would put Off between On and Mute on
 *  one television and not on another. `label` is the word rather than the command, because
 *  nobody thinks "power toggle" and a screen that says it is a screen written by whoever wrote
 *  the contract.
 */
function Row({ title, keys, commands, busy, send }: {
  title: string;
  keys: readonly { command: string; label: string; args?: Record<string, unknown> }[];
  commands: readonly string[];
  busy: string | null;
  send: (command: string, args?: Record<string, unknown>) => void;
}) {
  const shown = keys.filter((k) => commands.includes(k.command));
  if (shown.length === 0) return null;
  return (
    <div className="ctl-cmd">
      <label>{title}</label>
      <div className="ctl-row wrap">
        {shown.map((k) => (
          <button key={k.label} className="act" disabled={busy === k.command}
                  onClick={() => send(k.command, k.args)}>
            {k.label}
          </button>
        ))}
      </div>
    </div>
  );
}

const POWER = [
  { command: "on", label: "On" },
  { command: "off", label: "Off" },
  { command: "power_toggle", label: "Power" },
] as const;

const SOUND = [
  { command: "volume_down", label: "−" },
  { command: "volume_up", label: "+" },
  { command: "mute_toggle", label: "Mute" },
  // Only where the set has separate mute and unmute. `set_mute` takes a bool, and the generic
  // path would draw it as a checkbox with a Send button beside it — nobody thinks "mute, true".
  // Same reasoning as `CecLink`'s two power buttons.
  { command: "set_mute", label: "Mute on", args: { mute: true } },
  { command: "set_mute", label: "Mute off", args: { mute: false } },
] as const;

/**
 * A television: power, sound, and which input it is showing.
 *
 * The half of a set-top-box-with-a-screen that is not a `media_player`, and drawn from the same
 * parts — see `components/blocks`. A `tv` had no pane of its own, so it fell to the generic
 * path: power as three bare buttons in the strip at the top, mute as a checkbox halfway down,
 * and the inputs as a dropdown. Which is a control surface, but not the same one as the
 * streamer sitting in the same device on the same screen, and the two are read together.
 *
 * Nothing here is per-vendor. A Roku TV and a VIZIO declare the same contract and get the same
 * pane; what differs is which commands each declares, which is what decides what is drawn. A
 * set with no discrete power gets one Power button rather than two dead ones.
 */
export function Tv({ binding, busy, send }: {
  binding: Binding; busy: string | null;
  send: (command: string, args?: Record<string, unknown>) => void;
}) {
  const names = binding.commands.map((c) => c.name);

  // The inputs this set reported, not the ones its manifest guessed — core resolves that before
  // this is handed the parameter, so a three-port panel offers three. The values are connection
  // ids because that is what a project was wired against; `titles` is what to put on the tile.
  const input = binding.commands.find((c) => c.name === "set_input")
    ?.params.find((p) => p.name === "connection");
  const inputs = input?.values ?? [];
  const named = (i: number) => input?.titles?.[i] ?? inputs[i];
  // What it is on now, matched by id and answered as the title, because that is what the tiles
  // are keyed on.
  const on = inputs.indexOf(String(binding.values.connection));

  return (
    <>
      <Row title="Power" keys={POWER} commands={names} busy={busy} send={send} />
      <Row title="Sound" keys={SOUND} commands={names} busy={busy} send={send} />

      {/* The same wall of tiles a media player's channels are drawn as, without artwork: an
          input has no logo, and `Channels` already falls back to the name for the ones that do
          not — an HDMI port is that case for the same reason a bare tuner is. A dropdown here
          was the one control on this pane you had to open before you could see what it held. */}
      {inputs.length > 0 && (
        <Channels
          title="Inputs"
          apps={inputs.map((_, i) => named(i))}
          playing={on >= 0 ? named(on) : undefined}
          busy={busy === "set_input"}
          // By position, and back down the wire as the number it is. The contract says u32 and
          // the controller refuses "1002" as the wrong type rather than guessing.
          send={(_, i) => send("set_input", { connection: Number(inputs[i]) })}
        />
      )}

      {/* Only where there is no list to pick from. `pulse_input` is the fallback for a set that
          cannot be told which input to show, and beside a wall of them it is a button that
          moves the television somewhere nobody asked for. */}
      {inputs.length === 0 && (
        <Row title="Inputs" keys={[{ command: "pulse_input", label: "Next input" }]}
             commands={names} busy={busy} send={send} />
      )}
    </>
  );
}
