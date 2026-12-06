import { useId } from "react";
import { useAppStore } from "@/stores/appStore";
import { Input } from "@/components/ui/input";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { ModelPicker } from "@/components/ai/ModelPicker";
import {
  ItemDeleteButton,
  ItemField,
  ItemNameField,
  ItemPromptField,
  ItemRow,
} from "@/components/settings/ItemList";
import {
  CADENCE_PRESET_OPTIONS,
  INSIGHT_TYPE_OPTIONS,
  applyTemplate,
  describeTrigger,
  resolveTriggerConfig,
  type CadencePreset,
  type Insight,
  type InsightType,
  type TriggerConfig,
} from "@/lib/insights";

/// One insight in the Live insights list: a row that opens its editor in place.
export function InsightItem({
  insight,
  open,
  isDefault,
  autoFocusName,
  onNameFocused,
  onToggle,
  onUpdate,
  onDelete,
}: {
  insight: Insight;
  open: boolean;
  /** Runs from the start of every session. */
  isDefault: boolean;
  autoFocusName: boolean;
  onNameFocused: () => void;
  onToggle: (id: string) => void;
  onUpdate: (id: string, updates: Partial<Insight>) => void;
  onDelete: (id: string) => void;
}) {
  const insightsDefault = useAppStore((s) => s.settings.aiConfig.usageDefaults.insights);
  const defaultModel = useAppStore((s) => s.settings.aiConfig.defaultModel);
  const inheritTarget = insightsDefault === "inherit" ? defaultModel : insightsDefault;
  const name = insight.name.trim() || "New Insight";

  const handleTypeChange = (next: InsightType) => {
    if (next === "custom") {
      // Selecting Custom just marks it freeform — leave the prompt + cadence as-is.
      onUpdate(insight.id, { type: "custom" });
    } else {
      // Seed the starter prompt + recommended cadence for this type.
      onUpdate(insight.id, applyTemplate(next));
    }
  };

  const handlePresetChange = (next: CadencePreset) => {
    if (next === "custom") {
      // Seed the custom knobs from whatever was effective before, so the user
      // starts editing from their current cadence rather than a blank slate.
      onUpdate(insight.id, {
        trigger: { preset: "custom", ...resolveTriggerConfig(insight) },
      });
    } else {
      // Keep the stored numbers (harmless — the engine reads the preset's
      // values); just flip the preset.
      onUpdate(insight.id, { trigger: { ...insight.trigger, preset: next } });
    }
  };

  const typeLabel = INSIGHT_TYPE_OPTIONS.find((o) => o.value === insight.type)?.label;
  const cadenceLabel = CADENCE_PRESET_OPTIONS.find((o) => o.value === insight.trigger.preset)?.label;
  const modelLabel = insight.model === "inherit" ? inheritTarget?.model : insight.model.model;
  const summary = [typeLabel, cadenceLabel, modelLabel].filter(Boolean).join(" · ");

  return (
    <ItemRow
      id={insight.id}
      name={name}
      summary={summary}
      trailing={isDefault ? <span className="shrink-0 text-xs text-muted-foreground">Default</span> : undefined}
      trailingText={isDefault ? "Default insight" : undefined}
      open={open}
      onToggle={onToggle}
    >
      <ItemNameField
        value={insight.name}
        fallback="New Insight"
        autoFocus={autoFocusName}
        onFocused={onNameFocused}
        onChange={(next) => onUpdate(insight.id, { name: next })}
      />
      <ItemField
        field="type"
        label="Type"
        control={
          <Select value={insight.type} onValueChange={(v) => handleTypeChange(v as InsightType)}>
            <SelectTrigger size="xs" aria-label={`Type for ${name}`}>
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {INSIGHT_TYPE_OPTIONS.map((o) => (
                <SelectItem key={o.value} value={o.value}>
                  {o.label}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        }
      />
      <ItemField
        field="cadence"
        label="How often"
        description={describeTrigger(resolveTriggerConfig(insight))}
        control={
          <Select
            value={insight.trigger.preset}
            onValueChange={(v) => handlePresetChange(v as CadencePreset)}
          >
            <SelectTrigger size="xs" aria-label={`How often for ${name}`}>
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {CADENCE_PRESET_OPTIONS.map((o) => (
                <SelectItem key={o.value} value={o.value}>
                  {o.label}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        }
      />
      {insight.trigger.preset === "custom" && <CadenceKnobs insight={insight} onUpdate={onUpdate} />}
      <ItemField
        field="model"
        label="Model"
        control={
          <ModelPicker
            ariaLabel={`Model for ${name}`}
            variant="field"
            modes="inherit"
            value={insight.model}
            inheritTarget={inheritTarget}
            onChange={(next) => onUpdate(insight.id, { model: next })}
          />
        }
      />
      {/* Editing a templated prompt flips the type to Custom, mirroring how
          editing a cadence knob flips the cadence preset to Custom. */}
      <ItemPromptField
        label="Prompt"
        value={insight.prompt}
        placeholder="Describe what this insight should pull from the live transcript, e.g. “list any acronyms or jargon a newcomer might miss”."
        onChange={(prompt) => onUpdate(insight.id, { prompt, type: "custom" })}
      />
      <ItemDeleteButton
        name={name}
        noun="insight"
        consequence={
          isDefault
            ? "It’s your default insight, so new sessions will start with none."
            : "Its prompt is deleted too."
        }
        onConfirm={() => onDelete(insight.id)}
      />
    </ItemRow>
  );
}

/** The custom cadence knobs of one Insight, under its How often field. */
function CadenceKnobs({
  insight,
  onUpdate,
}: {
  insight: Insight;
  onUpdate: (id: string, updates: Partial<Insight>) => void;
}) {
  const setKnob = (field: keyof TriggerConfig, value: number) => {
    onUpdate(insight.id, {
      trigger: { ...insight.trigger, preset: "custom", [field]: value },
    });
  };

  return (
    <div data-item-field="cadence-knobs" className="pl-4">
      <Knob
        label="Threshold"
        suffix="words"
        step={10}
        value={insight.trigger.thresholdWords}
        onChange={(v) => setKnob("thresholdWords", v)}
      />
      <Knob
        label="Settle"
        suffix="s"
        step={0.5}
        value={insight.trigger.settleSeconds}
        onChange={(v) => setKnob("settleSeconds", v)}
      />
      <Knob
        label="Min gap"
        suffix="s"
        step={1}
        value={insight.trigger.minIntervalSeconds}
        onChange={(v) => setKnob("minIntervalSeconds", v)}
      />
      <Knob
        label="Max wait"
        suffix="s"
        step={5}
        value={insight.trigger.maxWaitSeconds}
        onChange={(v) => setKnob("maxWaitSeconds", v)}
      />
    </div>
  );
}

function Knob({
  label,
  suffix,
  step,
  value,
  onChange,
}: {
  label: string;
  suffix: string;
  step: number;
  value: number;
  onChange: (value: number) => void;
}) {
  const id = useId();
  return (
    <ItemField
      label={label}
      htmlFor={id}
      control={
        <>
          <Input
            id={id}
            density="compact"
            type="number"
            min={0}
            step={step}
            value={value}
            onChange={(e) => onChange(Number(e.target.value))}
            className="w-16 text-right tabular-nums"
          />
          <span className="w-9 text-muted-foreground">{suffix}</span>
        </>
      }
    />
  );
}
