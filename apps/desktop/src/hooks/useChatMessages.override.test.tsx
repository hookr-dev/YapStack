import { renderHook, waitFor, act } from "@testing-library/react";
import { describe, it, expect, vi, beforeEach } from "vitest";
import {
  tauriCoreMock,
  tauriEventMock,
  tauriWindowMock,
  tauriDpiMock,
  tauriWebviewWindowMock,
  tauriSqlMock,
  tauriCommandsMock,
} from "@/test/tauri-mocks";
import type { AIContextValue } from "@/lib/ai-context";
import type { AIConfig, ModelRef, Provider } from "@/lib/ai";

const {
  getChatMessagesMock,
  insertChatMessageMock,
  getChatContextModelRefMock,
  createAIClientMock,
  resolveModelSpy,
  streamChatWithToolsMock,
  executeToolMock,
} = vi.hoisted(() => ({
  getChatMessagesMock: vi.fn(),
  insertChatMessageMock: vi.fn(),
  getChatContextModelRefMock: vi.fn(),
  createAIClientMock: vi.fn(),
  resolveModelSpy: vi.fn(),
  streamChatWithToolsMock: vi.fn(),
  executeToolMock: vi.fn(),
}));

vi.mock("@tauri-apps/api/core", () => tauriCoreMock());
vi.mock("@tauri-apps/api/event", () => tauriEventMock());
vi.mock("@tauri-apps/api/window", () => tauriWindowMock());
vi.mock("@tauri-apps/api/dpi", () => tauriDpiMock());
vi.mock("@tauri-apps/api/webviewWindow", () => tauriWebviewWindowMock());
vi.mock("@/lib/db-backend", () => tauriSqlMock());
vi.mock("@/lib/tauri", () => tauriCommandsMock());
vi.mock("@aptabase/tauri", () => ({
  trackEvent: vi.fn().mockResolvedValue(undefined),
}));
vi.mock("sonner", () => ({
  toast: { success: vi.fn(), error: vi.fn(), info: vi.fn() },
}));
vi.mock("@/lib/db", async () => {
  const actual = await vi.importActual<typeof import("@/lib/db")>("@/lib/db");
  return {
    ...actual,
    getChatMessages: getChatMessagesMock,
    insertChatMessage: insertChatMessageMock,
    getChatContextModelRef: getChatContextModelRefMock,
    // Folder tree is assembled for session-context actions; keep it out of
    // the DB mock surface.
  };
});
vi.mock("@/lib/ai-context", async () => {
  const actual =
    await vi.importActual<typeof import("@/lib/ai-context")>("@/lib/ai-context");
  return { ...actual, assembleFolderTreeForActions: vi.fn().mockResolvedValue("") };
});
vi.mock("@/lib/ai", async () => {
  const actual = await vi.importActual<typeof import("@/lib/ai")>("@/lib/ai");
  return {
    ...actual,
    createAIClient: createAIClientMock,
    streamChatWithTools: streamChatWithToolsMock,
  };
});

vi.mock("@/lib/ai-config", async () => {
  const actual =
    await vi.importActual<typeof import("@/lib/ai-config")>("@/lib/ai-config");
  resolveModelSpy.mockImplementation(actual.resolveModel);
  return { ...actual, resolveModel: resolveModelSpy };
});

vi.mock("@/lib/ai-tools", async () => {
  const actual =
    await vi.importActual<typeof import("@/lib/ai-tools")>("@/lib/ai-tools");
  return { ...actual, executeTool: executeToolMock };
});

import { useAppStore } from "@/stores/appStore";
import { getAction } from "@/lib/ai-actions";
import { useChatMessages } from "./useChatMessages";

const CLOUD: Provider = {
  id: "c-cloud",
  kind: "openai",
  label: "OpenAI",
  baseUrl: "https://api.openai.com/v1",
  apiKey: "sk-x", enabled: true,
};
const LOCAL: Provider = {
  id: "c-local",
  kind: "custom",
  label: "Ollama",
  baseUrl: "http://127.0.0.1:11434/v1",
  apiKey: "", enabled: true,
};
const CHAT_DEFAULT: ModelRef = { kind: "openai", label: "OpenAI", model: "gpt-5-mini" };
const ACTIONS_DEFAULT: ModelRef = { kind: "openai", label: "OpenAI", model: "gpt-5" };
const PICKED: ModelRef = { kind: "custom", label: "Ollama", model: "llama3.1:8b" };
const REMOVED: ModelRef = { kind: "custom", label: "Old server", model: "gone" };

const CONFIG: AIConfig = {
  providers: [CLOUD, LOCAL],
  defaultModel: CHAT_DEFAULT,
  usageDefaults: { actions: ACTIONS_DEFAULT, dictation: "inherit", insights: "inherit" },
};

