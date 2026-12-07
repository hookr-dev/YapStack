import { useAppStore } from "@/stores/appStore";
import type { AIConfig, ModelChoice, ModelUsage } from "@/lib/ai";
import { resolveModel, type ModelRequest } from "@/lib/ai-config";
import { LocalityBadge, ModelPicker } from "./ModelPicker";
import { TestedChoice } from "./TestedChoice";
import { USAGE_ROWS } from "./useModelTest";

const USED_BY: Record<ModelUsage, string> = {
  actions: "Summaries and chat-bar actions.",
  dictation: "Dictation slots set to Use default.",
  insights: "Insights set to Use default.",
};

/** Settings → AI → Models: the main default and one optional default per usage. */
export function ModelsSection() {
  const aiConfig = useAppStore((s) => s.settings.aiConfig);
  const updateSettings = useAppStore((s) => s.updateSettings);

  const setConfig = (next: Partial<AIConfig>) =>
    updateSettings({ aiConfig: { ...aiConfig, ...next } });
  const setUsageDefault = (usage: ModelUsage, choice: ModelChoice) =>
    setConfig({ usageDefaults: { ...aiConfig.usageDefaults, [usage]: choice } });

  return (
    <div className="space-y-3">
      <div>
        <h4 className="text-xs font-medium uppercase text-muted-foreground">Models</h4>
        <p className="text-sm text-muted-foreground">
          Every AI feature uses the default model unless you choose another here.
        </p>
      </div>
      <div className="divide-y divide-border rounded-md border border-border bg-card">
        <ModelRow
          label="Default model"
          subtitle={
            aiConfig.defaultModel
              ? "Chat, and everything left on Use default."
              : "Not set. AI features need a model."
          }
          config={aiConfig}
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
        {USAGE_ROWS.map(({ usage, label, request }) => {
          const choice = aiConfig.usageDefaults[usage];
          return (
            <ModelRow
              key={usage}
              label={label}
              subtitle={choice === "inherit" ? `Follows Default model. ${USED_BY[usage]}` : USED_BY[usage]}
              config={aiConfig}
              request={request}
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
  config,
  request,
  children,
}: {
  label: string;
  subtitle: string;
  config: AIConfig;
  /** What this row's feature asks the resolver, so Test runs what the feature would. */
  request: ModelRequest;
  children: React.ReactNode;
}) {
  const resolved = resolveModel(config, request);
  return (
    <div className="flex items-start gap-3 px-3 py-2.5">
      <div className="min-w-0 flex-1">
        <div className="text-sm font-medium">{label}</div>
        <p className="truncate text-xs text-muted-foreground">{subtitle}</p>
        {resolved.status === "ready" && <LocalityBadge provider={resolved.provider} />}
      </div>
      <div className="w-[23rem] shrink-0">
        <TestedChoice label={label} config={config} request={request}>
          {children}
        </TestedChoice>
      </div>
    </div>
  );
}
