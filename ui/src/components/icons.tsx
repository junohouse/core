import {
  Armchair, Bath, BedDouble, Blinds, Briefcase, Car, ChefHat, ChevronDown, ChevronRight,
  Fan,
  Camera, Cast, CircleDot, Compass, Cpu, Disc, Dumbbell, Gamepad, Gamepad2,
  Gauge, Lamp, Lightbulb, Link2, Lock, Mic, MonitorSpeaker, PanelsTopLeft, RadioTower, Router,
  Laptop, Plug, Radio, Sofa, ShieldCheck, Speaker, Thermometer, Trees, Tv, UtensilsCrossed,
  Volume2, WashingMachine, Warehouse,
} from "lucide-react";
import type { MouseEvent } from "react";
import type { LucideIcon } from "lucide-react";

/** An icon for a device class. Recognizing a thermostat at a glance is most of what a tree
 *  is for; text alone makes every row look the same. */
export function classIcon(kind: string, size = 14) {
  const p = { size, strokeWidth: 1.8 };
  switch (kind) {
    case "light": return <Lightbulb {...p} />;
    case "switch": return <Lamp {...p} />;
    case "bridge": return <Router {...p} />;
    case "thermostat": return <Thermometer {...p} />;
    case "sensor": return <Gauge {...p} />;
    case "keypad": return <CircleDot {...p} />;
    case "security_partition": return <ShieldCheck {...p} />;
    case "media_player": return <MonitorSpeaker {...p} />;
    case "tv": return <Tv {...p} />;
    // A screen somebody navigates, which is not a speaker — it fell to the default and looked
    // like one, beside the audio half of the same device, which also looked like one. A compass
    // rather than a monitor, because the panel is not the point: half the navigators in a house
    // are a set-top box with no screen of their own, and every other device in this list is
    // drawn as what it does rather than what it is made of.
    case "navigator": return <Compass {...p} />;
    // The audio half. Explicit rather than left to the default, so it stops being right by
    // accident on the day the default changes.
    case "media_output": return <Speaker {...p} />;
    // A CEC line is a way of pressing buttons at a television, which is what a remote is. The
    // same mark, because it is the same job down a different wire.
    case "cec_link": case "remote": return <Gamepad {...p} />;
    case "receiver": return <Volume2 {...p} />;
    case "relay": case "contact": return <Link2 {...p} />;
    case "ir_out": return <RadioTower {...p} />;
    // Products, not just bindings: a lock and a blind lead their own packages, and without a
    // case here they fell to the default and were drawn as speakers on the shelf.
    case "lock": return <Lock {...p} />;
    case "blind": return <Blinds {...p} />;
    case "fan": return <Fan {...p} />;
    case "voice_speaker": return <Mic {...p} />;
    case "serial_port": return <Cpu {...p} />;
    // Something with no control path — see the `input` contract. The plug is the fallback and
    // is drawn only where nobody has said what is on the end of the cable; `inputIcon` is what
    // a row that knows uses instead.
    case "input": return <Plug {...p} />;
    default: return <Speaker {...p} />;
  }
}

/** What is on the end of a Basic Input's cable, as a picture.
 *
 *  The `kind` a `juno.input` device reports — `console`, `disc`, `mac` — which is the whole
 *  reason that driver asks the question. A row of identical plug icons is a room with four
 *  things called Input in it, and the point of adding one is being able to tell them apart at a
 *  glance from across the room.
 *
 *  Falls back to the plug rather than guessing. The list of kinds is deliberately open — a house
 *  with a laser projector types its own — and a picture invented for a word nobody recognised
 *  would be worse than the honest neutral one.
 */
export function inputIcon(kind: string | undefined, size = 14) {
  const p = { size, strokeWidth: 1.8 };
  switch ((kind ?? "").toLowerCase()) {
    case "console": return <Gamepad2 {...p} />;
    case "disc": return <Disc {...p} />;
    case "computer": case "mac": return <Laptop {...p} />;
    case "streamer": case "cable box": return <MonitorSpeaker {...p} />;
    case "chromecast": return <Cast {...p} />;
    case "camera": return <Camera {...p} />;
    case "turntable": return <Radio {...p} />;
    default: return <Plug {...p} />;
  }
}

