import { act, renderHook } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import {
  tauriCoreMock,
  tauriEventMock,
  tauriWindowMock,
  tauriDpiMock,
  tauriWebviewWindowMock,
  tauriSqlMock,
  tauriCommandsMock,
} from "@/test/tauri-mocks";
import { ModelListError, type Provider } from "@/lib/ai";

const { listMock } = vi.hoisted(() => ({ listMock: vi.fn() }));

vi.mock("@tauri-apps/api/core", () => tauriCoreMock());
vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@tauri-apps/api/window", () => tauriWindowMock());
vi.mock("@tauri-apps/api/dpi", () => tauriDpiMock());
vi.mock("@tauri-apps/api/webviewWindow", () => tauriWebviewWindowMock());
vi.mock("@/lib/db-backend", () => tauriSqlMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());
vi.mock("@/lib/ai", async () => {
  const actual = await vi.importActual<typeof import("@/lib/ai")>("@/lib/ai");
  return { ...actual, fetchModelList: listMock };
});

import { useAppStore } from "@/stores/appStore";
import { checkProvider, refreshDueProviders, useCheckingProviders } from "./useProviderCheck";

const HOUR = 60 * 60 * 1000;
const ago = (ms: number) => new Date(Date.now() - ms).toISOString();

const provider = (id: string, patch: Partial<Provider> = {}): Provider => ({
  id,
  kind: "openai",
  label: id,
  baseUrl: `https://${id}.example/v1`,
  apiKey: `sk-${id}`,
  enabled: true,
  availableModels: ["old"],
  fetchedAt: ago(25 * HOUR),
  ...patch,
});

function seed(...providers: Provider[]) {
  useAppStore.setState((s) => ({
    settings: { ...s.settings, aiConfig: { ...s.settings.aiConfig, providers } },
  }));
}
const saved = (id: string) => useAppStore.getState().settings.aiConfig.providers.find((p) => p.id === id)!;

/** Answers for `fetchModelList`, resolved by address when the test says so. */
function controlled() {
  const pending = new Map<string, { resolve: (models: string[]) => void; reject: (e: unknown) => void }>();
  listMock.mockImplementation(
    (_kind: string, baseUrl: string) =>
      new Promise<string[]>((resolve, reject) => pending.set(new URL(baseUrl).hostname.split(".")[0]!, { resolve, reject })),
  );
  return pending;
}

beforeEach(() => {
  listMock.mockReset();
});

describe("refreshDueProviders", () => {
  it("checks only providers that are on and whose list is over a day old or missing", async () => {
    listMock.mockResolvedValue(["new"]);
    seed(
      provider("stale"),
      provider("fresh", { fetchedAt: ago(23 * HOUR) }),
      provider("off", { enabled: false }),
      provider("never", { availableModels: undefined, fetchedAt: undefined }),
    );
    refreshDueProviders();
    await vi.waitFor(() => expect(saved("never").availableModels).toEqual(["new"]));
    expect(listMock.mock.calls).toEqual([
      ["openai", "https://stale.example/v1", "sk-stale"],
      ["openai", "https://never.example/v1", "sk-never"],
    ]);
    expect(saved("stale").availableModels).toEqual(["new"]);
    expect(saved("fresh").availableModels).toEqual(["old"]);
    refreshDueProviders();
    expect(listMock).toHaveBeenCalledTimes(2);
  });

  it("keeps the old list after a failure, records why, and waits an hour before trying again", async () => {
    listMock.mockRejectedValue(new ModelListError("unreachable", "refused"));
    seed(provider("a"));
    refreshDueProviders();
    await vi.waitFor(() => expect(saved("a").fetchError).toMatch(/a\.example/));
    expect(saved("a").availableModels).toEqual(["old"]);

    refreshDueProviders();
    expect(listMock).toHaveBeenCalledTimes(1);

    listMock.mockResolvedValue(["new"]);
    seed({ ...saved("a"), fetchedAt: ago(2 * HOUR) });
    refreshDueProviders();
    await vi.waitFor(() => expect(saved("a").availableModels).toEqual(["new"]));
    expect(saved("a").fetchError).toBeUndefined();
  });

  it("keeps every result when several providers finish together, in any order", async () => {
    const pending = controlled();
    seed(provider("a"), provider("b"), provider("c"));
    const { result } = renderHook(() => useCheckingProviders());
    act(() => refreshDueProviders());
    expect([...result.current]).toEqual(["a", "b", "c"]);

    await act(async () => {
      pending.get("c")!.resolve(["c-new"]);
      pending.get("a")!.resolve(["a-new"]);
      pending.get("b")!.reject(new ModelListError("key-rejected", "HTTP 401"));
    });
    expect(saved("a").availableModels).toEqual(["a-new"]);
    expect(saved("b")).toMatchObject({ availableModels: ["old"], fetchError: expect.any(String) });
    expect(saved("c").availableModels).toEqual(["c-new"]);
    expect(result.current.size).toBe(0);
  });
});

describe("checkProvider", () => {
  it("joins a check already running instead of asking twice", async () => {
    const pending = controlled();
    seed(provider("a"));
    refreshDueProviders();
    const manual = checkProvider("a");
    refreshDueProviders();
    expect(listMock).toHaveBeenCalledTimes(1);
    pending.get("a")!.resolve(["new"]);
    await manual;
    expect(saved("a").availableModels).toEqual(["new"]);
  });

  it("drops an answer for a key that changed, or a provider removed, while it ran", async () => {
    const pending = controlled();
    seed(provider("a"), provider("b"));
    const checks = [checkProvider("a"), checkProvider("b")];
    seed(provider("a", { apiKey: "sk-other", availableModels: ["other"] }));
    pending.get("a")!.reject(new ModelListError("key-rejected", "HTTP 401"));
    pending.get("b")!.resolve(["new"]);
    await Promise.all(checks);
    expect(saved("a")).toMatchObject({ availableModels: ["other"], apiKey: "sk-other" });
    expect(saved("a").fetchError).toBeUndefined();
    expect(saved("b")).toBeUndefined();
  });
});
