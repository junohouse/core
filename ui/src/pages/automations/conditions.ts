/** Lists and condition trees.
 *
 *  A path addresses a condition wherever it is nested: `[1, 0]` is the first thing inside the
 *  second condition. Pure, so the editor's drag-and-drop can be reasoned about without a DOM.
 */

import { isGroup, type Condition } from "../../lib/doc";

export const insert = <T,>(list: T[], index: number, item: T): T[] =>
  [...list.slice(0, index), item, ...list.slice(index)];

export const drop = <T,>(list: T[], index: number): T[] => list.filter((_, i) => i !== index);

/** Move within a list. The index is where the line was drawn, which is one further along than
 *  the destination once the dragged node itself is taken out. */
export function reorder<T>(list: T[], from: number, to: number): T[] {
  return insert(drop(list, from), from < to ? to - 1 : to, list[from]);
}

export const childrenOf = (c: Condition): Condition[] =>
  isGroup(c) ? c.of : c.kind === "not" ? [c.of] : [];

export const withChildren = (c: Condition, kids: Condition[]): Condition =>
  isGroup(c) ? { ...c, of: kids }
    : c.kind === "not" ? { ...c, of: kids[0] ?? { kind: "all", of: [] } }
      : c;

export function condAt(list: Condition[], path: number[]): Condition | undefined {
  const [head, ...rest] = path;
  const here = list[head];
  return rest.length === 0 ? here : here && condAt(childrenOf(here), rest);
}

/** Rewrite the list with `edit` applied to the branch `path` points into. One recursion
 *  serves insert, remove and replace, so nesting cannot behave differently at depth. */
export function editAt(
  list: Condition[], path: number[], edit: (kids: Condition[], index: number) => Condition[],
): Condition[] {
  const [head, ...rest] = path;
  if (rest.length === 0) return edit(list, head);
  const here = list[head];
  if (!here) return list;
  return list.map((c, i) =>
    i === head ? withChildren(here, editAt(childrenOf(here), rest, edit)) : c);
}

export const insertCond = (list: Condition[], path: number[], item: Condition) =>
  editAt(list, path, (kids, i) => insert(kids, i, item));
export const removeCond = (list: Condition[], path: number[]) =>
  editAt(list, path, (kids, i) => drop(kids, i));
export const replaceCond = (list: Condition[], path: number[], next: Condition) =>
  editAt(list, path, (kids, i) => kids.map((c, j) => (j === i ? next : c)));

export const samePath = (a: number[], b: number[]) =>
  a.length === b.length && a.every((x, i) => x === b[i]);
