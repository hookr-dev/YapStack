import { useEffect } from "react";
import { register, unregisterAll } from "@tauri-apps/plugin-global-shortcut";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { useAppStore } from "@/stores/appStore";
import type { DictationSlot } from "@/stores/appStore";
import {
  SHORTCUTS,
  SHORTCUT_MAP,
  dictationBinding,
  dictationShortcutId,
  getBinding,
  normalizeGlobalShortcut,
  shortcutCaptureActive,
} from "@/lib/shortcuts";
import { trackShortcutUsed } from "@/lib/analytics";
import { toast } from "sonner";

/** One registered global shortcut: its normalized binding, its shortcut id, and its slot for dictation. */
type GlobalBinding = { binding: string; id: string; slotId?: string };

/**
 * Every global shortcut to register, keyed by the normalized binding so the
 * crate's event string finds it. Serialized, so the registration effect
 * re-runs only when a binding changes, not on every slot edit.
 */
function serializeGlobalBindings(overrides: Record<string, string>, slots: DictationSlot[]): string {
  const bindings = new Map<string, GlobalBinding>();

  for (const shortcut of SHORTCUTS) {
    if (!shortcut.isGlobal) continue;
    const binding = getBinding(shortcut.id, overrides);
    if (binding) {
      const normalized = normalizeGlobalShortcut(binding);
      bindings.set(normalized, { binding: normalized, id: shortcut.id });
    }
  }

  for (const slot of slots) {
    if (!slot.enabled) continue;
    const shortcutId = dictationShortcutId(slot.id);
    const binding = dictationBinding(slot, overrides);
    if (binding) {
      const normalized = normalizeGlobalShortcut(binding);
      bindings.set(normalized, { binding: normalized, id: shortcutId, slotId: slot.id });
    }
  }

  return JSON.stringify([...bindings.values()]);
}

async function focusWindow() {
  try {
    const win = getCurrentWindow();
    await win.show();
    await win.setFocus();
  } catch {
    // Graceful degradation
  }
}

/** Tracks slots currently active in toggle mode (first press starts, second stops). */
const toggleActiveSlots = new Set<string>();

/** Module-level handle so recording components can suspend/resume. */
let reregisterFn: (() => void) | null = null;

/** Only show the registration failure toast once per app session. */
let toastShownForFailures = false;

/**
 * Unregister all global shortcuts so the webview can receive key events
 * during shortcut capture (rebinding in settings).
 */
export function suspendGlobalShortcuts() {
  unregisterAll().catch(() => {});
}

/**
 * Re-register global shortcuts after shortcut capture ends.
 */
export function resumeGlobalShortcuts() {
  reregisterFn?.();
}

