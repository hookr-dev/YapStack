export interface Rect {
  x: number;
  y: number;
  width: number;
  height: number;
}

/** How near the ambient surface's edge a released card docks, and how far
 *  off centre it may be, in logical points. */
export const DOCK_REACH = 48;
export const DOCK_SPREAD = 160;

/**
 * Whether a torn-off card released at `card` goes back into the ambient
 * surface: roughly centred on the display and with its near edge within
 * reach of the edge the surface hangs from (`top` under a notch or menu
 * bar, `bottom` above a taskbar). `work` is the display's work area; all
 * rects share one space, `scale` per point.
 */
export function inDockZone(card: Rect, work: Rect, edge: "top" | "bottom", scale: number): boolean {
  const offCentre = Math.abs(card.x + card.width / 2 - (work.x + work.width / 2));
  const gap = edge === "top" ? card.y - work.y : work.y + work.height - (card.y + card.height);
  return offCentre <= DOCK_SPREAD * scale && gap <= DOCK_REACH * scale;
}

/** The torn-off card's width, in points. Its height follows its content. */
export const INSIGHT_CARD_WIDTH = 360;
