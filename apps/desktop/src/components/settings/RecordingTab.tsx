import { useAppStore } from "@/stores/appStore";
import { Button } from "@/components/ui/button";
import { SegmentedControl } from "@/components/ui/segmented-control";
import { Slider } from "@/components/ui/slider";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { RotateCcw } from "lucide-react";
import { open } from "@tauri-apps/plugin-dialog";
import { revealAudioFile } from "@/lib/reveal-file";
import { appDataDir } from "@tauri-apps/api/path";
import type { CaptureSourceDto } from "@/lib/tauri";
import { AdvancedFold } from "./AdvancedFold";
import { SettingDescription, SettingRow, SettingsSection } from "./SettingRow";

const BUFFER_OPTIONS = [60, 120, 300, 600].map((d) => ({
  value: String(d),
  label: `${d / 60} min`,
}));

const FORMAT_OPTIONS = [
  { value: "mp3", label: "MP3" },
  { value: "wav", label: "WAV" },
] as const;

const BITRATE_OPTIONS = [
  { kbps: 16, label: "16 kbps" },
  { kbps: 32, label: "32 kbps" },
  { kbps: 64, label: "64 kbps" },
  { kbps: 128, label: "128 kbps" },
  { kbps: 192, label: "192 kbps" },
] as const;
import { InfoSheet } from "./InfoSheet";
import {
  REWIND_DEFINITION,
  REWIND_SHEET_DICTATION,
  REWIND_SHEET_LEAD,
  REWIND_SHEET_MIC_DOT,
  REWIND_SHEET_PAUSE,
} from "@/lib/backfill";

