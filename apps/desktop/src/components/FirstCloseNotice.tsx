import {
  AlertDialog,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from "@/components/ui/alert-dialog";
import { Button } from "@/components/ui/button";

export type FirstCloseChoice = "keep" | "pause" | "quit";

const WHERE = {
  mac: "click the YapStack icon in the menu bar",
  windows: "click the YapStack icon in the notification area (it may be under the ^ arrow)",
};

/** Shown once, the first time the main window closes while Rewind is on: the
 *  microphone stays open with no window in sight, so say so and how to stop. */
export function FirstCloseNotice({
  open,
  isMac,
  onChoose,
}: {
  open: boolean;
  isMac: boolean;
  onChoose: (choice: FirstCloseChoice) => void;
}) {
  return (
    <AlertDialog open={open} onOpenChange={(next) => !next && onChoose("keep")}>
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle>YapStack is still running</AlertDialogTitle>
          <AlertDialogDescription>
            Rewind keeps recent sound in memory while this window is closed.
            Nothing is saved unless you record. To quit, {isMac ? WHERE.mac : WHERE.windows},
            then choose Quit.
          </AlertDialogDescription>
        </AlertDialogHeader>
        <AlertDialogFooter>
          <Button variant="ghost" className="sm:mr-auto" onClick={() => onChoose("quit")}>
            Quit YapStack
          </Button>
          <Button variant="outline" onClick={() => onChoose("pause")}>
            Pause Rewind
          </Button>
          <Button onClick={() => onChoose("keep")}>Got it</Button>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}
