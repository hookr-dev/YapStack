/** Deterministic pseudo-random helpers so demo markup is stable across builds. */
export function rng(seed: number) {
  let s = seed >>> 0;
  return () => {
    s = (s * 1664525 + 1013904223) >>> 0;
    return s / 4294967296;
  };
}

/** Waveform bar styles: height fraction, duration, delay. */
export function bars(n: number, seed = 7, quiet = 0.18) {
  const r = rng(seed);
  return Array.from({ length: n }, (_, i) => {
    const env = 0.55 + 0.45 * Math.sin((i / n) * Math.PI * 2.3 + 0.6);
    const h = Math.max(quiet, Math.min(1, env * (0.45 + r() * 0.6)));
    return `--h:${h.toFixed(2)};--d:${(0.7 + r() * 0.8).toFixed(2)}s;--delay:-${(r() * 1.2).toFixed(2)}s`;
  });
}
