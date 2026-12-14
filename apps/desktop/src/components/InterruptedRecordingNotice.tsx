import { Notice } from "@/components/Notice";
import { formatTime } from "@/lib/utils";
import { useAppStore } from "@/stores/appStore";

export const INTERRUPTED_TITLE = "Your last recording stopped unexpectedly.";
export const INTERRUPTED_BODY = (savedUpTo: string) =>
  `Everything up to ${savedUpTo} was saved.`;

/// Shown at the start of the launch after a recording was cut off by a crash
/// or a quit, until the person opens the recording or dismisses it.
export function InterruptedRecordingNotice() {
  const interrupted = useAppStore((s) => s.interruptedRecording);
  const dismiss = useAppStore((s) => s.dismissInterruptedRecording);
  const openSession = useAppStore((s) => s.openSession);

  if (!interrupted) return null;

  return (
    <div className="px-4 pt-3">
      <Notice
        tone="neutral"
        title={INTERRUPTED_TITLE}
        body={INTERRUPTED_BODY(formatTime(interrupted.saved_seconds))}
        action={{
          label: "Open recording",
          run: () => {
            dismiss();
            return openSession(interrupted.session_id);
          },
        }}
        onDismiss={dismiss}
      />
    </div>
  );
}
