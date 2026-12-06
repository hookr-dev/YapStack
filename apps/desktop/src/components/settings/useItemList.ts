import { useCallback, useEffect, useRef, useState } from "react";

/// Which item of a settings list is open, which one was just added, and where
/// focus goes when one is removed. Spread `ref` on an element around the list
/// and its add button (`data-item-add`).
export function useItemList() {
  const [openId, setOpenId] = useState<string | null>(null);
  const [newId, setNewId] = useState<string | null>(null);
  const [focusTarget, setFocusTarget] = useState<string | null>(null);
  const ref = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (focusTarget === null) return;
    ref.current
      ?.querySelector<HTMLElement>(focusTarget ? `[data-item-header="${focusTarget}"]` : "[data-item-add]")
      ?.focus();
    setFocusTarget(null);
  }, [focusTarget]);

  return {
    ref,
    openId,
    newId,
    toggle: useCallback((id: string) => {
      setNewId(null);
      setOpenId((current) => (current === id ? null : id));
    }, []),
    /** Opens a just-added item and has its name field take focus once. */
    added: useCallback((id: string) => {
      setOpenId(id);
      setNewId(id);
    }, []),
    clearNew: useCallback(() => setNewId(null), []),
    /** Closes the editor and moves focus to `nextId`'s row, or to the add button. */
    removed: useCallback((nextId: string | undefined) => {
      setOpenId(null);
      setFocusTarget(nextId ?? "");
    }, []),
  };
}
