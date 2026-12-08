import { useState } from "react";
import { Pencil, Trash2 } from "lucide-react";
import { useAppStore } from "@/stores/appStore";
import type { PersonalWord } from "@/stores/appStore";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  MAX_PERSONAL_WORDS,
  addSoundsLike,
  canAddWord,
  parseSoundsLike,
} from "@/lib/personalWords";
import { SettingDescription, SettingRow, SettingsSection } from "./SettingRow";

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
      className="flex items-center gap-2 py-1.5"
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
        density="compact"
        aria-label="Spelling"
        placeholder="Word or phrase"
        value={spelling}
        onChange={(e) => setSpelling(e.target.value)}
        autoFocus={!!initial}
        className="w-40 shrink-0"
      />
      <Input
        density="compact"
        aria-label="Sounds like"
        placeholder="Sounds like (optional, comma-separated)"
        value={soundsLike}
        onChange={(e) => setSoundsLike(e.target.value)}
        className="min-w-0 flex-1"
      />
      <Button type="submit" variant="secondary" size="compact" disabled={!spelling.trim()}>
        {submitLabel}
      </Button>
      {onCancel && (
        <Button type="button" variant="quiet" size="compact" onClick={onCancel}>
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
    <SettingsSection id="personal-words" title="Personal words">
      <SettingDescription className="mt-0 mb-1">
        Dictation writes these exactly as you spell them. Add what it mishears under
        “sounds like”. Kept on this device only.
      </SettingDescription>

      {full ? (
        <SettingDescription className="py-2">
          You’ve saved {MAX_PERSONAL_WORDS} words, the most dictation can hold.
        </SettingDescription>
      ) : (
        <WordForm
          submitLabel="Add"
          onSubmit={(spelling, soundsLike) => save(addSoundsLike(words, spelling, soundsLike))}
        />
      )}

      {words.length > 0 && (
        <ul className="max-h-64 overflow-y-auto">
          {words.map((word) =>
            word.id === editingId ? (
              <li key={word.id}>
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
              <li key={word.id}>
                <SettingRow
                  className="group"
                  label={<span className="truncate">{word.spelling}</span>}
                  description={
                    word.soundsLike.length > 0 && (
                      <span className="line-clamp-1" title={word.soundsLike.join(", ")}>
                        sounds like {word.soundsLike.join(", ")}
                      </span>
                    )
                  }
                  control={
                    <div className="flex opacity-0 transition-opacity group-hover:opacity-100 focus-within:opacity-100">
                      <Button
                        variant="ghost"
                        size="icon-xs"
                        aria-label={`Edit ${word.spelling}`}
                        className="text-muted-foreground"
                        onClick={() => setEditingId(word.id)}
                      >
                        <Pencil />
                      </Button>
                      <Button
                        variant="ghost"
                        size="icon-xs"
                        aria-label={`Delete ${word.spelling}`}
                        className="text-muted-foreground hover:text-destructive"
                        onClick={() => save(words.filter((w) => w.id !== word.id))}
                      >
                        <Trash2 />
                      </Button>
                    </div>
                  }
                />
              </li>
            ),
          )}
        </ul>
      )}
    </SettingsSection>
  );
}
