import { useState, useEffect } from "react";
import { useAppStore } from "@/stores/appStore";
import type { ThemeMode } from "@/stores/appStore";
import { invoke } from "@tauri-apps/api/core";
import { SegmentedControl } from "@/components/ui/segmented-control";
import { Switch } from "@/components/ui/switch";
import { InfoSheet } from "./InfoSheet";
import { SettingRow, SettingsSection } from "./SettingRow";
import {
  ANALYTICS_DEFAULT,
  ANALYTICS_DETAIL,
  ANALYTICS_LABEL,
  ANALYTICS_SUMMARY,
} from "./privacy-copy";

const THEME_OPTIONS: { value: ThemeMode; label: string }[] = [
  { value: "light", label: "Light" },
  { value: "dark", label: "Dark" },
  { value: "system", label: "Match system" },
];

export function GeneralTab() {
  const theme = useAppStore((s) => s.settings.theme);
  const showRecordingIndicator = useAppStore((s) => s.settings.showRecordingIndicator);
  const analyticsEnabled = useAppStore((s) => s.settings.analyticsEnabled);
  const updateSettings = useAppStore((s) => s.updateSettings);

  const [autostart, setAutostart] = useState(false);
  useEffect(() => {
    invoke<boolean>("get_autostart_enabled").then(setAutostart).catch(() => {});
  }, []);

  const handleToggleAutostart = async (enabled: boolean) => {
    try {
      await invoke("set_autostart_enabled", { enabled });
      setAutostart(enabled);
    } catch {
      // revert on failure
    }
  };

  return (
    <>
      <SettingsSection>
        <SettingRow
          id="theme"
          label="Theme"
          control={
            <SegmentedControl
              aria-label="Theme"
              value={theme}
              onValueChange={(value) => updateSettings({ theme: value })}
              options={THEME_OPTIONS}
            />
          }
        />
        <SettingRow
          id="launch-at-login"
          label="Launch at login"
          htmlFor="settings-launch-at-login"
          description="Start YapStack when you log in to this computer."
          control={
            <Switch
              id="settings-launch-at-login"
              size="md"
              checked={autostart}
              onCheckedChange={handleToggleAutostart}
            />
          }
        />
        <SettingRow
          id="recording-indicator"
          label="Recording indicator"
          htmlFor="settings-recording-indicator"
          description="A small floating badge while you record with YapStack in the background."
          control={
            <Switch
              id="settings-recording-indicator"
              size="md"
              checked={showRecordingIndicator}
              onCheckedChange={(checked) => updateSettings({ showRecordingIndicator: checked })}
            />
          }
        />
      </SettingsSection>

      <SettingsSection title="Privacy">
        <SettingRow
          id="analytics"
          label={ANALYTICS_LABEL}
          htmlFor="settings-analytics"
          aside={
            <InfoSheet label="About usage analytics">
              <p className="leading-relaxed text-foreground">{ANALYTICS_DEFAULT}</p>
              <p className="leading-relaxed text-muted-foreground">{ANALYTICS_DETAIL}</p>
            </InfoSheet>
          }
          description={ANALYTICS_SUMMARY}
          control={
            <Switch
              id="settings-analytics"
              size="md"
              checked={analyticsEnabled}
              onCheckedChange={(checked) => updateSettings({ analyticsEnabled: checked })}
            />
          }
        />
      </SettingsSection>
    </>
  );
}
