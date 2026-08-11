import {
  Armchair, Bath, BedDouble, Briefcase, Car, ChefHat, CircleDot, Cpu, Dumbbell, Gamepad2,
  Gauge, Lamp, Lightbulb, Link2, MonitorSpeaker, PanelsTopLeft, RadioTower, Router, Sofa,
  ShieldCheck, Speaker, Thermometer, Trees, Tv, UtensilsCrossed, Volume2, WashingMachine,
  Warehouse,
} from "lucide-react";
import type { LucideIcon } from "lucide-react";

/** An icon for a device class. Recognising a thermostat at a glance is most of what a tree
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
    case "receiver": return <Volume2 {...p} />;
    case "relay": case "contact": return <Link2 {...p} />;
    case "ir_out": return <RadioTower {...p} />;
    case "serial_port": return <Cpu {...p} />;
    default: return <Speaker {...p} />;
  }
}

/** An icon per kind of room.
 *
 * Matched on the name rather than stored, so an existing house gets icons without anyone
 * editing it and a new room is right the moment it is named. A room called something we do
 * not recognise keeps the neutral panel icon — which is the honest answer, and better than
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
  // A stored choice wins; an unrecognised one falls through to the name rather than to a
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
