// Chat with tools against a stub HTTP endpoint that speaks both OpenAI wire
// APIs. The real OpenAI SDK client from `createAIClient` builds the requests
// and parses the server-sent events; the stub sits where the Tauri HTTP
// plugin would send them, records each request and answers with a queued
// reply.
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { ChatCompletionTool } from "openai/resources/chat/completions";

interface Recorded {
  path: string;
  body: Record<string, unknown>;
}

type Reply = { status: number; sse?: unknown[]; json?: unknown };

const BASE_URL = "http://stub.test/v1";
let requests: Recorded[] = [];
let replies: Reply[] = [];

async function stubServer(input: RequestInfo | URL, init?: RequestInit): Promise<Response> {
  const url = new URL(input instanceof Request ? input.url : String(input));
  const raw = typeof init?.body === "string" ? init.body : "";
  requests.push({ path: url.pathname, body: raw ? JSON.parse(raw) : {} });
  const reply = replies.shift() ?? { status: 500, json: { error: { message: "no reply queued" } } };
  if (reply.sse) {
    let text = "";
    for (const event of reply.sse) {
      const type = (event as { type?: string }).type;
      if (type) text += `event: ${type}\n`;
      text += `data: ${JSON.stringify(event)}\n\n`;
    }
    if (url.pathname.endsWith("/chat/completions")) text += "data: [DONE]\n\n";
    return new Response(text, {
      status: reply.status,
      headers: { "content-type": "text/event-stream" },
    });
  }
  return new Response(JSON.stringify(reply.json ?? {}), {
    status: reply.status,
    headers: { "content-type": "application/json" },
  });
}

vi.mock("@/lib/db", () => ({}));
vi.mock("@tauri-apps/plugin-http", () => ({
  fetch: (input: RequestInfo | URL, init?: RequestInit) => stubServer(input, init),
}));

import {
  chatWireApiFor,
  createAIClient,
  streamChatWithTools,
  type AIProviderKind,
  type ChatRequestMessage,
  type Provider,
  type StreamEvent,
} from "./ai";

beforeEach(() => {
  requests = [];
  replies = [];
});

function provider(kind: AIProviderKind): Provider {
  return { id: "p", kind, label: "Test", baseUrl: BASE_URL, apiKey: "sk-test", enabled: true };
}

const TOOLS: ChatCompletionTool[] = [
  {
    type: "function",
    function: {
      name: "search_sessions",
      description: "Search sessions.",
      parameters: {
        type: "object",
        properties: { query: { type: "string" } },
        required: ["query"],
      },
    },
  },
];

async function collect(gen: AsyncGenerator<StreamEvent>): Promise<StreamEvent[]> {
  const events: StreamEvent[] = [];
  for await (const e of gen) events.push(e);
  return events;
}

const REASONING = {
  type: "reasoning",
  id: "rs_1",
  summary: [],
  encrypted_content: "opaque-reasoning",
};
const FUNCTION_CALL = {
  type: "function_call",
  id: "fc_1",
  call_id: "call_1",
  name: "search_sessions",
  arguments: '{"query":"standup"}',
  status: "completed",
};

/** A Responses stream where the model reasons, then calls one tool. */
const TOOL_CALL_STREAM = [
  { type: "response.created", sequence_number: 0, response: { id: "resp_1", output: [] } },
  { type: "response.output_item.added", sequence_number: 1, output_index: 0, item: { ...REASONING } },
  { type: "response.output_item.done", sequence_number: 2, output_index: 0, item: REASONING },
  {
    type: "response.output_item.added",
    sequence_number: 3,
    output_index: 1,
    item: { ...FUNCTION_CALL, arguments: "", status: "in_progress" },
  },
  {
    type: "response.function_call_arguments.delta",
    sequence_number: 4,
    item_id: "fc_1",
    output_index: 1,
    delta: '{"query":',
  },
  {
    type: "response.function_call_arguments.delta",
    sequence_number: 5,
    item_id: "fc_1",
    output_index: 1,
    delta: '"standup"}',
  },
  {
    type: "response.function_call_arguments.done",
    sequence_number: 6,
    item_id: "fc_1",
    output_index: 1,
    arguments: '{"query":"standup"}',
  },
  { type: "response.output_item.done", sequence_number: 7, output_index: 1, item: FUNCTION_CALL },
  { type: "response.completed", sequence_number: 8, response: { id: "resp_1", status: "completed" } },
];