export function RecordingTab() {
  const captureSource = useAppStore((s) => s.settings.captureSource);
  const selectedMicDeviceId = useAppStore((s) => s.settings.selectedMicDeviceId);
  const bufferMaxSeconds = useAppStore((s) => s.settings.bufferMaxSeconds);
  const mixConfig = useAppStore((s) => s.settings.mixConfig);
  const audioSaveLocation = useAppStore((s) => s.settings.audioSaveLocation);
  const audioExportFormat = useAppStore((s) => s.settings.audioExportFormat);
  const mp3Bitrate = useAppStore((s) => s.settings.mp3Bitrate);
  const devices = useAppStore((s) => s.devices);
  const updateSettings = useAppStore((s) => s.updateSettings);

  const inputDevices = devices.filter((d) => d.device_type === "Input");

  const handlePickFolder = async () => {
    const selected = await open({ directory: true, multiple: false });
    if (selected) {
      updateSettings({ audioSaveLocation: selected });
    }
  };

  const handleOpenFolder = async () => {
    const folder = audioSaveLocation ?? (await appDataDir()) + "/audio";
    revealAudioFile(folder);
  };

  return (
    <>
      <SettingsSection title="Capture">
        <SettingRow
          id="capture-source"
          label="Capture source"
          htmlFor="settings-capture-source"
          description="What YapStack listens to when you record."
          control={
            <Select
              value={captureSource}
              onValueChange={(v) =>
                updateSettings({ captureSource: v as CaptureSourceDto })
              }
            >
              <SelectTrigger id="settings-capture-source" size="xs">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="MicOnly">Microphone only</SelectItem>
                <SelectItem value="SystemOnly">Computer sound only</SelectItem>
                <SelectItem value="Mixed">Microphone and computer sound</SelectItem>
              </SelectContent>
            </Select>
          }
        />
        <SettingRow
          id="input-device"
          label="Input device"
          htmlFor="settings-input-device"
          control={
            <Select
              value={selectedMicDeviceId ?? "__default"}
              onValueChange={(v) =>
                updateSettings({ selectedMicDeviceId: v === "__default" ? null : v })
              }
            >
              <SelectTrigger id="settings-input-device" size="xs">
                <SelectValue placeholder="Default" />
              </SelectTrigger>
              <SelectContent>
                {/* Sentinel row (same idiom as onboarding): null means
                    follow-the-OS-default, which Radix can't express as an
                    empty item value. Without this row there's no way back
                    to Default after picking a concrete device. */}
                <SelectItem value="__default">System default</SelectItem>
                {inputDevices.map((device) => (
                  <SelectItem
                    key={device.id ?? device.name}
                    value={device.id ?? device.name}
                  >
                    {device.name}
                    {device.is_default ? " (default)" : ""}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          }
        />
        <SettingRow
          id="buffer-size"
          label="Rewind length"
          aside={
            <InfoSheet label="About Rewind">
              <p className="leading-relaxed text-foreground">{REWIND_SHEET_LEAD}</p>
              <ul className="list-disc space-y-1.5 pl-4 leading-relaxed text-muted-foreground">
                <li>{REWIND_SHEET_MIC_DOT}</li>
                <li>{REWIND_SHEET_PAUSE}</li>
                <li>{REWIND_SHEET_DICTATION}</li>
              </ul>
            </InfoSheet>
          }
          description={REWIND_DEFINITION(bufferMaxSeconds / 60)}
          control={
            <SegmentedControl
              aria-label="Rewind length"
              value={String(bufferMaxSeconds)}
              onValueChange={(v) => updateSettings({ bufferMaxSeconds: Number(v) })}
              options={BUFFER_OPTIONS}
            />
          }
        />
      </SettingsSection>

      <SettingsSection title="Saved audio">
        <SettingRow
          id="audio-format"
          label="Format"
          description={
            audioExportFormat === "mp3"
              ? "Compressed, much smaller files."
              : "Uncompressed and lossless, larger files."
          }
          control={
            <SegmentedControl
              aria-label="Saved audio format"
              value={audioExportFormat}
              onValueChange={(v) => updateSettings({ audioExportFormat: v })}
              options={FORMAT_OPTIONS}
            />
          }
        />

        {audioExportFormat === "mp3" && (
          <SettingRow
            id="audio-quality"
            label="Quality"
            htmlFor="settings-audio-quality"
            description={
              mp3Bitrate <= 16
                ? "Smallest files, audible artifacts."
                : mp3Bitrate <= 32
                  ? "Small files, less clear."
                  : mp3Bitrate <= 64
                    ? "Best for speech, small files."
                    : mp3Bitrate <= 128
                      ? "Balanced quality and size."
                      : "Higher quality, larger files."
            }
            control={
              <Select
                value={String(mp3Bitrate)}
                onValueChange={(v) => updateSettings({ mp3Bitrate: Number(v) })}
              >
                <SelectTrigger id="settings-audio-quality" size="xs">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {BITRATE_OPTIONS.map(({ kbps, label }) => (
                    <SelectItem key={kbps} value={String(kbps)}>
                      {label}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            }
          />
        )}

        <SettingRow
          id="save-location"
          label="Location"
          control={
            <>
              <Button variant="quiet" size="compact" onClick={handleOpenFolder}>
                Open folder
              </Button>
              <Button variant="secondary" size="compact" onClick={handlePickFolder}>
                Change
              </Button>
            </>
          }
        >
          <SettingDescription className="truncate font-mono">
            {audioSaveLocation ?? "Default (app data folder)"}
          </SettingDescription>
          {audioSaveLocation && (
            <Button
              variant="inline"
              size="inline"
              className="mt-1"
              onClick={() => updateSettings({ audioSaveLocation: null })}
            >
              <RotateCcw />
              Reset to default
            </Button>
          )}
        </SettingRow>
      </SettingsSection>

      <AdvancedFold>
        <SettingsSection footer="Boosts apply from the next recording.">
          <SettingRow
            id="mic-boost"
            label="Microphone boost"
            control={
              <BoostControl
                value={mixConfig.mic_gain}
                onChange={(v) =>
                  updateSettings({ mixConfig: { ...mixConfig, mic_gain: v } })
                }
              />
            }
          />
          <SettingRow
            id="system-boost"
            label="Computer sound boost"
            control={
              <BoostControl
                value={mixConfig.system_gain}
                onChange={(v) =>
                  updateSettings({ mixConfig: { ...mixConfig, system_gain: v } })
                }
              />
            }
          />
        </SettingsSection>
      </AdvancedFold>
    </>
  );
}

function BoostControl({
  value,
  onChange,
}: {
  value: number;
  onChange: (value: number) => void;
}) {
  return (
    <>
      <span className="font-mono text-2xs text-muted-foreground tabular-nums">
        {value.toFixed(1)}
      </span>
      <Slider
        className="w-36"
        value={[value]}
        min={0}
        max={2}
        step={0.1}
        onValueChange={([v]) => onChange(v)}
      />
    </>
  );
}
