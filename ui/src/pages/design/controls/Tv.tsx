import type { Binding } from "../../../api";
import { Channels } from "../../../components/blocks";
import { Widget } from "../../../components/widgets";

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

/** Volume keys and mute. A set that takes a number gets the slider below them as well. */
const SOUND: readonly { command: string; label: string; args?: Record<string, unknown> }[] = [
  { command: "volume_down", label: "−" },
  { command: "volume_up", label: "+" },
  { command: "mute_toggle", label: "Mute" },
  // Only where the set has separate mute and unmute. `set_mute` takes a bool, and the generic
  // path would draw it as a checkbox with a Send button beside it — nobody thinks "mute, true".
  // Same reasoning as `CecLink`'s two power buttons.
  { command: "set_mute", label: "Mute on", args: { mute: true } },
  { command: "set_mute", label: "Mute off", args: { mute: false } },
];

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

  // The number this set can be put at, where it has one. A television that can only be nudged
  // declares no `set_volume` and gets the two keys and nothing else — a slider against a box
  // that cannot be told a level is a control that lies about where it is.
  const level = binding.commands.find((c) => c.name === "set_volume")
    ?.params.find((p) => p.name === "level");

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

  // The set's own sources — AirPlay, a built-in free-TV app — drawn beside the jacks because
  // that is where the television lists them.
  //
  // Deliberately not connections: nothing is wired to one, so the pathfinder must never be
  // handed one as a jack — it would solve a path to a socket that does not exist, and no room
  // is ever *routed* to AirPlay. Switching to one from here is a different act, and it is why
  // `select_source` exists beside `set_input`: somebody is standing in front of the television
  // choosing it. A set whose driver cannot do that declares no `select_source` and these stay a
  // readout, which is still worth drawing.
  const builtIn = (binding.values.built_in_sources as string[] | undefined) ?? [];
  const onSource = typeof binding.values.source === "string" ? binding.values.source : "";
  const canSelect = names.includes("select_source");

  return (
    <>
      <Row title="Power" keys={POWER} commands={names} busy={busy} send={send} />

      {/* One block, because it is one thing: the keys a set has, and the number it can be put
          at where it has one. `set_volume` fell to the generic path before this, which drew it
          as its own card halfway down the pane — a slider for the sound, nowhere near the
          buttons for the sound. */}
      {(SOUND.some((k) => names.includes(k.command)) || level) && (
        <div className="ctl-cmd">
          <label>Sound</label>
          <div className="ctl-row wrap">
            {SOUND.filter((k) => names.includes(k.command)).map((k) => (
              <button key={k.label} className="act" disabled={busy === k.command}
                      onClick={() => send(k.command, k.args)}>
                {k.label}
              </button>
            ))}
          </div>
          {/* Follows the device rather than the last thing this pane asked for: `liveKey` is
              the state `set_volume` lands in, so turning the sound up anywhere else moves this
              slider too. */}
          {level && (
            <Widget param={level} binding={binding} busy={busy === "set_volume"}
                    liveKey="volume"
                    onCommit={(v) => send("set_volume", { level: v })} />
          )}
        </div>
      )}

      {/* The same wall of tiles a media player's channels are drawn as, without artwork: an
          input has no logo, and `Channels` already falls back to the name for the ones that do
          not — an HDMI port is that case for the same reason a bare tuner is. A dropdown here
          was the one control on this pane you had to open before you could see what it held. */}
      {(inputs.length > 0 || builtIn.length > 0) && (
        <Channels
          title="Inputs"
          apps={[...inputs.map((_, i) => named(i)), ...builtIn]}
          playing={onSource || (on >= 0 ? named(on) : undefined)}
          busy={busy === "set_input"}
          // The set's own are past the end of the jack list, and that index is what tells them
          // apart — a name comparison would break on a television with an HDMI port somebody
          // renamed "AirPlay".
          why={(app, i) => (i < inputs.length || canSelect
            ? null
            : `${app} is one of this set's own sources. This driver cannot switch to it — a `
              + "phone or the set's own remote does.")}
          // Two commands, because they are two different things. A jack is a signal connection
          // and goes by the number a project was wired against — the contract says u32, and the
          // controller refuses "1002" as the wrong type rather than guessing. One of the set's
          // own goes by the name the set draws, which is the same string it reports back.
          send={(app, i) => (i < inputs.length
            ? send("set_input", { connection: Number(inputs[i]) })
            : send("select_source", { source: app }))}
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
