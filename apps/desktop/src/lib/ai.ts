import OpenAI, {
  APIConnectionError,
  APIConnectionTimeoutError,
  APIError,
  AuthenticationError,
  NotFoundError,
  PermissionDeniedError,
} from "openai";
import { fetch as tauriFetch } from "@tauri-apps/plugin-http";
import type {
  ChatCompletionMessageParam,
  ChatCompletionTool,
} from "openai/resources/chat/completions";
import type {
  FunctionTool,
  ResponseFunctionToolCall,
  ResponseInputItem,
  ResponseOutputItem,
  ResponseOutputMessage,
  ResponseReasoningItem,
} from "openai/resources/responses/responses";
import { marked } from "marked";
import DOMPurify from "dompurify";
import type { DbSegment } from "./db";
import type { DbDictationHistory } from "./db";
import type { ToolCallResult } from "./ai-tools";
import type { FolderTreeNode } from "./folder-tree";
import {
  resolveSpeakerLabel,
  type SessionSpeakers,
  type SpeakerSegment,
} from "./speakers";

// ----- ChatContext -----

export type ChatContext =
  | { type: "session"; sessionId: string }
  | { type: "folder"; folderId: string }
  | { type: "all" }
  | { type: "pinned" }
  | { type: "dictation" };

/**
 * Inverse of `chatContextKey` for the context *type* only — the id is dropped.
 * A session context's key is the bare session id, so anything that isn't one
 * of the fixed keys or a `folder:` key is a session.
 */
export function chatContextTypeFromKey(key: string): ChatContext["type"] {
  if (key === "global") return "all";
  if (key === "pinned" || key === "dictation") return key;
  if (key.startsWith("folder:")) return "folder";
  return "session";
}

export function chatContextKey(ctx: ChatContext): string {
  switch (ctx.type) {
    case "session":
      return ctx.sessionId;
    case "folder":
      return `folder:${ctx.folderId}`;
    case "all":
      return "global";
    case "pinned":
      return "pinned";
    case "dictation":
      return "dictation";
  }
}

// ----- Providers and model references -----

export type AIProviderKind = "openai" | "openrouter" | "custom";

/** What each kind is called in the UI. */
export const PROVIDER_KIND_NAMES: Record<AIProviderKind, string> = {
  openai: "OpenAI",
  openrouter: "OpenRouter",
  custom: "Custom server",
};

/**
 * One configured AI backend on this device: a cloud account or a local
 * server. Records are device-local and never sync, because they hold keys.
 */
export interface Provider {
  /** Device-local opaque id. Never stored inside a `ModelRef`. */
  id: string;
  kind: AIProviderKind;
  /** Account label, unique among this device's providers of the same kind. */
  label: string;
  baseUrl: string;
  apiKey: string;
  availableModels?: string[];
  fetchedAt?: string;
  fetchError?: string;
}

/**
 * A portable model reference: "this provider kind and account, this model".
 * It is a value stored inline wherever a choice lives, with no identity of its
 * own, and it never carries a device-local provider id. A reference that
 * crosses devices (a synced slot, a settings export) means the same thing on
 * both.
 *
 * Resolution rule: on each device a reference resolves to the one provider
 * with the same `kind` and the same `label`. Labels are unique per kind, so the
 * match is exact. No match makes the choice Unavailable. A reference never
 * matches on kind alone and never falls back to another provider.
 */
export interface ModelRef {
  kind: AIProviderKind;
  label: string;
  model: string;
}

/** A choice that can follow its parent default instead of naming a model. */
export type ModelChoice = ModelRef | "inherit";

/**
 * A dictation slot's AI rewrite choice. `"off"` is a stored fact: this slot
 * never sends dictated text to a model, whatever the defaults say.
 */
export type SlotModelChoice = ModelChoice | "off";

/** The usages with their own default. Chat uses the main default directly. */
export type ModelUsage = "actions" | "dictation" | "insights";

export interface AIConfig {
  providers: Provider[];
  /** The main default. `null` means AI isn't set up. */
  defaultModel: ModelRef | null;
  usageDefaults: Record<ModelUsage, ModelChoice>;
}

