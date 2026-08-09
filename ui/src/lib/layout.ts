/** Where a box goes when nobody has said where it goes.
 *
 *  Its own file so it can be run without a browser — the arithmetic is small and it was wrong
 *  twice: once when a saved position and a grid slot collided, and once when a device added to
 *  a drawing landed exactly on top of the one already on screen. See layout.check.ts.
 */
export type Spot = { x: number; y: number };

/** Boxes are about 200×110 with room to breathe; anything closer than this reads as one box. */
export const over = (a: Spot, b: Spot) =>
  Math.abs(a.x - b.x) < 220 && Math.abs(a.y - b.y) < 140;

/** The first grid slot at or after `p` that nothing is sitting on. Four down, then across. */
export function clear(p: Spot, taken: Spot[]): Spot {
  let q = p;
  for (let i = 0; i < 64 && taken.some((t) => over(t, q)); i += 1) {
    q = q.y >= 40 + 3 * 190 ? { x: q.x + 300, y: 40 } : { x: q.x, y: q.y + 190 };
  }
  return q;
}

/** Slots in reading order, skipping whatever is already occupied. Each one it hands out counts
 *  as occupied from then on, or every unplaced box would be given the same slot. */
export function grid(taken: Spot[]) {
  let slot = 0;
  return () => {
    const p = clear({ x: 40 + Math.floor(slot / 4) * 300, y: 40 + (slot % 4) * 190 }, taken);
    slot += 1;
    taken.push(p);
    return p;
  };
}

/** Run by `npm run check`. Two boxes on the same slot is the bug this exists to stop. */
export function check(): string {
  const same = (a: Spot, b: Spot) => a.x === b.x && a.y === b.y;
  const ok = (c: boolean, why: string) => { if (!c) throw new Error(why); };

  // Nothing in the way: the slot asked for is the slot given.
  ok(same(clear({ x: 40, y: 40 }, []), { x: 40, y: 40 }), "moved a free slot");
  // Something on it: down one row, and off it.
  ok(same(clear({ x: 40, y: 40 }, [{ x: 40, y: 40 }]), { x: 40, y: 230 }), "did not step down");
  // A near miss counts as occupied — a box 30px away is not a second box, it is a smudge.
  ok(same(clear({ x: 40, y: 40 }, [{ x: 70, y: 60 }]), { x: 40, y: 230 }), "allowed a smudge");
  // Bottom of a column wraps to the top of the next.
  ok(same(clear({ x: 40, y: 610 }, [{ x: 40, y: 610 }]), { x: 340, y: 40 }), "did not wrap");

  // Twelve boxes placed in a row all land somewhere different — the real case, where the
  // answer used to be "all of them at 40,40".
  const taken: Spot[] = [];
  const next = grid(taken);
  const placed = Array.from({ length: 12 }, next);
  ok(placed.every((p, i) => placed.every((q, j) => i === j || !over(p, q))),
     "grid handed out an occupied slot");

  // The reported case: a drawing already holding one box that nobody dragged.
  const one = [{ x: 40, y: 40 }];
  ok(!over(clear({ x: 40, y: 40 }, one), one[0]), "landed on the box already there");

  return "layout ok";
}
