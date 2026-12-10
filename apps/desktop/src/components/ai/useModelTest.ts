import { useState } from "react";
import { testModel, type AIConfig, type ModelUsage } from "@/lib/ai";
import { resolveModel, type ModelRequest } from "@/lib/ai-config";

/** Each usage that can have its own default, and what its feature asks the resolver. */
export const USAGE_ROWS: { usage: ModelUsage; label: string; request: ModelRequest }[] = [
  { usage: "actions", label: "AI actions & summaries", request: { usage: "actions", override: null } },
  { usage: "dictation", label: "Dictation AI rewrite", request: { usage: "dictation", choice: "inherit" } },
  { usage: "insights", label: "Live insights", request: { usage: "insights", choice: "inherit" } },
];

export type ModelTestState =
  | { status: "running" }
  | { status: "ok"; model: string }
  | { status: "failed"; message: string };

/**
 * Test what a feature would run: resolve its request against a config (the
 * saved one, or a draft that isn't saved yet) and send that model a one-token
 * completion. An unresolvable choice fails with the resolver's own words; it
 * never tries a different model.
 */
export function useModelTest() {
  const [state, setState] = useState<ModelTestState | null>(null);

  async function run(config: AIConfig, request: ModelRequest) {
    const resolution = resolveModel(config, request);
    if (resolution.status === "off") return;
    if (resolution.status === "unavailable") {
      setState({ status: "failed", message: resolution.message });
      return;
    }
    setState({ status: "running" });
    const result = await testModel(resolution.provider, resolution.model);
    setState(
      result.ok
        ? { status: "ok", model: resolution.model }
        : { status: "failed", message: result.error },
    );
  }

  return { state, run, reset: () => setState(null) };
}