export const DEFAULT_AI_CONFIG: AIConfig = {
  providers: [],
  defaultModel: null,
  usageDefaults: { actions: "inherit", dictation: "inherit", insights: "inherit" },
};

export function sameModelRef(a: ModelRef, b: ModelRef): boolean {
  return a.kind === b.kind && a.label === b.label && a.model === b.model;
}

/** The provider on this device that a reference names, by kind and label. */
export function findProvider(
  providers: Provider[],
  ref: Pick<ModelRef, "kind" | "label">,
): Provider | undefined {
  return providers.find((p) => p.kind === ref.kind && p.label === ref.label);
}

/**
 * `desired` when no other provider of `kind` uses it, otherwise the first free
 * `desired (2)`, `desired (3)`, and so on. `exceptId` skips the provider being
 * edited.
 */
export function uniqueProviderLabel(
  providers: Provider[],
  kind: AIProviderKind,
  desired: string,
  exceptId?: string,
): string {
  const taken = new Set(
    providers.filter((p) => p.kind === kind && p.id !== exceptId).map((p) => p.label),
  );
  if (!taken.has(desired)) return desired;
  let n = 2;
  while (taken.has(`${desired} (${n})`)) n++;
  return `${desired} (${n})`;
}

/** True when the address points at this computer (a local server). */
export function isLoopbackAddress(baseUrl: string): boolean {
  let host: string;
  try {
    host = new URL(baseUrl).hostname;
  } catch {
    return false;
  }
  return (
    host === "localhost" ||
    host.endsWith(".localhost") ||
    host === "[::1]" ||
    /^127(\.\d{1,3}){3}$/.test(host)
  );
}

/** Where a provider's requests go, in the words every picker shows. */
export function providerLocality(provider: Provider): string {
  return isLoopbackAddress(provider.baseUrl)
    ? "On this computer"
    : `Sent to ${provider.label}`;
}

// ----- Vault-wrapping AI connection secrets (CRYPTO_SPEC §4, sync deliverable E) -----

export type ToolExecutionStatus = "running" | "done" | "error";

export interface ToolExecution {
  name: string;
  label: string;
  detail?: string;
  status: ToolExecutionStatus;
  /** True if the user reverted this call via Undo. Renderer applies a
   * grayed/strike-through style; the call still appears in chat history. */
  undone?: boolean;
}

export interface ChatMessage {
  id: string;
  role: "user" | "assistant";
  content: string;
  action?: AIActionType;
  isStreaming?: boolean;
  toolExecutions?: ToolExecution[];
}

export interface FileAttachment {
  name: string;
  content: string;
}

/** Any action ID. Built-in: "summarize" | "key-points" | "action-items" | "meeting-minutes" | "general" */
export type AIActionType = string;

// ----- Defaults -----

// ----- Client -----

/**
 * Construct an OpenAI client for a provider. Local OpenAI-compatible
 * servers (custom kind) accept a blank apiKey; the placeholder satisfies
 * the SDK constructor without misleading the remote server.
 */
export function createAIClient(provider: Provider): OpenAI {
  const headers: Record<string, string> = {};
  if (provider.kind === "openrouter") {
    headers["HTTP-Referer"] = "https://yapstack.app";
    headers["X-Title"] = "YapStack";
  }
  const apiKey =
    provider.kind === "custom" && !provider.apiKey
      ? "sk-no-key-required"
      : provider.apiKey;
  return new OpenAI({
    apiKey,
    baseURL: provider.baseUrl,
    dangerouslyAllowBrowser: true,
    defaultHeaders: Object.keys(headers).length > 0 ? headers : undefined,
    fetch: tauriFetch,
  });
}

/**
 * Turn an error from an AI request into a short, human reason. Covers the
 * failures the OpenAI SDK distinguishes; anything else keeps its own message.
 */
export function describeAIRequestError(err: unknown): string {
  if (err instanceof APIConnectionTimeoutError) return "The request timed out.";
  if (err instanceof APIConnectionError) return "Couldn't reach the AI server.";
  if (err instanceof AuthenticationError || err instanceof PermissionDeniedError) {
    return "The API key was rejected.";
  }
  if (err instanceof NotFoundError) return "The model wasn't found.";
  if (err instanceof APIError) return `The AI server returned an error (${err.status}).`;
  return err instanceof Error ? err.message : String(err);
}

