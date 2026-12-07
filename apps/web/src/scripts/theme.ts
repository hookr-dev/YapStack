/**
 * Theme toggle. The pre-paint script in BaseLayout already set
 * <html data-theme>; this wires the toggle buttons, persists the choice, and
 * follows prefers-color-scheme while the visitor hasn't chosen.
 */
const KEY = "yap-theme";
type Theme = "light" | "dark";

const read = (): Theme | null => {
  try {
    const v = localStorage.getItem(KEY);
    return v === "light" || v === "dark" ? v : null;
  } catch {
    return null;
  }
};

const apply = (t: Theme) => {
  document.documentElement.dataset.theme = t;
  for (const b of document.querySelectorAll<HTMLButtonElement>("[data-theme-toggle]")) {
    b.setAttribute("aria-pressed", String(t === "light"));
    b.setAttribute("aria-label", t === "light" ? "Switch to dark theme" : "Switch to light theme");
  }
};

export function initTheme() {
  const current = (document.documentElement.dataset.theme as Theme) || "dark";
  apply(current);
  for (const b of document.querySelectorAll<HTMLButtonElement>("[data-theme-toggle]")) {
    b.addEventListener("click", () => {
      const next: Theme = document.documentElement.dataset.theme === "light" ? "dark" : "light";
      try {
        localStorage.setItem(KEY, next);
      } catch {
        /* private mode: theme lasts for this page only */
      }
      apply(next);
    });
  }
  const mq = window.matchMedia("(prefers-color-scheme: light)");
  mq.addEventListener?.("change", (e) => {
    if (!read()) apply(e.matches ? "light" : "dark");
  });
}
