/// <reference types="astro/client" />

declare namespace App {
  interface Locals {
    /** The content entry being rendered (set by [...path].astro for MDX components). */
    entry?: { collection: string; data: Record<string, unknown> };
    /**
     * Visuals the page hero already shows. <Screenshot>/<Demo> in the MDX
     * body with the same name render nothing, so a visual never appears twice.
     */
    claimed?: { screenshot?: string; demo?: string };
  }
}

interface ImportMetaEnv {
  /** "1" on preview deploys: adds noindex to every page. */
  readonly PUBLIC_NOINDEX?: string;
}
