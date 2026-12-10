/// A text field in our own window that dictation types into directly. While
/// one is set and the window has focus, a dictation that would paste lands
/// there instead of going through the OS paste, which needs a permission our
/// own window doesn't.
type DictationTarget = (text: string) => void;

let target: DictationTarget | null = null;

export function setDictationTarget(next: DictationTarget | null) {
  target = next;
}

export function focusedDictationTarget(): DictationTarget | null {
  return target && document.hasFocus() ? target : null;
}
