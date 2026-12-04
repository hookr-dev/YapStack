import { useEffect } from "react";
import { useAppStore } from "@/stores/appStore";
import { commands } from "@/lib/tauri";

/** Keeps the backend's compiled personal words in step with settings. */
export function usePolishLexicon() {
  const words = useAppStore((s) => s.settings.personalWords);
  useEffect(() => {
    commands
      .setPolishLexicon(words.map(({ spelling, soundsLike }) => ({ spelling, soundsLike })))
      .catch((err) => console.error("Failed to load personal words for dictation:", err));
  }, [words]);
}
