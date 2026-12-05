import { useAppStore } from "@/stores/appStore";
import { Switch } from "@/components/ui/switch";
import { Button } from "@/components/ui/button";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { Plus } from "lucide-react";
import { InsightCadenceKnobs, InsightCard } from "@/components/insights/InsightCard";
import { buildInsight, type Insight } from "@/lib/insights";
import { AdvancedFold } from "./AdvancedFold";
import { SettingDescription, SettingRow, SettingsSection } from "./SettingRow";

const DEFAULT_INSIGHT_NONE = "__none__";

export function InsightsTab() {
  const insights = useAppStore((s) => s.settings.insights);
  const updateSettings = useAppStore((s) => s.updateSettings);
  const setCurrentInsightId = useAppStore((s) => s.setCurrentInsightId);

  const handleToggleEnabled = (checked: boolean) => {
    updateSettings({ insights: { ...insights, enabled: checked } });
  };

  const handleDefaultChange = (value: string) => {
    updateSettings({
      insights: {
        ...insights,
        defaultInsightId: value === DEFAULT_INSIGHT_NONE ? null : value,
      },
    });
  };

  const handleSlotUpdate = (id: string, updates: Partial<Insight>) => {
    const newSlots = insights.slots.map((s) =>
      s.id === id ? { ...s, ...updates } : s,
    );
    updateSettings({ insights: { ...insights, slots: newSlots } });
  };

  const handleAddSlot = () => {
    const next = buildInsight(`Insight ${insights.slots.length + 1}`);
    updateSettings({
      insights: { ...insights, slots: [...insights.slots, next] },
    });
  };

  const handleDeleteSlot = (id: string) => {
    const newSlots = insights.slots.filter((s) => s.id !== id);
    // If the deleted Insight was the Default, clear the Default so future
    // sessions don't try to auto-load a non-existent slot.
    const newDefaultId =
      insights.defaultInsightId === id ? null : insights.defaultInsightId;
    updateSettings({
      insights: {
        ...insights,
        slots: newSlots,
        defaultInsightId: newDefaultId,
      },
    });
    // If the deleted Insight is the one running right now, clear the runtime
    // Current Insight too. The overlay gate already hides on a missing slot,
    // but this avoids leaving a dangling id in session state.
    if (useAppStore.getState().currentInsightId === id) {
      setCurrentInsightId(null);
    }
  };


  const hasSlots = insights.slots.length > 0;
  const customSlots = insights.slots.filter((s) => s.trigger.preset === "custom");

  return (
    <>
      <SettingRow
        id="insights"
        label="Live insights"
        htmlFor="settings-insights"
        description="Surface AI commentary on the live transcript while a session is running."
        control={
          <Switch
            id="settings-insights"
            size="md"
            checked={insights.enabled}
            onCheckedChange={handleToggleEnabled}
          />
        }
      />

      {insights.enabled && (
        <>
          {/* Default Insight picker — drives session-start auto-load only. */}
          <SettingRow
            id="default-insight"
            label="Default Insight"
            description="Auto-loads at the start of each session. Overlay switches are session-only and don’t change this."
            control={
              <Select
                value={insights.defaultInsightId ?? DEFAULT_INSIGHT_NONE}
                onValueChange={handleDefaultChange}
              >
                <SelectTrigger size="xs">
                  <SelectValue placeholder="None" />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value={DEFAULT_INSIGHT_NONE}>None — no auto-start</SelectItem>
                  {insights.slots.map((s) => (
                    <SelectItem key={s.id} value={s.id}>
                      {s.name}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            }
          />

          <div data-setting-id="insight-list" className="mt-6.5">
            <SettingsSection
              title="Insights"
              footer={
                hasSlots ? (
                  <Button variant="secondary" size="compact" onClick={handleAddSlot}>
                    <Plus />
                    Add Insight
                  </Button>
                ) : (
                  <Button size="compact" onClick={handleAddSlot}>
                    <Plus />
                    Add your first Insight
                  </Button>
                )
              }
            >
              {hasSlots ? (
                insights.slots.map((insight) => (
                  <InsightCard
                    key={insight.id}
                    insight={insight}
                    onUpdate={handleSlotUpdate}
                    onDelete={handleDeleteSlot}
                  />
                ))
              ) : (
                <SettingDescription className="py-2">
                  No Insights yet. Each Insight bundles a system prompt and a cadence
                  — assign one to feed the overlay during a live session.
                </SettingDescription>
              )}
            </SettingsSection>

            {customSlots.length > 0 && (
              <AdvancedFold>
                {customSlots.map((insight) => (
                  <InsightCadenceKnobs
                    key={insight.id}
                    insight={insight}
                    onUpdate={handleSlotUpdate}
                  />
                ))}
              </AdvancedFold>
            )}
          </div>
        </>
      )}
    </>
  );
}
