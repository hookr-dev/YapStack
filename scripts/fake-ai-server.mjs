#!/usr/bin/env node
// A scriptable OpenAI-compatible server for manual testing of AI flows.
// Point a connection at http://127.0.0.1:8787/v1 with any API key.
//
//   node scripts/fake-ai-server.mjs [--port 8787] [--mode ok] [--text "Reply"] [--delay 0]
//
// Modes:
//   ok             /v1/models lists the models; chat replies with --text
//   empty          chat replies with an empty message
//   401            every route answers 401 invalid_api_key
//   404            every route answers 404, as a wrong base URL would
//   model-missing  /v1/models works; chat answers 404 model_not_found
//   timeout        requests are accepted and never answered
//
// Switch modes while it runs:  curl 'http://127.0.0.1:8787/__fake/mode?set=401'

import { createServer } from "node:http";
import { parseArgs } from "node:util";

const MODES = ["ok", "empty", "401", "404", "model-missing", "timeout"];
const MODELS = ["fake-small", "fake-large"];

const { values: args } = parseArgs({
  options: {
    port: { type: "string", default: "8787" },
    mode: { type: "string", default: "ok" },
    text: { type: "string", default: "This is a reply from the fake AI server." },
    delay: { type: "string", default: "0" },
  },
});

let mode = args.mode;
if (!MODES.includes(mode)) {
  console.error(`Unknown mode "${mode}". Modes: ${MODES.join(", ")}`);
  process.exit(2);
}

function json(res, status, body) {
  res.writeHead(status, { "content-type": "application/json" });
  res.end(JSON.stringify(body));
}

function apiError(res, status, message, code) {
  json(res, status, { error: { message, type: "invalid_request_error", param: null, code } });
}

async function readJson(req) {
  let raw = "";
  for await (const chunk of req) raw += chunk;
  try {
    return JSON.parse(raw);
  } catch {
    return {};
  }
}

function completion(model, content) {
  return {
    id: `chatcmpl-fake-${Date.now()}`,
    object: "chat.completion",
    created: Math.floor(Date.now() / 1000),
    model,
    choices: [{ index: 0, message: { role: "assistant", content }, finish_reason: "stop" }],
    usage: { prompt_tokens: 0, completion_tokens: 0, total_tokens: 0 },
  };
}

function streamCompletion(res, model, content) {
  res.writeHead(200, { "content-type": "text/event-stream", "cache-control": "no-cache" });
  const id = `chatcmpl-fake-${Date.now()}`;
  const created = Math.floor(Date.now() / 1000);
  const chunk = (delta, finish_reason = null) =>
    `data: ${JSON.stringify({ id, object: "chat.completion.chunk", created, model, choices: [{ index: 0, delta, finish_reason }] })}\n\n`;
  res.write(chunk({ role: "assistant", content: "" }));
  for (const word of content.match(/\S+\s*/g) ?? []) res.write(chunk({ content: word }));
  res.write(chunk({}, "stop"));
  res.end("data: [DONE]\n\n");
}

const server = createServer(async (req, res) => {
  const url = new URL(req.url, "http://localhost");
  console.log(`${new Date().toISOString().slice(11, 19)} [${mode}] ${req.method} ${url.pathname}`);

  if (url.pathname === "/__fake/mode") {
    const next = url.searchParams.get("set");
    if (next !== null) {
      if (!MODES.includes(next)) return json(res, 400, { error: `Modes: ${MODES.join(", ")}` });
      mode = next;
    }
    return json(res, 200, { mode });
  }

  const delay = Number(args.delay);
  if (delay > 0) await new Promise((r) => setTimeout(r, delay));

  if (mode === "timeout") return;
  if (mode === "401") return apiError(res, 401, "Incorrect API key provided.", "invalid_api_key");
  if (mode === "404") return apiError(res, 404, "Not found.", null);

  if (req.method === "GET" && url.pathname === "/v1/models") {
    return json(res, 200, {
      object: "list",
      data: MODELS.map((id) => ({ id, object: "model", created: 0, owned_by: "fake" })),
    });
  }

  if (req.method === "POST" && url.pathname === "/v1/chat/completions") {
    const body = await readJson(req);
    const model = body.model ?? MODELS[0];
    if (mode === "model-missing") {
      return apiError(res, 404, `The model \`${model}\` does not exist.`, "model_not_found");
    }
    const content = mode === "empty" ? "" : args.text;
    return body.stream ? streamCompletion(res, model, content) : json(res, 200, completion(model, content));
  }

  apiError(res, 404, `Unknown route ${req.method} ${url.pathname}.`, null);
});

server.listen(Number(args.port), "127.0.0.1", () => {
  console.log(`Fake AI server on http://127.0.0.1:${args.port}/v1 (mode: ${mode})`);
});
