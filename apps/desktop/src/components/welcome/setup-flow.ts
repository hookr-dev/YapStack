import { createContext, useContext } from "react";
import type { SetupRow, SetupStepId } from "@/lib/setup-checklist";
import { isMac, shortcutKeyParts, type KeyPart } from "@/lib/utils";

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

export interface ShortcutKey extends KeyPart {
  matches: (e: KeyboardEvent) => boolean;
}

/// The `KeyboardEvent.key` of each global-shortcut modifier.
const MODIFIER_EVENT_KEY: Record<string, string> = {
  Control: "Control",
  CommandOrControl: isMac ? "Meta" : "Control",
  Shift: "Shift",
  Alt: "Alt",
};

/// A global shortcut binding ("Control+Shift+D") as keycaps, and how to spot
/// each key being pressed.
export function shortcutKeycaps(binding: string): ShortcutKey[] {
  const parts = shortcutKeyParts(binding);
  return binding.split("+").map((part, i) => {
    const eventKey = MODIFIER_EVENT_KEY[part];
    return {
      ...parts[i],
      matches: eventKey
        ? (e: KeyboardEvent) => e.key === eventKey
        : (e: KeyboardEvent) =>
            e.code === part || e.code === `Key${part}` || e.code === `Digit${part}`,
    };
  });
}
