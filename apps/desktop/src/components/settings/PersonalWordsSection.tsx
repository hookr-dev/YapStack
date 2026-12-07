import { useState } from "react";
import { Pencil, Trash2 } from "lucide-react";
import { useAppStore } from "@/stores/appStore";
import type { PersonalWord } from "@/stores/appStore";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import {
  MAX_PERSONAL_WORDS,
  addSoundsLike,
  canAddWord,
  parseSoundsLike,
} from "@/lib/personalWords";

const FIELD = "!h-6 rounded border-border px-2 text-xs shadow-none md:text-xs";

function WordForm({
  initial,
  submitLabel,
  onSubmit,
  onCancel,
}: {
  initial?: PersonalWord;
  submitLabel: string;
  onSubmit: (spelling: string, soundsLike: string) => void;
  onCancel?: () => void;
}) {
  const [spelling, setSpelling] = useState(initial?.spelling ?? "");
  const [soundsLike, setSoundsLike] = useState(initial?.soundsLike.join(", ") ?? "");

  return (
    <form
      className="flex items-center gap-1.5"
      onSubmit={(e) => {
        e.preventDefault();
        if (!spelling.trim()) return;
        onSubmit(spelling.trim(), soundsLike);
        if (!initial) {
          setSpelling("");
          setSoundsLike("");
        }
      }}
      onKeyDown={(e) => {
        if (e.key === "Escape" && onCancel) {
          e.stopPropagation();
          onCancel();
        }
      }}
    >
      <Input
        aria-label="Spelling"
        placeholder="Word or phrase"
        value={spelling}
        onChange={(e) => setSpelling(e.target.value)}
        autoFocus={!!initial}
        className={`${FIELD} w-[140px] shrink-0`}
      />
      <Input
        aria-label="Sounds like"
        placeholder="Sounds like (optional, comma-separated)"
        value={soundsLike}
        onChange={(e) => setSoundsLike(e.target.value)}
        className={`${FIELD} min-w-0 flex-1`}
      />
      <Button type="submit" variant="outline" size="xs" disabled={!spelling.trim()}>
        {submitLabel}
      </Button>
      {onCancel && (
        <Button type="button" variant="ghost" size="xs" onClick={onCancel}>
          Cancel
        </Button>
      )}
    </form>
  );
}

export function PersonalWordsSection() {
  const words = useAppStore((s) => s.settings.personalWords);
  const updateSettings = useAppStore((s) => s.updateSettings);
  const [editingId, setEditingId] = useState<string | null>(null);
  const full = !canAddWord(words);

  const save = (personalWords: PersonalWord[]) => updateSettings({ personalWords });

  return (
    <div data-setting-id="personal-words" className="space-y-2">
      <div>
        <Label className="text-xs text-muted-foreground">Your words</Label>
        <p className="text-[11px] text-muted-foreground mt-0.5">
          Dictation writes these exactly as you spell them. Add what it mishears under
          “sounds like”. Kept on this device only.
        </p>
      </div>

      {full ? (
        <p className="text-[11px] text-muted-foreground">
          You’ve saved {MAX_PERSONAL_WORDS} words, the most dictation can hold.
        </p>
      ) : (
        <WordForm
          submitLabel="Add"
          onSubmit={(spelling, soundsLike) => save(addSoundsLike(words, spelling, soundsLike))}
        />
      )}

      {words.length > 0 && (
        <ul className="max-h-64 overflow-y-auto rounded-lg border divide-y divide-border">
          {words.map((word) =>
            word.id === editingId ? (
              <li key={word.id} className="px-2 py-1.5">
                <WordForm
                  initial={word}
                  submitLabel="Save"
                  onCancel={() => setEditingId(null)}
                  onSubmit={(spelling, soundsLike) => {
                    save(
                      words.map((w) =>
                        w.id === word.id
                          ? { ...w, spelling, soundsLike: parseSoundsLike(soundsLike) }
                          : w,
                      ),
                    );
                    setEditingId(null);
                  }}
                />
              </li>
            ) : (
              <li key={word.id} className="group flex items-center gap-2 px-2.5 py-1.5">
                <span className="text-xs font-medium truncate shrink-0 max-w-[45%]">
                  {word.spelling}
                </span>
                {word.soundsLike.length > 0 && (
                  <span
                    className="text-[11px] text-muted-foreground truncate min-w-0"
                    title={word.soundsLike.join(", ")}
                  >
                    sounds like {word.soundsLike.join(", ")}
                  </span>
                )}
                <div className="ml-auto flex shrink-0 opacity-0 transition-opacity group-hover:opacity-100 focus-within:opacity-100">
                  <Button
                    variant="ghost"
                    size="icon-xs"
                    aria-label={`Edit ${word.spelling}`}
                    onClick={() => setEditingId(word.id)}
                  >
                    <Pencil />
                  </Button>
                  <Button
                    variant="ghost"
                    size="icon-xs"
                    aria-label={`Delete ${word.spelling}`}
                    className="hover:text-destructive"
                    onClick={() => save(words.filter((w) => w.id !== word.id))}
                  >
                    <Trash2 />
                  </Button>
                </div>
              </li>
            ),
          )}
        </ul>
      )}
    </div>
  );
}