/** An icon per kind of room.
 *
 * Matched on the name rather than stored, so an existing house gets icons without anyone
 * editing it and a new room is right the moment it is named. A room called something we do
 * not recognize keeps the neutral panel icon — which is the honest answer, and better than
 * guessing wrong at a glance.
 */
const RULES: [RegExp, LucideIcon][] = [
  [/\b(kitchen|pantry|galley)\b/i, ChefHat],
  [/\b(dining|breakfast)\b/i, UtensilsCrossed],
  [/\b(living|lounge|family|sitting|den)\b/i, Sofa],
  [/\b(bed|bedroom|nursery|primary|master|guest)\b/i, BedDouble],
  [/\b(bath|shower|ensuite|powder|wc|toilet)\b/i, Bath],
  [/\b(office|study|desk|work)\b/i, Briefcase],
  [/\b(theater|theatre|cinema|media|tv)\b/i, Tv],
  [/\b(game|games|play|playroom)\b/i, Gamepad2],
  [/\b(gym|fitness|workout|exercise)\b/i, Dumbbell],
  [/\b(laundry|utility|mud)\b/i, WashingMachine],
  [/\b(garage|shop|workshop)\b/i, Car],
  [/\b(basement|attic|loft|cellar|storage|closet)\b/i, Warehouse],
  [/\b(patio|deck|porch|yard|garden|outdoor|outside|pool)\b/i, Trees],
  [/\b(hall|entry|foyer|landing|stair|corridor)\b/i, Armchair],
];

/** The pickable ones, by the name stored on the room. Same set the rules above choose from,
 *  so a picked icon and an inferred one are the same kind of thing. */
export const ROOM_ICONS: Record<string, LucideIcon> = {
  kitchen: ChefHat, dining: UtensilsCrossed, living: Sofa, bedroom: BedDouble, bath: Bath,
  office: Briefcase, media: Tv, games: Gamepad2, gym: Dumbbell, laundry: WashingMachine,
  garage: Car, storage: Warehouse, outside: Trees, hall: Armchair, plain: PanelsTopLeft,
};

export function roomIcon(title: string, icon?: string): LucideIcon {
  // A stored choice wins; an unrecognized one falls through to the name rather than to a
  // blank, because a project edited by hand should not be able to break the tree.
  return (icon ? ROOM_ICONS[icon] : undefined)
    ?? RULES.find(([re]) => re.test(title))?.[1]
    ?? PanelsTopLeft;
}

/** The icon for a room, at the tree's size. */
export function RoomIcon({ title, icon, size = 14 }: {
  title: string; icon?: string; size?: number;
}) {
  const Icon = roomIcon(title, icon);
  return <Icon size={size} strokeWidth={1.8} />;
}

/** The open/shut marker on a tree row.
 *
 *  A drawn chevron rather than the ▸/▾ glyphs it replaces. Those are a font's idea of a
 *  triangle: they land at a different weight and baseline in whichever font the browser falls
 *  back to, and beside lucide's device icons on the same row they read as a rendering fault
 *  rather than as a control. It is the same family as everything else in the row now.
 *
 *  `open === undefined` means nothing is underneath. The space is still taken, so a leaf's
 *  label lines up with its siblings' rather than shifting left by a character.
 */
export function Twisty({ open, onToggle }: {
  open?: boolean;
  /** Given where the marker itself toggles the row, rather than the whole row doing it. */
  onToggle?: (e: MouseEvent) => void;
}) {
  return (
    <span className={"tw-tw" + (onToggle ? " hit" : "")} onClick={onToggle}
          aria-hidden={open === undefined ? true : undefined}>
      {open === undefined ? null
        : open ? <ChevronDown size={13} strokeWidth={2} />
          : <ChevronRight size={13} strokeWidth={2} />}
    </span>
  );
}
