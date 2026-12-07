import type { MarkdownHeading } from "astro";
import type { AnyEntry } from "../lib/content";
import type { Crumb } from "../lib/page";

/** Props every template receives from src/pages/[...path].astro. */
export interface TemplateProps {
  entry: AnyEntry;
  trail: Crumb[];
  headings: MarkdownHeading[];
  /** The rendered MDX body (from astro:content render()). */
  Content: any;
}
