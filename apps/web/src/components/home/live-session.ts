/**
 * Controller for "The Live Session" (LiveSession.astro + SessionWindow.astro).
 *
 * Scroll is the playhead: the chapter crossing the reading line sets
 * `data-ch` on the window, and CSS shows that state's final frame. When motion
 * is allowed, a short choreography then plays the way into it (text developing
 * from noise, typing, the REC timer). Leaving a chapter aborts its
 * choreography and snaps everything to its final frame, so fast scrolling
 * never leaves half-built states.
 *
 * Also here: rail progress, the dock fallback for browsers without CSS
 * scroll-driven animations, and a gentle pointer parallax on the window.
 */
import { develop, typeInto, type Clock } from "../../scripts/demo-runtime";

type Id = "record" | "rewind" | "ask" | "find" | "dictate" | "ai" | "sync";
const LIVE: Id[] = ["record", "rewind"];

/** A cancellable clock: once aborted, pending waits never resolve. */
class Run implements Clock {
  aborted = false;
  private timers = new Set<number>();
  sleep(ms: number) {
    return new Promise<void>((resolve) => {
      const id = window.setTimeout(() => {
        this.timers.delete(id);
        if (!this.aborted) resolve();
      }, ms);
      this.timers.add(id);
    });
  }
  frames(ms: number, cb: (t: number) => void) {
    return new Promise<void>((resolve) => {
      const start = performance.now();
      const step = (now: number) => {
        if (this.aborted) return;
        const t = Math.min(1, (now - start) / Math.max(1, ms));
        cb(t);
        if (t < 1) requestAnimationFrame(step);
        else resolve();
      };
      requestAnimationFrame(step);
    });
  }
  abort() {
    this.aborted = true;
    for (const id of this.timers) clearTimeout(id);
    this.timers.clear();
  }
}

const fmt = (s: number) => `${Math.floor(s / 60)}:${String(Math.floor(s % 60)).padStart(2, "0")}`;
const ease = (t: number) => 1 - Math.pow(1 - t, 3);

