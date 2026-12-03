import { useEffect, useRef } from "react";

/**
 * Calls `onEscape` when Esc is pressed while `active` is true: the keyboard
 * way out of a dialog. Pass `active` false while the dialog is busy or while
 * another dialog is open on top of it.
 */
export function useEscapeKey(active: boolean, onEscape: () => void): void {
  const handler = useRef(onEscape);
  handler.current = onEscape;
  useEffect(() => {
    if (!active) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") handler.current();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [active]);
}
