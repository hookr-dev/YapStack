import { beforeEach, expect, it, vi } from "vitest";

vi.mock("@/lib/db", () => ({}));
vi.mock("@tauri-apps/plugin-http", () => ({ fetch: vi.fn() }));

import { fetch as tauriFetch } from "@tauri-apps/plugin-http";
import { createAIClient, streamChatWithTools, type Provider } from "./ai";

const WORDS = "the merger closes on Friday";
const PROVIDER: Provider = {
  id: "p",
  kind: "custom",
  label: "Custom server",
  baseUrl: "https://ai.example.com/v1",
  apiKey: "",
  enabled: true,
};

const logged = [
  vi.spyOn(console, "error").mockImplementation(() => {}),
  vi.spyOn(console, "warn").mockImplementation(() => {}),
];

function serverSends(body: string) {
  vi.mocked(tauriFetch).mockImplementation(
    async () => new Response(body, { headers: { "content-type": "text/event-stream" } }),
  );
}

beforeEach(() => logged.forEach((spy) => spy.mockClear()));

const everythingLogged = () => JSON.stringify(logged.map((spy) => spy.mock.calls));

it("a malformed tool call is logged by name, without its arguments", async () => {
  const call = { index: 0, id: "c", function: { name: "save_to_notes", arguments: `${WORDS}` } };
  const chunk = { choices: [{ index: 0, delta: { tool_calls: [call] }, finish_reason: "tool_calls" }] };
  serverSends(`data: ${JSON.stringify(chunk)}\n\ndata: [DONE]\n\n`);
  for await (const _ of streamChatWithTools(
    createAIClient(PROVIDER),
    "m",
    [{ role: "user", content: WORDS }],
    [],
    "chat_completions",
  ));
  expect(everythingLogged()).toContain("save_to_notes");
  expect(everythingLogged()).not.toContain("the merger");
});
