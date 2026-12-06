import { useState, useCallback, useEffect, useRef } from "react";
import { useDebouncedCallback } from "use-debounce";
import { useAppStore } from "@/stores/appStore";
import type {
  DictationSlot,
  DictationOutputAction,
  DictationActivationMode,
  DictationStyle,
} from "@/stores/appStore";
import { trackDictationSlotCreated, trackDictationSlotDeleted, trackDictationSlotConfigured } from "@/lib/analytics";
import { Switch } from "@/components/ui/switch";
import { ModelPicker } from "@/components/ai/ModelPicker";
import { Slider } from "@/components/ui/slider";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { KbdKeys } from "@/components/ui/kbd";
import { SegmentedControl } from "@/components/ui/segmented-control";
import { Textarea } from "@/components/ui/textarea";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import {
  eventToGlobalBinding,
  findShortcutConflict,
  shortcutCaptureActive,
} from "@/lib/shortcuts";
import { toast } from "sonner";
import { suspendGlobalShortcuts, resumeGlobalShortcuts } from "@/hooks/useGlobalShortcuts";
import { formatGlobalShortcutDisplay, globalShortcutKeys } from "@/lib/utils";
import { Plus, Trash2 } from "lucide-react";
import { PersonalWordsSection } from "./PersonalWordsSection";
import { SettingRow, SettingsSection } from "./SettingRow";

const OUTPUT_ACTION_LABELS: Record<DictationOutputAction, string> = {
  paste: "Paste",
  clipboard: "Copy to clipboard",
  "new-note": "New note",
};

const ACTIVATION_OPTIONS: { value: DictationActivationMode; label: string }[] = [
  { value: "hold", label: "Hold" },
  { value: "toggle", label: "Toggle" },
];

function KeybindRecorder({
  slotId,
  binding,
  onCapture,
}: {
  slotId: string;
  binding: string;
  onCapture: (slotId: string, binding: string) => void;
}) {
  const [recording, setRecording] = useState(false);

  // We need useEffect for the keydown listener
  // but since we're using useState for recording, we handle it inline
  if (recording) {
    return (
      <KeybindCaptureInline
        onCapture={(b) => {
          onCapture(slotId, b);
          setRecording(false);
        }}
        onCancel={() => setRecording(false)}
      />
    );
  }

  return (
    <Button
      variant="ghost"
      size="compact"
      aria-label={formatGlobalShortcutDisplay(binding)}
      onClick={() => setRecording(true)}
      className="min-w-22 justify-end px-1"
    >
      {binding ? (
        <KbdKeys keys={globalShortcutKeys(binding)} />
      ) : (
        <span className="text-muted-foreground">Not set</span>
      )}
    </Button>
  );
}

function KeybindCaptureInline({
  onCapture,
  onCancel,
}: {
  onCapture: (binding: string) => void;
  onCancel: () => void;
}) {
  const containerRef = useRef<HTMLDivElement>(null);
  const onCaptureRef = useRef(onCapture);
  const onCancelRef = useRef(onCancel);
  onCaptureRef.current = onCapture;
  onCancelRef.current = onCancel;

  const pendingRef = useRef<string | null>(null);
  const [pendingDisplay, setPendingDisplay] = useState<string | null>(null);

  useEffect(() => {
    shortcutCaptureActive.current = true;
    suspendGlobalShortcuts();

    function onKeyDown(e: KeyboardEvent) {
      if (e.repeat) return;
      e.preventDefault();
      e.stopPropagation();

      if (e.key === "Escape") {
        onCancelRef.current();
        return;
      }

      const captured = eventToGlobalBinding(e);
      if (captured) {
        pendingRef.current = captured;
        setPendingDisplay(formatGlobalShortcutDisplay(captured));
      }
    }

    function onKeyUp(e: KeyboardEvent) {
      e.preventDefault();
      e.stopPropagation();
      if (
        !e.metaKey &&
        !e.ctrlKey &&
        !e.shiftKey &&
        !e.altKey &&
        pendingRef.current
      ) {
        onCaptureRef.current(pendingRef.current);
      }
    }

    function onMouseDown(e: MouseEvent) {
      if (containerRef.current && !containerRef.current.contains(e.target as Node)) {
        onCancelRef.current();
      }
    }

    function onWindowBlur() {
      // If the user already pressed a combo, save it — blur may be
      // involuntary (e.g. a global shortcut opened another window).
      if (pendingRef.current) {
        onCaptureRef.current(pendingRef.current);
      } else {
        onCancelRef.current();
      }
    }

    window.addEventListener("keydown", onKeyDown, true);
    window.addEventListener("keyup", onKeyUp, true);
    window.addEventListener("mousedown", onMouseDown, true);
    window.addEventListener("blur", onWindowBlur);
    return () => {
      shortcutCaptureActive.current = false;
      resumeGlobalShortcuts();
      window.removeEventListener("keydown", onKeyDown, true);
      window.removeEventListener("keyup", onKeyUp, true);
      window.removeEventListener("mousedown", onMouseDown, true);
      window.removeEventListener("blur", onWindowBlur);
    };
  }, []);

  return (
    <div
      ref={containerRef}
      className="inline-flex h-6 min-w-22 items-center justify-center rounded-sm px-2 text-muted-foreground ring-2 ring-ring"
    >
      {pendingDisplay ?? "Press keys..."}
    </div>
  );
}

