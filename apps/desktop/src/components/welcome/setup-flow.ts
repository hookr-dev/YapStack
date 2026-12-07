import { createContext, useContext } from "react";
import type { SetupRow, SetupStepId } from "@/lib/setup-checklist";
import { isMac } from "@/lib/utils";

/// What every step can read about the flow and do to move through it.
export interface SetupFlow {
  steps: SetupStepId[];
  step: SetupStepId;
  rows: SetupRow[];
  /// The step was entered by going back, so it slides in from the left.
  wentBack: boolean;
  resumed: boolean;
  go: (step: SetupStepId) => void;
  next: () => void;
  back: () => void;
}

export const SetupFlowContext = createContext<SetupFlow | null>(null);

export function useSetupFlow(): SetupFlow {
  const flow = useContext(SetupFlowContext);
  if (!flow) throw new Error("useSetupFlow outside the setup flow");
  return flow;
}

export interface ShortcutKey {
  glyph: string;
  /// The modifier's name under its symbol on a Mac keycap.
  word: string;
  matches: (e: KeyboardEvent) => boolean;
}

/// A global shortcut binding ("Control+Shift+D") as keycaps, and how to spot
/// each key being pressed.
export function shortcutKeys(binding: string): ShortcutKey[] {
  return binding.split("+").map((part) => {
    const modifier = (symbol: string, word: string, name: string, eventKey: string) => ({
      glyph: isMac ? symbol : name,
      word: isMac ? word : "",
      matches: (e: KeyboardEvent) => e.key === eventKey,
    });
    switch (part) {
      case "Control":
        return modifier("⌃", "control", "Ctrl", "Control");
      case "CommandOrControl":
        return isMac ? modifier("⌘", "command", "", "Meta") : modifier("", "", "Ctrl", "Control");
      case "Shift":
        return modifier("⇧", "shift", "Shift", "Shift");
      case "Alt":
        return modifier("⌥", "option", "Alt", "Alt");
      default:
        return {
          glyph: part,
          word: "",
          matches: (e: KeyboardEvent) => e.code === part || e.code === `Key${part}` || e.code === `Digit${part}`,
        };
    }
  });
}
