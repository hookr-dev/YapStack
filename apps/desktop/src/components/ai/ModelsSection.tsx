import { useState } from "react";
import { Loader2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { useAppStore } from "@/stores/appStore";
import { testModel, type AIConfig, type ModelChoice, type ModelUsage } from "@/lib/ai";
import { resolveModel, type ModelRequest } from "@/lib/ai-config";
import { LocalityBadge, ModelPicker } from "./ModelPicker";

const USAGE_ROWS: { usage: ModelUsage; label: string; usedBy: string }[] = [
  { usage: "actions", label: "AI actions & summaries", usedBy: "Summaries and chat-bar actions." },
  { usage: "dictation", label: "Dictation AI rewrite", usedBy: "Dictation slots set to Use default." },
  { usage: "insights", label: "Live insights", usedBy: "Insights set to Use default." },
];

type TestState =
  | { status: "running" }
  | { status: "ok"; model: string }
  | { status: "failed"; message: string };

/** Settings → AI → Models: the main default and one optional default per usage. */
export function ModelsSection() {
  const aiConfig = useAppStore((s) => s.settings.aiConfig);
  const updateSettings = useAppStore((s) => s.updateSettings);

  const setConfig = (next: Partial<AIConfig>) =>
    updateSettings({ aiConfig: { ...aiConfig, ...next } });
  const setUsageDefault = (usage: ModelUsage, choice: ModelChoice) =>
    setConfig({ usageDefaults: { ...aiConfig.usageDefaults, [usage]: choice } });

  return (
    <div data-setting-id="models" className="space-y-3">
      <div>
        <h4 className="text-[11px] font-medium uppercase text-muted-foreground">Models</h4>
        <p className="text-[11px] text-muted-foreground">
          Every AI feature uses the default model unless you choose another here.
        </p>
      </div>
      <div className="divide-y divide-border rounded-md border border-border bg-card">
        {/* Keyed on the choices a row resolves through, so a stale Test result clears. */}
        <ModelRow
          key={JSON.stringify(aiConfig.defaultModel)}
          label="Default model"
          subtitle={
            aiConfig.defaultModel
              ? "Chat, and everything left on Use default."
              : "Not set. AI features need a model."
          }
          request={{ usage: "chat", override: null }}
        >
          <ModelPicker
            ariaLabel="Default model"
            variant="field"
            modes="none"
            value={aiConfig.defaultModel}
            onChange={(next) => setConfig({ defaultModel: next })}
          />
        </ModelRow>
        {USAGE_ROWS.map(({ usage, label, usedBy }) => {
          const choice = aiConfig.usageDefaults[usage];
          return (
            <ModelRow
              key={`${usage}:${JSON.stringify([choice, aiConfig.defaultModel])}`}
              label={label}
              subtitle={choice === "inherit" ? `Follows Default model. ${usedBy}` : usedBy}
              request={
                usage === "actions"
                  ? { usage, override: null }
                  : { usage, choice: "inherit" }
              }
            >
              <ModelPicker
                ariaLabel={label}
                variant="field"
                modes="inherit"
                value={choice}
                inheritTarget={aiConfig.defaultModel}
                onChange={(next) => setUsageDefault(usage, next)}
              />
            </ModelRow>
          );
        })}
      </div>
    </div>
  );
}

function ModelRow({
  label,
  subtitle,
  request,
  children,
}: {
  label: string;
  subtitle: string;
  /** What this row's feature asks the resolver, so Test runs what the feature would. */
  request: ModelRequest;
  children: React.ReactNode;
}) {
  const [test, setTest] = useState<TestState | null>(null);
  const aiConfig = useAppStore((s) => s.settings.aiConfig);
  const resolved = resolveModel(aiConfig, request);

  async function runTest() {
    const resolution = resolveModel(useAppStore.getState().settings.aiConfig, request);
    if (resolution.status === "off") return;
    if (resolution.status === "unavailable") {
      setTest({ status: "failed", message: resolution.message });
      return;
    }
    setTest({ status: "running" });
    const result = await testModel(resolution.provider, resolution.model);
    setTest(
      result.ok
        ? { status: "ok", model: resolution.model }
        : { status: "failed", message: result.error },
    );
  }

  return (
    <div className="space-y-1.5 px-3 py-2.5">
      <div className="flex items-center gap-3">
        <div className="min-w-0 flex-1">
          <div className="text-xs font-medium">{label}</div>
          <p className="truncate text-[11px] text-muted-foreground">{subtitle}</p>
          {resolved.status === "ready" && <LocalityBadge provider={resolved.provider} />}
        </div>
        <div className="w-72 shrink-0">{children}</div>
        <Button
          variant="outline"
          size="sm"
          className="h-8 w-14 shrink-0 text-xs"
          onClick={runTest}
          disabled={test?.status === "running"}
          aria-label={`Test ${label}`}
        >
          {test?.status === "running" ? <Loader2 className="size-3 animate-spin" /> : "Test"}
        </Button>
      </div>
      {test && test.status !== "running" && (
        <p
          role="status"
          className={
            test.status === "ok" ? "text-[11px] text-muted-foreground" : "text-[11px] text-destructive"
          }
        >
          {test.status === "ok" ? `${test.model} answered.` : test.message}
        </p>
      )}
    </div>
  );
}
