import { useAppStore } from "@/stores/appStore";
import { Button } from "@/components/ui/button";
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
import { toast } from "sonner";
import { Diagnostics } from "./Diagnostics";
import { SettingRow, SettingsSection } from "./SettingRow";
import { SpeechDetails } from "./SpeechDetails";

/// Settings › Advanced: the technical truth, kept out of the default views,
/// and the destructive data actions, kept away from everyday settings.
export function AdvancedTab() {
  return (
    <>
      <Diagnostics />
      <SettingsSection id="speech-details" title="Speech details">
        <SpeechDetails />
      </SettingsSection>
      <YourData />
    </>
  );
}

function YourData() {
  const clearAllSessions = useAppStore((s) => s.clearAllSessions);
  return (
    <SettingsSection title="Your data">
      <SettingRow
        id="clear-all-sessions"
        label="Clear all sessions"
        description="Permanently deletes every session and transcript."
        control={
          <AlertDialog>
            <AlertDialogTrigger asChild>
              <Button variant="secondary" size="compact">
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
        }
      />
    </SettingsSection>
  );
}
