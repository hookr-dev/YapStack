import { useState } from "react";
import { Loader2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import type { AIConfig } from "@/lib/ai";
import { resolveModel, type ModelRequest } from "@/lib/ai-config";
import { modelDisplayName } from "@/lib/model-catalogue";
import { cn } from "@/lib/utils";
import { useModelTest } from "./useModelTest";

/**
 * A choice with a Test button beside it and the result under it. Test runs
 * what the feature would, against the given config (saved, or a draft on
 * screen). A changed choice clears a stale result.
 */
export function TestedChoice({
  label,
  title,
  config,
  request,
  children,
}: {
  label: string;
  /** A row title shown before the picker. */
  title?: string;
  config: AIConfig;
  request: ModelRequest;
  children: React.ReactNode;
}) {
  const { state, run, reset } = useModelTest();
  const resolved = resolveModel(config, request);
  const resolvedKey =
    resolved.status === "ready" ? `${resolved.provider.id}::${resolved.model}` : resolved.status;
  const [testedKey, setTestedKey] = useState(resolvedKey);
  if (testedKey !== resolvedKey) {
    setTestedKey(resolvedKey);
    reset();
  }

  return (
    <div className="space-y-1">
      <div className="flex items-center gap-2">
        {title && <span className="min-w-0 flex-1 text-sm">{title}</span>}
        <div className={title ? "w-56 shrink-0" : "min-w-0 flex-1"}>{children}</div>
        <Button
          type="button"
          variant="secondary"
          size="compact"
          className="w-16 shrink-0"
          onClick={() => void run(config, request)}
          disabled={state?.status === "running"}
          aria-label={`Test ${label}`}
        >
          {state?.status === "running" ? <Loader2 className="animate-spin" /> : "Test"}
        </Button>
      </div>
      {state && state.status !== "running" && (
        <p
          role="status"
          className={cn("text-xs", state.status === "ok" ? "text-muted-foreground" : "text-destructive")}
        >
          {state.status === "ok"
            ? `${resolved.status === "ready" ? modelDisplayName(resolved.provider.kind, state.model) : state.model} answered. It works.`
            : state.message}
        </p>
      )}
    </div>
  );
}
