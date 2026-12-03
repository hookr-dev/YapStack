---
version: 1
slug: "src-pages-index-astro"
primary_target: "src/pages/index.astro"
related_targets: []
---

# Homepage (yapstack.app/)

Scope: the homepage of the marketing site. Mode: Persuade. Feature, platform, compare and resource pages are Read-leaning pages in the same world and inherit it.

Audience: privacy-first professionals in many calls; secondary: dictation users, developers. Action: Download (macOS .dmg / Windows -setup.exe) from GitHub Releases. Proof: real screenshots (docs/screenshots), animated SVG/HTML recreations of real app surfaces with labeled fictional demo content (Q3 Roadmap Planning Sync), the "what leaves your machine" facts, AGPL source. Constraints: honest alpha label, no invented testimonials/stats, prefers-reduced-motion path, content visible without JS.

## Direction contract

THESIS: Scroll is the playhead. One fictional meeting records, transcribes, rewinds, gets asked, searched, and dictated into as the visitor reads. Refuses the split hero + three equal feature cards + logo strip.

OWN-WORLD: The desktop app's dark theme: warm charcoal ground (oklch .16 .003 60), card oklch .20, hairline warm borders, foreground oklch .96, one amber (oklch .78 .14 65) lit only where the product acts: live audio, REC, citations, the primary action. A faint 48px technical grid that brightens near the cursor. App chrome rendered faithfully: traffic lights, sidebar folders, Mic "You" right bubbles vs System "Other" left bubbles, ⏱ citation chips, ⌘K palette. Light theme mirrors the app's warm-neutral light tokens.

STORY: In seconds: this records my calls on my own machine with no bot, and I can download it free. Then, chapter by chapter, Record → Rewind → Ask (cited) → Find → Dictate → Models → Sync, each linking to its feature page. Models (amended 2026-11-06) shows the chat model pill switching from Default to a local model; it carries the owner's bring-your-own-AI product truth (PRODUCT.md Positioning: "any AI provider or a fully local model (or none)"; Product Principle 3, "Optional means optional"). After the pinned sequence ends with the Sync chapter, the page runs: real-app screenshots, the privacy ledger ("what leaves your machine"), open source, the full feature index, FAQ, and the final Download. The feature index and screenshots are there because the owner requires every feature to be discoverable from the homepage (owner requirement, recorded at the 2026-11-06 finish review); the page still closes on privacy facts and Download.

FIRST VIEWPORT: Top ~32%: compact nav; centred headline (display face, ~5.5rem max) with one supporting line, Download for macOS (amber) + Windows + "free · open source · alpha". Below, a full-width app window bleeding off the bottom edge: sidebar, transcript streaming bubbles beside a live amber waveform and a REC timer, notes pane forming. A slim chapter rail at the left edge shows Record active.

FORM: Grounded structure 1 of 7 ("The Live Session"), dealt at position 1 of 5,1,6. seed:678a0fb9f2ad0c1d. Signature interaction: the pinned session window advances state with scroll (scroll-driven, with IntersectionObserver fallback); text "develops" from noise as it is transcribed (kept from Darkroom Safelight); mouse-reactive grid and gentle parallax depth on the window.

FINISH: unreviewed and undocumented is unfinished; this build ends with the finish review, the verdict, DESIGN.md, and every shipping raster carrying its provenance

Unresolved: final hero headline wording (from copy workflow).
