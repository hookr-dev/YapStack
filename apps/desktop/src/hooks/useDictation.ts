import { useEffect, useRef } from "react";
import { WebviewWindow } from "@tauri-apps/api/webviewWindow";
import { currentMonitor } from "@tauri-apps/api/window";
import { PhysicalPosition } from "@tauri-apps/api/dpi";
import { register as registerGlobalShortcut, unregister as unregisterGlobalShortcut } from "@tauri-apps/plugin-global-shortcut";
import { useAppStore, type DictationSlot, type Settings } from "@/stores/appStore";
import { commands } from "@/lib/tauri";
import type { SpeechOutcome } from "@/lib/types";
import {
  EVENTS,
  WINDOWS,
  listenEvent,
  emitEvent,
  emitEventTo,
  type BubbleState,
  type Delivery,
  type DictationIssueFlash,
  type DictationPhase,
  type DictationStateEvent,
  type ScreensChanged,
} from "@/lib/events";
import { formatGlobalShortcutDisplay, isMac } from "@/lib/utils";
import { dictationBinding } from "@/lib/shortcuts";
import { createAIClient, markdownToBasicHtml, describeAIRequestError } from "@/lib/ai";
import { resolveModel } from "@/lib/ai-config";
import { createManualSession as dbCreateManualSession, saveNote, insertDictationHistory } from "@/lib/db";
import { toast } from "sonner";
import { isPasteBlocked } from "@/lib/os-permissions";
import { focusedDictationTarget } from "@/lib/dictation-target";
import {
  PASTE_BLOCKED_ACTION,
  PASTE_BLOCKED_BODY,
  PASTE_BLOCKED_TITLE,
} from "@/components/welcome/welcome-copy";
import { trackDictationStarted, trackDictationCompleted, trackDictationFailed, trackDictationCancelled } from "@/lib/analytics";

// "delivering": the words are on their way out, so the run can't be cancelled.
type DictationState = "idle" | "recording" | "transcribing" | "processing" | "delivering" | "cancelling" | "done";

// How long the pill shows a cancel or a failure before hiding. A new
// dictation replaces a failure at once. A delivery closes the pill at once.
// The notch toasts a failure on its own clock and drops a cancel at once.
const CANCEL_DISPLAY_MS = 450;
const FAILURE_DISPLAY_MS = 4000;
// How long a stopped run waits for its part to be finalized
// (session-part-ready): a cancel to delete it, a failure to say it was kept.
// After a cancel, a part that comes later is deleted when it comes.
const PART_GRACE_MS = 1500;
// How long a stop waits for a start that hasn't answered, as when the audio
// device doesn't.
const START_WAIT_MS = 5000;
/** Wait before trying again to delete audio that nothing will use. */
const DELETE_RETRY_MS = 2000;

const BUBBLE_WIDTH = 360;
const BUBBLE_HEIGHT = 104;
const BOTTOM_MARGIN = 30;

const ENERGY_SILENCE_THRESHOLD = 0.005;
const SILENT_POLLS_FOR_NO_INPUT = 6;
const ENERGY_POLL_MS = 500;
const ENERGY_WINDOW_SECS = 0.5;

/**
 * Where a dictation shows, decided as it starts from the display it will
 * show on (the one the user works on, which the ambient surface and the
 * pill both go to): the notch's wings on a notched display, the floating
 * pill on any other display and on Windows. A dictation whose notch goes
 * away, as when the lid closes, carries on in the pill.
 */
export type DictationSurface = "notch" | "pill";

export async function chooseDictationSurface(): Promise<DictationSurface> {
  if (!isMac) return "pill";
  try {
    const r = await commands.activeAmbientDisplay();
    return r.status === "ok" && r.data.kind === "notch" ? "notch" : "pill";
  } catch (e) {
    console.debug("Couldn't read the display the user works on; using the pill:", e);
    return "pill";
  }
}

async function emitNotchPhase(state: DictationPhase, slot?: DictationSlot) {
  await emitEventTo(WINDOWS.AMBIENT, EVENTS.AMBIENT_DICTATION, {
    state,
    slotName: slot?.name,
  }).catch(() => {});
}

/** What the failure state adds to its own words. */
type FailureInfo = Pick<DictationStateEvent, "reason" | "audioKept">;

async function toastIssue(issue: DictationIssueFlash["issue"], slot: DictationSlot, info?: FailureInfo) {
  await emitEventTo(WINDOWS.AMBIENT, EVENTS.AMBIENT_FLASH, {
    kind: "dictation-issue",
    issue,
    retry: issue === "no-input" ? null : (retryShortcut(slot) ?? null),
    ...info,
  }).catch(() => {});
}

