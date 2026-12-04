import { act, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { tauriDpiMock, tauriEventMock } from "@/test/tauri-mocks";
import { emit, listen } from "@tauri-apps/api/event";
import { currentMonitor } from "@tauri-apps/api/window";
import { EVENTS, type InsightStateEvent } from "@/lib/events";
import { InsightCard, RELEASE_MS } from "./InsightCard";
import { DOCK_REACH, DOCK_SPREAD, inDockZone } from "./dock";
import { ageOf } from "./util";

vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@tauri-apps/api/dpi", () => tauriDpiMock());
const win = vi.hoisted(() => ({
  moved: null as null | (() => void),
  position: { x: 0, y: 0 },
}));
vi.mock("@tauri-apps/api/window", () => {
  const current = {
    setSize: vi.fn().mockResolvedValue(undefined),
    outerPosition: vi.fn(async () => win.position),
    outerSize: vi.fn(async () => ({ width: 360, height: 140 })),
    onMoved: vi.fn(async (handler: () => void) => {
      win.moved = handler;
      return () => {};
    }),
  };
  return {
    getCurrentWindow: vi.fn(() => current),
    currentMonitor: vi.fn(async () => ({
      scaleFactor: 1,
      workArea: { position: { x: 0, y: 37 }, size: { width: 1512, height: 945 } },
    })),
  };
});

const platform = vi.hoisted(() => ({ isMac: true }));
vi.mock("@/lib/utils", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/utils")>()),
  get isMac() {
    return platform.isMac;
  },
}));

let handlers: Record<string, (payload: unknown) => void> = {};
const flush = async () => {
  for (let i = 0; i < 4; i++) await act(async () => {});
};
const emitted = (event: string) =>
  vi.mocked(emit).mock.calls.filter(([name]) => name === event).map(([, p]) => p);

const view = (p: Partial<InsightStateEvent> = {}): InsightStateEvent => ({
  insightName: "Action items",
  status: "idle",
  content: "- Ship Thursday",
  html: "<ul><li>Ship Thursday</li></ul>",
  generatedAt: null,
  error: null,
  currentInsightId: "i1",
  slots: [{ id: "i1", name: "Action items" }],
  hideText: false,
  ...p,
});

async function mount() {
  render(<InsightCard />);
  await flush();
  act(() => handlers[EVENTS.INSIGHT_STATE](view()));
  await flush();
}

beforeEach(() => {
  vi.clearAllMocks();
  handlers = {};
  win.moved = null;
  platform.isMac = true;
  vi.mocked(listen).mockImplementation(async (event, handler) => {
    handlers[event as string] = (payload) => handler({ payload } as Parameters<typeof handler>[0]);
    return () => {};
  });
});

describe("InsightCard", () => {
  it("asks main for the state once it listens, then draws it", async () => {
    await mount();
    expect(emitted(EVENTS.INSIGHT_REQUEST_STATE)).toHaveLength(1);
    expect(screen.getByText("Ship Thursday")).toBeInTheDocument();
    expect(screen.getByRole("region", { name: "Live insight" })).toHaveClass("bg-notch");
  });

  it("docks from its button", async () => {
    await mount();
    act(() => screen.getByRole("button", { name: "Dock" }).click());
    await flush();
    expect(emitted(EVENTS.INSIGHT_PLACE)).toEqual(["docked"]);
  });

  it("docks when a drag ends under the notch, and not elsewhere", async () => {
    await mount();
    vi.useFakeTimers();
    // Dropped at the top right: stays torn off.
    win.position = { x: 1130, y: 52 };
    act(() => win.moved?.());
    await act(async () => vi.advanceTimersByTime(RELEASE_MS));
    await flush();
    expect(emitted(EVENTS.INSIGHT_PLACE)).toEqual([]);
    // Dropped centred under the menu bar: docks, once it stays put.
    win.position = { x: (1512 - 360) / 2, y: 40 };
    act(() => win.moved?.());
    await act(async () => vi.advanceTimersByTime(RELEASE_MS - 1));
    expect(emitted(EVENTS.INSIGHT_PLACE)).toEqual([]);
    await act(async () => vi.advanceTimersByTime(1));
    await flush();
    expect(emitted(EVENTS.INSIGHT_PLACE)).toEqual(["docked"]);
    expect(vi.mocked(currentMonitor)).toHaveBeenCalled();
    vi.useRealTimers();
  });

  it("on Windows docks above the taskbar, with its own dock glyph", async () => {
    platform.isMac = false;
    await mount();
    vi.useFakeTimers();
    expect(screen.getByRole("region", { name: "Live insight" })).toHaveClass("rounded-lg");
    expect(screen.getByRole("button", { name: "Dock" })).toHaveAttribute("title", "Dock above the taskbar");
    // Under the top edge is not where the taskbar pill hangs.
    win.position = { x: (1512 - 360) / 2, y: 40 };
    act(() => win.moved?.());
    await act(async () => vi.advanceTimersByTime(RELEASE_MS));
    await flush();
    expect(emitted(EVENTS.INSIGHT_PLACE)).toEqual([]);
    win.position = { x: (1512 - 360) / 2, y: 37 + 945 - 140 - 10 };
    act(() => win.moved?.());
    await act(async () => vi.advanceTimersByTime(RELEASE_MS));
    await flush();
    expect(emitted(EVENTS.INSIGHT_PLACE)).toEqual(["docked"]);
    vi.useRealTimers();
  });
});

describe("inDockZone", () => {
  const work = { x: 0, y: 37, width: 1512, height: 945 };
  const card = (x: number, y: number) => ({ x, y, width: 360, height: 140 });
  const centre = (1512 - 360) / 2;

  it("takes a card near the notch's edge and roughly centred", () => {
    expect(inDockZone(card(centre, 37), work, "top", 1)).toBe(true);
    expect(inDockZone(card(centre + DOCK_SPREAD, 37 + DOCK_REACH), work, "top", 1)).toBe(true);
    expect(inDockZone(card(centre + DOCK_SPREAD + 1, 37), work, "top", 1)).toBe(false);
    expect(inDockZone(card(centre, 37 + DOCK_REACH + 1), work, "top", 1)).toBe(false);
  });

  it("measures from the taskbar for a bottom pill, in pixels at the display's scale", () => {
    const screen = { x: 0, y: 0, width: 2880, height: 1548 };
    const near = { x: (2880 - 540) / 2, y: 1548 - 210 - 60, width: 540, height: 210 };
    expect(inDockZone(near, screen, "bottom", 1.5)).toBe(true);
    expect(inDockZone({ ...near, y: near.y - 20 }, screen, "bottom", 1.5)).toBe(false);
    expect(inDockZone(near, screen, "top", 1.5)).toBe(false);
  });
});

describe("ageOf", () => {
  it("says how long ago, in a few words", () => {
    const at = Date.parse("2026-12-04T10:00:00Z");
    expect(ageOf(null, at)).toBeNull();
    expect(ageOf("2026-12-04T09:59:55Z", at)).toBe("Just now");
    expect(ageOf("2026-12-04T09:59:40Z", at)).toBe("20 s ago");
    expect(ageOf("2026-12-04T09:57:30Z", at)).toBe("2 min ago");
  });
});