const STYLES: { value: DictationStyle; label: string; hint: string }[] = [
  { value: "verbatim", label: "Verbatim", hint: "As recognized. Only your words’ spellings are applied." },
  {
    value: "standard",
    label: "Standard",
    hint: "Removes ums and restarts, and applies spoken punctuation, numbers and your words.",
  },
  {
    value: "formal",
    label: "Formal",
    hint: "Standard, plus sentence capitals, full words for gonna or wanna, and a closing period.",
  },
  { value: "casual", label: "Casual", hint: "Standard, without the closing period." },
];

function StylePicker({
  slotName,
  value,
  onChange,
}: {
  slotName: string;
  value: DictationStyle;
  onChange: (style: DictationStyle) => void;
}) {
  const index = STYLES.findIndex((s) => s.value === value);
  return (
    <div
      role="radiogroup"
      aria-label={`Style for ${slotName}`}
      className="inline-flex h-6 shrink-0 gap-0.5 rounded-sm bg-secondary p-0.5"
      onKeyDown={(e) => {
        const step = e.key === "ArrowRight" ? 1 : e.key === "ArrowLeft" ? -1 : 0;
        if (!step) return;
        e.preventDefault();
        const next = STYLES[(index + step + STYLES.length) % STYLES.length]!;
        onChange(next.value);
        e.currentTarget
          .querySelector<HTMLButtonElement>(`[data-style="${next.value}"]`)
          ?.focus();
      }}
    >
      {STYLES.map((style) => {
        const checked = style.value === value;
        return (
          <button
            key={style.value}
            type="button"
            role="radio"
            aria-checked={checked}
            tabIndex={checked ? 0 : -1}
            data-style={style.value}
            title={style.hint}
            onClick={() => onChange(style.value)}
            className="rounded-[calc(var(--radius-sm)-2px)] px-2.25 whitespace-nowrap text-muted-foreground outline-none transition-colors duration-(--duration-state) ease-(--ease-state) hover:text-foreground focus-visible:ring-[3px] focus-visible:ring-ring/50 aria-checked:bg-card aria-checked:text-foreground aria-checked:shadow-xs"
          >
            {style.label}
          </button>
        );
      })}
    </div>
  );
}