/**
 * Fetch the `/models` catalog from an OpenAI-compatible endpoint.
 *
 * OpenAI requires `Authorization: Bearer <key>` on this endpoint (returns
 * 401 without it). OpenRouter accepts the same header but works unauthed.
 * Local OpenAI-compatible servers (Ollama, llama.cpp, LM Studio, vLLM)
 * typically don't require auth — passing the header is a no-op for them.
 * Send it whenever the caller has a key; omit otherwise.
 */
export async function fetchCustomModels(
  baseUrl: string,
  apiKey?: string,
): Promise<string[]> {
  const url = baseUrl.replace(/\/$/, "") + "/models";
  const trimmedKey = apiKey?.trim();
  const res = trimmedKey
    ? await tauriFetch(url, {
        headers: { Authorization: `Bearer ${trimmedKey}` },
      })
    : await tauriFetch(url);
  if (!res.ok) throw new Error(`HTTP ${res.status}`);
  const json = (await res.json()) as { data?: Array<{ id?: unknown }> };
  if (!Array.isArray(json.data)) throw new Error("Unexpected response shape");
  return json.data
    .map((m) => (typeof m.id === "string" ? m.id : null))
    .filter((id): id is string => !!id);
}

/**
 * Decide whether the provider editor should kick off a background model
 * re-fetch when the dialog is saved.
 *
 *  - On create: refresh only if the user hasn't already fetched a catalog in
 *    the dialog (otherwise we'd duplicate the fetch they just ran).
 *  - On edit: refresh when the endpoint OR the credentials changed since the
 *    dialog opened — a corrected API key must re-validate just like a changed
 *    base URL, otherwise a stale `fetchError` / model list sticks around. A
 *    manual "Refresh" inside the dialog moves the baseline forward (the caller
 *    resets the baseline to the just-fetched values), so this returns false
 *    and we don't fire a redundant second fetch on save.
 *  - Never while a fetch is already in flight.
 */
export function shouldAutoRefreshModels(params: {
  mode: "create" | "edit";
  hasLocalModels: boolean;
  fetching: boolean;
  baseUrl: string;
  baseUrlBaseline: string;
  apiKey: string;
  apiKeyBaseline: string;
}): boolean {
  if (params.fetching) return false;
  if (params.mode === "create") return !params.hasLocalModels;
  return (
    params.baseUrl !== params.baseUrlBaseline ||
    params.apiKey !== params.apiKeyBaseline
  );
}

// ----- Context Assembly -----

/**
 * Speaker label for a segment in transcript text rendered for the LLM: the
 * `"model"` audience of `resolveSpeakerLabel`. Every path that shows a
 * segment to the model (transcript context, `get_session_context`,
 * `search_sessions` snippets) goes through here, so the label convention in
 * `SPEAKER_INSTRUCTION` holds everywhere.
 */
export function formatSegmentSpeaker(
  seg: SpeakerSegment,
  speakers?: SessionSpeakers,
): string {
  return resolveSpeakerLabel(seg, speakers, "model");
}

/**
 * The single visibility gate for AI processing. A segment is eligible to reach
 * any LLM / AI feature only if it is neither hidden nor soft-deleted. Hidden is
 * a user action meaning "keep this in the transcript UI but exclude it from AI";
 * deleted is gone entirely. EVERY path that feeds segment text to a model
 * (transcript context, insights, chat tools, auto-tag suggestions) must gate on
 * this — segments are loaded unfiltered for the transcript UI (which renders and
 * un-hides them), so exclusion happens here at the AI boundary, not at load.
 */
export function isVisibleSegment(seg: DbSegment): boolean {
  return seg.hidden !== 1 && !seg.deleted_at;
}

export function assembleTranscriptContext(
  segments: DbSegment[],
  speakers?: SessionSpeakers,
): string {
  return segments
    .filter(isVisibleSegment)
    .map((s) => {
      const mins = Math.floor(s.audio_offset_seconds / 60);
      const secs = Math.floor(s.audio_offset_seconds % 60);
      const ts = `${mins}:${secs.toString().padStart(2, "0")}`;
      const label = formatSegmentSpeaker(s, speakers);
      return `[seg:${s.id} ${ts}] (${label}) ${s.text}`;
    })
    .join("\n");
}

