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
import { InsightCadenceKnobs, InsightItem } from "@/components/insights/InsightCard";
import { buildInsight, type Insight } from "@/lib/insights";
import { AdvancedFold } from "./AdvancedFold";
import { SettingDescription, SettingRow, SettingsSection } from "./SettingRow";
import { useItemList } from "./useItemList";

const DEFAULT_INSIGHT_NONE = "__none__";

export function InsightsTab() {
  const insights = useAppStore((s) => s.settings.insights);
  const updateSettings = useAppStore((s) => s.updateSettings);
  const setCurrentInsightId = useAppStore((s) => s.setCurrentInsightId);
  const list = useItemList();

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
    list.added(next.id);
  };

  const handleDeleteSlot = (id: string) => {
    const index = insights.slots.findIndex((s) => s.id === id);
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
    list.removed((insights.slots[index + 1] ?? insights.slots[index - 1])?.id);
  };


  const hasSlots = insights.slots.length > 0;
  const customSlots = insights.slots.filter((s) => s.trigger.preset === "custom");

  return (
    <>
      <SettingsSection>
        <SettingRow
          id="insights"
          label="Live insights"
          htmlFor="settings-insights"
          description="AI commentary on the live transcript while you record."
          control={
            <Switch
              id="settings-insights"
              size="md"
              checked={insights.enabled}
              onCheckedChange={handleToggleEnabled}
            />
          }
        />
        {/* Default Insight picker — drives session-start auto-load only. */}
        {insights.enabled && (
          <SettingRow
            id="default-insight"
            label="Default insight"
            description="Runs from the start of every session. Switching in the overlay doesn’t change it."
            control={
              <Select
                value={insights.defaultInsightId ?? DEFAULT_INSIGHT_NONE}
                onValueChange={handleDefaultChange}
              >
                <SelectTrigger size="xs">
                  <SelectValue placeholder="None" />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value={DEFAULT_INSIGHT_NONE}>None</SelectItem>
                  {insights.slots.map((s) => (
                    <SelectItem key={s.id} value={s.id}>
                      {s.name}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            }
          />
        )}
      </SettingsSection>

      {insights.enabled && (
        <>
          <div ref={list.ref} data-setting-id="insight-list" className="mt-8">
            <SettingsSection
              className="first:mt-0"
              title="Insights"
              footer={
                hasSlots ? (
                  <Button data-item-add variant="secondary" size="compact" onClick={handleAddSlot}>
                    <Plus />
                    Add insight
                  </Button>
                ) : (
                  <Button data-item-add size="compact" onClick={handleAddSlot}>
                    <Plus />
                    Add your first insight
                  </Button>
                )
              }
            >
              {hasSlots ? (
                insights.slots.map((insight) => (
                  <InsightItem
                    key={insight.id}
                    insight={insight}
                    open={list.openId === insight.id}
                    isDefault={insights.defaultInsightId === insight.id}
                    autoFocusName={list.newId === insight.id}
                    onNameFocused={list.clearNew}
                    onToggle={list.toggle}
                    onUpdate={handleSlotUpdate}
                    onDelete={handleDeleteSlot}
                  />
                ))
              ) : (
                <SettingDescription className="py-2">
                  No insights yet. An insight is a prompt that runs on the live
                  transcript as you record.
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
