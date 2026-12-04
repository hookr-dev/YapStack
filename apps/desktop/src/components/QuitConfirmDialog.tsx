import { useEffect, useState } from "react";
import { useAppStore } from "@/stores/appStore";
import { EVENTS, emitEvent, listenEvent } from "@/lib/events";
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

const COPY = {
  recording: {
    title: "Stop recording and quit?",
    body: "YapStack saves what you've recorded so far, then quits.",
    cancel: "Keep recording",
    confirm: "Stop and quit",
  },
  saving: {
    title: "Quit when saving finishes?",
    body: "YapStack is still saving your recording. It quits as soon as that's done.",
    cancel: "Keep open",
    confirm: "Quit when saved",
  },
} as const;

/** Rust asks here before a quit that would cut off a recording. Confirming
 *  stops the session; Rust quits once it has finished saving. Mounted in
 *  MainApp. */
export function QuitConfirmDialog() {
  const [mode, setMode] = useState<keyof typeof COPY | null>(null);

  useEffect(() => {
    const unlisten = listenEvent(EVENTS.APP_CONFIRM_QUIT, () => {
      setMode(useAppStore.getState().sessionStopping ? "saving" : "recording");
    });
    return () => void unlisten.then((fn) => fn());
  }, []);

  const confirm = async () => {
    setMode(null);
    const { stopActiveSession } = useAppStore.getState();
    await stopActiveSession();
    const { activeSessionId, sessionStopping } = useAppStore.getState();
    // The stop failed and reported itself; quitting now would cut the
    // recording off, so stay open.
    if (activeSessionId && !sessionStopping) return;
    void emitEvent(EVENTS.APP_QUIT_CONFIRMED);
  };

  const copy = COPY[mode ?? "recording"];
  return (
    <AlertDialog open={mode !== null} onOpenChange={(open) => !open && setMode(null)}>
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle>{copy.title}</AlertDialogTitle>
          <AlertDialogDescription>{copy.body}</AlertDialogDescription>
        </AlertDialogHeader>
        <AlertDialogFooter>
          <AlertDialogCancel>{copy.cancel}</AlertDialogCancel>
          <AlertDialogAction onClick={() => void confirm()}>{copy.confirm}</AlertDialogAction>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}
