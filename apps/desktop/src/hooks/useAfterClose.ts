import { useCallback, useRef } from "react";

/// For a menu or popover whose item moves the keyboard elsewhere. Closing gives the
/// focus back to the button, so what the item does waits until just before that:
/// what it renders takes the focus after it.
export function useAfterClose() {
  const next = useRef<(() => void) | null>(null);
  const afterClose = useCallback((action: () => void) => {
    next.current = action;
  }, []);
  const onCloseAutoFocus = useCallback(() => {
    next.current?.();
    next.current = null;
  }, []);
  return { afterClose, onCloseAutoFocus };
}
