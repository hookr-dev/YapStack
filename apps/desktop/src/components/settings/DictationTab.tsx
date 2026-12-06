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
import { KbdKeys } from "@/components/ui/kbd";
import { SegmentedControl } from "@/components/ui/segmented-control";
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
import { cn, formatGlobalShortcutDisplay, globalShortcutKeys } from "@/lib/utils";
import { Plus } from "lucide-react";
import { PersonalWordsSection } from "./PersonalWordsSection";
import { SettingRow, SettingsSection } from "./SettingRow";
import { ItemDeleteButton, ItemField, ItemNameField, ItemPromptField, ItemRow } from "./ItemList";
import { useItemList } from "./useItemList";

const OUTPUT_ACTION_LABELS: Record<DictationOutputAction, string> = {
  paste: "Paste",
  clipboard: "Copy to clipboard",
  "new-note": "New note",
};

const ACTIVATION_OPTIONS: { value: DictationActivationMode; label: string }[] = [
  { value: "hold", label: "Hold" },
  { value: "toggle", label: "Toggle" },
];

/// The field look shared by the slot editor's pickers (see ModelPicker's `field` variant).
const FIELD =
  "inline-flex h-6 items-center rounded-sm border border-input bg-card px-2 text-xs outline-none transition-[border-color,box-shadow] focus-visible:ring-[3px] focus-visible:ring-ring/50 hover:border-foreground/25";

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
  const buttonRef = useRef<HTMLButtonElement>(null);
  const refocus = useRef(false);

  useEffect(() => {
    if (!recording && refocus.current) {
      refocus.current = false;
      buttonRef.current?.focus();
    }
  }, [recording]);

  if (recording) {
    return (
      <KeybindCaptureInline
        onCapture={(b) => {
          onCapture(slotId, b);
          refocus.current = true;
          setRecording(false);
        }}
        onCancel={(fromKeyboard) => {
          refocus.current = fromKeyboard;
          setRecording(false);
        }}
      />
    );
  }

  return (
    <button
      ref={buttonRef}
      type="button"
      aria-label={binding ? `Change shortcut, ${formatGlobalShortcutDisplay(binding)}` : "Set shortcut"}
      onClick={() => setRecording(true)}
      className={cn(FIELD, "min-w-24 justify-center gap-1.5", !binding && "text-muted-foreground")}
    >
      {binding ? <KbdKeys keys={globalShortcutKeys(binding)} /> : "Set shortcut"}
    </button>
  );
}