function makeCtx(): AIContextValue {
  return {
    contextKey: "s1",
    sessionId: "s1",
    isSessionContext: true,
    sources: [],
    tools: { availableToolIds: [] },
    buildSystemPrompt: vi.fn().mockResolvedValue("system"),
  } as unknown as AIContextValue;
}

beforeEach(() => {
  vi.clearAllMocks();
  getChatMessagesMock.mockResolvedValue([]);
  insertChatMessageMock.mockResolvedValue(undefined);
  // The user picked "Local llama" in the chat-bar pill for this conversation.
  getChatContextModelRefMock.mockResolvedValue(PICKED);
  createAIClientMock.mockImplementation((c: Provider) => ({
    tag: `client-for-${c.id}`,
  }));
  streamChatWithToolsMock.mockImplementation(async function* () {
    yield { type: "token", content: "ok" };
    yield { type: "done" };
  });
  useAppStore.setState((s) => ({
    syncAppliedSeq: 0,
    settings: { ...s.settings, aiConfig: CONFIG },
  }));
});

async function send(actionId?: string) {
  const { result } = renderHook(() =>
    useChatMessages(makeCtx(), actionId ? "" : "hello", vi.fn(), [], vi.fn()),
  );
  await waitFor(() => expect(getChatMessagesMock).toHaveBeenCalled());
  await act(async () => {
    await result.current.handleSend(actionId ? getAction(actionId) : undefined);
  });
  expect(resolveModelSpy).toHaveBeenCalledTimes(1);
  expect(createAIClientMock).toHaveBeenCalledTimes(1);
  const connection = createAIClientMock.mock.calls[0][0] as Provider;
  const model = streamChatWithToolsMock.mock.calls[0][1] as string;
  return { label: connection.label, model };
}

const ref = (r: ModelRef) => ({ label: r.label, model: r.model });

describe("chat-bar model override wins over every per-usage default", () => {
  it("plain chat send uses the picked model", async () => {
    expect(await send()).toEqual(ref(PICKED));
  });

  it.each(["summarize", "key-points", "action-items", "meeting-minutes"])(
    "action '%s' sent from the chat bar uses the picked model, not the AI-actions default",
    async (actionId) => {
      expect(getAction(actionId)).toBeDefined();
      expect(await send(actionId)).toEqual(ref(PICKED));
    },
  );
});

describe("chat-bar sends without an override follow the defaults per usage", () => {
  it("no override: chat uses the main default", async () => {
    getChatContextModelRefMock.mockResolvedValue(null);
    expect(await send()).toEqual(ref(CHAT_DEFAULT));
  });

  it("no override: an action uses the AI-actions default", async () => {
    getChatContextModelRefMock.mockResolvedValue(null);
    expect(await send("summarize")).toEqual(ref(ACTIONS_DEFAULT));
  });
});

describe("chat-bar sends with an unavailable model", () => {
  it("an override whose provider was removed shows the error and calls no provider", async () => {
    getChatContextModelRefMock.mockResolvedValue(REMOVED);
    const { result } = renderHook(() =>
      useChatMessages(makeCtx(), "hello", vi.fn(), [], vi.fn()),
    );
    await waitFor(() => expect(getChatMessagesMock).toHaveBeenCalled());
    await act(async () => {
      await result.current.handleSend();
    });

    expect(createAIClientMock).not.toHaveBeenCalled();
    expect(streamChatWithToolsMock).not.toHaveBeenCalled();
    const { messages } = result.current;
    expect(messages[messages.length - 1]?.content).toContain(
      'gone is unavailable: no Custom server provider named "Old server"',
    );
  });
});

