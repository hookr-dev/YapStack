import { useState, useCallback, useEffect, useId, useLayoutEffect, useRef } from "react";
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
import { cn, formatGlobalShortcutDisplay, globalShortcutKeys } from "@/lib/utils";
import { ChevronDown, Plus, Trash2 } from "lucide-react";
import { Label } from "@/components/ui/label";
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from "@/components/ui/alert-dialog";
import { PersonalWordsSection } from "./PersonalWordsSection";
import { SettingDescription, SettingRow, SettingsSection } from "./SettingRow";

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
  "inline-flex h-6.5 items-center rounded-sm border border-input bg-card px-2 text-body outline-none transition-[border-color,box-shadow] focus-visible:ring-[3px] focus-visible:ring-ring/50 hover:border-foreground/25";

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

const OUTPUT_SHORT: Record<DictationOutputAction, string> = {
  paste: "Paste",
  clipboard: "Copy",
  "new-note": "New note",
};

/// Grows with its text from three lines up to its max height, then scrolls.
function PromptField({
  id,
  value,
  onChange,
}: {
  id: string;
  value: string;
  onChange: (value: string) => void;
}) {
  const ref = useRef<HTMLTextAreaElement>(null);
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    el.style.height = "auto";
    el.style.height = `${el.scrollHeight + el.offsetHeight - el.clientHeight}px`;
  }, [value]);
  return (
    <Textarea
      ref={ref}
      id={id}
      value={value}
      onChange={(e) => onChange(e.target.value)}
      placeholder="Tell the AI how to rewrite what you said, e.g. “Turn this into a short, friendly reply.”"
      rows={3}
      className="mt-1 max-h-32 min-h-0 resize-none overflow-y-auto rounded-sm bg-card px-2 py-1.5 text-xs/5 shadow-none focus-visible:border-foreground/35 focus-visible:ring-0"
    />
  );
}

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
  const ids = useId();
  const panelId = `${ids}-panel`;
  const nameId = `${ids}-name`;
  const promptId = `${ids}-prompt`;
  const deleteHintId = `${ids}-delete-hint`;
  const itemRef = useRef<HTMLDivElement>(null);
  const nameRef = useRef<HTMLInputElement>(null);
  const nameBeforeEdit = useRef(slot.name);

  useEffect(() => {
    if (!open || !autoFocusName) return;
    nameRef.current?.focus();
    nameRef.current?.select();
    onNameFocused();
  }, [open, autoFocusName, onNameFocused]);

  useEffect(() => {
    if (open) itemRef.current?.scrollIntoView?.({ block: "nearest" });
  }, [open]);

  const aiModel = slot.model === "off" ? null : slot.model === "inherit" ? inheritTarget?.model : slot.model.model;
  const ai = slot.model === "off" ? null : slot.prompt.trim() ? `AI rewrite${aiModel ? ` with ${aiModel}` : ""}` : "AI rewrite, no instructions";
  const summary = [style?.label, ai, OUTPUT_SHORT[outputAction]].filter(Boolean).join(" · ");

  return (
    <div ref={itemRef} data-slot-id={slot.id}>
      <div className="-mx-2">
        <button
          type="button"
          data-slot-header={slot.id}
          aria-expanded={open}
          aria-controls={panelId}
          aria-label={`Edit ${name}`}
          aria-description={`${summary}${binding ? ` · ${formatGlobalShortcutDisplay(binding)}` : " · No shortcut"}`}
          onClick={() => onToggle(slot.id)}
          className="flex min-h-12 w-full items-center gap-4 rounded-md px-2 py-2.5 text-left outline-none transition-colors duration-(--duration-state) ease-(--ease-state) hover:bg-accent/60 focus-visible:ring-[3px] focus-visible:ring-ring/50"
        >
          <span className="min-w-0 flex-1">
            <span className="block truncate font-medium">{name}</span>
            <span className="mt-0.5 block truncate text-xs/4 text-muted-foreground">{summary}</span>
          </span>
          {!open &&
            (binding ? (
              <KbdKeys keys={globalShortcutKeys(binding)} className="shrink-0" />
            ) : (
              <span className="shrink-0 text-xs text-muted-foreground">No shortcut</span>
            ))}
          <ChevronDown
            aria-hidden
            className={cn(
              "size-4 shrink-0 text-muted-foreground transition-transform duration-(--duration-state) ease-(--ease-state)",
              open && "rotate-180",
            )}
          />
        </button>
      </div>

      {open && (
        <div id={panelId} role="group" aria-label={`${name} settings`} className="pb-3 pl-5">
          <SettingRow
            label={<Label htmlFor={nameId} className="text-sm/5 font-normal">Name</Label>}
            description="Shows in the notch while you dictate."
            className="py-2"
            control={
              <Input
                ref={nameRef}
                id={nameId}
                density="compact"
                value={slot.name}
                onFocus={() => {
                  nameBeforeEdit.current = slot.name;
                }}
                onChange={(e) => onUpdate(slot.id, { name: e.target.value })}
                onBlur={(e) => {
                  const trimmed = e.currentTarget.value.trim();
                  const next = trimmed || nameBeforeEdit.current.trim() || "Untitled slot";
                  if (next !== slot.name) onUpdate(slot.id, { name: next });
                }}
                className="w-48"
              />
            }
          />
          <SettingRow
            label="Shortcut"
            className="py-2"
            control={
              <KeybindRecorder
                slotId={`global.dictation-${slot.id}`}
                binding={binding}
                onCapture={onKeybindCapture}
              />
            }
          />
          <SettingRow
            label="Style"
            description={style?.hint}
            className="py-2"
            control={
              <StylePicker
                slotName={name}
                value={slot.style}
                onChange={(next) => onUpdate(slot.id, { style: next })}
              />
            }
          />
          <SettingRow
            label="AI rewrite"
            description={slot.model === "off" ? "Off. Dictated text is never sent to a model." : undefined}
            className="py-2"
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
            <div className="-mt-1 pb-2">
              <Label htmlFor={promptId} className="text-xs/4 font-normal text-muted-foreground">
                Instructions
              </Label>
              <PromptField
                id={promptId}
                value={slot.prompt}
                onChange={(prompt) => onUpdate(slot.id, { prompt })}
              />
              {!slot.prompt.trim() && (
                <SettingDescription className="mt-1">With no instructions, the rewrite is skipped.</SettingDescription>
              )}
            </div>
          )}
          <SettingRow
            label="Output"
            className="py-2"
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
          <div className="flex items-center gap-3 pt-1 pb-2">
            <Button
              variant="inline-destructive"
              size="compact"
              className="-ml-0.5 px-0"
              disabled={live}
              aria-describedby={live ? deleteHintId : undefined}
              onClick={() => onDelete(slot.id)}
            >
              <Trash2 />
              Delete slot
            </Button>
            {live && (
              <SettingDescription className="mt-0">
                <span id={deleteHintId}>You can delete this slot once its dictation ends.</span>
              </SettingDescription>
            )}
          </div>
        </div>
      )}
    </div>
  );
}

