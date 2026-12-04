/** A spring's feel: `response` is roughly the settle time in seconds, and
 *  `damping` 1 is critically damped (no bounce). */
export interface SpringParams {
  response: number;
  damping: number;
}

export const SPRINGS = {
  open: { response: 0.4, damping: 0.82 },
  close: { response: 0.45, damping: 1 },
  /** A glance lifting or settling, and wings changing width: no bounce. */
  lift: { response: 0.3, damping: 1 },
} satisfies Record<string, SpringParams>;

const STEP = 1 / 240;

/**
 * A damped spring over a set of named values, stepped on animation frames.
 * Retargeting keeps the current velocity, so an interrupted move bends
 * instead of restarting. The frame loop runs only while something moves and
 * stops once every value has settled.
 */
export class Spring<T extends Record<string, number>> {
  private value: T;
  private target: T;
  private velocity: Record<string, number>;
  private params: SpringParams = SPRINGS.lift;
  private frame = 0;
  private last = 0;
  private settled: (() => void) | null = null;

  constructor(
    initial: T,
    private readonly draw: (value: T) => void,
  ) {
    this.value = { ...initial };
    this.target = { ...initial };
    this.velocity = Object.fromEntries(Object.keys(initial).map((k) => [k, 0]));
    draw(this.value);
  }

  get current(): T {
    return this.value;
  }

  get moving(): boolean {
    return this.frame !== 0;
  }

  /** Jumps to `value` with no motion. */
  set(value: T) {
    this.stop();
    this.value = { ...value };
    this.target = { ...value };
    for (const k in this.velocity) this.velocity[k] = 0;
    this.draw(this.value);
  }

  /** Springs toward `target`, calling `onSettle` once it comes to rest
   *  (unless a later `to` or `set` replaces it). Snaps when `snap` is set,
   *  as under reduced motion. */
  to(target: T, params: SpringParams, onSettle: () => void, snap = false) {
    this.settled = null;
    if (snap) {
      this.set(target);
      onSettle();
      return;
    }
    this.target = { ...target };
    this.params = params;
    this.settled = onSettle;
    if (!this.frame) {
      this.last = performance.now();
      this.frame = requestAnimationFrame(this.tick);
    }
  }

  stop() {
    if (this.frame) cancelAnimationFrame(this.frame);
    this.frame = 0;
    this.settled = null;
  }

  private tick = (now: number) => {
    const dt = Math.min((now - this.last) / 1000, 1 / 30);
    this.last = now;
    const { response, damping } = this.params;
    const stiffness = (2 * Math.PI / response) ** 2;
    const friction = (4 * Math.PI * damping) / response;
    const steps = Math.max(1, Math.ceil(dt / STEP));
    const h = dt / steps;
    let moving = false;
    const next = { ...this.value } as Record<string, number>;
    for (const k in this.target) {
      const goal = this.target[k];
      let x = next[k];
      let v = this.velocity[k];
      for (let i = 0; i < steps; i++) {
        v += (-stiffness * (x - goal) - friction * v) * h;
        x += v * h;
      }
      if (Math.abs(x - goal) < 0.05 && Math.abs(v) < 0.5) {
        x = goal;
        v = 0;
      } else {
        moving = true;
      }
      next[k] = x;
      this.velocity[k] = v;
    }
    this.value = next as T;
    this.draw(this.value);
    if (moving) {
      this.frame = requestAnimationFrame(this.tick);
      return;
    }
    this.frame = 0;
    const settled = this.settled;
    this.settled = null;
    settled?.();
  };
}
