import { useEffect, useRef, useState, type RefObject } from "react";
import {
  eventToBinding,
  eventToGlobalBinding,
  shortcutCaptureActive,
} from "@/lib/shortcuts";
import { formatGlobalShortcutDisplay, formatShortcutDisplay } from "@/lib/utils";
import { resumeGlobalShortcuts, suspendGlobalShortcuts } from "./useGlobalShortcuts";

/**
 * Records one shortcut while mounted. Global shortcuts are suspended so the
 * keys being recorded don't fire, and the combo is captured when its last
 * modifier is released. Escape cancels from the keyboard; a click outside
 * `containerRef` cancels; losing window focus saves a pressed combo, since
 * the blur may come from that combo opening another window.
 *
 * Returns the pending combo as display text, or null before a key is pressed.
 */
export function useShortcutCapture({
  global,
  containerRef,
  onCapture,
  onCancel,
}: {
  /// Record a global binding ("CommandOrControl+Shift+D") rather than an
  /// in-app one ("mod+shift+d").
  global: boolean;
  containerRef: RefObject<HTMLElement | null>;
  onCapture: (binding: string) => void;
  onCancel: (fromKeyboard: boolean) => void;
}): string | null {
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
        onCancelRef.current(true);
        return;
      }

      const binding = global ? eventToGlobalBinding(e) : eventToBinding(e);
      if (binding) {
        pendingRef.current = binding;
        setPendingDisplay(
          global ? formatGlobalShortcutDisplay(binding) : formatShortcutDisplay(binding),
        );
      }
    }

    function onKeyUp(e: KeyboardEvent) {
      e.preventDefault();
      e.stopPropagation();
      if (!e.metaKey && !e.ctrlKey && !e.shiftKey && !e.altKey && pendingRef.current) {
        onCaptureRef.current(pendingRef.current);
      }
    }

    function onMouseDown(e: MouseEvent) {
      if (containerRef.current && !containerRef.current.contains(e.target as Node)) {
        onCancelRef.current(false);
      }
    }

    function onWindowBlur() {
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
  }, [global, containerRef]);

  return pendingDisplay;
}