/** Registers and manages global OS-level keyboard shortcuts via Tauri plugin. Mounted in App.tsx. */
export function useGlobalShortcuts() {
  const serializedBindings = useAppStore((s) =>
    serializeGlobalBindings(s.settings.shortcutBindings, s.settings.dictation.slots),
  );

  // Clear toggle state when dictation goes idle (handles error/completion paths)
  useEffect(() => {
    const handler = () => toggleActiveSlots.clear();
    window.addEventListener("yapstack:dictation-idle", handler);
    return () => window.removeEventListener("yapstack:dictation-idle", handler);
  }, []);

  useEffect(() => {
    let cancelled = false;

    async function setup() {
      try {
        await unregisterAll();
      } catch {
        // May fail if nothing was registered
      }

      if (cancelled || shortcutCaptureActive.current) return;

      const entries = JSON.parse(serializedBindings) as GlobalBinding[];
      const bindingMap = new Map(entries.map((e) => [e.binding, e.id]));
      const dictationSlotMap = new Map(
        entries.flatMap((e) => (e.slotId ? [[e.id, e.slotId] as const] : [])),
      );
      const bindings = Array.from(bindingMap.keys());

      if (bindings.length === 0) return;

      const handler = (event: { shortcut: string; state: string }) => {
        if (shortcutCaptureActive.current) return;

        const normalized = normalizeGlobalShortcut(event.shortcut);
        const id = bindingMap.get(normalized);

        console.debug(
          `[global-shortcut] event="${event.shortcut}" state="${event.state}" normalized="${normalized}" id=${id ?? "none"}`,
        );

        if (!id) return;

        // Dictation shortcuts: hold or toggle mode
        const slotId = dictationSlotMap.get(id);
        if (slotId) {
          const activationMode = useAppStore.getState().settings.dictation.activationMode ?? "hold";

          if (activationMode === "toggle") {
            // Toggle: only react to Pressed
            if (event.state === "Pressed") {
              if (toggleActiveSlots.has(slotId)) {
                toggleActiveSlots.delete(slotId);
                window.dispatchEvent(new CustomEvent("yapstack:dictation-stop"));
              } else {
                toggleActiveSlots.add(slotId);
                window.dispatchEvent(
                  new CustomEvent("yapstack:dictation-start", { detail: { slotId } }),
                );
              }
            }
          } else {
            // Hold: Pressed starts, Released stops
            if (event.state === "Pressed") {
              window.dispatchEvent(
                new CustomEvent("yapstack:dictation-start", { detail: { slotId } }),
              );
            } else {
              window.dispatchEvent(new CustomEvent("yapstack:dictation-stop"));
            }
          }
          return;
        }

        // Non-dictation shortcuts: only handle key-down
        if (event.state !== "Pressed") return;

        trackShortcutUsed({ shortcut_id: id });
        const s = useAppStore.getState();

        switch (id) {
          // Both new-session cases are fire-and-forget: `createAndStartSession`
          // never rejects and toasts its own failures (it used to reject unhandled
          // here, so a start that lost the DB write lock showed the user nothing).
          case "global.new-session": {
            if (
              s.enginePhase === "ready" &&
              s.captureStatus?.state === "Capturing" &&
              !s.activeSessionId
            ) {
              void focusWindow().then(() => s.createAndStartSession(0, "shortcut"));
            }
            break;
          }
          case "global.new-session-backfill": {
            if (
              s.enginePhase === "ready" &&
              s.captureStatus?.state === "Capturing" &&
              !s.activeSessionId
            ) {
              void focusWindow().then(() => {
                const avail = Math.max(
                  s.bufferInfo?.mic?.available_seconds ?? 0,
                  s.bufferInfo?.system?.available_seconds ?? 0,
                );
                return s.createAndStartSession(avail, "shortcut");
              });
            }
            break;
          }
          case "global.stop-recording": {
            if (s.activeSessionId) {
              focusWindow().then(() => s.stopActiveSession());
            }
            break;
          }
          case "global.new-note": {
            focusWindow().then(() => s.createManualNote());
            break;
          }
        }
      };

      // Register each shortcut individually to prevent one conflict from
      // blocking all subsequent shortcuts (Win32 RegisterHotKey is exclusive).
      const failed: { binding: string; id: string }[] = [];
      for (const binding of bindings) {
        if (cancelled) return;
        try {
          await register([binding], handler);
        } catch (e) {
          const id = bindingMap.get(binding) ?? binding;
          failed.push({ binding, id });
          console.warn(`[global-shortcut] Failed to register "${binding}" (${id}): ${e}`);
        }
      }

      if (failed.length > 0 && !toastShownForFailures) {
        toastShownForFailures = true;
        const names = failed
          .map((f) => SHORTCUT_MAP.get(f.id)?.label ?? f.id)
          .join(", ");
        toast.warning("Some shortcuts couldn't be registered", {
          description: `${names} may be in use by another app. Change them in Settings › Shortcuts.`,
          duration: 8000,
        });
      }
      if (failed.length === 0) {
        toastShownForFailures = false;
      }
    }

    reregisterFn = () => { if (!cancelled) setup(); };
    setup();

    return () => {
      cancelled = true;
      reregisterFn = null;
      unregisterAll().catch(() => {});
    };
  }, [serializedBindings]);
}
