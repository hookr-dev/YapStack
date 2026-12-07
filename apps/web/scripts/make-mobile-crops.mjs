#!/usr/bin/env node
/**
 * Phone crops of the real app screenshots.
 *
 * The docs captures are full desktop windows (2088px wide, 1344px for
 * rewind). Squeezed into a ~345px phone column their text is about 3px
 * tall, so phones get a crop of the readable region instead: about 600 to
 * 950 source pixels wide (kept at native pixels, never upscaled), which puts
 * body text at roughly 8 to 12 CSS px.
 *
 * Source: repo-root docs/screenshots/{name}-{theme}.webp (the same files
 * copied to src/assets/screenshots). Output: src/assets/screenshots/
 * {name}-{theme}-mobile.webp, which <Screenshot> serves to
 * (max-width: 40rem) in both themes. Light and dark captures share their
 * geometry, so one box per screenshot serves both.
 *
 * Re-run after recapturing: node scripts/make-mobile-crops.mjs
 */
import sharp from "sharp";
import { fileURLToPath } from "node:url";
import path from "node:path";

const here = path.dirname(fileURLToPath(import.meta.url));
const src = path.resolve(here, "../../../docs/screenshots");
const out = path.resolve(here, "../src/assets/screenshots");

/** Crop boxes in source pixels, chosen by looking at each capture. */
const BOXES = {
  // Session title, player bar and the transcript column (bubbles whole).
  session: { left: 476, top: 140, width: 608, height: 860 },
  // The AI answer with its citation chips, plus the chat input and pills.
  "ai-chat": { left: 1100, top: 636, width: 890, height: 640 },
  // Dictation History title and its two most recent entries, lines whole.
  dictation: { left: 478, top: 140, width: 932, height: 400 },
  // The Rewind button, its dropdown, and the sessions list beside it.
  rewind: { left: 76, top: 128, width: 760, height: 610 },
  // The whole command palette: query, grouped hits and badges.
  search: { left: 566, top: 266, width: 956, height: 734 },
};

for (const [name, box] of Object.entries(BOXES)) {
  for (const theme of ["dark", "light"]) {
    const file = `${name}-${theme}`;
    const info = await sharp(path.join(src, `${file}.webp`))
      .extract(box)
      .webp({ quality: 88, effort: 6 })
      .toFile(path.join(out, `${file}-mobile.webp`));
    console.log(`${file}-mobile.webp ${info.width}x${info.height} ${(info.size / 1024).toFixed(0)} KB`);
  }
}
