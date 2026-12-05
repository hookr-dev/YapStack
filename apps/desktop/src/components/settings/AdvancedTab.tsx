import { useAppStore } from "@/stores/appStore";
import { Button } from "@/components/ui/button";
import { Label } from "@/components/ui/label";
import { Separator } from "@/components/ui/separator";
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
  AlertDialogTrigger,
} from "@/components/ui/alert-dialog";
import { Trash2 } from "lucide-react";
import { toast } from "sonner";
import { Diagnostics } from "./Diagnostics";
import { SpeechDetails } from "./SpeechDetails";

/// Settings › Advanced: the technical truth, kept out of the default views,
/// and the destructive data actions, kept away from everyday settings.
export function AdvancedTab() {
  return (
    <div className="max-w-3xl space-y-5">
      <Diagnostics />
      <Separator />
      <section data-setting-id="speech-details" aria-labelledby="speech-details-heading" className="space-y-3">
        <h3 id="speech-details-heading" className="text-sm font-medium">
          Speech details
        </h3>
        <SpeechDetails />
      </section>
      <Separator />
      <YourData />
    </div>
  );
}

function YourData() {
  const clearAllSessions = useAppStore((s) => s.clearAllSessions);
  return (
    <section aria-labelledby="your-data-heading" className="space-y-3">
      <h3 id="your-data-heading" className="text-sm font-medium">
        Your data
      </h3>
      <div data-setting-id="clear-all-sessions" className="flex items-center justify-between">
        <div className="space-y-0.5">
          <Label className="text-xs">Clear all sessions</Label>
          <p className="text-2xs text-muted-foreground">
            Permanently delete all sessions and transcripts
          </p>
        </div>
        <AlertDialog>
          <AlertDialogTrigger asChild>
            <Button
              variant="outline"
              size="sm"
              className="gap-1.5 border-destructive/40 text-xs text-destructive hover:bg-destructive hover:text-white"
            >
              <Trash2 className="h-3.5 w-3.5" />
              Clear
            </Button>
          </AlertDialogTrigger>
          <AlertDialogContent>
            <AlertDialogHeader>
              <AlertDialogTitle>Clear all sessions?</AlertDialogTitle>
              <AlertDialogDescription>
                This will permanently delete all recorded sessions and their
                transcriptions. This action cannot be undone.
              </AlertDialogDescription>
            </AlertDialogHeader>
            <AlertDialogFooter>
              <AlertDialogCancel>Cancel</AlertDialogCancel>
              <AlertDialogAction
                className="bg-destructive text-white hover:bg-destructive/90"
                onClick={() => {
                  clearAllSessions();
                  toast.success("All sessions cleared");
                }}
              >
                Delete All
              </AlertDialogAction>
            </AlertDialogFooter>
          </AlertDialogContent>
        </AlertDialog>
      </div>
    </section>
  );
}
