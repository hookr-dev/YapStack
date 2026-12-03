/**
 * Subtle parallax: elements with data-parallax="0.06" drift on scroll by that
 * fraction of their distance from the viewport centre. Transform only, only
 * while in view, and off entirely under prefers-reduced-motion.
 * data-parallax-max caps the drift in px (default 80) for elements that sit
 * close to their neighbours.
 */
export function initParallax() {
  if (window.matchMedia("(prefers-reduced-motion: reduce)").matches) return;
  const els = [...document.querySelectorAll<HTMLElement>("[data-parallax]")];
  if (!els.length) return;
  const active = new Set<HTMLElement>();
  let raf = 0;
  const update = () => {
    raf = 0;
    const vh = window.innerHeight;
    for (const el of active) {
      const f = Number(el.dataset.parallax) || 0.06;
      const max = Number(el.dataset.parallaxMax) || 80;
      const r = el.getBoundingClientRect();
      const delta = r.top + r.height / 2 - vh / 2;
      const y = Math.max(-max, Math.min(max, -delta * f));
      el.style.transform = `translate3d(0, ${y.toFixed(1)}px, 0)`;
    }
  };
  const schedule = () => {
    if (!raf && active.size) raf = requestAnimationFrame(update);
  };
  const io = new IntersectionObserver((entries) => {
    for (const e of entries) {
      const el = e.target as HTMLElement;
      if (e.isIntersecting) active.add(el);
      else active.delete(el);
    }
    schedule();
  });
  for (const el of els) {
    el.style.willChange = "transform";
    io.observe(el);
  }
  window.addEventListener("scroll", schedule, { passive: true });
  window.addEventListener("resize", schedule);
}
