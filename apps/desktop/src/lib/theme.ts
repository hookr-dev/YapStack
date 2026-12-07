import type { ThemeMode } from "@/stores/appStore";

/** Sets the `dark` class on the document for `theme`, then runs
 *  `onApplied`. For "system" it also follows the OS scheme and returns the
 *  cleanup that stops following it. */
export function applyTheme(
  theme: ThemeMode,
  onApplied?: () => void,
): (() => void) | undefined {
  const query = window.matchMedia("(prefers-color-scheme: dark)");
  const apply = () => {
    document.documentElement.classList.toggle(
      "dark",
      theme === "dark" || (theme === "system" && query.matches),
    );
    onApplied?.();
  };
  apply();
  if (theme !== "system") return;
  query.addEventListener("change", apply);
  return () => query.removeEventListener("change", apply);
}