async function showBubble(surface: DictationSurface) {
  if (surface === "notch") return;
  try {
    const win = await WebviewWindow.getByLabel(WINDOWS.DICTATION);
    if (win) {
      // Bottom-centre here; showing carries it, spot kept, to the display
      // the user works on.
      const monitor = await currentMonitor();
      if (monitor) {
        const { position, size } = monitor;
        const scale = monitor.scaleFactor;
        const x = position.x + (size.width - BUBBLE_WIDTH * scale) / 2;
        const y =
          position.y + size.height - (BUBBLE_HEIGHT + BOTTOM_MARGIN) * scale;
        await win.setPosition(new PhysicalPosition(Math.round(x), Math.round(y)));
      }
    }
    await commands.showOverlayPanel(WINDOWS.DICTATION);
  } catch {
    // Bubble window may not exist yet
  }
}

async function hideBubble(surface: DictationSurface) {
  if (surface === "notch") {
    await emitNotchPhase("idle");
    return;
  }
  try {
    await commands.hideOverlayPanel(WINDOWS.DICTATION);
  } catch {
    // Graceful degradation
  }
}

/** The slot's shortcut, display-formatted, for a "try again" hint. */
function retryShortcut(slot: DictationSlot): { keys: string; hold: boolean } | undefined {
  const { settings } = useAppStore.getState();
  const binding = dictationBinding(slot, settings.shortcutBindings);
  return binding
    ? { keys: formatGlobalShortcutDisplay(binding), hold: settings.dictation.activationMode === "hold" }
    : undefined;
}

/** Shows a dictation state on its surface. The notch draws the live phases
 *  in its wings and toasts the rest; a failure or a cancel ends it there. */
async function emitBubbleState(
  state: BubbleState,
  slot: DictationSlot,
  surface: DictationSurface,
  info?: FailureInfo,
) {
  if (surface === "pill") {
    await emitEvent(EVENTS.DICTATION_STATE, {
      state,
      slotName: slot.name,
      shortcut: retryShortcut(slot),
      ...info,
    }).catch(() => {});
    return;
  }
  switch (state) {
    case "recording":
    case "transcribing":
    case "processing":
      return emitNotchPhase(state, slot);
    case "no-input":
      return toastIssue("no-input", slot);
    case "no-speech":
    case "error":
      await emitNotchPhase("idle");
      return toastIssue(state, slot, info);
    case "cancelled":
      return emitNotchPhase("idle");
  }
}

/** Closes the pill and tells the delivery on the ambient surface, the one
 *  place a failed AI rewrite shows its reason and Open provider. Otherwise
 *  only a copy gets a toast, since it lands out of sight: pasted words appear
 *  where the user is typing, and a note opens in the main window. */
async function announceDelivery(surface: DictationSurface, delivery: Delivery, reason: string | null) {
  await hideBubble(surface);
  if (delivery !== "copied" && reason === null) return;
  await emitEventTo(WINDOWS.AMBIENT, EVENTS.AMBIENT_FLASH, {
    kind: "delivered",
    delivery,
    reason,
  }).catch(() => {});
}

async function registerCancelHotkey() {
  try {
    await registerGlobalShortcut(["Escape"], (event) => {
      if (event.state === "Pressed") {
        window.dispatchEvent(new CustomEvent("yapstack:dictation-cancel"));
      }
    });
  } catch (e) {
    // Escape may already be registered (e.g. by another in-flight dictation)
    // or rejected by the OS; cancel via in-app focus still works.
    console.debug("Failed to register Escape cancel hotkey:", e);
  }
}

async function unregisterCancelHotkey() {
  try {
    await unregisterGlobalShortcut("Escape");
  } catch {
    // Not registered, or already unregistered — fine.
  }
}

async function focusMainWindow() {
  try {
    const win = await WebviewWindow.getByLabel(WINDOWS.MAIN);
    if (win) {
      await win.show();
      await win.setFocus();
    }
  } catch {
    // Graceful degradation
  }
}

function openPermissionHelper() {
  useAppStore.getState().setWelcomeVisibility("open-at-blocked");
  void focusMainWindow();
}

function openAISettings() {
  const store = useAppStore.getState();
  store.setSettingsRequest("ai");
  store.navigateTo("settings");
  void focusMainWindow();
}

/** Deletes the audio of a dictation that was cancelled or caught no speech,
 *  trying once more if the file is still there, as when another program has
 *  just opened it. It has no history entry, so the log is the only place left
 *  that names it. */
async function deleteUnusedAudio(id: string, path: string): Promise<void> {
  let reason: unknown;
  for (const wait of [0, DELETE_RETRY_MS]) {
    if (wait > 0) await new Promise((r) => setTimeout(r, wait));
    try {
      const result = await commands.deleteAudioFiles([{ owner_id: id, path }]);
      reason = result.status === "error" ? result.error : undefined;
      const [left] = await commands.audioFilesExist([path]);
      if (!left && result.status === "ok") return;
    } catch (e) {
      reason = e;
    }
  }
  console.warn("A dictation's unused audio was not deleted:", path, ...(reason ? [reason] : []));
}