function KeybindCaptureInline({
  onCapture,
  onCancel,
}: {
  onCapture: (binding: string) => void;
  onCancel: (fromKeyboard: boolean) => void;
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
    containerRef.current?.focus();

    function onKeyDown(e: KeyboardEvent) {
      if (e.repeat) return;
      e.preventDefault();
      e.stopPropagation();

      if (e.key === "Escape") {
        onCancelRef.current(true);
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
        onCancelRef.current(false);
      }
    }

    function onWindowBlur() {
      // If the user already pressed a combo, save it — blur may be
      // involuntary (e.g. a global shortcut opened another window).
      if (pendingRef.current) {
        onCaptureRef.current(pendingRef.current);
      } else {
        onCancelRef.current(false);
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
      role="status"
      tabIndex={-1}
      className={cn(FIELD, "min-w-24 justify-center border-ring text-muted-foreground ring-[3px] ring-ring/50")}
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
      className="inline-flex h-6 shrink-0 gap-0.5 rounded-sm bg-secondary p-0.5 text-xs"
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

const OUTPUT_SHORT: Record<DictationOutputAction, string> = {
  paste: "Paste",
  clipboard: "Copy",
  "new-note": "New note",
};

function SlotItem({
  slot,
  binding,
  open,
  live,
  autoFocusName,
  onNameFocused,
  onToggle,
  onUpdate,
  onKeybindCapture,
  onDelete,
}: {
  slot: DictationSlot;
  binding: string;
  open: boolean;
  /** This slot is dictating right now. */
  live: boolean;
  autoFocusName: boolean;
  onNameFocused: () => void;
  onToggle: (id: string) => void;
  onUpdate: (id: string, updates: Partial<DictationSlot>) => void;
  onKeybindCapture: (slotId: string, binding: string) => void;
  onDelete: (id: string) => void;
}) {
  const dictationDefault = useAppStore((s) => s.settings.aiConfig.usageDefaults.dictation);
  const defaultModel = useAppStore((s) => s.settings.aiConfig.defaultModel);
  const inheritTarget = dictationDefault === "inherit" ? defaultModel : dictationDefault;
  const style = STYLES.find((s) => s.value === slot.style);
  const outputAction = slot.outputAction ?? "paste";
  const name = slot.name.trim() || "Untitled slot";

  const aiModel = slot.model === "off" ? null : slot.model === "inherit" ? inheritTarget?.model : slot.model.model;
  const ai = slot.model === "off" ? null : slot.prompt.trim() ? `AI rewrite${aiModel ? ` with ${aiModel}` : ""}` : "AI rewrite, no instructions";
  const summary = [style?.label, ai, OUTPUT_SHORT[outputAction]].filter(Boolean).join(" · ");

  return (
    <ItemRow
      id={slot.id}
      name={name}
      summary={summary}
      trailingText={binding ? formatGlobalShortcutDisplay(binding) : "No shortcut"}
      trailing={
        // The open editor shows the shortcut in its own field.
        open ? undefined : binding ? (
          <KbdKeys keys={globalShortcutKeys(binding)} className="shrink-0" />
        ) : (
          <span className="shrink-0 text-xs text-muted-foreground">No shortcut</span>
        )
      }
      open={open}
      onToggle={onToggle}
    >
      <ItemNameField
        value={slot.name}
        fallback="Untitled slot"
        description="Shows in the notch while you dictate."
        autoFocus={autoFocusName}
        onFocused={onNameFocused}
        onChange={(next) => onUpdate(slot.id, { name: next })}
      />
      <ItemField
        field="shortcut"
        label="Shortcut"
        control={
          <KeybindRecorder
            slotId={`global.dictation-${slot.id}`}
            binding={binding}
            onCapture={onKeybindCapture}
          />
        }
      />
      <ItemField
        field="style"
        label="Style"
        description={style?.hint}
        control={
          <StylePicker
            slotName={name}
            value={slot.style}
            onChange={(next) => onUpdate(slot.id, { style: next })}
          />
        }
      />
      <ItemField
        field="model"
        label="AI rewrite"
        description={slot.model === "off" ? "Off. Dictated text is never sent to a model." : undefined}
        control={
          <ModelPicker
            ariaLabel={`AI rewrite model for ${name}`}
            variant="field"
            modes="off-or-inherit"
            value={slot.model}
            inheritTarget={inheritTarget}
            onChange={(next) => onUpdate(slot.id, { model: next })}
          />
        }
      />
      {slot.model !== "off" && (
        <ItemPromptField
          value={slot.prompt}
          placeholder="Tell the AI how to rewrite what you said, e.g. “Turn this into a short, friendly reply.”"
          hint={slot.prompt.trim() ? undefined : "With no instructions, the rewrite is skipped."}
          onChange={(prompt) => onUpdate(slot.id, { prompt })}
        />
      )}
      <ItemField
        field="output"
        label="Output"
        control={
          <Select
            value={outputAction}
            onValueChange={(v) => onUpdate(slot.id, { outputAction: v as DictationOutputAction })}
          >
            <SelectTrigger size="xs" aria-label={`Output for ${name}`}>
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
      <ItemDeleteButton
        name={name}
        noun="slot"
        consequence={
          binding
            ? `Its shortcut, ${formatGlobalShortcutDisplay(binding)}, stops working.`
            : "Its settings and instructions are deleted."
        }
        disabledReason={live ? "You can delete this slot once its dictation ends." : undefined}
        onConfirm={() => onDelete(slot.id)}
      />
    </ItemRow>
  );
}

export function DictationTab() {
  const dictation = useAppStore((s) => s.settings.dictation);
  const shortcutBindings = useAppStore((s) => s.settings.shortcutBindings);
  const dictationDuckEnabled = useAppStore((s) => s.settings.dictationDuckEnabled);
  const dictationDuckAmount = useAppStore((s) => s.settings.dictationDuckAmount);
  const updateSettings = useAppStore((s) => s.updateSettings);
  const list = useItemList("dictation-slots", dictation.slots[0]?.id);
  const liveSlotId = useAppStore((s) => s.dictationSlotId);

  const bindingFor = (slot: DictationSlot) =>
    shortcutBindings[`global.dictation-${slot.id}`] ?? slot.defaultBinding ?? "";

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
    list.openNew(newSlot.id);
    trackDictationSlotCreated();
  };

  const deleteSlot = (id: string) => {
    const state = useAppStore.getState();
    if (state.dictationSlotId === id) return;
    const { dictation: current, shortcutBindings: bindings } = state.settings;
    const index = current.slots.findIndex((s) => s.id === id);
    if (index === -1) return;
    const overrides = { ...bindings };
    delete overrides[`global.dictation-${id}`];
    updateSettings({
      dictation: { ...current, slots: current.slots.filter((s) => s.id !== id) },
      shortcutBindings: overrides,
    });
    list.closeAndFocusNeighbour((current.slots[index + 1] ?? current.slots[index - 1])?.id);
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

          <div ref={list.ref} className="contents">
            <SettingsSection
              id="dictation-slots"
              title="Dictation slots"
              description="Each slot is a dictation mode with its own shortcut. Its name shows in the notch while you dictate."
              footer={
                <Button data-item-add variant="secondary" size="compact" onClick={handleAddSlot}>
                  <Plus />
                  Add slot
                </Button>
              }
            >
              {dictation.slots.length === 0 ? (
                <p className="py-3 text-muted-foreground">
                  No slots yet. Add one to dictate with its own shortcut.
                </p>
              ) : (
                dictation.slots.map((slot) => (
                  <SlotItem
                    key={slot.id}
                    slot={slot}
                    binding={bindingFor(slot)}
                    open={list.openId === slot.id}
                    live={liveSlotId === slot.id}
                    autoFocusName={list.newId === slot.id}
                    onNameFocused={list.clearNew}
                    onToggle={list.toggle}
                    onUpdate={handleSlotUpdate}
                    onKeybindCapture={handleKeybindCapture}
                    onDelete={deleteSlot}
                  />
                ))
              )}
            </SettingsSection>
          </div>


          <PersonalWordsSection />
        </>
      )}
    </>
  );
}