function SlotRows({
  slot,
  binding,
  onUpdate,
  onKeybindCapture,
  onDelete,
}: {
  slot: DictationSlot;
  binding: string;
  onUpdate: (id: string, updates: Partial<DictationSlot>) => void;
  onKeybindCapture: (slotId: string, binding: string) => void;
  onDelete: (id: string) => void;
}) {
  const dictationDefault = useAppStore((s) => s.settings.aiConfig.usageDefaults.dictation);
  const defaultModel = useAppStore((s) => s.settings.aiConfig.defaultModel);
  const style = STYLES.find((s) => s.value === slot.style);
  const outputAction = slot.outputAction ?? "paste";
  const summary = [style?.label, OUTPUT_ACTION_LABELS[outputAction], slot.model !== "off" && "AI rewrite"]
    .filter(Boolean)
    .join(" · ");

  return (
    <>
      <SettingRow
        label={
          <Input
            density="compact"
            value={slot.name}
            onChange={(e) => onUpdate(slot.id, { name: e.target.value })}
            className="-my-1 -ml-2 w-44 border-transparent font-semibold hover:border-input data-[density=compact]:text-sm data-[density=compact]:bg-transparent"
          />
        }
        description={summary}
        control={
          <>
            {binding && <KbdKeys keys={globalShortcutKeys(binding)} />}
            <Button
              variant="ghost"
              size="icon-xs"
              onClick={() => onDelete(slot.id)}
              className="text-muted-foreground hover:text-destructive"
              title="Delete slot"
            >
              <Trash2 />
            </Button>
          </>
        }
      />
      <SettingRow
        inset
        label="Shortcut"
        control={
          <KeybindRecorder
            slotId={`global.dictation-${slot.id}`}
            binding={binding}
            onCapture={onKeybindCapture}
          />
        }
      />
      <SettingRow
        inset
        label="Style"
        description={style?.hint}
        control={
          <StylePicker
            slotName={slot.name}
            value={slot.style}
            onChange={(next) => onUpdate(slot.id, { style: next })}
          />
        }
      />
      <SettingRow
        inset
        label="Output"
        control={
          <Select
            value={outputAction}
            onValueChange={(v) => onUpdate(slot.id, { outputAction: v as DictationOutputAction })}
          >
            <SelectTrigger size="xs">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="paste">{OUTPUT_ACTION_LABELS.paste}</SelectItem>
              <SelectItem value="clipboard">{OUTPUT_ACTION_LABELS.clipboard}</SelectItem>
              <SelectItem value="new-note">{OUTPUT_ACTION_LABELS["new-note"]}</SelectItem>
            </SelectContent>
          </Select>
        }
      />
      <SettingRow
        inset
        label="AI rewrite"
        control={
          <ModelPicker
            ariaLabel={`AI rewrite model for ${slot.name}`}
            variant="field"
            modes="off-or-inherit"
            value={slot.model}
            inheritTarget={dictationDefault === "inherit" ? defaultModel : dictationDefault}
            onChange={(next) => onUpdate(slot.id, { model: next })}
          />
        }
      >
        {slot.model !== "off" && (
          <Textarea
            value={slot.prompt}
            onChange={(e) => onUpdate(slot.id, { prompt: e.target.value })}
            placeholder="Instructions for the AI rewrite. With none, the rewrite is skipped."
            rows={3}
            className="mt-2 min-h-0 resize-none rounded-sm bg-card px-2 py-1.5 text-body shadow-none focus-visible:border-foreground/35 focus-visible:ring-0"
          />
        )}
      </SettingRow>
    </>
  );
}

