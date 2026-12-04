import { useState } from "react";
import { Loader2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";
import { useAppStore } from "@/stores/appStore";
import { SettingRow, SettingsSection } from "@/components/settings/SettingRow";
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
    <SettingsSection
      id="models"
      title="Models"
      description="Every AI feature uses the default model unless you choose another here."
    >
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
    </SettingsSection>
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
    <SettingRow
      label={label}
      description={
        <>
          {subtitle}
          {resolved.status === "ready" && (
            <LocalityBadge provider={resolved.provider} className="mt-0.5 flex" />
          )}
        </>
      }
      control={
        <>
          {children}
          <Button
            variant="secondary"
            size="compact"
            onClick={runTest}
            disabled={test?.status === "running"}
            aria-label={`Test ${label}`}
          >
            {test?.status === "running" ? <Loader2 className="animate-spin" /> : "Test"}
          </Button>
        </>
      }
    >
      {test && test.status !== "running" && (
        <p
          role="status"
          className={cn(
            "mt-1 text-2xs/3.5",
            test.status === "ok" ? "text-muted-foreground" : "text-destructive",
          )}
        >
          {test.status === "ok" ? `${test.model} answered.` : test.message}
        </p>
      )}
    </SettingRow>
  );
}