/** A Responses stream with the final streamed answer and no tool calls. */
const ANSWER_STREAM = [
  { type: "response.created", sequence_number: 0, response: { id: "resp_2", output: [] } },
  { type: "response.output_text.delta", sequence_number: 1, item_id: "msg_1", output_index: 0, content_index: 0, delta: "You had " },
  { type: "response.output_text.delta", sequence_number: 2, item_id: "msg_1", output_index: 0, content_index: 0, delta: "one standup." },
  {
    type: "response.output_item.done",
    sequence_number: 3,
    output_index: 0,
    item: {
      type: "message",
      id: "msg_1",
      role: "assistant",
      status: "completed",
      content: [{ type: "output_text", text: "You had one standup.", annotations: [] }],
    },
  },
  { type: "response.completed", sequence_number: 4, response: { id: "resp_2", status: "completed" } },
];

const CHAT_COMPLETIONS_KINDS: AIProviderKind[] = [
  "openrouter",
  "ollama",
  "lmstudio",
  "llamacpp",
  "custom",
];

describe("streamChatWithTools over the Responses API", () => {
  it("runs a tool call, sends the tool result back, then streams the answer", async () => {
    const client = createAIClient(provider("openai"));
    const messages: ChatRequestMessage[] = [
      { role: "system", content: "You are YapStack." },
      { role: "user", content: "Find my standup" },
    ];

    // Round 1: the model calls a tool.
    replies.push({ status: 200, sse: TOOL_CALL_STREAM });
    const round1 = await collect(
      streamChatWithTools(client, "gpt-6.1-terra", messages, TOOLS, "responses"),
    );

    expect(requests).toHaveLength(1);
    expect(requests[0].path).toBe("/v1/responses");
    expect(requests[0].body).toMatchObject({
      model: "gpt-6.1-terra",
      stream: true,
      store: false,
      tool_choice: "auto",
      input: [
        { role: "system", content: "You are YapStack." },
        { role: "user", content: "Find my standup" },
      ],
      tools: [
        {
          type: "function",
          name: "search_sessions",
          description: "Search sessions.",
          strict: false,
          parameters: TOOLS[0].type === "function" ? TOOLS[0].function.parameters : undefined,
        },
      ],
    });
    expect(requests[0].body).not.toHaveProperty("reasoning_effort");

    const toolEvent = round1.find((e) => e.type === "tool_calls");
    expect(toolEvent).toEqual({
      type: "tool_calls",
      calls: [{ id: "call_1", name: "search_sessions", arguments: { query: "standup" } }],
      responsesOutput: [REASONING, FUNCTION_CALL],
    });
    expect(round1[round1.length - 1]).toEqual({ type: "done" });

    // Round 2: the loop appends the assistant turn and the tool result, the
    // way useChatMessages does, and the model answers.
    const calls = toolEvent?.type === "tool_calls" ? toolEvent : undefined;
    const nextMessages: ChatRequestMessage[] = [
      ...messages,
      {
        role: "assistant",
        content: null,
        tool_calls: [
          {
            id: "call_1",
            type: "function",
            function: { name: "search_sessions", arguments: '{"query":"standup"}' },
          },
        ],
        responsesOutput: calls?.responsesOutput,
      },
      { role: "tool", tool_call_id: "call_1", content: '[{"id":"s1","title":"Standup"}]' },
    ];
    replies.push({ status: 200, sse: ANSWER_STREAM });
    const round2 = await collect(
      streamChatWithTools(client, "gpt-6.1-terra", nextMessages, TOOLS, "responses"),
    );

    expect(requests).toHaveLength(2);
    expect(requests[1].body.input).toEqual([
      { role: "system", content: "You are YapStack." },
      { role: "user", content: "Find my standup" },
      REASONING,
      FUNCTION_CALL,
      {
        type: "function_call_output",
        call_id: "call_1",
        output: '[{"id":"s1","title":"Standup"}]',
      },
    ]);
    expect(round2).toEqual([
      { type: "token", content: "You had " },
      { type: "token", content: "one standup." },
      { type: "done" },
    ]);
  });

  it("replays tool calls from earlier sends, which carry no output items", async () => {
    const client = createAIClient(provider("openai"));
    replies.push({ status: 200, sse: ANSWER_STREAM });
    await collect(
      streamChatWithTools(
        client,
        "gpt-6-luna",
        [
          { role: "user", content: "Find my standup" },
          {
            role: "assistant",
            content: "Looking.",
            tool_calls: [
              { id: "call_0", type: "function", function: { name: "search_sessions", arguments: "{}" } },
            ],
          },
          { role: "tool", tool_call_id: "call_0", content: "[]" },
          { role: "assistant", content: "Nothing found." },
          { role: "user", content: "Try again" },
        ],
        TOOLS,
        "responses",
      ),
    );
    expect(requests[0].body.input).toEqual([
      { role: "user", content: "Find my standup" },
      { role: "assistant", content: "Looking." },
      { type: "function_call", call_id: "call_0", name: "search_sessions", arguments: "{}" },
      { type: "function_call_output", call_id: "call_0", output: "[]" },
      { role: "assistant", content: "Nothing found." },
      { role: "user", content: "Try again" },
    ]);
  });

  it("surfaces an HTTP error and makes no other request", async () => {
    const client = createAIClient(provider("openai"));
    replies.push({
      status: 400,
      json: { error: { message: "Unsupported parameter: 'tools'.", type: "invalid_request_error" } },
    });
    await expect(
      collect(streamChatWithTools(client, "gpt-6.2-astra", [{ role: "user", content: "Hi" }], TOOLS, "responses")),
    ).rejects.toThrow(/Unsupported parameter/);
    expect(requests.map((r) => r.path)).toEqual(["/v1/responses"]);
  });

  it("surfaces a response that fails mid-stream and makes no other request", async () => {
    const client = createAIClient(provider("openai"));
    replies.push({
      status: 200,
      sse: [
        { type: "response.created", sequence_number: 0, response: { id: "resp_3", output: [] } },
        {
          type: "response.failed",
          sequence_number: 1,
          response: { id: "resp_3", status: "failed", error: { code: "server_error", message: "The model crashed." } },
        },
      ],
    });
    await expect(
      collect(streamChatWithTools(client, "gpt-6.2-sol", [{ role: "user", content: "Hi" }], TOOLS, "responses")),
    ).rejects.toThrow("The model crashed.");
    expect(requests.map((r) => r.path)).toEqual(["/v1/responses"]);
  });

  it("surfaces a response cut off at the output limit instead of ending quietly", async () => {
    const client = createAIClient(provider("openai"));
    replies.push({
      status: 200,
      sse: [
        { type: "response.created", sequence_number: 0, response: { id: "resp_4", output: [] } },
        { type: "response.output_text.delta", sequence_number: 1, item_id: "m1", output_index: 0, content_index: 0, delta: "Half an ans" },
        {
          type: "response.incomplete",
          sequence_number: 2,
          response: { id: "resp_4", status: "incomplete", incomplete_details: { reason: "max_output_tokens" } },
        },
      ],
    });
    await expect(
      collect(streamChatWithTools(client, "gpt-6.2-sol", [{ role: "user", content: "Hi" }], TOOLS, "responses")),
    ).rejects.toThrow("The response stopped before it finished (max_output_tokens).");
  });
});

