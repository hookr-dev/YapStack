/** A tab's corner radius at its free end, and the concave fillet where it
 *  leaves the edge it sits on, so the tab and its body read as one shape. */
export const TAB_RADIUS = 10;
export const TAB_FILLET = 4;

const fmt = (n: number) => +n.toFixed(2);

/**
 * SVG outline segments, drawn left to right, for a tab `width` wide and
 * `depth` deep on a horizontal edge at `y`, starting at `x0`. `dir` 1 hangs
 * the tab below the edge, -1 stands it above. `room` caps the fillet where
 * the edge ends nearby. The first segment is an `L` along the edge, so the
 * result splices into an outline that is already on that edge.
 */
export function tabSegments(
  x0: number,
  width: number,
  y: number,
  depth: number,
  dir: 1 | -1,
  room = Infinity,
): string[] {
  const x1 = x0 + width;
  const fl = Math.max(0, Math.min(TAB_FILLET, depth / 2, room));
  const r = Math.max(0, Math.min(TAB_RADIUS, depth - fl, width / 2));
  const at = (d: number) => fmt(y + dir * d);
  const end = at(depth);
  return [
    `L${fmt(x0 - fl)} ${fmt(y)}`,
    `Q${fmt(x0)} ${fmt(y)} ${fmt(x0)} ${at(fl)}`,
    `L${fmt(x0)} ${at(depth - r)}`,
    `Q${fmt(x0)} ${end} ${fmt(x0 + r)} ${end}`,
    `L${fmt(x1 - r)} ${end}`,
    `Q${fmt(x1)} ${end} ${fmt(x1)} ${at(depth - r)}`,
    `L${fmt(x1)} ${at(fl)}`,
    `Q${fmt(x1)} ${fmt(y)} ${fmt(x1 + fl)} ${fmt(y)}`,
  ];
}
