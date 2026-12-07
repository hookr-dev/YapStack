import { useAppStore } from "@/stores/appStore";
import { Button } from "@/components/ui/button";
import { Label } from "@/components/ui/label";
import { Slider } from "@/components/ui/slider";
import { Separator } from "@/components/ui/separator";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { Folder, RotateCcw } from "lucide-react";
import { open } from "@tauri-apps/plugin-dialog";
import { revealAudioFile } from "@/lib/reveal-file";
import { appDataDir } from "@tauri-apps/api/path";
import type { CaptureSourceDto } from "@/lib/tauri";
import { AdvancedFold } from "./AdvancedFold";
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
      {/* Capture Source + Input Device — source decides whether the mic
          device matters, so it reads left-to-right. */}
      <div className="flex gap-3">
        <div data-setting-id="capture-source" className="flex-1 min-w-0 space-y-2">
          <Label className="text-xs text-muted-foreground">Capture source</Label>
          <Select
            value={captureSource}
            onValueChange={(v) =>
              updateSettings({ captureSource: v as CaptureSourceDto })
            }
          >
            <SelectTrigger className="h-8 w-full text-xs">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="MicOnly" className="text-xs">
                Microphone Only
              </SelectItem>
              <SelectItem value="SystemOnly" className="text-xs">
                System Only
              </SelectItem>
              <SelectItem value="Mixed" className="text-xs">
                Mixed
              </SelectItem>
            </SelectContent>
          </Select>
        </div>

        <div data-setting-id="input-device" className="flex-1 min-w-0 space-y-2">
          <Label className="text-xs text-muted-foreground">Input device</Label>
          <Select
            value={selectedMicDeviceId ?? "__default"}
            onValueChange={(v) =>
              updateSettings({ selectedMicDeviceId: v === "__default" ? null : v })
            }
          >
            <SelectTrigger className="h-8 w-full text-xs">
              <SelectValue placeholder="Default" />
            </SelectTrigger>
            <SelectContent>
              {/* Sentinel row (same idiom as onboarding): null means
                  follow-the-OS-default, which Radix can't express as an
                  empty item value. Without this row there's no way back
                  to Default after picking a concrete device. */}
              <SelectItem value="__default" className="text-xs">
                System Default
              </SelectItem>
              {inputDevices.map((device) => (
                <SelectItem
                  key={device.id ?? device.name}
                  value={device.id ?? device.name}
                  className="text-xs"
                >
                  {device.name}
                  {device.is_default ? " (default)" : ""}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </div>
      </div>

      <Separator />

      <section data-setting-id="buffer-size" aria-labelledby="rewind-heading" className="space-y-3">
        <div className="flex items-center gap-1">
          <h3 id="rewind-heading" className="text-xs font-medium">
            Rewind
          </h3>
          <InfoSheet label="About Rewind">
            <p className="leading-relaxed text-foreground">{REWIND_SHEET_LEAD}</p>
            <ul className="list-disc space-y-1.5 pl-4 leading-relaxed text-muted-foreground">
              <li>{REWIND_SHEET_MIC_DOT}</li>
              <li>{REWIND_SHEET_PAUSE}</li>
              <li>{REWIND_SHEET_DICTATION}</li>
            </ul>
          </InfoSheet>
        </div>
        <p className="max-w-prose text-xs leading-relaxed text-muted-foreground">
          {REWIND_DEFINITION(bufferMaxSeconds / 60)}
        </p>
        <div className="space-y-2">
          <Label id="rewind-length-label" className="text-xs text-muted-foreground">
            Keep the last
          </Label>
          <div role="group" aria-labelledby="rewind-length-label" className="flex gap-1.5">
            {[60, 120, 300, 600].map((d) => (
              <Button
                key={d}
                size="sm"
                variant={bufferMaxSeconds === d ? "default" : "outline"}
                aria-pressed={bufferMaxSeconds === d}
                className="flex-1 text-xs"
                onClick={() => updateSettings({ bufferMaxSeconds: d })}
              >
                {`${d / 60} min`}
              </Button>
            ))}
          </div>
        </div>
      </section>

      <AdvancedFold>
        <div data-setting-id="audio-format" className="space-y-2">
          <Label className="text-xs text-muted-foreground">Saved audio format</Label>
          <div className="flex gap-1.5">
            <Button
              size="sm"
              variant={audioExportFormat === "mp3" ? "default" : "outline"}
              className="flex-1 text-xs"
              onClick={() => updateSettings({ audioExportFormat: "mp3" })}
            >
              MP3
            </Button>
            <Button
              size="sm"
              variant={audioExportFormat === "wav" ? "default" : "outline"}
              className="flex-1 text-xs"
              onClick={() => updateSettings({ audioExportFormat: "wav" })}
            >
              WAV
            </Button>
          </div>
          <p className="text-2xs text-muted-foreground/60">
            {audioExportFormat === "mp3"
              ? "Compressed — significantly smaller files"
              : "Uncompressed — larger files, lossless quality"}
          </p>
        </div>

        {audioExportFormat === "mp3" && (
          <div data-setting-id="audio-quality" className="space-y-2">
            <Label className="text-xs text-muted-foreground">Saved audio quality</Label>
            <div className="flex gap-1.5">
              {([
                { kbps: 16, label: "16 kbps" },
                { kbps: 32, label: "32 kbps" },
                { kbps: 64, label: "64 kbps" },
                { kbps: 128, label: "128 kbps" },
                { kbps: 192, label: "192 kbps" },
              ] as const).map(({ kbps, label }) => (
                <Button
                  key={kbps}
                  size="sm"
                  variant={mp3Bitrate === kbps ? "default" : "outline"}
                  className="flex-1 text-xs"
                  onClick={() => updateSettings({ mp3Bitrate: kbps })}
                >
                  {label}
                </Button>
              ))}
            </div>
            <p className="text-2xs text-muted-foreground/60">
              {mp3Bitrate <= 16
                ? "Very low — smallest files, noticeable artifacts"
                : mp3Bitrate <= 32
                  ? "Minimum — small files, reduced clarity"
                : mp3Bitrate <= 64
                  ? "Best for speech — small files"
                  : mp3Bitrate <= 128
                    ? "Balanced quality and file size"
                    : "Higher quality — larger files"}
            </p>
          </div>
        )}

        <Separator />

        <div data-setting-id="save-location" className="space-y-2">
          <Label className="text-xs text-muted-foreground">
            Save location
          </Label>
          <div className="flex items-center gap-2">
            <div className="flex-1 min-w-0 rounded-md border bg-muted/50 px-2.5 py-1.5">
              <p className="truncate text-xs text-muted-foreground">
                {audioSaveLocation ?? "Default (App Data)"}
              </p>
            </div>
            <Button size="sm" variant="ghost" className="shrink-0 px-2" onClick={handleOpenFolder} aria-label="Open folder">
              <Folder className="h-3.5 w-3.5" />
            </Button>
            <Button size="sm" variant="outline" className="text-xs shrink-0" onClick={handlePickFolder}>
              Change
            </Button>
          </div>
          {audioSaveLocation && (
            <div className="flex items-center gap-2">
              <Button
                variant="inline"
                size="inline"
                onClick={() => updateSettings({ audioSaveLocation: null })}
              >
                <RotateCcw className="h-3 w-3" />
                Reset to default
              </Button>
            </div>
          )}
        </div>

        <Separator />

        <div data-setting-id="mic-boost" className="space-y-2">
          <div className="flex items-center justify-between">
            <Label className="text-xs text-muted-foreground">Mic volume boost</Label>
            <span className="font-mono text-xs text-muted-foreground">
              {mixConfig.mic_gain.toFixed(1)}
            </span>
          </div>
          <Slider
            value={[mixConfig.mic_gain]}
            min={0}
            max={2}
            step={0.1}
            onValueChange={([v]) =>
              updateSettings({
                mixConfig: { ...mixConfig, mic_gain: v },
              })
            }
          />
        </div>
        <div data-setting-id="system-boost" className="space-y-2">
          <div className="flex items-center justify-between">
            <Label className="text-xs text-muted-foreground">Computer sound volume boost</Label>
            <span className="font-mono text-xs text-muted-foreground">
              {mixConfig.system_gain.toFixed(1)}
            </span>
          </div>
          <Slider
            value={[mixConfig.system_gain]}
            min={0}
            max={2}
            step={0.1}
            onValueChange={([v]) =>
              updateSettings({
                mixConfig: { ...mixConfig, system_gain: v },
              })
            }
          />
        </div>
        <p className="text-2xs text-muted-foreground/60">
          Volume boosts apply to the next recording
        </p>
      </AdvancedFold>
    </>
  );
}