describe("streamChatWithTools over Chat Completions", () => {
  it.each(CHAT_COMPLETIONS_KINDS)(
    "%s still sends tools to /chat/completions",
    async (kind) => {
      const client = createAIClient(provider(kind));
      replies.push({
        status: 200,
        sse: [
          {
            id: "c1",
            object: "chat.completion.chunk",
            created: 0,
            model: "m",
            choices: [
              {
                index: 0,
                delta: {
                  tool_calls: [
                    {
                      index: 0,
                      id: "call_9",
                      type: "function",
                      function: { name: "search_sessions", arguments: '{"query":"x"}' },
                    },
                  ],
                },
                finish_reason: null,
              },
            ],
          },
        ],
      });
      const events = await collect(
        streamChatWithTools(
          client,
          "m",
          [{ role: "user", content: "Hi" }],
          TOOLS,
          chatWireApiFor(kind),
        ),
      );
      expect(requests.map((r) => r.path)).toEqual(["/v1/chat/completions"]);
      expect(requests[0].body).toMatchObject({ model: "m", tools: TOOLS, tool_choice: "auto" });
      expect(events).toEqual([
        { type: "tool_calls", calls: [{ id: "call_9", name: "search_sessions", arguments: { query: "x" } }] },
        { type: "done" },
      ]);
    },
  );
});
