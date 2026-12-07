/**
 * Components available to every MDX body without an import (passed through
 * <Content components={mdxComponents} />). Keep this list in sync with
 * CONTENT_GUIDE.md.
 */
import Callout from "./Callout.astro";
import CompareTable from "./CompareTable.astro";
import Demo from "./Demo.astro";
import Download from "./Download.astro";
import FeatureLinks from "./FeatureLinks.astro";
import Kbd from "./Kbd.astro";
import Screenshot from "./Screenshot.astro";

export const mdxComponents = { Callout, CompareTable, Demo, Download, FeatureLinks, Kbd, Screenshot };
