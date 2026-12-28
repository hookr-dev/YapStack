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
import { Marked } from "marked";
import DOMPurify from "dompurify";
import { parseDbTimestampMs, type DbDictationHistory, type DbSegment } from "./db";
import type { ToolCallResult } from "./ai-tools";
import type { FolderTreeNode } from "./folder-tree";
import { isSegmentHidden } from "./segment-visibility";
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

export type AIProviderKind =
  | "openai"
  | "anthropic"
  | "gemini"
  | "openrouter"
  | "ollama"
  | "lmstudio"
  | "llamacpp"
  | "custom";

/**
 * Where a kind's requests go, which is how Connect groups the kinds: a cloud
 * account, a server on this computer, or any address the user types.
 */
export type ProviderGroup = "cloud" | "local" | "custom";

export interface ProviderKindInfo {
  /** What the kind is called in the UI, and its first account's label. */
  name: string;
  group: ProviderGroup;
  /** The line under the name in the Connect gallery. */
  tagline: string;
  /** Where Connect looks first. Custom has none: the user types an address. */
  defaultBaseUrl: string;
  /** Cloud kinds need a key; local servers and custom servers usually don't. */
  needsKey: boolean;
  keyUrl?: string;
  /** How the kind's API keys start: the key field's placeholder, and how Connect spots a key pasted under the wrong provider. */
  keyPrefix?: string;
}

/** Every kind, in the order Connect offers them. */
export const PROVIDER_KINDS: Record<AIProviderKind, ProviderKindInfo> = {
  openai: {
    name: "OpenAI",
    group: "cloud",
    tagline: "GPT models",
    defaultBaseUrl: "https://api.openai.com/v1",
    needsKey: true,
    keyUrl: "https://platform.openai.com/api-keys",
    keyPrefix: "sk-",
  },
  anthropic: {
    name: "Anthropic",
    group: "cloud",
    tagline: "Claude models",
    defaultBaseUrl: "https://api.anthropic.com/v1",
    needsKey: true,
    keyUrl: "https://platform.claude.com/settings/keys",
    keyPrefix: "sk-ant-",
  },
  gemini: {
    name: "Google Gemini",
    group: "cloud",
    tagline: "Gemini models",
    defaultBaseUrl: "https://generativelanguage.googleapis.com/v1beta/openai",
    needsKey: true,
    keyUrl: "https://aistudio.google.com/apikey",
    keyPrefix: "AIza",
  },
  openrouter: {
    name: "OpenRouter",
    group: "cloud",
    tagline: "Many models, one key",
    defaultBaseUrl: "https://openrouter.ai/api/v1",
    needsKey: true,
    keyUrl: "https://openrouter.ai/settings/keys",
    keyPrefix: "sk-or-",
  },
  ollama: {
    name: "Ollama",
    group: "local",
    tagline: "Runs models on this computer",
    defaultBaseUrl: "http://127.0.0.1:11434/v1",
    needsKey: false,
  },
  lmstudio: {
    name: "LM Studio",
    group: "local",
    tagline: "Runs models on this computer",
    defaultBaseUrl: "http://127.0.0.1:1234/v1",
    needsKey: false,
  },
  llamacpp: {
    name: "llama.cpp",
    group: "local",
    tagline: "Runs models on this computer",
    defaultBaseUrl: "http://127.0.0.1:8080/v1",
    needsKey: false,
  },
  custom: {
    name: "Custom server",
    group: "custom",
    tagline: "Any address that speaks the OpenAI API, such as Groq, Mistral or vLLM",
    defaultBaseUrl: "",
    needsKey: false,
  },
};

/** False for a kind this build doesn't know, such as one synced from a newer build. */
export function isKnownKind(kind: string): kind is AIProviderKind {
  return Object.prototype.hasOwnProperty.call(PROVIDER_KINDS, kind);
}

/** The kinds in `group`, in Connect's order. */
export function kindsIn(group: ProviderGroup): AIProviderKind[] {
  return (Object.keys(PROVIDER_KINDS) as AIProviderKind[]).filter(
    (kind) => PROVIDER_KINDS[kind].group === group,
  );
}

