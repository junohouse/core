import {
  Armchair, Bath, BedDouble, Briefcase, Car, ChefHat, Dumbbell, Gamepad2, Sofa,
  Trees, Tv, UtensilsCrossed, WashingMachine, Warehouse, PanelsTopLeft,
} from "lucide-react";
import type { LucideIcon } from "lucide-react";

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

export function roomIcon(title: string): LucideIcon {
  return RULES.find(([re]) => re.test(title))?.[1] ?? PanelsTopLeft;
}

/** The icon for a room, at the tree's size. */
export function RoomIcon({ title, size = 14 }: { title: string; size?: number }) {
  const Icon = roomIcon(title);
  return <Icon size={size} strokeWidth={1.8} />;
}
