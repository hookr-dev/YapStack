import { useState, useEffect } from "react";
import { useAppStore } from "@/stores/appStore";
import type { ThemeMode } from "@/stores/appStore";
import { invoke } from "@tauri-apps/api/core";
import { Button } from "@/components/ui/button";
import { Label } from "@/components/ui/label";
import { Separator } from "@/components/ui/separator";
import { Switch } from "@/components/ui/switch";
import { AdvancedFold } from "./AdvancedFold";
import { InfoSheet } from "./InfoSheet";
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
      <div data-setting-id="theme" className="space-y-2">
        <Label className="text-xs text-muted-foreground">Theme</Label>
        <div className="flex gap-1.5">
          {THEME_OPTIONS.map(({ value, label }) => (
            <Button
              key={value}
              size="sm"
              variant={theme === value ? "default" : "outline"}
              aria-pressed={theme === value}
              className="flex-1 text-xs"
              onClick={() => updateSettings({ theme: value })}
            >
              {label}
            </Button>
          ))}
        </div>
      </div>

      <Separator />

      <div data-setting-id="launch-at-login" className="flex items-center justify-between">
        <div className="space-y-0.5">
          <Label htmlFor="settings-launch-at-login" className="text-xs">
            Launch at login
          </Label>
          <p className="text-2xs text-muted-foreground">
            Automatically start YapStack when you log in
          </p>
        </div>
        <Switch
          id="settings-launch-at-login"
          size="sm"
          checked={autostart}
          onCheckedChange={handleToggleAutostart}
        />
      </div>

      <Separator />

      <section aria-labelledby="privacy-heading" className="space-y-3">
        <h3 id="privacy-heading" className="text-xs font-medium text-muted-foreground">
          Privacy
        </h3>
        <div data-setting-id="analytics" className="flex items-center justify-between gap-4">
          <div className="space-y-0.5">
            <div className="flex items-center gap-1">
              <Label htmlFor="settings-analytics" className="text-xs">
                {ANALYTICS_LABEL}
              </Label>
              <InfoSheet label="About usage analytics">
                <p className="leading-relaxed text-foreground">{ANALYTICS_DEFAULT}</p>
                <p className="leading-relaxed text-muted-foreground">{ANALYTICS_DETAIL}</p>
              </InfoSheet>
            </div>
            <p className="text-2xs text-muted-foreground">{ANALYTICS_SUMMARY}</p>
          </div>
          <Switch
            id="settings-analytics"
            size="sm"
            checked={analyticsEnabled}
            onCheckedChange={(checked) => updateSettings({ analyticsEnabled: checked })}
          />
        </div>
      </section>

      <AdvancedFold>
        <div data-setting-id="recording-indicator" className="flex items-center justify-between">
          <div className="space-y-0.5">
            <Label htmlFor="settings-recording-indicator" className="text-xs">
              Recording indicator
            </Label>
            <p className="text-2xs text-muted-foreground">
              Show floating indicator when recording and app is not focused
            </p>
          </div>
          <Switch
            id="settings-recording-indicator"
            size="sm"
            checked={showRecordingIndicator}
            onCheckedChange={(checked) =>
              updateSettings({ showRecordingIndicator: checked })
            }
          />
        </div>
      </AdvancedFold>
    </>
  );
}
