/**
 * Shared runtime for the animated app recreations in components/demos.
 *
 * Contract every demo follows:
 * - The markup ships in its final, meaningful state, so the demo reads
 *   correctly without JavaScript and under prefers-reduced-motion.
 * - When motion is allowed, the runtime sets `data-anim` on the root (which
 *   enables the demo's CSS animations) and toggles `data-playing` while the
 *   root is in view and the tab is visible. CSS pauses every animation inside
 *   a root without `data-playing`.
 * - A scripted demo registers a `run` function. It is called in a loop; its
 *   `sleep()` only advances while the demo is playing, so a demo scrolled
 *   away freezes mid-step and resumes where it left off.
 */

export interface Clock {
  sleep(ms: number): Promise<void>;
  /** Animation-frame loop that runs only while playing. Resolves after `ms`. */
  frames(ms: number, onFrame: (t: number) => void): Promise<void>;
}

export interface Demo {
  /** Return the markup to its starting state before each loop. */
  reset?(): void;
  /** One pass of the animation. Called repeatedly. */
  run?(clock: Clock): Promise<void>;
}

const reduce = () => window.matchMedia("(prefers-reduced-motion: reduce)").matches;

class DemoClock implements Clock {
  elapsed = 0;
  playing = false;
  private waiters: { at: number; resolve: () => void }[] = [];
  private framers: { until: number; start: number; cb: (t: number) => void; resolve: () => void }[] = [];
  private raf = 0;
  private last = 0;

  setPlaying(p: boolean) {
    this.playing = p;
    if (p && !this.raf) {
      this.last = performance.now();
      this.raf = requestAnimationFrame(this.tick);
    }
  }

  private tick = (now: number) => {
    this.raf = 0;
    if (!this.playing) return;
    this.elapsed += Math.min(64, now - this.last);
    this.last = now;
    const due = this.waiters.filter((w) => w.at <= this.elapsed);
    this.waiters = this.waiters.filter((w) => w.at > this.elapsed);
    for (const w of due) w.resolve();
    for (const f of [...this.framers]) {
      const t = Math.min(1, (this.elapsed - f.start) / Math.max(1, f.until - f.start));
      f.cb(t);
      if (t >= 1) {
        this.framers.splice(this.framers.indexOf(f), 1);
        f.resolve();
      }
    }
    this.raf = requestAnimationFrame(this.tick);
  };

  sleep(ms: number) {
    return new Promise<void>((resolve) => this.waiters.push({ at: this.elapsed + ms, resolve }));
  }

  frames(ms: number, cb: (t: number) => void) {
    return new Promise<void>((resolve) =>
      this.framers.push({ start: this.elapsed, until: this.elapsed + ms, cb, resolve }),
    );
  }
}

const NOISE = "abcdefghijklmnopqrstuvwxyz;:,.-=+*/\\|<>~^";
/**
 * Text "develops" out of noise, left to right, like a print in a tray: the
 * element keeps its final width the whole time, so nothing reflows.
 */
export async function develop(el: HTMLElement, text: string, clock: Clock, ms = 900) {
  const real = document.createElement("span");
  const fuzz = document.createElement("span");
  fuzz.className = "demo-noise";
  el.replaceChildren(real, fuzz);
  const words = text;
  await clock.frames(ms, (t) => {
    const eased = 1 - Math.pow(1 - t, 2);
    const n = Math.round(words.length * eased);
    real.textContent = words.slice(0, n);
    let rest = "";
    for (let i = n; i < words.length; i++) {
      const ch = words[i]!;
      rest += ch === " " ? " " : i < n + 14 ? NOISE[(Math.random() * NOISE.length) | 0] : ch === "\n" ? ch : " ";
    }
    fuzz.textContent = rest;
  });
  el.textContent = text;
}

/** Type text into an element at a human-ish pace. */
export async function typeInto(el: HTMLElement, text: string, clock: Clock, cps = 22) {
  el.textContent = "";
  for (let i = 0; i < text.length; i++) {
    el.textContent = text.slice(0, i + 1);
    const ch = text[i];
    await clock.sleep((1000 / cps) * (ch === " " ? 0.6 : ch === "," || ch === "." ? 3 : 0.8 + Math.random() * 0.6));
  }
}

const registry = new Map<string, (root: HTMLElement) => Demo>();
const booted = new WeakSet<HTMLElement>();

export function registerDemo(name: string, make: (root: HTMLElement) => Demo = () => ({})) {
  registry.set(name, make);
  bootAll();
}

function boot(root: HTMLElement) {
  if (booted.has(root)) return;
  const make = registry.get(root.dataset.demo || "");
  if (!make) return;
  booted.add(root);
  if (reduce()) return; // static final frame stays as rendered

  const demo = make(root);
  const clock = new DemoClock();
  let inView = false;
  let looping = false;
  root.dataset.anim = "";

  const sync = () => {
    const playing = inView && !document.hidden;
    clock.setPlaying(playing);
    if (playing) root.dataset.playing = "";
    else delete root.dataset.playing;
    if (playing && !looping && demo.run) {
      looping = true;
      void (async () => {
        for (;;) {
          demo.reset?.();
          await demo.run!(clock);
        }
      })();
    }
  };

  new IntersectionObserver(
    (entries) => {
      inView = entries.some((e) => e.isIntersecting);
      sync();
    },
    { threshold: 0.2 },
  ).observe(root);
  document.addEventListener("visibilitychange", sync);
}

function bootAll() {
  for (const el of document.querySelectorAll<HTMLElement>("[data-demo]")) boot(el);
}

export const $ = <T extends Element = HTMLElement>(root: ParentNode, sel: string) => root.querySelector<T & Element>(sel) as T;
export const $$ = <T extends Element = HTMLElement>(root: ParentNode, sel: string) => [...root.querySelectorAll(sel)] as T[];

