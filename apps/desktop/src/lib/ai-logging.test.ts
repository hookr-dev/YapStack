import { beforeEach, expect, it, vi } from "vitest";

vi.mock("@/lib/db", () => ({}));
vi.mock("@tauri-apps/plugin-http", () => ({ fetch: vi.fn() }));

import { fetch as tauriFetch } from "@tauri-apps/plugin-http";
import { createAIClient, describeAIRequestError, streamChat, type Provider } from "./ai";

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

it("a chat reply the SDK can't parse fails without its text reaching the log", async () => {
  serverSends(`data: can't process "${WORDS}"\n\n`);
  const read = async () => {
    for await (const _ of streamChat(createAIClient(PROVIDER), "m", [{ role: "user", content: WORDS }]));
  };
  await expect(read()).rejects.toThrow();
  expect(everythingLogged()).not.toContain(WORDS);
});

it("a 200 reply with broken JSON is described without its text", async () => {
  vi.mocked(tauriFetch).mockResolvedValue(
    new Response(WORDS, { headers: { "content-type": "application/json" } }),
  );
  const error = await createAIClient(PROVIDER)
    .chat.completions.create({ model: "m", messages: [{ role: "user", content: "Hi" }] })
    .then(() => null, (e: unknown) => e);
  expect(describeAIRequestError(error)).toBe("The AI server's reply couldn't be read.");
});