/**
 * True for any transcript with at least one segment — speaker labels are
 * now applied universally (see `formatSegmentSpeaker`), so the
 * SPEAKER_INSTRUCTION prompt always applies when a transcript is in
 * scope. Kept as a function (not inlined) so callers stay readable and
 * we have one place to flip if the convention ever needs to be gated
 * again (e.g. for an engine that produces no source-tagged segments).
 */
export function transcriptHasSpeakers(segments: DbSegment[]): boolean {
  return segments.length > 0;
}

export function assembleNoteContext(noteHtml: string): string {
  // Strip HTML tags to get plain text
  return noteHtml
    .replace(/<br\s*\/?>/gi, "\n")
    .replace(/<\/p>/gi, "\n")
    .replace(/<\/h[1-6]>/gi, "\n")
    .replace(/<\/li>/gi, "\n")
    .replace(/<[^>]+>/g, "")
    .replace(/&amp;/g, "&")
    .replace(/&lt;/g, "<")
    .replace(/&gt;/g, ">")
    .replace(/&quot;/g, '"')
    .replace(/&#39;/g, "'")
    .replace(/\n{3,}/g, "\n\n")
    .trim();
}

// ----- Folder Tree Context -----

export function assembleFolderTreeContext(tree: FolderTreeNode[]): string {
  function renderNode(node: FolderTreeNode, depth: number): string {
    const indent = "  ".repeat(depth);
    const desc = node.folder.description
      ? ` — "${node.folder.description}"`
      : "";
    let line = `${indent}- [${node.folder.id}] ${node.folder.name}${desc}`;
    for (const child of node.children) {
      line += "\n" + renderNode(child, depth + 1);
    }
    return line;
  }
  return tree.map((root) => renderNode(root, 0)).join("\n");
}

// ----- Multi-session context -----

/**
 * Compact, retrieval-friendly listing of session candidates. Used by
 * multi-session Chats so the LLM sees a candidate list (id + title + date
 * + folder path) and decides which sessions to expand via the
 * `get_session_context` tool, instead of being handed every session's
 * notes/transcript up front.
 */
export function assembleSessionCandidates(
  candidates: { id: string; title: string; date: string; folderPath: string | null }[],
): string {
  if (candidates.length === 0) return "";
  const lines = candidates.map((c) => {
    const date = c.date ? new Date(c.date).toLocaleDateString() : "";
    const folder = c.folderPath ? ` folder="${c.folderPath}"` : "";
    return `- session_id=${c.id} title="${c.title || "Untitled"}" date=${date}${folder}`;
  });
  return lines.join("\n");
}

// ----- Dictation Context Assembly -----

export function assembleDictationContext(entries: DbDictationHistory[]): string {
  return entries
    .map((e) => {
      const date = new Date(e.created_at);
      const dateStr = date.toLocaleDateString(undefined, {
        month: "short",
        day: "numeric",
      });
      const timeStr = date.toLocaleTimeString(undefined, {
        hour: "numeric",
        minute: "2-digit",
      });
      const dur = e.wav_duration_seconds
        ? `${Math.round(e.wav_duration_seconds)}s`
        : "";
      const meta = [dateStr, timeStr, dur].filter(Boolean).join(" · ");

      let block = `- **${e.slot_name}** (${meta})`;

      const inputDiffers = e.ai_enabled && e.input_text !== e.output_text;
      if (inputDiffers) {
        block += `\n  Input: "${e.input_text}"`;
        block += `\n  Output: "${e.output_text}"`;
      } else {
        block += `\n  Text: "${e.output_text || e.input_text}"`;
      }

      if (e.ai_enabled && e.ai_prompt) {
        block += `\n  AI prompt: "${e.ai_prompt}"`;
      }
      block += `\n  Action: ${e.output_action}`;

      return block;
    })
    .join("\n\n");
}

// ----- Streaming -----

export async function* streamChat(
  client: OpenAI,
  model: string,
  messages: ChatCompletionMessageParam[],
  signal?: AbortSignal,
): AsyncGenerator<string> {
  const stream = await client.chat.completions.create(
    {
      model,
      messages,
      stream: true,
    },
    { signal },
  );

  for await (const chunk of stream) {
    const delta = chunk.choices[0]?.delta?.content;
    if (delta) {
      yield delta;
    }
  }
}

// ----- Streaming with Tool Calls -----

/**
 * The wire API a chat request with tools goes over. OpenAI's current models
 * only call tools through the Responses API: GPT-6.1 Terra requires it, and
 * GPT-6 Luna allows tools on Chat Completions only with reasoning turned off.
 * Every other kind (OpenRouter, local servers, custom servers) speaks Chat
 * Completions.
 */
export type ChatWireApi = "chat_completions" | "responses";

export function chatWireApiFor(kind: AIProviderKind): ChatWireApi {
  return kind === "openai" ? "responses" : "chat_completions";
}

/**
 * A message in the chat tool loop. Chat Completions is the loop's message
 * model on every wire API. A Responses round's assistant message also keeps
 * the exact output items that round returned (reasoning included), so the
 * next round replays them verbatim next to the tool results, as the
 * Responses API asks for reasoning models.
 */
export type ChatRequestMessage = ChatCompletionMessageParam & {
  responsesOutput?: ResponseInputItem[];
};

export type StreamEvent =
  | { type: "token"; content: string }
  | { type: "tool_calls"; calls: ToolCallResult[]; responsesOutput?: ResponseInputItem[] }
  | { type: "done" };

export async function* streamChatWithTools(
  client: OpenAI,
  model: string,
  messages: ChatRequestMessage[],
  tools: ChatCompletionTool[],
  api: ChatWireApi,
  signal?: AbortSignal,
): AsyncGenerator<StreamEvent> {
  if (api === "responses") {
    yield* streamResponsesWithTools(client, model, messages, tools, signal);
    return;
  }

  const stream = await client.chat.completions.create(
    {
      model,
      messages,
      tools: tools.length > 0 ? tools : undefined,
      tool_choice: tools.length > 0 ? "auto" : undefined,
      stream: true,
    },
    { signal },
  );

  // Accumulate tool calls across chunks
  const toolCallMap = new Map<
    number,
    { id: string; name: string; arguments: string }
  >();

  for await (const chunk of stream) {
    const choice = chunk.choices[0];
    if (!choice) continue;

    const delta = choice.delta;

    if (delta?.content) {
      yield { type: "token", content: delta.content };
    }

    if (delta?.tool_calls) {
      for (const tc of delta.tool_calls) {
        const existing = toolCallMap.get(tc.index);
        if (existing) {
          if (tc.function?.arguments) {
            existing.arguments += tc.function.arguments;
          }
        } else {
          toolCallMap.set(tc.index, {
            id: tc.id ?? "",
            name: tc.function?.name ?? "",
            arguments: tc.function?.arguments ?? "",
          });
        }
      }
    }
  }

  const calls = parseToolCalls([...toolCallMap.values()]);
  if (calls.length > 0) {
    yield { type: "tool_calls", calls };
  }

  yield { type: "done" };
}

/**
 * Parse streamed tool calls. If a parse fails we still emit the call so the
 * orchestrator can produce a tool-error result back to the model (every
 * tool call must have a matching result, otherwise the next turn errors out).
 */
function parseToolCalls(
  raw: { id: string; name: string; arguments: string }[],
): ToolCallResult[] {
  return raw.map((tc) => {
    try {
      const parsed = JSON.parse(tc.arguments) as Record<string, unknown>;
      return { id: tc.id, name: tc.name, arguments: parsed };
    } catch (e) {
      console.warn(
        `[ai] tool ${tc.name} returned malformed JSON arguments: ${
          e instanceof Error ? e.message : String(e)
        }`,
      );
      return { id: tc.id, name: tc.name, arguments: { __parseError: tc.arguments } };
    }
  });
}

function messageText(content: ChatCompletionMessageParam["content"]): string {
  if (content == null) return "";
  if (typeof content === "string") return content;
  return content
    .map((part) => ("text" in part ? part.text : ""))
    .join("");
}

/** Translate the loop's Chat Completions messages into Responses input items. */
export function toResponsesInput(messages: ChatRequestMessage[]): ResponseInputItem[] {
  const items: ResponseInputItem[] = [];
  for (const m of messages) {
    switch (m.role) {
      case "system":
      case "developer":
      case "user":
        items.push({ role: m.role, content: messageText(m.content) });
        break;
      case "assistant": {
        if (m.responsesOutput) {
          items.push(...m.responsesOutput);
          break;
        }
        const text = messageText(m.content);
        if (text) items.push({ role: "assistant", content: text });
        for (const tc of m.tool_calls ?? []) {
          if (tc.type !== "function") continue;
          items.push({
            type: "function_call",
            call_id: tc.id,
            name: tc.function.name,
            arguments: tc.function.arguments,
          });
        }
        break;
      }
      case "tool":
        items.push({
          type: "function_call_output",
          call_id: m.tool_call_id,
          output: messageText(m.content),
        });
        break;
      case "function":
        // Legacy role; the chat loop never produces it.
        break;
    }
  }
  return items;
}

/** Translate Chat Completions tool definitions into Responses function tools. */
export function toResponsesTools(tools: ChatCompletionTool[]): FunctionTool[] {
  return tools.flatMap((t) =>
    t.type === "function"
      ? [
          {
            type: "function" as const,
            name: t.function.name,
            description: t.function.description ?? null,
            parameters: t.function.parameters ?? null,
            // Our schemas are written for Chat Completions, which is
            // non-strict by default. Keep that meaning on Responses.
            strict: t.function.strict ?? false,
          },
        ]
      : [],
  );
}

async function* streamResponsesWithTools(
  client: OpenAI,
  model: string,
  messages: ChatRequestMessage[],
  tools: ChatCompletionTool[],
  signal?: AbortSignal,
): AsyncGenerator<StreamEvent> {
  const responsesTools = toResponsesTools(tools);
  const stream = await client.responses.create(
    {
      model,
      input: toResponsesInput(messages),
      tools: responsesTools.length > 0 ? responsesTools : undefined,
      tool_choice: responsesTools.length > 0 ? "auto" : undefined,
      // Nothing is kept on OpenAI's side between rounds. The loop replays the
      // full history, with reasoning carried as encrypted content.
      store: false,
      include: ["reasoning.encrypted_content"],
      stream: true,
    },
    { signal },
  );

  // Finished output items, by their position in the response.
  const output: ResponseOutputItem[] = [];

  for await (const event of stream) {
    switch (event.type) {
      case "response.output_text.delta":
        if (event.delta) yield { type: "token", content: event.delta };
        break;
      case "response.output_item.done":
        output[event.output_index] = event.item;
        break;
      case "response.failed":
        throw new Error(
          event.response.error?.message ?? "The AI server couldn't finish the response.",
        );
      case "error":
        throw new Error(event.message);
    }
  }

  const finished = output.filter((item) => item !== undefined);
  const calls = parseToolCalls(
    finished.flatMap((item) =>
      item.type === "function_call"
        ? [{ id: item.call_id, name: item.name, arguments: item.arguments }]
        : [],
    ),
  );
  if (calls.length > 0) {
    const responsesOutput = finished.filter(
      (item): item is ResponseReasoningItem | ResponseOutputMessage | ResponseFunctionToolCall =>
        item.type === "reasoning" || item.type === "message" || item.type === "function_call",
    );
    yield { type: "tool_calls", calls, responsesOutput };
  }

  yield { type: "done" };
}

// ----- Model Test -----

/**
 * Send a tiny completion to confirm a provider answers for a model with
 * valid credentials. Used by the Models section's Test buttons and the
 * onboarding AI step.
 */
export async function testModel(
  provider: Provider,
  model: string,
): Promise<{ ok: true } | { ok: false; error: string }> {
  try {
    await createAIClient(provider).chat.completions.create({
      model,
      messages: [{ role: "user", content: "Hi" }],
    });
    return { ok: true };
  } catch (e) {
    return { ok: false, error: describeAIRequestError(e) };
  }
}

// ----- Markdown to HTML -----

export function markdownToBasicHtml(md: string): string {
  const raw = marked.parse(md, { async: false }) as string;
  return DOMPurify.sanitize(raw);
}
