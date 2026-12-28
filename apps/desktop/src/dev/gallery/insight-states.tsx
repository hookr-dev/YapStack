import { DrawerBody, type DrawerActions } from "@/components/ambient/drawer";
import { DRAWER_WIDTH } from "@/components/ambient/model";
import { InsightCard } from "@/components/insight/InsightCard";
import { INSIGHT_CARD_WIDTH } from "@/components/insight/dock";
import { markdownToBasicHtml } from "@/lib/ai";
import { EVENTS, emitEvent, type InsightStateEvent } from "@/lib/events";
import { EmitOnMount } from "./EmitOnMount";
import type { GalleryState } from "./states";

const RESULT = `The team is choosing a date for the beta and what has to be in it.

### Decided
- Beta opens on **March 4**, for the people already on the waiting list.
- Billing stays out. Everyone in the beta uses the free plan until it ends.

### Still open
- Who answers support mail during the first week.
- Whether the import tool is ready, or ships a week later.

### Next steps
1. Priya writes the invitation and sends it round by Friday.
2. Sam checks the import tool with two large files.`;

const base: InsightStateEvent = {
  insightName: "Key points",
  status: "idle",
  content: RESULT,
  html: markdownToBasicHtml(RESULT),
  generatedAt: new Date().toISOString(),
  error: null,
  currentInsightId: "points",
  slots: [
    { id: "points", name: "Key points" },
    { id: "questions", name: "Questions to ask" },
  ],
  hideText: false,
};
const empty = { content: null, html: null, generatedAt: null };
const none = () => {};
const actions: DrawerActions = { pick: none, off: none, openAISettings: none, collapse: none, tearOff: none };

const drawer = (id: string, label: string, over: Partial<InsightStateEvent> = {}): GalleryState => ({
  id,
  label,
  width: DRAWER_WIDTH,
  height: 300,
  render: () => (
    <div className="rounded-b-2xl bg-notch text-hud-foreground">
      <DrawerBody insight={{ ...base, ...over }} bottom={false} peek={false} actions={actions} />
    </div>
  ),
});

export const INSIGHT_STATES: GalleryState[] = [
  drawer("insight-drawer", "Under the notch"),
  drawer("insight-drawer-waiting", "Waiting", empty),
  drawer("insight-drawer-error", "Couldn't update", {
    ...empty,
    status: "error",
    error: "The provider didn't answer.",
  }),
  drawer("insight-drawer-hidden", "Hide text on", { hideText: true }),
  {
    id: "insight-card",
    label: "Broken away",
    width: INSIGHT_CARD_WIDTH,
    height: 420,
    render: () => (
      <>
        <InsightCard />
        <EmitOnMount run={() => void emitEvent(EVENTS.INSIGHT_STATE, base)} />
      </>
    ),
  },
];