export function initLiveSession(root: HTMLElement) {
  const sw = root.querySelector<HTMLElement>("[data-sw]");
  const stage = root.querySelector<HTMLElement>("[data-stage]");
  if (!sw || !stage) return;
  const chapters = [...root.querySelectorAll<HTMLElement>("[data-chapter]")];
  const railLinks = new Map([...root.querySelectorAll<HTMLAnchorElement>("[data-rail-link]")].map((a) => [a.dataset.railLink!, a]));
  const reduce = window.matchMedia("(prefers-reduced-motion: reduce)");
  const compact = window.matchMedia("(width < 64rem)");
  const $ = <T extends HTMLElement = HTMLElement>(sel: string) => sw.querySelector<T>(sel)!;
  const $$ = <T extends HTMLElement = HTMLElement>(sel: string) => [...sw.querySelectorAll<T>(sel)];

  // Final texts, restored whenever a choreography is cut short.
  const texts = new Map($$("[data-dv]").map((el) => [el, el.textContent ?? ""]));
  const query = $("[data-query]");
  const queryText = query.textContent ?? "";
  const recTime = $("[data-rec-time]");
  const trIn = $("[data-tr-in]");
  const buf = $("[data-buf]");
  const packet = $("[data-packet]");
  const track = $("[data-track]");

  let current = (sw.dataset.ch as Id) || "record";
  let run: Run | null = null;
  let inView = true;

  const motion = () => !reduce.matches;
  if (motion()) sw.dataset.anim = "";

  /* ---------- Final frames ---------- */
  const finalize = () => {
    for (const [el, t] of texts) el.textContent = t;
    query.textContent = queryText;
    for (const el of $$(".is-pending")) el.classList.remove("is-pending");
    for (const el of $$(".is-off")) el.classList.remove("is-off");
    for (const el of $$(".is-in")) el.classList.remove("is-in");
    for (const el of $$(".is-fresh")) el.classList.remove("is-fresh");
    for (const el of $$(".is-dim")) el.classList.remove("is-dim");
    buf.style.removeProperty("--head");
    track.style.removeProperty("--x");
    packet.style.removeProperty("opacity");
    const models = $$("[data-model-opt]");
    for (const o of models) {
      o.classList.toggle("is-hover", o === models.at(-1));
      o.classList.toggle("is-sel", o === models.at(-1));
    }
    for (const o of $$("[data-rw-opt]")) o.classList.toggle("is-hover", o === $$("[data-rw-opt]")[0]);
    recTime.textContent = current === "rewind" ? "4:12" : "2:14";
  };

  /**
   * Live: keep the transcript top-anchored until it outgrows the pane, then
   * hold its newest line at the bottom. Done: scroll so the cited 5:17 line
   * sits in view.
   */
  const placeTranscript = () => {
    const box = trIn.parentElement!;
    if (!box.clientHeight) return;
    if (LIVE.includes(current)) {
      const over = Math.max(0, trIn.scrollHeight - box.clientHeight);
      trIn.style.setProperty("--tr-y", `${-over}px`);
      return;
    }
    const seg = sw.querySelector<HTMLElement>('.seg[data-t="5:17"]');
    if (!seg) return;
    const y = Math.max(0, seg.offsetTop - box.clientHeight * 0.34);
    trIn.style.setProperty("--tr-y", `${-y}px`);
  };

  /* ---------- Choreographies ---------- */
  const show = (el: Element) => {
    el.classList.remove("is-pending");
    el.classList.add("is-in");
  };
  const pend = (...els: Element[]) => els.forEach((e) => e.classList.add("is-pending"));

  const ticker = (r: Run, from: number) => {
    let s = from;
    void (async () => {
      for (;;) {
        recTime.textContent = fmt(s);
        await r.sleep(1000);
        s++;
      }
    })();
  };

  const choreo: Partial<Record<Id, (r: Run) => Promise<void>>> = {
    // 0:00 and 0:42 are already in when the page opens; 1:19 develops,
    // then 2:01 fills in below it.
    async record(r) {
      const segs = $$(".seg").slice(2, 4);
      pend(...segs);
      placeTranscript();
      const marks = [79, 121, 134];
      let s = 44;
      recTime.textContent = fmt(s);
      for (let i = 0; i < segs.length; i++) {
        const seg = segs[i]!;
        const to = marks[i + 1]!;
        await r.sleep(i === 0 ? 350 : 300);
        show(seg);
        const el = seg.querySelector<HTMLElement>("[data-dv]")!;
        const text = texts.get(el)!;
        const ms = 420 + text.length * 15;
        const from = s;
        void r.frames(ms, (t) => {
          s = from + (to - from) * t;
          recTime.textContent = fmt(s);
          placeTranscript();
        });
        await develop(el, text, r, ms);
        placeTranscript();
      }
      ticker(r, 134);
    },

    async rewind(r) {
      const btn = $("[data-rw-btn]");
      const menu = $("[data-rw-menu]");
      const opts = $$("[data-rw-opt]");
      const divider = $("[data-divider]");
      const early = $$(".seg").slice(0, 4);
      const tail = $$(".seg")[4]!;
      // The transcript never empties: it stays in place, dimmed, while the
      // prior audio is processed; then the rewound lines backfill at the top,
      // above the divider, one by one.
      btn.classList.add("is-off");
      pend(menu, divider);
      for (const seg of [...early, tail]) seg.classList.add("is-dim");
      opts.forEach((o) => o.classList.remove("is-hover"));
      buf.style.setProperty("--head", "100%");
      ticker(r, 237);
      await r.sleep(300);
      btn.classList.remove("is-off");
      await r.sleep(160);
      show(menu);
      await r.sleep(300);
      opts[0]!.classList.add("is-hover");
      await r.sleep(400);
      // Playhead scrubs back to the start of the buffer.
      await r.frames(700, (t) => buf.style.setProperty("--head", `${(1 - ease(t)) * 100}%`));
      show(divider);
      tail.classList.remove("is-dim");
      requestAnimationFrame(placeTranscript);
      for (const seg of early) {
        await r.sleep(120);
        seg.classList.remove("is-dim");
        const el = seg.querySelector<HTMLElement>("[data-dv]")!;
        await develop(el, texts.get(el)!, r, 260 + texts.get(el)!.length * 5);
      }
    },

    async ask(r) {
      const q = $("[data-ask-q]");
      const tools = $$("[data-ask-tool]");
      const answers = $$("[data-ask-a]");
      const items = $$("[data-ask-item]");
      const lines = $$("[data-note-line]");
      const cited = $('.seg[data-t="5:17"]');
      const cites = answers.flatMap((a) => [...a.querySelectorAll<HTMLElement>(".cite")]);
      cited.classList.add("is-off");
      pend(q, ...tools, ...answers, ...items, ...lines, ...cites);
      await r.sleep(250);
      show(q);
      for (const t of tools) {
        await r.sleep(380);
        show(t);
      }
      for (const a of answers) {
        await r.sleep(200);
        show(a);
        const el = a.querySelector<HTMLElement>("[data-dv]")!;
        await develop(el, texts.get(el)!, r, 260 + texts.get(el)!.length * 7);
        for (const c of a.querySelectorAll(".cite")) show(c);
      }
      cited.classList.remove("is-off");
      for (const it of items) {
        await r.sleep(130);
        show(it);
      }
      await r.sleep(200);
      for (const l of lines) {
        await r.sleep(90);
        show(l);
      }
    },

    async find(r) {
      const groups = $$("[data-pal-group]");
      pend(...groups);
      query.textContent = "";
      await r.sleep(380);
      await typeInto(query, queryText, r, 16);
      for (const g of groups) {
        await r.sleep(90);
        show(g);
      }
    },

    async dictate(r) {
      const keys = $("[data-keys]");
      const bubble = $("[data-dbub]");
      const raw = $("[data-raw]");
      const text = $("[data-compose-text]");
      keys.classList.add("is-off");
      pend(bubble, text);
      await r.sleep(500);
      keys.classList.remove("is-off");
      await r.sleep(180);
      bubble.classList.remove("is-pending");
      await develop(raw, texts.get(raw)!, r, 2300);
      await r.sleep(350);
      keys.classList.add("is-off");
      await r.sleep(380);
      text.classList.remove("is-pending");
      text.classList.add("is-fresh");
      await r.sleep(60);
      text.classList.remove("is-fresh");
    },

    async ai(r) {
      const menu = $("[data-model-menu]");
      const opts = $$("[data-model-opt]");
      const pillLocal = $('[data-model-pill] [data-show="ai sync"]');
      const pillDefault = $('[data-model-pill] [data-show~="ask"]');
      pend(menu);
      opts.forEach((o) => o.classList.remove("is-hover"));
      opts.at(-1)!.classList.remove("is-sel");
      opts[0]!.classList.add("is-sel");
      pillLocal.classList.add("is-pending");
      // The "Default" label is hidden in this state by CSS; show it for the run.
      pillDefault.style.display = "inline";
      try {
        await r.sleep(450);
        show(menu);
        for (const o of opts) {
          await r.sleep(380);
          opts.forEach((x) => x.classList.toggle("is-hover", x === o));
        }
        await r.sleep(320);
        opts[0]!.classList.remove("is-sel");
        opts.at(-1)!.classList.add("is-sel");
        pillLocal.classList.remove("is-pending");
        pillDefault.style.removeProperty("display");
      } finally {
        if (r.aborted) pillDefault.style.removeProperty("display");
      }
    },

    async sync(r) {
      const [mac, pc] = [0, 1].map((d) => $(`[data-sync-todo="${d}"]`));
      mac!.classList.add("is-off");
      pc!.classList.add("is-off");
      packet.style.opacity = "0";
      track.style.setProperty("--x", "0");
      await r.sleep(600);
      mac!.classList.remove("is-off");
      await r.sleep(450);
      packet.style.opacity = "1";
      await r.frames(1700, (t) => track.style.setProperty("--x", String(ease(t))));
      packet.style.opacity = "0";
      await r.sleep(150);
      pc!.classList.remove("is-off");
      await r.sleep(500);
      track.style.setProperty("--x", "0.5");
      packet.style.opacity = "1";
    },
  };

  const setState = (id: Id, force = false) => {
    if (id === current && !force) return;
    run?.abort();
    run = null;
    // The model pill keeps its "Default" override only during the ai run.
    sw.querySelectorAll<HTMLElement>("[data-model-pill] [data-show]").forEach((e) => e.style.removeProperty("display"));
    current = id;
    sw.dataset.ch = id;
    sw.dataset.phase = LIVE.includes(id) ? "live" : "done";
    finalize();
    for (const [k, a] of railLinks) {
      if (k === id) a.setAttribute("aria-current", "step");
      else a.removeAttribute("aria-current");
    }
    requestAnimationFrame(placeTranscript);
    if (motion() && inView && choreo[id]) {
      const r = new Run();
      run = r;
      void choreo[id]!(r);
    }
  };

  /* ---------- Scroll: active chapter, rail progress, dock fallback ---------- */
  // Without CSS scroll timelines the dock (full width under the headline to
  // the right column) is driven by --dock-p, 0 at the top to 1 docked.
  const cssDock = CSS.supports("animation-timeline: scroll()");

  let raf = 0;
  const update = () => {
    raf = 0;
    const vh = window.innerHeight;
    const line = vh * (compact.matches ? 0.72 : 0.5);
    let active: Id = chapters[0]!.dataset.chapter as Id;
    for (const ch of chapters) {
      const r = ch.getBoundingClientRect();
      if (r.top <= line) active = ch.dataset.chapter as Id;
      const p = Math.max(0, Math.min(1, (line - r.top) / Math.max(1, r.height)));
      railLinks.get(ch.dataset.chapter!)?.style.setProperty("--p", p.toFixed(3));
    }
    setState(active);
    if (!cssDock) {
      const p = Math.min(1, window.scrollY / (vh * 0.48));
      stage.style.setProperty("--dock-p", p.toFixed(4));
    }
  };
  const schedule = () => {
    if (!raf) raf = requestAnimationFrame(update);
  };
  window.addEventListener("scroll", schedule, { passive: true });
  window.addEventListener("resize", () => {
    placeTranscript();
    schedule();
  });

  /* ---------- Visibility: pause loops and choreography off-screen ---------- */
  new IntersectionObserver((entries) => {
    inView = entries.some((e) => e.isIntersecting);
    if (inView && !document.hidden) sw.dataset.playing = "";
    else delete sw.dataset.playing;
  }).observe(root);
  document.addEventListener("visibilitychange", () => {
    if (document.hidden) delete sw.dataset.playing;
    else if (inView) sw.dataset.playing = "";
  });

  reduce.addEventListener("change", () => {
    if (reduce.matches) delete sw.dataset.anim;
    else sw.dataset.anim = "";
    setState(current, true);
  });

  /* ---------- Pointer parallax (fine pointers only) ---------- */
  const fine = window.matchMedia("(pointer: fine)");
  if (fine.matches) {
    let tx = 0,
      ty = 0,
      x = 0,
      y = 0,
      praf = 0;
    const loop = () => {
      x += (tx - x) * 0.08;
      y += (ty - y) * 0.08;
      sw.style.setProperty("--mx", x.toFixed(3));
      sw.style.setProperty("--my", y.toFixed(3));
      praf = Math.abs(tx - x) + Math.abs(ty - y) > 0.002 ? requestAnimationFrame(loop) : 0;
    };
    window.addEventListener(
      "pointermove",
      (e) => {
        if (!motion() || compact.matches || !inView) return;
        tx = (e.clientX / window.innerWidth) * 2 - 1;
        ty = (e.clientY / window.innerHeight) * 2 - 1;
        if (!praf) praf = requestAnimationFrame(loop);
      },
      { passive: true },
    );
  }

  // First paint: the record frame is already in the HTML; play its way in.
  setState(current, true);
  schedule();
}