export function DictationTab() {
  const dictation = useAppStore((s) => s.settings.dictation);
  const shortcutBindings = useAppStore((s) => s.settings.shortcutBindings);
  const dictationDuckEnabled = useAppStore((s) => s.settings.dictationDuckEnabled);
  const dictationDuckAmount = useAppStore((s) => s.settings.dictationDuckAmount);
  const updateSettings = useAppStore((s) => s.updateSettings);

  const handleToggleEnabled = (checked: boolean) => {
    updateSettings({
      dictation: { ...dictation, enabled: checked },
    });
  };

  // Coalesce per-keystroke edits to slot fields into one analytics
  // event per ~2 s edit session. The accumulator lives in a ref so
  // typing doesn't re-render; the debounced callback fires the event
  // with the union of changed field names. `flush()` is invoked on
  // unmount and on pagehide so an event can't be lost when the user
  // closes the window before the timer elapses (Aptabase's Tauri-side
  // exit flush only flushes events already enqueued via `track()`).
  const slotConfigFieldsRef = useRef<Set<string>>(new Set());
  const flushSlotConfigured = useDebouncedCallback(() => {
    if (slotConfigFieldsRef.current.size === 0) return;
    trackDictationSlotConfigured({
      changed_fields: Array.from(slotConfigFieldsRef.current).join(","),
    });
    slotConfigFieldsRef.current.clear();
  }, 2000);

  useEffect(() => {
    const onPageHide = () => flushSlotConfigured.flush();
    window.addEventListener("pagehide", onPageHide);
    return () => {
      window.removeEventListener("pagehide", onPageHide);
      flushSlotConfigured.flush();
    };
  }, [flushSlotConfigured]);

  const handleSlotUpdate = (id: string, updates: Partial<DictationSlot>) => {
    const newSlots = dictation.slots.map((s) =>
      s.id === id ? { ...s, ...updates } : s,
    );
    updateSettings({
      dictation: { ...dictation, slots: newSlots },
    });
    for (const k of Object.keys(updates)) slotConfigFieldsRef.current.add(k);
    flushSlotConfigured();
  };

  const handleKeybindCapture = useCallback(
    (shortcutId: string, binding: string) => {
      const conflict = findShortcutConflict(
        binding,
        shortcutId,
        true, // dictation slot bindings are always global
        shortcutBindings,
        dictation.slots,
      );
      if (conflict) {
        const target =
          conflict.kind === "dictation"
            ? `dictation slot "${conflict.label}"`
            : `"${conflict.label}"`;
        toast.error(
          `${formatGlobalShortcutDisplay(binding)} is already bound to ${target}. Rebind it first.`,
        );
        return;
      }
      const newOverrides = { ...shortcutBindings, [shortcutId]: binding };
      updateSettings({ shortcutBindings: newOverrides });
    },
    [shortcutBindings, dictation.slots, updateSettings],
  );

  const handleAddSlot = () => {
    const newSlot: DictationSlot = {
      id: crypto.randomUUID(),
      name: `Slot ${dictation.slots.length + 1}`,
      enabled: true,
      style: "standard",
      model: "off",
      prompt: "",
      outputAction: "paste",
    };
    updateSettings({
      dictation: { ...dictation, slots: [...dictation.slots, newSlot] },
    });
    trackDictationSlotCreated();
  };

  const handleDeleteSlot = (id: string) => {
    const keybindKey = `global.dictation-${id}`;
    const hasKeybind = !!shortcutBindings[keybindKey];

    if (hasKeybind && !window.confirm("This slot has a shortcut assigned. Delete it?")) {
      return;
    }

    const newSlots = dictation.slots.filter((s) => s.id !== id);
    const newOverrides = { ...shortcutBindings };
    delete newOverrides[keybindKey];

    updateSettings({
      dictation: { ...dictation, slots: newSlots },
      shortcutBindings: newOverrides,
    });
    trackDictationSlotDeleted();
  };

  return (
    <>
      <SettingsSection>
        <SettingRow
          id="dictation"
          label="Voice dictation"
          htmlFor="settings-dictation"
          description="Press a shortcut to dictate into any app. Uses your microphone only."
          control={
            <Switch
              id="settings-dictation"
              size="md"
              checked={dictation.enabled}
              onCheckedChange={handleToggleEnabled}
            />
          }
        />
      </SettingsSection>

      {dictation.enabled && (
        <>
          <SettingsSection title="Behavior">
            <SettingRow
              id="activation-mode"
              label="Activation mode"
              description={
                dictation.activationMode === "toggle"
                  ? "Press the shortcut to start, press again to stop."
                  : "Hold the shortcut while you talk, release to stop."
              }
              control={
                <SegmentedControl
                  aria-label="Activation mode"
                  value={dictation.activationMode ?? "hold"}
                  onValueChange={(activationMode) =>
                    updateSettings({ dictation: { ...dictation, activationMode } })
                  }
                  options={ACTIVATION_OPTIONS}
                />
              }
            />
            <SettingRow
              id="lower-volume"
              label="Lower volume while dictating"
              htmlFor="settings-lower-volume"
              description="Quiets other sound on this computer while you talk."
              control={
                <Switch
                  id="settings-lower-volume"
                  size="md"
                  checked={dictationDuckEnabled}
                  onCheckedChange={(checked) => updateSettings({ dictationDuckEnabled: checked })}
                />
              }
            />
            <SettingRow
              id="duck-amount"
              inset
              label={
                <span className={dictationDuckEnabled ? undefined : "text-muted-foreground"}>
                  Reduce volume by
                </span>
              }
              control={
                <>
                  <Slider
                    aria-label="Reduce volume by"
                    min={0}
                    max={100}
                    step={5}
                    value={[Math.round(dictationDuckAmount * 100)]}
                    disabled={!dictationDuckEnabled}
                    onValueChange={(values) => {
                      const pct = values[0] ?? 80;
                      updateSettings({ dictationDuckAmount: pct / 100 });
                    }}
                    className="w-32"
                  />
                  <span className="w-9 text-right text-muted-foreground tabular-nums">
                    {Math.round(dictationDuckAmount * 100)}%
                  </span>
                </>
              }
            />
          </SettingsSection>

          <SettingsSection
            id="dictation-slots"
            title="Dictation slots"
            description="Each slot has its own shortcut, style, output and AI rewrite."
            footer={
              <Button variant="secondary" size="compact" onClick={handleAddSlot}>
                <Plus />
                Add slot
              </Button>
            }
          >
            {dictation.slots.map((slot) => (
              <div key={slot.id} className="pb-2">
                <SlotRows
                  slot={slot}
                  binding={shortcutBindings[`global.dictation-${slot.id}`] ?? ""}
                  onUpdate={handleSlotUpdate}
                  onKeybindCapture={handleKeybindCapture}
                  onDelete={handleDeleteSlot}
                />
              </div>
            ))}
          </SettingsSection>

          <PersonalWordsSection />
        </>
      )}
    </>
  );
}