describe("Summarize's title, tag and folder tool rounds", () => {
  it("every round runs on the picked model's client", async () => {
    const pickedClient = { tag: "client-for-c-local" };
    createAIClientMock.mockImplementation((c: Provider) =>
      c.id === "c-local" ? pickedClient : { tag: `client-for-${c.id}` },
    );
    executeToolMock.mockResolvedValue({ name: "x", detail: "done" });
    const rounds = [
      [
        { id: "t1", name: "update_title", arguments: { title: "Standup" } },
        { id: "t2", name: "tag_session", arguments: { tags: ["team"] } },
      ],
      [{ id: "t3", name: "add_session_to_folder", arguments: { folder_id: "f1" } }],
    ];
    let call = 0;
    streamChatWithToolsMock.mockImplementation(async function* () {
      const calls = rounds[call++];
      if (calls) {
        yield { type: "tool_calls", calls };
      } else {
        yield { type: "token", content: "summary" };
      }
      yield { type: "done" };
    });

    const ctx = makeCtx();
    (ctx as unknown as { tools: unknown }).tools = {
      availableToolIds: ["update_title", "tag_session", "add_session_to_folder"],
      getToolContext: vi.fn().mockResolvedValue({}),
    };
    const { result } = renderHook(() =>
      useChatMessages(ctx, "", vi.fn(), [], vi.fn()),
    );
    await waitFor(() => expect(getChatMessagesMock).toHaveBeenCalled());
    await act(async () => {
      await result.current.handleSend(getAction("summarize"));
    });

    expect(resolveModelSpy).toHaveBeenCalledTimes(1);
    expect(resolveModelSpy.mock.calls[0][1]).toEqual({
      usage: "actions",
      override: PICKED,
    });
    expect(createAIClientMock).toHaveBeenCalledTimes(1);
    expect(executeToolMock.mock.calls.map((c) => c[0])).toEqual([
      "update_title",
      "tag_session",
      "add_session_to_folder",
    ]);
    // Two tool rounds plus the final synthesis round.
    expect(streamChatWithToolsMock).toHaveBeenCalledTimes(3);
    for (const [client, model] of streamChatWithToolsMock.mock.calls) {
      expect(client).toBe(pickedClient);
      expect(model).toBe("llama3.1:8b");
    }
  });
});

describe("chat wire API per provider kind", () => {
  function toolCtx(): AIContextValue {
    const ctx = makeCtx();
    (ctx as unknown as { tools: unknown }).tools = {
      availableToolIds: ["update_title"],
      getToolContext: vi.fn().mockResolvedValue({}),
    };
    return ctx;
  }

  it("an OpenAI model runs every round over the Responses API and replays its output items", async () => {
    getChatContextModelRefMock.mockResolvedValue(CHAT_DEFAULT);
    executeToolMock.mockResolvedValue({ name: "update_title", detail: "done" });
    const replay = [
      { type: "reasoning", id: "rs_1", summary: [], encrypted_content: "x" },
      {
        type: "function_call",
        id: "fc_1",
        call_id: "t1",
        name: "update_title",
        arguments: '{"title":"Standup"}',
      },
    ];
    let call = 0;
    streamChatWithToolsMock.mockImplementation(async function* () {
      if (call++ === 0) {
        yield {
          type: "tool_calls",
          calls: [{ id: "t1", name: "update_title", arguments: { title: "Standup" } }],
          responsesOutput: replay,
        };
      } else {
        yield { type: "token", content: "Renamed." };
      }
      yield { type: "done" };
    });

    const { result } = renderHook(() =>
      useChatMessages(toolCtx(), "rename it", vi.fn(), [], vi.fn()),
    );
    await waitFor(() => expect(getChatMessagesMock).toHaveBeenCalled());
    await act(async () => {
      await result.current.handleSend();
    });

    expect(streamChatWithToolsMock).toHaveBeenCalledTimes(2);
    for (const args of streamChatWithToolsMock.mock.calls) {
      expect(args[4]).toBe("responses");
    }
    const round2Messages = streamChatWithToolsMock.mock.calls[1][2] as Array<{
      role: string;
      responsesOutput?: unknown;
      tool_call_id?: string;
    }>;
    const assistant = round2Messages.find((m) => m.role === "assistant");
    expect(assistant?.responsesOutput).toEqual(replay);
    expect(round2Messages[round2Messages.length - 1]).toMatchObject({ role: "tool", tool_call_id: "t1" });
  });

  it("a custom server stays on Chat Completions", async () => {
    await send();
    expect(streamChatWithToolsMock.mock.calls[0][4]).toBe("chat_completions");
  });

  it("a failed OpenAI request shows the error and tries no other provider or model", async () => {
    getChatContextModelRefMock.mockResolvedValue(CHAT_DEFAULT);
    streamChatWithToolsMock.mockImplementation(async function* () {
      yield* [];
      throw new Error("Unsupported parameter: 'tools'.");
    });
    const { result } = renderHook(() =>
      useChatMessages(toolCtx(), "hello", vi.fn(), [], vi.fn()),
    );
    await waitFor(() => expect(getChatMessagesMock).toHaveBeenCalled());
    await act(async () => {
      await result.current.handleSend();
    });

    expect(createAIClientMock).toHaveBeenCalledTimes(1);
    expect((createAIClientMock.mock.calls[0][0] as Provider).id).toBe("c-cloud");
    expect(streamChatWithToolsMock).toHaveBeenCalledTimes(1);
    const [, model, , , api] = streamChatWithToolsMock.mock.calls[0];
    expect(model).toBe(CHAT_DEFAULT.model);
    expect(api).toBe("responses");
    const { messages } = result.current;
    expect(messages[messages.length - 1]?.content).toBe(
      "Error: Unsupported parameter: 'tools'.",
    );
  });
});
