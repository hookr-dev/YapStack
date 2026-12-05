import { useState } from "react";
import { toast } from "sonner";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { useAppStore } from "@/stores/appStore";
import { MAX_PERSONAL_WORDS, addSoundsLike } from "@/lib/personalWords";

/** Saves a phrase from a dictation as a sounds-like hint for one of the user's words. */
export function AlwaysWriteAsDialog({
  heard,
  onClose,
}: {
  heard: string;
  onClose: () => void;
}) {
  const [spelling, setSpelling] = useState(heard);
  const [heardText, setHeardText] = useState(heard);

  const save = () => {
    const target = spelling.trim();
    const phrase = heardText.trim();
    if (!target || !phrase) return;
    const { settings, updateSettings } = useAppStore.getState();
    const words = settings.personalWords;
    if (
      words.length >= MAX_PERSONAL_WORDS &&
      !words.some((w) => w.spelling === target)
    ) {
      toast.error(`You’ve saved ${MAX_PERSONAL_WORDS} words, the most dictation can hold.`);
      return;
    }
    updateSettings({ personalWords: addSoundsLike(words, target, phrase) });
    toast.success(`Dictation will write “${phrase}” as “${target}”.`);
    onClose();
  };

  return (
    <Dialog open onOpenChange={(open) => !open && onClose()}>
      <DialogContent className="sm:max-w-sm">
        <DialogHeader>
          <DialogTitle>Always write as…</DialogTitle>
          <DialogDescription className="text-xs">
            Saved to Your words in Dictation settings.
          </DialogDescription>
        </DialogHeader>
        <form
          id="always-write-as"
          className="space-y-3"
          onSubmit={(e) => {
            e.preventDefault();
            save();
          }}
        >
          <div className="space-y-1.5">
            <label htmlFor="always-write-as-heard" className="text-xs font-medium text-muted-foreground">
              When dictation hears
            </label>
            <Input
              id="always-write-as-heard"
              value={heardText}
              onChange={(e) => setHeardText(e.target.value)}
              className="text-xs md:text-xs"
            />
          </div>
          <div className="space-y-1.5">
            <label htmlFor="always-write-as-spelling" className="text-xs font-medium text-muted-foreground">
              Write
            </label>
            <Input
              id="always-write-as-spelling"
              value={spelling}
              onChange={(e) => setSpelling(e.target.value)}
              onFocus={(e) => e.currentTarget.select()}
              autoFocus
              className="text-xs md:text-xs"
            />
          </div>
        </form>
        <DialogFooter>
          <Button variant="ghost" size="sm" onClick={onClose}>
            Cancel
          </Button>
          <Button
            type="submit"
            form="always-write-as"
            size="sm"
            disabled={!spelling.trim() || !heardText.trim()}
          >
            Save
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
