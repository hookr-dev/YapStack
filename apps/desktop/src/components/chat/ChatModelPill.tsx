import { useEffect, useRef, useState } from "react";
import { toast } from "sonner";
import { useAppStore } from "@/stores/appStore";
import { ModelPicker } from "@/components/ai/ModelPicker";
import type { ModelChoice, ModelRef } from "@/lib/ai";
import { inheritTarget } from "@/lib/ai-config";
import {
  clearChatContextModelRef,
  getChatContextModelRef,
  setChatContextModelRef,
} from "@/lib/db";

/**
 * The chat composer's per-conversation model. Reads and writes the override
 * row in `chat_context_settings`; "Use default" deletes the row so the
 * defaults apply again (the main default for typed messages, the AI actions
 * default for actions).
 *
 * The async DB read stays local: nothing else shows the override, and a copy
 * in Zustand would be a second source of truth. State resets when the
 * contextKey changes.
 */
export function ChatModelPill({ contextKey }: { contextKey: string }) {
  const inheritModel = useAppStore((s) => inheritTarget(s.settings.aiConfig, "chat"));
  const [override, setOverride] = useState<ModelRef | null>(null);
  // The conversation on screen right now. A save started in one conversation
  // can finish after the user switched to another; its result must not land
  // in the new conversation's pill.
  const contextKeyRef = useRef(contextKey);
  contextKeyRef.current = contextKey;

  useEffect(() => {
    let cancelled = false;
    if (!contextKey) {
      setOverride(null);
      return;
    }
    getChatContextModelRef(contextKey)
      .then((value) => {
        if (!cancelled) setOverride(value);
      })
      .catch(() => {
        if (!cancelled) setOverride(null);
      });
    return () => {
      cancelled = true;
    };
  }, [contextKey]);

  // Persist before updating local state: the send path reads the DB row, so
  // the pill must never show a pick the next send won't use.
  async function handleChange(next: ModelChoice) {
    const startedKey = contextKey;
    try {
      if (next === "inherit") await clearChatContextModelRef(startedKey);
      else await setChatContextModelRef(startedKey, next);
      if (contextKeyRef.current === startedKey) setOverride(next === "inherit" ? null : next);
    } catch (err) {
      toast.error(
        `Couldn't save the model choice: ${err instanceof Error ? err.message : String(err)}`,
      );
    }
  }

  return (
    <ModelPicker
      ariaLabel="Model for this chat"
      modes="inherit"
      value={override ?? "inherit"}
      inheritTarget={inheritModel}
      onChange={handleChange}
    />
  );
}