/**
 * The cloud kind a pasted key belongs to, by its prefix, or undefined. The
 * longest matching prefix wins, so an Anthropic key ("sk-ant-…") never reads
 * as an OpenAI one ("sk-…").
 */
export function kindForKey(key: string): AIProviderKind | undefined {
  const trimmed = key.trim();
  let best: { kind: AIProviderKind; length: number } | undefined;
  for (const [kind, info] of Object.entries(PROVIDER_KINDS) as [AIProviderKind, ProviderKindInfo][]) {
    const prefix = info.keyPrefix;
    if (prefix && trimmed.startsWith(prefix) && prefix.length > (best?.length ?? 0)) {
      best = { kind, length: prefix.length };
    }
  }
  return best?.kind;
}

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
  /** Off keeps the key and catalogue; choices that name it read Unavailable. */
  enabled: boolean;
  availableModels?: string[];
  fetchedAt?: string;
  /** The last check's failure, in the words the status line shows. */
  fetchError?: string;
  /** Model ids the user added by hand. Always offered, listed or not. */
  customModels?: string[];
  /** Model ids the user hid from every picker. */
  hiddenModels?: string[];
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
  /**
   * Providers removed while at an address other than their kind's default.
   * A choice that still names one must not resume at the default address.
   */
  removedAtOtherAddress?: Pick<ModelRef, "kind" | "label">[];
  /**
   * Starred models, the picker's opening view. Portable references, so a
   * favorite whose provider is gone stays listed as Unavailable. Absent in
   * state saved before favorites existed.
   */
  favorites?: ModelRef[];
  /** Models picked on this device, newest first. Absent until one is picked. */
  recents?: ModelRef[];
}

export const DEFAULT_AI_CONFIG: AIConfig = {
  providers: [],
  defaultModel: null,
  usageDefaults: { actions: "inherit", dictation: "inherit", insights: "inherit" },
};

export function sameModelRef(a: ModelRef, b: ModelRef): boolean {
  return a.kind === b.kind && a.label === b.label && a.model === b.model;
}

/** `refs` with `ref` added at the end, or removed when it is already there. */
export function toggleModelRef(refs: readonly ModelRef[], ref: ModelRef): ModelRef[] {
  return refs.some((r) => sameModelRef(r, ref))
    ? refs.filter((r) => !sameModelRef(r, ref))
    : [...refs, ref];
}

const MAX_RECENTS = 12;

/** `recents` with `picked` first and the model it replaced, if any, next. */
export function addRecentModel(
  recents: readonly ModelRef[],
  picked: ModelRef,
  replaced: ModelRef | null,
): ModelRef[] {
  const front = replaced && !sameModelRef(replaced, picked) ? [picked, replaced] : [picked];
  return [...front, ...recents.filter((r) => !front.some((f) => sameModelRef(f, r)))].slice(0, MAX_RECENTS);
}

/** The provider on this device that a reference names, by kind and label. */
export function findProvider(
  providers: Provider[],
  ref: Pick<ModelRef, "kind" | "label">,
): Provider | undefined {
  return providers.find((p) => p.kind === ref.kind && p.label === ref.label);
}

/**
 * True for a cloud or local kind at its unchanged default address, which
 * always leads to the same company or stays on this computer.
 * Custom servers have no default address.
 */
export function isDefaultAddress(kind: AIProviderKind, baseUrl: string): boolean {
  const { group, defaultBaseUrl } = PROVIDER_KINDS[kind];
  return group !== "custom" && baseUrl.trim().replace(/\/$/, "") === defaultBaseUrl;
}

/**
 * `desired` when no other provider of `kind` uses it and it isn't `reserved`,
 * otherwise the first free `desired (2)`, `desired (3)`, and so on. `exceptId`
 * skips the provider being edited.
 */
