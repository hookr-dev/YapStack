/**
 * Per-page Open Graph images (1200x630), rendered at build time with satori
 * (layout -> SVG) and sharp (SVG -> PNG). Branded: the YapStack mark and
 * wordmark over the site's 48px grid, the page heading, and a footer line.
 */
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { resolve } from "node:path";
import satori from "satori";
import sharp from "sharp";

/** OG image path for a page path: "/features/rewind/" -> "features/rewind", "/" -> "home". */
export const ogSlug = (path: string) => path.replace(/^\/|\/$/g, "") || "home";

const require = createRequire(import.meta.url);
const font = (pkg: string, file: string) => readFileSync(require.resolve(`${pkg}/files/${file}`));

let fonts: { name: string; data: Buffer; weight: 400 | 500 | 600 | 700; style: "normal" }[] | undefined;
const loadFonts = () =>
  (fonts ??= [
    { name: "Geist", data: font("@fontsource/geist", "geist-latin-400-normal.woff"), weight: 400, style: "normal" },
    { name: "Geist", data: font("@fontsource/geist", "geist-latin-500-normal.woff"), weight: 500, style: "normal" },
    { name: "Bricolage", data: font("@fontsource/bricolage-grotesque", "bricolage-grotesque-latin-600-normal.woff"), weight: 600, style: "normal" },
  ]);

const BG = "#141211";
const FG = "#f4f2f0";
const MUTED = "#a29e9a";
const AMBER = "#f0a64a";
const LINE = "rgba(244,242,240,0.06)";

/** The mark's path, read from the brand asset (a copy of apps/desktop/src/assets/icon.svg). */
const MARK = (() => {
  const svg = readFileSync(resolve(process.cwd(), "src/assets/brand/logo.svg"), "utf8");
  return svg.match(/<path[^>]*\sd="([^"]+)"/)?.[1] ?? "";
})();
type Node = { type: string; props: Record<string, unknown> & { children?: unknown } };
const h = (type: string, style: Record<string, unknown>, children?: unknown, extra: Record<string, unknown> = {}): Node => ({
  type,
  props: { style, children, ...extra },
});

export interface OgInput extends Record<string, unknown> {
  heading: string;
  /** Short line under the heading (summary or lede). */
  sub?: string;
  /** Section label, e.g. "Features". Shown next to the wordmark. */
  section?: string;
}

export async function renderOgSvg({ heading, sub, section }: OgInput): Promise<string> {
  const size = heading.length > 60 ? 54 : heading.length > 36 ? 62 : 74;
  const tree = h(
    "div",
    {
      width: 1200,
      height: 630,
      display: "flex",
      flexDirection: "column",
      justifyContent: "space-between",
      padding: "64px 72px",
      boxSizing: "border-box",
      background: BG,
      backgroundImage: `linear-gradient(${LINE} 1px, transparent 1px), linear-gradient(90deg, ${LINE} 1px, transparent 1px)`,
      backgroundSize: "48px 48px",
      fontFamily: "Geist",
      color: FG,
    },
    [
      h("div", { display: "flex", alignItems: "center", gap: 18 }, [
        { type: "svg", props: { viewBox: "26 20 128 175", width: 37, height: 50, children: [{ type: "path", props: { d: MARK, fill: FG } }] } },
        h("div", { fontFamily: "Bricolage", fontSize: 38, fontWeight: 600, letterSpacing: "-0.03em" }, "YapStack"),
        section ? h("div", { marginLeft: 10, fontSize: 24, color: MUTED }, `/ ${section}`) : null,
      ].filter(Boolean)),
      h("div", { display: "flex", flexDirection: "column", gap: 22 }, [
        h(
          "div",
          { fontFamily: "Bricolage", fontSize: size, fontWeight: 600, lineHeight: 1.04, letterSpacing: "-0.035em", maxWidth: 1000, textWrap: "balance" },
          heading,
        ),
        sub ? h("div", { fontSize: 28, lineHeight: 1.4, color: MUTED, maxWidth: 940, textWrap: "balance" }, sub) : null,
      ].filter(Boolean)),
      h("div", { display: "flex", alignItems: "center", justifyContent: "space-between", fontSize: 22, color: MUTED }, [
        h("div", { display: "flex", alignItems: "center", gap: 12 }, [
          h("div", { width: 12, height: 12, borderRadius: 6, background: AMBER }),
          h("div", { color: FG }, "yapstack.app"),
        ]),
        h("div", {}, "Free and open source · macOS and Windows"),
      ]),
    ],
  );
  return satori(tree as never, { width: 1200, height: 630, fonts: loadFonts() });
}

export async function renderOg(input: OgInput): Promise<Buffer> {
  const svg = await renderOgSvg(input);
  return sharp(Buffer.from(svg)).png({ compressionLevel: 9, palette: true, quality: 90 }).toBuffer();
}
