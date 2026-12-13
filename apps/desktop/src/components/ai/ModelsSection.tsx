import { useAppStore } from "@/stores/appStore";
import { SettingRow, SettingsSection } from "@/components/settings/SettingRow";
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
    updateSettings({ aiConfig: { ...useAppStore.getState().settings.aiConfig, ...next } });
  const setUsageDefault = (usage: ModelUsage, choice: ModelChoice) =>
    setConfig({ usageDefaults: { ...aiConfig.usageDefaults, [usage]: choice } });

  return (
    <SettingsSection
      id="models"
      title="Models"
    >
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
            subtitle={USED_BY[usage]}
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
    </SettingsSection>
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
        <TestedChoice label={label} config={config} request={request}>
          {children}
        </TestedChoice>
      }
    />
  );
}
