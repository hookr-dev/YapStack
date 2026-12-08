/** The floating hud pills' shadow, shared so they match. Not a CSS token:
 *  the design system tokenises colours, not shadows. */
const SHADOW_Y = 6;
const SHADOW_BLUR = 18;
const SHADOW_COLOR = "oklch(0 0 0 / 28%)";

/** As a `box-shadow`. */
export const HUD_SHADOW = `0 ${SHADOW_Y}px ${SHADOW_BLUR}px ${SHADOW_COLOR}`;

/** The same shadow as a `filter`, for an SVG outline. A drop-shadow's blur
 *  is a standard deviation, half a box-shadow's blur radius. */
export const HUD_DROP_SHADOW = `drop-shadow(0 ${SHADOW_Y}px ${SHADOW_BLUR / 2}px ${SHADOW_COLOR})`;

/** The dark hairline just outside a hud outline, so it holds its edge over
 *  dark windows. */
export const HUD_OUTER_EDGE = "oklch(0 0 0 / 45%)";