export function uniqueProviderLabel(
  providers: Provider[],
  kind: AIProviderKind,
  desired: string,
  exceptId?: string,
  reserved: string[] = [],
): string {
  const taken = new Set([
    ...reserved,
    ...providers.filter((p) => p.kind === kind && p.id !== exceptId).map((p) => p.label),
  ]);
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
export function providerLocality(provider: Pick<Provider, "baseUrl" | "label">): string {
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
 * Construct an OpenAI client for a provider. Local and custom servers accept
 * a blank key; the placeholder only satisfies the SDK constructor.
 */
export function createAIClient(provider: Provider): OpenAI {
  const headers: Record<string, string> = {};
  if (provider.kind === "openrouter") {
    headers["HTTP-Referer"] = "https://yapstack.app";
    headers["X-Title"] = "YapStack";
  }
  const apiKey =
    !PROVIDER_KINDS[provider.kind].needsKey && !provider.apiKey
      ? "sk-no-key-required"
      : provider.apiKey;
  return new OpenAI({
    apiKey,
    baseURL: provider.baseUrl,
    dangerouslyAllowBrowser: true,
    defaultHeaders: Object.keys(headers).length > 0 ? headers : undefined,
    fetch: tauriFetch,
    // The SDK logs replies it can't parse, and console.error reaches the log file.
    logLevel: "off",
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
  // Its message quotes the reply.
  if (err instanceof SyntaxError) return "The AI server's reply couldn't be read.";
  return err instanceof Error ? err.message : String(err);
}

/** Why listing a provider's models failed, as Connect and the status line tell it. */
export type ModelListFailure =
  | "key-rejected"
  | "unreachable"
  | "not-compatible"
  | "timed-out"
  | "other";

export class ModelListError extends Error {
  constructor(
    readonly failure: ModelListFailure,
    message: string,
  ) {
    super(message);
    this.name = "ModelListError";
  }
}

const MODEL_LIST_TIMEOUT_MS = 10_000;

/**
 * List the models an OpenAI-compatible server offers. This is how Connect
 * validates a provider and how Test checks it. Failures throw a
 * `ModelListError` carrying the class Connect shows.
 *
 * The key goes in `Authorization: Bearer` when there is one, except for
 * Anthropic. Cloud kinds need it; local servers ignore it.
 */
export async function fetchModelList(
  kind: AIProviderKind,
  baseUrl: string,
  apiKey?: string,
): Promise<string[]> {
  // Anthropic pages its model list, 20 to a page unless asked for more.
  const url =
    baseUrl.trim().replace(/\/$/, "") + (kind === "anthropic" ? "/models?limit=1000" : "/models");
  const key = apiKey?.trim();
  // Anthropic's model list is its own API, which takes the key in x-api-key.
  // Chat goes through its OpenAI-compatible endpoint, which takes Bearer.
  const headers: Record<string, string> | undefined = !key
    ? undefined
    : kind === "anthropic"
      ? { "x-api-key": key, "anthropic-version": "2023-06-01" }
      : { Authorization: `Bearer ${key}` };
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), MODEL_LIST_TIMEOUT_MS);
  let res: Response;
  try {
    res = await tauriFetch(url, {
      headers,
      signal: controller.signal,
    });
  } catch (e) {
    const message = e instanceof Error ? e.message : String(e);
    throw new ModelListError(controller.signal.aborted ? "timed-out" : "unreachable", message);
  } finally {
    clearTimeout(timer);
  }
  if (res.status === 401 || res.status === 403) {
    throw new ModelListError("key-rejected", `HTTP ${res.status}`);
  }
  // Gemini answers a bad key with 400 INVALID_ARGUMENT, not 401.
  if (res.status === 400 && kind === "gemini" && /api key/i.test(await res.text().catch(() => ""))) {
    throw new ModelListError("key-rejected", "HTTP 400");
  }
  if (res.status === 404) throw new ModelListError("not-compatible", "HTTP 404");
  if (!res.ok) throw new ModelListError("other", `HTTP ${res.status}`);
  let json: { data?: Array<{ id?: unknown }> };
  try {
    json = (await res.json()) as typeof json;
  } catch {
    throw new ModelListError("not-compatible", "The response isn't JSON");
  }
  if (!Array.isArray(json.data)) {
    throw new ModelListError("not-compatible", "The response has no model list");
  }
  // Gemini lists "models/gemini-…"; chat takes the bare id.
  const bare = (id: string) => (kind === "gemini" ? id.replace(/^models\//, "") : id);
  return json.data
    .map((m) => (typeof m.id === "string" ? bare(m.id) : null))
    .filter((id): id is string => !!id);
}

/** `host:port` for copy, or the raw address when it doesn't parse. */
export function displayAddress(baseUrl: string): string {
  try {
    return new URL(baseUrl).host;
  } catch {
    return baseUrl;
  }
}

/**
 * A model-list failure in plain words: `summary` for the status line and the
 * Connect step, `detail` (the raw reason) only for failures we can't name.
 */
export function describeModelListError(
  err: unknown,
  kind: AIProviderKind,
  baseUrl: string,
): { summary: string; detail?: string } {
  const failure = err instanceof ModelListError ? err.failure : "other";
  const host = displayAddress(baseUrl);
  switch (failure) {
    case "key-rejected":
      return { summary: "Key rejected. Check the key and try again." };
    case "unreachable":
      return {
        summary:
          PROVIDER_KINDS[kind].group === "local"
            ? `Can't reach ${host}. Is ${PROVIDER_KINDS[kind].name} running?`
            : `Can't reach ${host}. Check the address and your connection.`,
      };
    case "not-compatible":
      return { summary: `${host} didn't answer like an OpenAI-compatible server.` };
    case "timed-out":
      return { summary: `${host} took too long to answer.` };
    case "other":
      return {
        summary: `Couldn't list models from ${host}.`,
        detail: err instanceof Error ? err.message : String(err),
      };
  }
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
 * any LLM / AI feature only if it is neither hidden nor soft-deleted. Hidden, by
 * the user or by the app as a copy of the other speaker, means "keep this in the
 * transcript UI but exclude it from AI";
 * deleted is gone entirely. EVERY path that feeds segment text to a model
 * (transcript context, insights, chat tools, auto-tag suggestions) must gate on
 * this — segments are loaded unfiltered for the transcript UI (which renders and
 * un-hides them), so exclusion happens here at the AI boundary, not at load.
 */
export function isVisibleSegment(seg: DbSegment): boolean {
  return !isSegmentHidden(seg) && !seg.deleted_at;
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

/** The user's local day of a database time as `YYYY-MM-DD`, which reads the same everywhere. */
export function localDay(dbTime: string): string {
  const d = new Date(parseDbTimestampMs(dbTime));
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
}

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
    const date = c.date ? localDay(c.date) : "";
    const folder = c.folderPath ? ` folder="${c.folderPath}"` : "";
    return `- session_id=${c.id} title="${c.title || "Untitled"}" date=${date}${folder}`;
  });
  return lines.join("\n");
}

// ----- Dictation Context Assembly -----

export function assembleDictationContext(entries: DbDictationHistory[]): string {
  return entries
    .map((e) => {
      const date = new Date(parseDbTimestampMs(e.created_at));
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
    } catch {
      console.warn(`[ai] tool ${tc.name} returned malformed JSON arguments`);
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
function toResponsesInput(messages: ChatRequestMessage[]): ResponseInputItem[] {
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
    }
  }
  return items;
}

/** Translate Chat Completions tool definitions into Responses function tools. */
function toResponsesTools(tools: ChatCompletionTool[]): FunctionTool[] {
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
      case "response.incomplete": {
        const reason = event.response.incomplete_details?.reason;
        throw new Error(`The response stopped before it finished${reason ? ` (${reason})` : ""}.`);
      }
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

const markdown = new Marked({
  renderer: { image: ({ text, href }) => text || href },
});

/** Sanitized HTML that loads nothing: an image address could carry library text to its server. */
export function markdownToBasicHtml(md: string): string {
  const raw = markdown.parse(md, { async: false }) as string;
  return DOMPurify.sanitize(raw, {
    FORBID_TAGS: ["img", "svg", "style"],
    FORBID_ATTR: ["src", "srcset", "poster", "background", "style"],
  });
}
