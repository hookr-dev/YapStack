import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { SPRINGS, Spring } from "./spring";

beforeEach(() => {
  vi.useFakeTimers({ toFake: ["requestAnimationFrame", "cancelAnimationFrame", "performance"] });
});
afterEach(() => {
  vi.useRealTimers();
});

describe("Spring", () => {
  it("settles exactly on the target, then stops asking for frames", () => {
    const frames: number[] = [];
    const spring = new Spring({ w: 100 }, (v) => frames.push(v.w));
    const settled = vi.fn();
    spring.to({ w: 300 }, SPRINGS.open, settled);
    vi.advanceTimersByTime(2000);
    expect(settled).toHaveBeenCalledOnce();
    expect(spring.current.w).toBe(300);
    expect(spring.moving).toBe(false);
    // Slightly underdamped: it passes the target once on the way.
    expect(Math.max(...frames)).toBeGreaterThan(300);
    const drawn = frames.length;
    vi.advanceTimersByTime(1000);
    expect(frames.length).toBe(drawn);
  });

  it("never overshoots when critically damped", () => {
    const frames: number[] = [];
    const spring = new Spring({ w: 300 }, (v) => frames.push(v.w));
    spring.to({ w: 100 }, SPRINGS.close, () => {});
    vi.advanceTimersByTime(2000);
    expect(Math.min(...frames)).toBe(100);
  });

  it("bends toward a new target mid-flight and settles only the latest move", () => {
    const frames: number[] = [];
    const spring = new Spring({ w: 0 }, (v) => frames.push(v.w));
    const first = vi.fn();
    const second = vi.fn();
    spring.to({ w: 200 }, SPRINGS.slot, first);
    vi.advanceTimersByTime(100);
    const mid = spring.current.w;
    expect(mid).toBeGreaterThan(0);
    expect(mid).toBeLessThan(200);
    spring.to({ w: 0 }, SPRINGS.close, second);
    vi.advanceTimersByTime(16);
    // Carried velocity keeps it moving outward for a moment before it turns.
    expect(spring.current.w).toBeGreaterThan(mid);
    vi.advanceTimersByTime(2000);
    expect(first).not.toHaveBeenCalled();
    expect(second).toHaveBeenCalledOnce();
    expect(spring.current.w).toBe(0);
  });

  it("snaps and settles at once under reduced motion", () => {
    const spring = new Spring({ w: 0 }, () => {});
    const settled = vi.fn();
    spring.to({ w: 200 }, SPRINGS.open, settled, true);
    expect(spring.current.w).toBe(200);
    expect(spring.moving).toBe(false);
    expect(settled).toHaveBeenCalledOnce();
  });
});
