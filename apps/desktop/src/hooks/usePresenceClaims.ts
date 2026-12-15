import { useEffect } from "react";
import { commands, type PresenceClaim } from "@/lib/tauri";
import { useAppStore, type EnginePhase } from "@/stores/appStore";

/** Renewal interval for a held claim. Rust drops a claim 5 s after its last
 *  renewal (`CLAIM_TTL` in `commands/presence.rs`), so a reloaded window
 *  can't pin a stale state. */
export const CLAIM_HEARTBEAT_MS = 1500;

let lastGeneration = 0;

/** Strictly increasing, and seeded from the clock so a reloaded window
 *  outranks every claim its previous instance sent. */
function nextGeneration(): number {
  lastGeneration = Math.max(Date.now(), lastGeneration + 1);
  return lastGeneration;
}

function engineClaim(phase: EnginePhase): PresenceClaim | null {
  if (phase === "downloading" || phase === "initializing") return "speech_loading";
  if (phase === "error") return "speech_failed";
  return null;
}

/** Reports the speech-engine phase, which only this window knows, to the
 *  Rust presence derivation as a leased claim. Mounted once, in the main
 *  window. */
export function usePresenceClaims() {
  const claim = useAppStore((s) => engineClaim(s.enginePhase));

  useEffect(() => {
    const send = () =>
      void commands.claimShellPresence(nextGeneration(), claim ? [claim] : []);
    send();
    if (!claim) return;
    const id = setInterval(send, CLAIM_HEARTBEAT_MS);
    return () => clearInterval(id);
  }, [claim]);
}
