import { useId } from "react";
import { useAppStore } from "@/stores/appStore";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Textarea } from "@/components/ui/textarea";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { ModelPicker } from "@/components/ai/ModelPicker";
import { SettingRow } from "@/components/settings/SettingRow";
import { Trash2 } from "lucide-react";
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

export function InsightCard({
  insight,
  onUpdate,
  onDelete,
}: {
  insight: Insight;
  onUpdate: (id: string, updates: Partial<Insight>) => void;
  onDelete: (id: string) => void;
}) {
  const insightsDefault = useAppStore((s) => s.settings.aiConfig.usageDefaults.insights);
  const defaultModel = useAppStore((s) => s.settings.aiConfig.defaultModel);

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

  return (
    <>
      <SettingRow
        label={
          <Input
            density="compact"
            value={insight.name}
            onChange={(e) => onUpdate(insight.id, { name: e.target.value })}
            className="-my-1 -ml-2 w-44 border-transparent font-semibold hover:border-input data-[density=compact]:text-sm data-[density=compact]:bg-transparent"
          />
        }
        description={describeTrigger(resolveTriggerConfig(insight))}
        control={
          <Button
            variant="ghost"
            size="icon-xs"
            onClick={() => onDelete(insight.id)}
            className="text-muted-foreground hover:text-destructive"
            title="Delete insight"
          >
            <Trash2 />
          </Button>
        }
      />
      <SettingRow
        inset
        label="Type"
        control={
          <Select value={insight.type} onValueChange={(v) => handleTypeChange(v as InsightType)}>
            <SelectTrigger size="xs">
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
      <SettingRow
        inset
        label="How often"
        control={
          <Select
            value={insight.trigger.preset}
            onValueChange={(v) => handlePresetChange(v as CadencePreset)}
          >
            <SelectTrigger size="xs">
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
      <SettingRow
        inset
        label="Model"
        control={
          <ModelPicker
            ariaLabel={`Model for ${insight.name}`}
            variant="field"
            modes="inherit"
            value={insight.model}
            inheritTarget={insightsDefault === "inherit" ? defaultModel : insightsDefault}
            onChange={(next) => onUpdate(insight.id, { model: next })}
          />
        }
      />
      {/* Editing a templated prompt flips the type to Custom, mirroring how
          editing a cadence knob flips the cadence preset to Custom. */}
      <div className="py-2 pl-5">
        <Textarea
          value={insight.prompt}
          onChange={(e) => onUpdate(insight.id, { prompt: e.target.value, type: "custom" })}
          placeholder="System prompt — describe what this insight should extract from the live transcript (e.g. 'list any acronyms or jargon a non-specialist might miss')…"
          rows={3}
          className="min-h-0 resize-none rounded-sm bg-card px-2 py-1.5 text-body shadow-none focus-visible:border-foreground/35 focus-visible:ring-0"
        />
      </div>
    </>
  );
}

/** The custom cadence knobs of one Insight, for the page's Advanced fold. */
export function InsightCadenceKnobs({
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
    <div className="mt-2 first:mt-0">
      <h4 className="pt-2 font-medium text-muted-foreground">{insight.name}</h4>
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
    <SettingRow
      inset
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