/** Manages hold-to-talk dictation lifecycle: start, capture, transcribe, AI, output. Mounted in App.tsx. */
export function useDictation() {
  const stateRef = useRef<DictationState>("idle");
  const startTimeRef = useRef<number>(0);
  const slotIdRef = useRef<string>("");
  const dictationIdRef = useRef<string>("");
  const abortRef = useRef<AbortController | null>(null);
  const accumulatedTextRef = useRef<string>("");
  const unlistenSegmentRef = useRef<(() => void) | null>(null);
  const unlistenStatusRef = useRef<(() => void) | null>(null);
  const unlistenWavRef = useRef<(() => void) | null>(null);
  const unlistenWarningRef = useRef<(() => void) | null>(null);
  // Settles once the backend has taken or refused the start. It refuses a
  // stop until then.
  const startingRef = useRef<Promise<void>>(Promise.resolve());
  const stoppedDeferredRef = useRef<{ promise: Promise<SpeechOutcome>; resolve: (outcome: SpeechOutcome) => void } | null>(null);
  const missedAudioRef = useRef<string | null>(null);
  // Cancelled dictations whose audio isn't finished yet, with the listener
  // that waits for each.
  const lateAudioRef = useRef(new Map<string, () => void>());
  const wavInfoRef = useRef<{ path: string; duration: number } | null>(null);
  const energyTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const outcomeTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  // Where this dictation shows, decided as it starts. Every state goes out
  // through it, in order, once the choice is known.
  const surfaceRef = useRef<Promise<DictationSurface>>(Promise.resolve("pill"));
  const silentPollCountRef = useRef(0);
  const noInputShownRef = useRef(false);
  // Tauri command tasks have no inter-task ordering guarantee, so a fast
  // tap can land the duck and restore commands out of order on the backend.
  // These refs let restore-then-duck and stop-then-start cycles serialize:
  // a restore awaits any pending duck before invoking the backend; a duck
  // awaits any pending restore before invoking the backend.
  const pendingDuckRef = useRef<Promise<unknown> | null>(null);
  const pendingRestoreRef = useRef<Promise<void> | null>(null);

  useEffect(() => {
    // Typed read defeats TS control-flow narrowing of stateRef.current after
    // intermediate assignments (e.g. = "transcribing"), so cancel bail-points
    // can compare against "cancelling".
    const phase = (): DictationState => stateRef.current;
    let shown: { state: BubbleState; slot: DictationSlot } | null = null;
    const bubble = (state: BubbleState, slot: DictationSlot, info?: FailureInfo) => {
      shown = { state, slot };
      return surfaceRef.current.then((surface) => emitBubbleState(state, slot, surface, info));
    };
    const show = () => surfaceRef.current.then(showBubble);
    const hide = () => surfaceRef.current.then(hideBubble);
    const failureHold = async () =>
      (await surfaceRef.current) === "notch" ? 0 : FAILURE_DISPLAY_MS;

    /**
     * Restore the system output volume after a dictation duck. Awaits any
     * pending duck first so we can't race past it; coalesces concurrent
     * callers onto a single in-flight promise.
     */
    function safeRestoreVolume(): Promise<void> {
      if (pendingRestoreRef.current) {
        return pendingRestoreRef.current;
      }
      const promise = (async () => {
        // pendingDuckRef holds a promise that has its own .catch, so it
        // never rejects — no try/catch needed on the await.
        if (pendingDuckRef.current) await pendingDuckRef.current;
        try {
          await commands.restoreVolume();
        } catch {
          // Volume control is a UX nicety; never let it bubble.
        }
      })();
      pendingRestoreRef.current = promise;
      promise.finally(() => {
        if (pendingRestoreRef.current === promise) {
          pendingRestoreRef.current = null;
        }
      });
      return promise;
    }

    function cleanupListeners() {
      unlistenSegmentRef.current?.();
      unlistenSegmentRef.current = null;
      unlistenStatusRef.current?.();
      unlistenStatusRef.current = null;
      unlistenWavRef.current?.();
      unlistenWavRef.current = null;
      unlistenWarningRef.current?.();
      unlistenWarningRef.current = null;
      stoppedDeferredRef.current = null;
      if (energyTimerRef.current) {
        clearTimeout(energyTimerRef.current);
        energyTimerRef.current = null;
      }
    }

    async function handleStart(e: Event) {
      const detail = (e as CustomEvent<{ slotId: string }>).detail;
      if (outcomeTimerRef.current) {
        endOutcome();
        setIdle();
      }
      if (stateRef.current !== "idle") return;

      const s = useAppStore.getState();
      const { dictation } = s.settings;

      if (!dictation.enabled) {
        toast.error("Dictation is off. Turn it on in Settings › Dictation.");
        return;
      }

      const slot = dictation.slots.find((sl) => sl.id === detail.slotId);
      if (!slot || !slot.enabled) {
        toast.error("This slot is off.");
        return;
      }

      if (s.enginePhase !== "ready") {
        toast.error("Speech recognition isn't ready yet.");
        return;
      }

      // Mixed capture can run on system audio alone when no microphone
      // opened, so capturing doesn't mean the mic is on.
      if (s.captureStatus?.state !== "Capturing" || !s.captureStatus.mic_active) {
        toast.error("The mic isn't on yet.");
        return;
      }

      // Set state before async work to prevent re-entry
      stateRef.current = "recording";
      surfaceRef.current = chooseDictationSurface();
      shown = null;
      startTimeRef.current = Date.now();
      slotIdRef.current = detail.slotId;
      dictationIdRef.current = crypto.randomUUID();
      accumulatedTextRef.current = "";
      wavInfoRef.current = null;

      // Chain the apply behind any pending restore so a stale restore from
      // a prior cycle can't land on the backend after our snapshot is taken
      // and clear it mid-recording.
      if (s.settings.dictationDuckEnabled) {
        const amount = s.settings.dictationDuckAmount;
        const prerequisite = pendingRestoreRef.current ?? Promise.resolve();
        const duckPromise = prerequisite
          .then(() => commands.applyVolumeDuck(amount))
          .catch((err) => {
            console.debug("volume duck failed:", err);
          });
        pendingDuckRef.current = duckPromise;
        duckPromise.finally(() => {
          if (pendingDuckRef.current === duckPromise) {
            pendingDuckRef.current = null;
          }
        });
      }

      // Register Escape as a Global hotkey for the duration of this Dictation
      // so the user can cancel from any app, not just YapStack's main window.
      registerCancelHotkey();
      // Tell the main store which synthetic session id dictation is using so
      // `onLiveSegment` can skip DB persistence for it (dictation session
      // isn't in the `sessions` table, and the FK would fail the insert).
      useAppStore.getState().setLiveDictation({
        sessionId: dictationIdRef.current,
        slotId: detail.slotId,
      });

      trackDictationStarted({
        slot_id: slot.id,
        ai_enabled: slot.model !== "off" ? 1 : 0,
        has_prompt: slot.prompt ? 1 : 0,
        output_action: slot.outputAction ?? "paste",
      });

      // One start at a time: a start still unanswered belongs to a run that
      // was given up. It has to be stopped and its listeners taken off first,
      // because the backend's stop doesn't say which run it means.
      const runId = dictationIdRef.current;
      const run = startingRef.current.then(() => startRun(runId, slot, s.settings));
      startingRef.current = run.catch(() => {});
      await run;
    }

    /** Whether `runId` still waits to record or to be transcribed. Not once it
     *  was cancelled or timed out, or another run has begun. */
    function awaitsStart(runId: string) {
      const live = stateRef.current === "recording" || stateRef.current === "transcribing";
      return live && dictationIdRef.current === runId;
    }

    async function startRun(currentDictId: string, slot: DictationSlot, settings: Settings) {
      if (!awaitsStart(currentDictId)) return;

      // Set up event listeners before starting live transcription. The
      // backend emits segment + status events with `source_kind`; we filter
      // by both `source_kind === "dictation"` AND matching dictation
      // session_id so a concurrent session's events never leak into this
      // dictation's accumulator.
      const segmentUnlisten = await listenEvent(
        EVENTS.LIVE_TRANSCRIPTION_SEGMENT,
        (payload) => {
          if (payload.source_kind !== "dictation") return;
          if (payload.session_id !== currentDictId) return;
          for (const seg of payload.segments) {
            const text = seg.text.trim();
            if (text) {
              const isFirstText = !accumulatedTextRef.current.trim();
              accumulatedTextRef.current += (accumulatedTextRef.current ? " " : "") + text;
              // Always restore bubble on first text (belt-and-suspenders with energy polling)
              if (isFirstText && stateRef.current === "recording") {
                noInputShownRef.current = false;
                bubble("recording", slot);
              }
            }
          }
        },
      );
      unlistenSegmentRef.current = segmentUnlisten;

      // Listen for the part-ready event for this dictation. Dictation always
      // produces a single part per recording, so we just stash the file
      // path/duration for the dictation_history insert below.
      const wavUnlisten = await listenEvent(
        EVENTS.SESSION_PART_READY,
        (payload) => {
          if (payload.session_id !== currentDictId) return;
          const stopWaiting = lateAudioRef.current.get(currentDictId);
          if (stopWaiting) {
            lateAudioRef.current.delete(currentDictId);
            stopWaiting();
            void deleteUnusedAudio(currentDictId, payload.file_path);
            return;
          }
          wavInfoRef.current = {
            path: payload.file_path,
            duration: payload.duration_seconds,
          };
        },
      );
      unlistenWavRef.current = wavUnlisten;

      missedAudioRef.current = null;
      unlistenWarningRef.current = await listenEvent(
        EVENTS.LIVE_TRANSCRIPTION_WARNING,
        (payload) => {
          if (payload.session_id === currentDictId) missedAudioRef.current = payload.message;
        },
      );

      let resolveStop!: (outcome: SpeechOutcome) => void;
      const stoppedPromise = new Promise<SpeechOutcome>((r) => { resolveStop = r; });
      stoppedDeferredRef.current = { promise: stoppedPromise, resolve: resolveStop };

      const statusUnlisten = await listenEvent(
        EVENTS.LIVE_TRANSCRIPTION_STATUS,
        (payload) => {
          // Filter: only resolve `stopped` when the *dictation* status flips
          // — without this, a concurrent session's `Stopped`/`Error` could
          // resolve our wait early. Two-prong: kind + matching session_id.
          if (payload.source_kind !== "dictation") return;
          if (payload.session_id !== currentDictId) return;
          if (payload.phase === "Stopped" || payload.phase === "Error") {
            stoppedDeferredRef.current?.resolve(
              (payload.phase === "Stopped" && payload.speech_outcome) || "incomplete",
            );
          }
        },
      );
      unlistenStatusRef.current = statusUnlisten;

      // Start live transcription (pass dictation ID for WAV saving)
      const { language } = settings;
      const result = await commands.startLiveTranscription({
        backfill_seconds: 0,
        source: "MicOnly",
        mix_config: null,
        language: language,
        session_id: currentDictId,
        // Dictations are not sessions — the synthetic id has no row in
        // `sessions`, so don't insert into `session_audio_parts`. The
        // finalized path is recorded against `dictation_history` instead
        // (see the session-part-ready listener below).
        persist_audio_part: false,
        audio_save_location: null,
        audio_export_format: settings.audioExportFormat,
        mp3_bitrate: settings.audioExportFormat === "mp3" ? settings.mp3Bitrate : null,
        diarization: settings.diarizationEnabled,
        source_kind: "dictation",
      });

      if (!awaitsStart(currentDictId)) {
        if (result.status === "error") {
          console.warn("A dictation that was given up failed to start late:", result.error.message);
        } else {
          await commands.stopLiveTranscription("dictation").catch(() => {});
        }
        // A cancel of this run cleans up after itself. The next run has no
        // listeners yet.
        if (stateRef.current !== "cancelling" || dictationIdRef.current !== currentDictId) {
          cleanupListeners();
        }
        return;
      }

      if (result.status === "error") {
        cleanupListeners();
        // Awaited before setIdle so a rapid retry can't start a new duck
        // while this restore is still in flight.
        await safeRestoreVolume();
        // Already stopped, so the notch says it is transcribing.
        if (stateRef.current !== "recording") hide();
        setIdle();
        toast.error(`Dictation failed: ${result.error.message}`);
        trackDictationFailed({
          slot_id: slotIdRef.current,
          error_reason: result.error.message,
        });
        return;
      }

      // Stopped while starting, as by a quick tap: handleStop waits for the
      // start and carries on from here, with a pill that wasn't shown yet.
      if (stateRef.current === "transcribing") {
        show();
        return;
      }

      bubble("recording", slot);
      show();

      // Start energy-based no-input detection (setTimeout chain to avoid overlap)
      silentPollCountRef.current = 0;
      noInputShownRef.current = false;
      const pollSlot = slot;
      async function pollEnergy() {
        if (stateRef.current !== "recording") return;
        try {
          const result = await commands.peekCaptureEnergy(ENERGY_WINDOW_SECS);
          if (result.status === "error") return;
          const energy = result.data;
          const hasEnergy = (energy.mic_rms ?? 0) > ENERGY_SILENCE_THRESHOLD
                         || (energy.system_rms ?? 0) > ENERGY_SILENCE_THRESHOLD;
          if (hasEnergy) {
            silentPollCountRef.current = 0;
            if (noInputShownRef.current) {
              noInputShownRef.current = false;
              bubble("recording", pollSlot);
            }
          } else {
            silentPollCountRef.current++;
            if (silentPollCountRef.current >= SILENT_POLLS_FOR_NO_INPUT && !accumulatedTextRef.current.trim() && !noInputShownRef.current) {
              noInputShownRef.current = true;
              bubble("no-input", pollSlot);
            }
          }
        } catch (err) {
          if (stateRef.current === "recording") {
            console.debug("Energy poll failed:", err);
          }
        }
        if (stateRef.current === "recording") {
          energyTimerRef.current = setTimeout(pollEnergy, ENERGY_POLL_MS);
        }
      }
      energyTimerRef.current = setTimeout(pollEnergy, ENERGY_POLL_MS);
    }

    async function handleStop() {
      if (stateRef.current !== "recording") return;

      const s = useAppStore.getState();
      const slot = s.settings.dictation.slots.find((sl) => sl.id === slotIdRef.current);
      if (!slot) {
        // Slot disappeared mid-recording (deleted from settings while the
        // hotkey was held). Awaited before setIdle to block a rapid re-press.
        await safeRestoreVolume();
        setIdle();
        cleanupListeners();
        hide();
        return;
      }

      const abort = new AbortController();
      abortRef.current = abort;
      const runId = dictationIdRef.current;

      try {
        // Signal stop — the loop will force-transcribe remaining audio
        stateRef.current = "transcribing";
        bubble("transcribing", slot);
        // Release the duck the moment we leave "recording" so the user's
        // normal volume is back before transcription / AI / output work
        // begins. Restore runs in the background; the awaits below give
        // it ample time to land before setIdle.
        safeRestoreVolume();

        const answered = await Promise.race([
          startingRef.current.then(() => true),
          new Promise<boolean>((resolve) => setTimeout(resolve, START_WAIT_MS, false)),
        ]);
        // Cancelled, or the start failed and said so.
        if (phase() !== "transcribing" || dictationIdRef.current !== runId) return;
        if (!answered) {
          show();
          throw new Error("the start didn't answer");
        }

        await commands.stopLiveTranscription("dictation");
        if (phase() === "cancelling") return;

        // Wait for "Stopped" event (final chunks will have been emitted)
        let speechOutcome: SpeechOutcome = "incomplete";
        if (stoppedDeferredRef.current) {
          const timeout = new Promise<SpeechOutcome>((resolve) =>
            setTimeout(resolve, 5000, "incomplete"),
          );
          speechOutcome = await Promise.race([stoppedDeferredRef.current.promise, timeout]);
        }
        if (phase() === "cancelling") return;

        const inputText = accumulatedTextRef.current.trim();
        const polished = await commands.polishText(inputText, slot.style);
        if (phase() === "cancelling") return;

        if (polished.kind === "nonActionable") {
          if (speechOutcome === "incomplete") {
            // An error can come before the file is saved.
            await waitForPart();
            if (phase() === "cancelling") return;
          }
          stateRef.current = "done";
          if (speechOutcome === "incomplete") {
            bubble("error", slot, { audioKept: !!wavInfoRef.current });
          } else {
            bubble("no-speech", slot);
          }
          // The engine can return no text for real words, so only audio in
          // which no speech was heard is deleted.
          if (speechOutcome === "no_speech" && !inputText && wavInfoRef.current) {
            void deleteUnusedAudio(dictationIdRef.current, wavInfoRef.current.path);
          }
          holdOutcome(await failureHold());
          return;
        }

        // The AI rewrite runs on the polished text when the slot isn't off
        // and has a prompt to apply. On any failure, an unavailable model
        // included, the polished text is still delivered and the failure is
        // surfaced after delivery. Never retried through another model or
        // provider.
        let text = polished.text;
        let aiFailureReason: string | null = null;
        const rewriteModel = resolveModel(s.settings.aiConfig, {
          usage: "dictation",
          choice: slot.model,
        });
        if (rewriteModel.status !== "off" && slot.prompt.trim()) {
          stateRef.current = "processing";
          bubble("processing", slot);

          if (rewriteModel.status === "unavailable") {
            aiFailureReason = rewriteModel.message;
          } else {
            try {
              const client = createAIClient(rewriteModel.provider);
              const response = await client.chat.completions.create(
                {
                  model: rewriteModel.model,
                  messages: [
                    { role: "system", content: slot.prompt },
                    { role: "user", content: text },
                  ],
                },
                { signal: abort.signal },
              );
              const processed = response.choices[0]?.message?.content;
              if (processed?.trim()) {
                text = await commands.restorePolishSpellings(processed.trim());
              } else {
                aiFailureReason = "The model returned no text.";
              }
            } catch (aiErr) {
              if (abort.signal.aborted) return;
              aiFailureReason = describeAIRequestError(aiErr);
              console.error("AI rewrite failed, delivering polished text:", aiFailureReason);
            }
          }
        }

        if (phase() === "cancelling") return;

        stateRef.current = "delivering";

        // Output based on slot action
        const action = slot.outputAction ?? "paste";

        let resultState: Delivery | "error";
        let noteSessionId: string | null = null;
        let pasteBlocked = false;
        const inWindowTarget = action === "paste" ? focusedDictationTarget() : null;

        if (inWindowTarget) {
          inWindowTarget(text);
          resultState = "pasted";
        } else if (action === "new-note") {
          try {
            noteSessionId = crypto.randomUUID();
            const sessionId = noteSessionId;
            const title = text.slice(0, 60);
            await dbCreateManualSession(sessionId, title);
            await saveNote(sessionId, markdownToBasicHtml(text));
            await focusMainWindow();
            const store = useAppStore.getState();
            await store.loadSessions();
            await store.openSession(sessionId);
            resultState = "note-created";
          } catch (noteErr) {
            console.error("Failed to create note from dictation:", noteErr);
            await commands.clipboardPaste(text, false);
            resultState = "copied";
          }
        } else if (action === "paste" && (await isPasteBlocked())) {
          // Paste would fail without the permission; copy and say so.
          const copyResult = await commands.clipboardPaste(text, false);
          if (copyResult.status === "error") {
            console.error("clipboard_paste error:", copyResult.error.message);
            resultState = "error";
          } else {
            resultState = "copied";
            pasteBlocked = true;
            useAppStore.getState().setPasteBlocked(true);
          }
        } else {
          const shouldPaste = action === "paste";
          if (shouldPaste) {
            // Hide bubble first so focus returns to the target app
            await hide();
            await new Promise((r) => setTimeout(r, 100));
          }
          const pasteResult = await commands.clipboardPaste(text, shouldPaste);
          if (pasteResult.status === "error") {
            console.error("clipboard_paste error:", pasteResult.error.message);
            resultState = "error";
          } else {
            resultState = shouldPaste ? "pasted" : "copied";
          }
        }

        const aiRewritten =
          slot.model !== "off" && !!slot.prompt.trim() && aiFailureReason === null;

        // Tell the outcome now and save the history behind it. A delivery
        // closes the pill and borrows the ambient surface, with the reason and
        // Open provider when the AI rewrite failed; a failed paste keeps the
        // pill up with the way to try again.
        if (resultState === "error") {
          bubble("error", slot, { reason: aiFailureReason ?? undefined });
          await show();
        } else {
          await announceDelivery(await surfaceRef.current, resultState, aiFailureReason);
        }
        if (missedAudioRef.current) {
          toast.warning(missedAudioRef.current, { id: "transcription-warning" });
        }

        trackDictationCompleted({
          slot_id: slotIdRef.current,
          duration_ms: Date.now() - startTimeRef.current,
          transcription_length: text.length,
          ai_processed: aiRewritten ? 1 : 0,
          output_action: action,
        });

        // Allow WAV finalization
        if (!wavInfoRef.current) {
          await new Promise((r) => setTimeout(r, 500));
        }

        // Persist dictation history (awaited so refresh sees the new entry)
        try {
          await insertDictationHistory({
            id: dictationIdRef.current,
            slot_id: slot.id,
            slot_name: slot.name,
            input_text: inputText,
            output_text: text,
            ai_enabled: aiRewritten ? 1 : 0,
            ai_prompt: slot.model !== "off" ? slot.prompt : null,
            output_action: action,
            wav_file_path: wavInfoRef.current?.path ?? null,
            wav_duration_seconds: wavInfoRef.current?.duration ?? null,
            session_id: noteSessionId,
          });
        } catch (e) {
          console.error("Failed to save dictation history:", e);
        }

        stateRef.current = "done";
        if (pasteBlocked) {
          toast.error(PASTE_BLOCKED_TITLE, {
            description: PASTE_BLOCKED_BODY,
            duration: 10_000,
            action: { label: PASTE_BLOCKED_ACTION, onClick: openPermissionHelper },
          });
        }
        if (resultState === "error") holdOutcome(await failureHold());
        else setIdle();
      } catch (err) {
        if (abort.signal.aborted) return;
        console.error("Dictation failed:", err);
        trackDictationFailed({
          slot_id: slotIdRef.current,
          error_reason: err instanceof Error ? err.message : String(err),
        });
        stateRef.current = "done";
        bubble("error", slot, { audioKept: !!wavInfoRef.current });
        holdOutcome(await failureHold());
      } finally {
        // A cancel cleans up after itself: its audio may still be coming.
        if (phase() !== "cancelling" && dictationIdRef.current === runId) {
          cleanupListeners();
          abortRef.current = null;
        }
      }
    }

    async function waitForPart() {
      const deadline = Date.now() + PART_GRACE_MS;
      while (!wavInfoRef.current && Date.now() < deadline) {
        await new Promise((r) => setTimeout(r, 100));
      }
    }

    /** Keeps the outcome on screen for `ms`, then hides the pill. A new
     *  dictation or Escape ends it sooner. */
    function holdOutcome(ms: number) {
      outcomeTimerRef.current = setTimeout(() => {
        outcomeTimerRef.current = null;
        hide();
        setIdle();
      }, ms);
    }

    function endOutcome() {
      if (outcomeTimerRef.current) {
        clearTimeout(outcomeTimerRef.current);
        outcomeTimerRef.current = null;
      }
    }

    function setIdle() {
      stateRef.current = "idle";
      useAppStore.getState().setLiveDictation(null);
      unregisterCancelHotkey();
      // Notify toggle mode that dictation is done (clears toggle state)
      window.dispatchEvent(new CustomEvent("yapstack:dictation-idle"));
    }

    async function handleCancel() {
      const startPhase = phase();

      // Nothing to cancel.
      if (startPhase === "idle" || startPhase === "cancelling") return;

      // Post-success / post-error display window: just dismiss the bubble fast.
      // No teardown work remains.
      if (startPhase === "done") {
        endOutcome();
        await hide();
        setIdle();
        return;
      }

      // Too late to cancel: handleStop saves the history entry, which owns
      // the audio, and goes idle.
      if (startPhase === "delivering") {
        await hide();
        return;
      }

      // Take ownership of the lifecycle. Any in-flight handleStart guard or
      // handleStop bail-point will see "cancelling" and exit without running
      // its own teardown.
      stateRef.current = "cancelling";
      // Mirror handleStop: release the duck on exit from "recording".
      // Restore runs in the background; the awaits below give it time
      // to land before setIdle.
      safeRestoreVolume();

      abortRef.current?.abort();
      // Unblock handleStop's wait on the Stopped/Error status event.
      stoppedDeferredRef.current?.resolve("incomplete");

      const slot = useAppStore
        .getState()
        .settings.dictation.slots.find((sl) => sl.id === slotIdRef.current);
      if (slot) bubble("cancelled", slot);

      trackDictationCancelled({
        slot_id: slotIdRef.current,
        phase: startPhase,
        duration_ms: Date.now() - startTimeRef.current,
      });

      // Stop live transcription — finalizes the session part (WAV or MP3 per
      // audioExportFormat) and emits "Stopped". Capture itself is app-wide
      // and stays running.
      await commands.stopLiveTranscription("dictation").catch(() => {});

      // Wait briefly for the part to finalize so we can delete it.
      // wavInfoRef populates from the session-part-ready listener, which is
      // still mounted at this point.
      await waitForPart();

      if (wavInfoRef.current) {
        // Not awaited: a second try mustn't hold up the next dictation.
        void deleteUnusedAudio(dictationIdRef.current, wavInfoRef.current.path);
      } else if (unlistenWavRef.current) {
        // Leave the listener on: it deletes the part when it comes.
        lateAudioRef.current.set(dictationIdRef.current, unlistenWavRef.current);
        unlistenWavRef.current = null;
      }

      cleanupListeners();
      abortRef.current = null;

      // Hold the "Cancelled" bubble briefly for visual confirmation, then hide.
      const held = (await surfaceRef.current) === "pill" ? CANCEL_DISPLAY_MS : 0;
      await new Promise((r) => setTimeout(r, held));
      await hide();
      setIdle();
    }

    /** A display came, went or moved. A live dictation whose notch is gone
     *  carries on in the pill, and a pill is placed again on a display that
     *  is still there. */
    async function handleScreensChanged({ notch }: ScreensChanged) {
      const live = phase();
      if (live === "idle" || live === "cancelling" || live === "done") return;
      const surface = await surfaceRef.current;
      if (surface === "pill") {
        await show();
        return;
      }
      if (notch) return;
      // Switch first, so a phase sent meanwhile goes to the pill; the
      // notch's idle goes last, so nothing lands in it after.
      surfaceRef.current = Promise.resolve("pill");
      if (shown) await bubble(shown.state, shown.slot);
      await show();
      await emitNotchPhase("idle");
    }

    const lateAudio = lateAudioRef.current;
    const unlistenOpenAISettings = listenEvent(EVENTS.DICTATION_OPEN_AI_SETTINGS, openAISettings);
    const unlistenScreens = listenEvent(EVENTS.SCREENS_CHANGED, handleScreensChanged);
    window.addEventListener("yapstack:dictation-start", handleStart);
    window.addEventListener("yapstack:dictation-stop", handleStop);
    window.addEventListener("yapstack:dictation-cancel", handleCancel);

    return () => {
      window.removeEventListener("yapstack:dictation-start", handleStart);
      window.removeEventListener("yapstack:dictation-stop", handleStop);
      window.removeEventListener("yapstack:dictation-cancel", handleCancel);
      void unlistenOpenAISettings.then((fn) => fn());
      void unlistenScreens.then((fn) => fn());
      abortRef.current?.abort();
      endOutcome();
      if (stateRef.current !== "idle" && stateRef.current !== "done") {
        commands.stopLiveTranscription("dictation").catch(() => {});
        safeRestoreVolume();
        unregisterCancelHotkey();
      }
      cleanupListeners();
      for (const stopWaiting of lateAudio.values()) stopWaiting();
      lateAudio.clear();
    };
  }, []);
}
