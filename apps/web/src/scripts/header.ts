/**
 * Header menus: disclosure dropdowns (Features mega menu, Use cases, Compare,
 * Guides) and the mobile sheet. Buttons own aria-expanded; Escape closes and
 * returns focus; clicking outside or tabbing out closes. Mouse users also get
 * hover-to-open with a short intent delay.
 */
export function initHeader() {
  const triggers = [...document.querySelectorAll<HTMLButtonElement>("[data-menu-trigger]")];
  const panelOf = (t: HTMLButtonElement) => document.getElementById(t.getAttribute("aria-controls") || "");
  let openT: HTMLButtonElement | null = null;
  let hoverTimer = 0;

  const close = (t: HTMLButtonElement | null, focus = false) => {
    if (!t) return;
    t.setAttribute("aria-expanded", "false");
    const p = panelOf(t);
    if (p) p.dataset.open = "false";
    if (openT === t) openT = null;
    if (focus) t.focus();
  };
  const open = (t: HTMLButtonElement) => {
    if (openT && openT !== t) close(openT);
    t.setAttribute("aria-expanded", "true");
    const p = panelOf(t);
    if (p) p.dataset.open = "true";
    openT = t;
  };

  for (const t of triggers) {
    const wrap = t.closest<HTMLElement>("[data-menu]");
    const p = panelOf(t);
    t.addEventListener("click", () => (t.getAttribute("aria-expanded") === "true" ? close(t) : open(t)));
    t.addEventListener("keydown", (e) => {
      if (e.key === "ArrowDown") {
        e.preventDefault();
        open(t);
        p?.querySelector<HTMLAnchorElement>("a")?.focus();
      }
    });
    wrap?.addEventListener("pointerenter", (e) => {
      if (e.pointerType !== "mouse") return;
      window.clearTimeout(hoverTimer);
      hoverTimer = window.setTimeout(() => open(t), openT ? 0 : 90);
    });
    wrap?.addEventListener("pointerleave", (e) => {
      if (e.pointerType !== "mouse") return;
      window.clearTimeout(hoverTimer);
      hoverTimer = window.setTimeout(() => close(t), 180);
    });
    wrap?.addEventListener("focusout", (e) => {
      const next = e.relatedTarget as Node | null;
      if (next && wrap.contains(next)) return;
      close(t);
    });
  }

  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape" && openT) close(openT, true);
  });
  document.addEventListener("pointerdown", (e) => {
    if (!openT) return;
    const wrap = openT.closest("[data-menu]");
    if (wrap && !wrap.contains(e.target as Node)) close(openT);
  });

  // Header elevation once scrolled.
  const header = document.querySelector<HTMLElement>("[data-site-header]");
  if (header) {
    const onScroll = () => (header.dataset.scrolled = String(window.scrollY > 8));
    onScroll();
    window.addEventListener("scroll", onScroll, { passive: true });
  }

  // Mobile sheet (native <dialog>: focus trap + Escape for free).
  const sheet = document.querySelector<HTMLDialogElement>("[data-mobile-sheet]");
  const openBtn = document.querySelector<HTMLButtonElement>("[data-mobile-open]");
  if (sheet && openBtn) {
    openBtn.addEventListener("click", () => {
      sheet.showModal();
      openBtn.setAttribute("aria-expanded", "true");
    });
    sheet.addEventListener("close", () => openBtn.setAttribute("aria-expanded", "false"));
    for (const c of sheet.querySelectorAll<HTMLElement>("[data-mobile-close]")) c.addEventListener("click", () => sheet.close());
    sheet.addEventListener("click", (e) => {
      if (e.target === sheet) sheet.close();
      if ((e.target as HTMLElement).closest("a")) sheet.close();
    });
  }
}
