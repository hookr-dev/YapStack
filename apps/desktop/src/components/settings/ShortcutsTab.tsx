import { useState, useCallback, useRef } from "react";
import { useAppStore } from "@/stores/appStore";
import {
  SHORTCUTS,
  SHORTCUT_CATEGORIES,
  dictationShortcutId,
  findShortcutConflict,
  getBinding,
} from "@/lib/shortcuts";
import { useShortcutCapture } from "@/hooks/useShortcutCapture";
import type { ShortcutDefinition } from "@/lib/shortcuts";
import {
  formatGlobalShortcutDisplay,
  formatShortcutDisplay,
  shortcutKeys,
} from "@/lib/utils";
import { Globe, RotateCcw } from "lucide-react";
import { Button } from "@/components/ui/button";
import { KbdKeys } from "@/components/ui/kbd";
import { toast } from "sonner";
import { SettingRow, SettingsSection } from "./SettingRow";

function ShortcutLabel({ shortcut }: { shortcut: ShortcutDefinition }) {
  return (
    <span className="flex items-center gap-1.5">
      {shortcut.label}
      {shortcut.isGlobal && (
        <span className="inline-flex items-center gap-0.5 text-2xs text-muted-foreground">
          <Globe className="size-2.5" />
          Global
        </span>
      )}
    </span>
  );
}

function ShortcutRow({
  shortcut,
  binding,
  onRebind,
  onReset,
  hasOverride,
  conflict,
}: {
  shortcut: ShortcutDefinition;
  binding: string;
  onRebind: (id: string) => void;
  onReset: (id: string) => void;
  hasOverride: boolean;
  conflict: string | null;
}) {
  const displayBinding = shortcut.isGlobal
    ? formatGlobalShortcutDisplay(binding)
    : formatShortcutDisplay(binding);

  const keys = shortcutKeys(binding);

  return (
    <SettingRow
      id={shortcut.isDictation ? undefined : `shortcut-${shortcut.id}`}
      className="group"
      label={<ShortcutLabel shortcut={shortcut} />}
      description={
        (shortcut.description || conflict) && (
          <>
            {shortcut.description}
            {conflict && <span className="block text-destructive">Conflicts with: {conflict}</span>}
          </>
        )
      }
      control={
        <>
          {hasOverride && (
            <Button
              variant="quiet"
              size="compact"
              onClick={() => onReset(shortcut.id)}
              className="opacity-0 transition-opacity group-hover:opacity-100 focus-visible:opacity-100"
            >
              Reset
            </Button>
          )}
          <Button
            variant="ghost"
            size="compact"
            aria-label={displayBinding}
            onClick={() => onRebind(shortcut.id)}
            className="min-w-22 justify-end px-1"
          >
            {binding ? (
              <KbdKeys keys={keys} />
            ) : (
              <span className="text-muted-foreground">{displayBinding}</span>
            )}
          </Button>
        </>
      }
    />
  );
}

function RecordingRow({
  shortcut,
  onCancel,
  onCapture,
}: {
  shortcut: ShortcutDefinition;
  onCancel: () => void;
  onCapture: (binding: string) => void;
}) {
  const rowRef = useRef<HTMLDivElement>(null);
  const pendingDisplay = useShortcutCapture({
    global: shortcut.isGlobal ?? false,
    containerRef: rowRef,
    onCapture,
    onCancel,
  });

  return (
    <div ref={rowRef}>
      <SettingRow
        label={<ShortcutLabel shortcut={shortcut} />}
        description={shortcut.description}
        control={
          <span className="inline-flex h-6 min-w-22 items-center justify-center rounded-sm px-2 text-muted-foreground ring-2 ring-ring">
            {pendingDisplay ?? "Press keys..."}
          </span>
        }
      />
    </div>
  );
}

