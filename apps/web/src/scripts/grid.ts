/**
 * Mouse-reactive technical grid behind the page.
 *
 * Straight, pixel-aligned 48px lines that never move or bend. Near the cursor
 * the lines and their intersections light up amber with a smooth falloff, the
 * light trailing the pointer slightly. Frames are drawn only while the light
 * is moving or fading, and never while the tab is hidden or the canvas is
 * offscreen. Under prefers-reduced-motion (or without a fine pointer) it
 * draws one static frame and never listens to the pointer.
 */
const CELL = 48;
const RADIUS = 220;
const FOLLOW = 0.2; // cursor smoothing per frame
// Lines sit where the static CSS fallback grid draws them, so the swap is seamless.
const ORIGIN = -1;

/** Scale the alpha of an `oklch(... / N%)` or `rgba(..., N)` color. */
const withAlpha = (color: string, k: number) =>
  color.replace(/\/\s*([\d.]+)(%?)\s*\)$/, (_, n, pct) => `/ ${+n * k}${pct})`);

export function initGrid(canvas: HTMLCanvasElement) {
  const ctx = canvas.getContext("2d");
  if (!ctx) return;
  const reduce = window.matchMedia("(prefers-reduced-motion: reduce)");
  const fine = window.matchMedia("(pointer: fine)");

  let w = 0;
  let h = 0;
  let dpr = 1;
  let lineDev = 1; // line width in device pixels
  let lineColor = "rgba(255,255,255,0.05)";
  let glowColor = "rgba(233,168,76,0.5)";
  let mx = -1e4;
  let my = -1e4;
  let sx = -1e4; // smoothed cursor
  let sy = -1e4;
  let energy = 0; // 0..1 fade of the light
  let inside = false;
  let raf = 0;
  let visible = true;

  const readColors = () => {
    const cs = getComputedStyle(document.documentElement);
    lineColor = cs.getPropertyValue("--grid-line").trim() || lineColor;
    glowColor = cs.getPropertyValue("--grid-glow").trim() || glowColor;
  };

  const resize = () => {
    dpr = Math.min(window.devicePixelRatio || 1, 2);
    w = window.innerWidth;
    h = window.innerHeight;
    canvas.width = Math.round(w * dpr);
    canvas.height = Math.round(h * dpr);
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    lineDev = Math.max(1, Math.round(dpr));
  };

  /** Snap a line centre so a 1 CSS-px line covers whole device pixels (no blur). */
  const crisp = (v: number) => (Math.round(v * dpr) + (lineDev % 2 ? 0.5 : 0)) / dpr;

  /** Straight grid lines inside a box, into the current path. */
  const traceLines = (x0: number, y0: number, x1: number, y1: number) => {
    const startX = Math.floor((x0 - ORIGIN) / CELL) * CELL + ORIGIN;
    const startY = Math.floor((y0 - ORIGIN) / CELL) * CELL + ORIGIN;
    for (let x = startX; x <= x1; x += CELL) {
      const px = crisp(x);
      ctx.moveTo(px, y0);
      ctx.lineTo(px, y1);
    }
    for (let y = startY; y <= y1; y += CELL) {
      const py = crisp(y);
      ctx.moveTo(x0, py);
      ctx.lineTo(x1, py);
    }
    return { startX, startY };
  };

  const draw = () => {
    ctx.clearRect(0, 0, w, h);
    ctx.lineWidth = lineDev / dpr;
    ctx.strokeStyle = lineColor;
    ctx.beginPath();
    traceLines(0, 0, w, h);
    ctx.stroke();

    if (energy < 0.01) return;
    const x0 = Math.max(0, sx - RADIUS);
    const y0 = Math.max(0, sy - RADIUS);
    const x1 = Math.min(w, sx + RADIUS);
    const y1 = Math.min(h, sy + RADIUS);
    if (x1 <= x0 || y1 <= y0) return;

    // Smooth (eased) falloff so the light has no visible edge.
    const g = ctx.createRadialGradient(sx, sy, 0, sx, sy, RADIUS);
    g.addColorStop(0, glowColor);
    g.addColorStop(0.4, withAlpha(glowColor, 0.45));
    g.addColorStop(0.7, withAlpha(glowColor, 0.12));
    g.addColorStop(1, "transparent");

    ctx.save();
    ctx.globalAlpha = energy;
    ctx.strokeStyle = g;
    ctx.fillStyle = g;
    ctx.beginPath();
    const { startX, startY } = traceLines(x0, y0, x1, y1);
    ctx.stroke();

    // Intersection marks: small squares centred on each crossing.
    ctx.beginPath();
    for (let x = startX; x <= x1; x += CELL) {
      for (let y = startY; y <= y1; y += CELL) {
        if (Math.hypot(x - sx, y - sy) > RADIUS) continue;
        const cx = Math.round(crisp(x) * dpr) / dpr;
        const cy = Math.round(crisp(y) * dpr) / dpr;
        ctx.rect(cx - 1.5, cy - 1.5, 3, 3);
      }
    }
    ctx.fill();
    ctx.restore();
  };

  const tick = () => {
    raf = 0;
    if (!visible || document.hidden) return;
    const target = inside ? 1 : 0;
    energy += (target - energy) * (inside ? 0.18 : 0.08);
    sx += (mx - sx) * FOLLOW;
    sy += (my - sy) * FOLLOW;
    draw();
    const settled =
      Math.abs(target - energy) < 0.005 && Math.abs(mx - sx) < 0.3 && Math.abs(my - sy) < 0.3;
    if (!settled) raf = requestAnimationFrame(tick);
  };

  const start = () => {
    if (reduce.matches || raf) return;
    raf = requestAnimationFrame(tick);
  };

  const onMove = (e: PointerEvent) => {
    if (e.pointerType !== "mouse") return;
    mx = e.clientX;
    my = e.clientY;
    if (energy < 0.02) {
      sx = mx;
      sy = my;
    }
    inside = true;
    start();
  };
  const onLeave = () => {
    inside = false;
    start();
  };

  const setup = () => {
    readColors();
    resize();
    draw();
    window.removeEventListener("pointermove", onMove);
    document.documentElement.removeEventListener("pointerleave", onLeave);
    if (!reduce.matches && fine.matches) {
      window.addEventListener("pointermove", onMove, { passive: true });
      document.documentElement.addEventListener("pointerleave", onLeave);
    }
  };

  window.addEventListener("resize", () => {
    resize();
    draw();
  });
  document.addEventListener("visibilitychange", () => {
    if (!document.hidden) start();
  });
  reduce.addEventListener?.("change", setup);
  new MutationObserver(() => {
    readColors();
    draw();
  }).observe(document.documentElement, { attributes: true, attributeFilter: ["data-theme"] });
  new IntersectionObserver((entries) => {
    visible = entries.some((e) => e.isIntersecting);
    if (visible) start();
  }).observe(canvas);

  setup();
}
