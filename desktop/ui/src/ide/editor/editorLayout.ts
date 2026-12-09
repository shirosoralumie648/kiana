/** Pure operations for layout trees used by split editor groups. */

/** Orientation of two sibling editor groups. */
export type SplitDirection = "side-by-side" | "stacked";
type Layout = { group: number } | { direction: SplitDirection; first: Layout; second: Layout };
type Bounds = { x: number; y: number; width: number; height: number };

/** Adds a group next to the target using the requested orientation. */
export function splitLayout(layout: Layout, target: number, group: number, direction: SplitDirection): Layout {
  if ("group" in layout) return layout.group === target ? { direction, first: layout, second: { group } } : layout;
  return { ...layout, first: splitLayout(layout.first, target, group, direction), second: splitLayout(layout.second, target, group, direction) };
}

/** Removes an editor group and collapses redundant split nodes. */
export function removeGroup(layout: Layout, group: number): Layout | undefined {
  if ("group" in layout) return layout.group === group ? undefined : layout;
  const first = removeGroup(layout.first, group);
  const second = removeGroup(layout.second, group);
  return first && second ? { ...layout, first, second } : first ?? second;
}

/** Computes editor group rectangles within the supplied layout bounds. */
export function layoutBounds(layout: Layout, bounds: Bounds = { x: 0, y: 0, width: 100, height: 100 }): Map<number, Bounds> {
  if ("group" in layout) return new Map([[layout.group, bounds]]);
  if (layout.direction === "side-by-side") {
    const width = bounds.width / 2;
    return new Map([...layoutBounds(layout.first, { ...bounds, width }),
      ...layoutBounds(layout.second, { ...bounds, x: bounds.x + width, width })]);
  }
  const height = bounds.height / 2;
  return new Map([...layoutBounds(layout.first, { ...bounds, height }),
    ...layoutBounds(layout.second, { ...bounds, y: bounds.y + height, height })]);
}

export type { Layout };