export function ShortcutsTab() {
  const overrides = useAppStore((s) => s.settings.shortcutBindings);
  const dictationSlots = useAppStore((s) => s.settings.dictation.slots);
  const updateSettings = useAppStore((s) => s.updateSettings);
  const [recordingId, setRecordingId] = useState<string | null>(null);

  const handleRebind = useCallback((id: string) => {
    setRecordingId(id);
  }, []);

  const handleCancel = useCallback(() => {
    setRecordingId(null);
  }, []);

  const handleCapture = useCallback(
    (binding: string) => {
      if (!recordingId) return;

      // Determine if the recording shortcut is global
      const staticShortcut = SHORTCUTS.find((s) => s.id === recordingId);
      const isGlobal = staticShortcut?.isGlobal ?? recordingId.startsWith("global.");

      const conflict = findShortcutConflict(
        binding,
        recordingId,
        isGlobal,
        overrides,
        dictationSlots,
      );
      if (conflict) {
        const target =
          conflict.kind === "dictation"
            ? `dictation slot "${conflict.label}"`
            : `"${conflict.label}"`;
        toast.error(
          `${formatGlobalShortcutDisplay(binding)} is already used by ${target}.`,
        );
        setRecordingId(null);
        return;
      }

      updateSettings({ shortcutBindings: { ...overrides, [recordingId]: binding } });
      setRecordingId(null);
    },
    [recordingId, overrides, dictationSlots, updateSettings],
  );

  const handleReset = useCallback(
    (id: string) => {
      const next = { ...overrides };
      delete next[id];
      updateSettings({ shortcutBindings: next });
    },
    [overrides, updateSettings],
  );

  const handleResetAll = useCallback(() => {
    updateSettings({ shortcutBindings: {} });
  }, [updateSettings]);

  // Group shortcuts by category (excluding "Dictation" — handled separately)
  const groups = SHORTCUT_CATEGORIES
    .filter((cat) => cat !== "Dictation")
    .map((cat) => ({
      category: cat,
      shortcuts: SHORTCUTS.filter((s) => s.category === cat),
    }))
    .filter((g) => g.shortcuts.length > 0);

  // Build dynamic dictation shortcut definitions from store slots
  const dictationShortcuts: ShortcutDefinition[] = dictationSlots
    .filter((slot) => slot.enabled)
    .map((slot) => ({
      id: dictationShortcutId(slot.id),
      label: slot.name,
      description: "Hold to dictate",
      category: "Dictation" as const,
      defaultBinding: slot.defaultBinding ?? "",
      isGlobal: true,
      isDictation: true,
    }));

  const hasAnyOverride = Object.keys(overrides).length > 0;

  return (
    <div data-setting-id="shortcuts" className="flex flex-col gap-8">
      <SettingsSection>
        <SettingRow
          label="Keyboard shortcuts"
          description="Click a shortcut to change it. Global shortcuts work in any app."
          control={
            hasAnyOverride && (
              <Button variant="quiet" size="compact" onClick={handleResetAll}>
                <RotateCcw />
                Reset all
              </Button>
            )
          }
        />
      </SettingsSection>

      {groups.map((group) => (
        <SettingsSection key={group.category} title={group.category}>
          {group.shortcuts.map((shortcut) => {
            if (recordingId === shortcut.id) {
              return (
                <RecordingRow
                  key={shortcut.id}
                  shortcut={shortcut}
                  onCancel={handleCancel}
                  onCapture={handleCapture}
                />
              );
            }

            const binding = getBinding(shortcut.id, overrides);

            return (
              <ShortcutRow
                key={shortcut.id}
                shortcut={shortcut}
                binding={binding}
                onRebind={handleRebind}
                onReset={handleReset}
                hasOverride={shortcut.id in overrides}
                conflict={null}
              />
            );
          })}
        </SettingsSection>
      ))}

      {dictationShortcuts.length > 0 && (
        <SettingsSection title="Dictation">
          {dictationShortcuts.map((shortcut) => {
            if (recordingId === shortcut.id) {
              return (
                <RecordingRow
                  key={shortcut.id}
                  shortcut={shortcut}
                  onCancel={handleCancel}
                  onCapture={handleCapture}
                />
              );
            }

            const binding = overrides[shortcut.id] ?? shortcut.defaultBinding ?? "";

            return (
              <ShortcutRow
                key={shortcut.id}
                shortcut={shortcut}
                binding={binding}
                onRebind={handleRebind}
                onReset={handleReset}
                hasOverride={shortcut.id in overrides}
                conflict={null}
              />
            );
          })}
        </SettingsSection>
      )}
    </div>
  );
}