export function DictationTab() {
  const dictation = useAppStore((s) => s.settings.dictation);
  const shortcutBindings = useAppStore((s) => s.settings.shortcutBindings);
  const dictationDuckEnabled = useAppStore((s) => s.settings.dictationDuckEnabled);
  const dictationDuckAmount = useAppStore((s) => s.settings.dictationDuckAmount);
  const updateSettings = useAppStore((s) => s.updateSettings);
  const [openSlotId, setOpenSlotId] = useState<string | null>(null);
  const [newSlotId, setNewSlotId] = useState<string | null>(null);
  const [focusAfterDelete, setFocusAfterDelete] = useState<string | null>(null);
  const [confirmDeleteId, setConfirmDeleteId] = useState<string | null>(null);
  const deletedFromDialog = useRef(false);
  const liveSlotId = useAppStore((s) => s.dictationSlotId);
  const clearNewSlot = useCallback(() => setNewSlotId(null), []);
  const slotsRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (focusAfterDelete === null) return;
    slotsRef.current
      ?.querySelector<HTMLElement>(focusAfterDelete ? `[data-slot-header="${focusAfterDelete}"]` : "[data-add-slot]")
      ?.focus();
    setFocusAfterDelete(null);
  }, [focusAfterDelete]);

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
    setOpenSlotId(newSlot.id);
    setNewSlotId(newSlot.id);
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
    const next = current.slots[index + 1] ?? current.slots[index - 1];
    setOpenSlotId(null);
    setFocusAfterDelete(next?.id ?? "");
    trackDictationSlotDeleted();
  };

  const handleDeleteSlot = (id: string) => {
    const slot = dictation.slots.find((s) => s.id === id);
    if (!slot || liveSlotId === id) return;
    if (bindingFor(slot)) setConfirmDeleteId(id);
    else deleteSlot(id);
  };

  const confirmDeleteSlot = dictation.slots.find((s) => s.id === confirmDeleteId);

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

          <div ref={slotsRef} className="contents">
            <SettingsSection
              id="dictation-slots"
              title="Dictation slots"
              description="Each slot is a dictation mode with its own shortcut. Its name shows in the notch while you dictate."
              footer={
                <Button data-add-slot variant="secondary" size="compact" onClick={handleAddSlot}>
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
                    open={openSlotId === slot.id}
                    live={liveSlotId === slot.id}
                    autoFocusName={newSlotId === slot.id}
                    onNameFocused={clearNewSlot}
                    onToggle={(id) => {
                      setNewSlotId(null);
                      setOpenSlotId((current) => (current === id ? null : id));
                    }}
                    onUpdate={handleSlotUpdate}
                    onKeybindCapture={handleKeybindCapture}
                    onDelete={handleDeleteSlot}
                  />
                ))
              )}
            </SettingsSection>
          </div>

          <AlertDialog
            open={confirmDeleteSlot !== undefined}
            onOpenChange={(open) => {
              if (!open) setConfirmDeleteId(null);
            }}
          >
            <AlertDialogContent
              onCloseAutoFocus={(e) => {
                // The deleted slot's button is gone; deleteSlot already moved focus.
                if (deletedFromDialog.current) e.preventDefault();
                deletedFromDialog.current = false;
              }}
            >
              <AlertDialogHeader>
                <AlertDialogTitle>Delete “{confirmDeleteSlot?.name.trim() || "Untitled slot"}”?</AlertDialogTitle>
                <AlertDialogDescription>
                  Its shortcut,{" "}
                  {confirmDeleteSlot && formatGlobalShortcutDisplay(bindingFor(confirmDeleteSlot))}, stops
                  working.
                </AlertDialogDescription>
              </AlertDialogHeader>
              <AlertDialogFooter>
                <AlertDialogCancel>Cancel</AlertDialogCancel>
                <AlertDialogAction
                  className="bg-destructive text-white hover:bg-destructive/90"
                  onClick={() => {
                    if (!confirmDeleteId) return;
                    deletedFromDialog.current = true;
                    deleteSlot(confirmDeleteId);
                  }}
                >
                  Delete slot
                </AlertDialogAction>
              </AlertDialogFooter>
            </AlertDialogContent>
          </AlertDialog>

          <PersonalWordsSection />
        </>
      )}
    </>
  );
}
