import { useRef, useState } from "react";
import { ChevronDown, ChevronUp, SquareArrowOutUpRight } from "lucide-react";
import type { InsightStateEvent } from "@/lib/events";
import { cn } from "@/lib/utils";
import {
  HudIconButton,
  InsightContent,
  InsightHeader,
  InsightPicker,
  type InsightActions,
} from "@/components/insight/InsightParts";
import { press } from "@/components/insight/util";
import { DRAWER_BODY_MAX } from "./model";

export interface DrawerActions extends InsightActions {
  collapse: () => void;
  tearOff: () => void;
}

/** How far the header is pulled away from the notch or taskbar before the
 *  drawer tears off into its own card. */
export const TEAR_DISTANCE = 24;

/**
 * Live insights hung under the wings: a header (the Insight, its age, tear
 * off and collapse) over the result. On a bottom pill the header sits next
 * to the wings below it, so the drawer reads the same way up. Pulling the
 * header away from the notch tears the drawer off.
 */
export function DrawerBody({
  insight,
  bottom,
  peek,
  actions,
}: {
  insight: InsightStateEvent;
  /** Hung above a taskbar rather than under a notch or menu bar. */
  bottom: boolean;
  /** Shown only while the pointer rests on a folded drawer. */
  peek: boolean;
  actions: DrawerActions;
}) {
  const [picking, setPicking] = useState(false);
  const pickerActions: InsightActions = {
    ...actions,
    pick: (id) => {
      setPicking(false);
      actions.pick(id);
    },
  };

  // A pull that tore the drawer off ends in a click on the header; swallow
  // that one click so it doesn't also act.
  const pull = useRef<number | null>(null);
  const tore = useRef(false);
  const onPointerDown = (e: React.PointerEvent) => {
    if ((e.target as Element).closest("button")) return;
    pull.current = e.clientY;
  };
  const onPointerMove = (e: React.PointerEvent) => {
    if (pull.current === null) return;
    const away = bottom ? pull.current - e.clientY : e.clientY - pull.current;
    if (away < TEAR_DISTANCE) return;
    pull.current = null;
    tore.current = true;
    actions.tearOff();
  };
  const endPull = () => {
    pull.current = null;
  };
  const onClickCapture = (e: React.MouseEvent) => {
    if (!tore.current) return;
    tore.current = false;
    e.stopPropagation();
  };

  const header = (
    <InsightHeader
      insight={insight}
      picking={picking}
      onTogglePicker={() => setPicking((p) => !p)}
      onPointerDown={onPointerDown}
      onPointerMove={onPointerMove}
      onPointerUp={endPull}
      onPointerCancel={endPull}
      onClickCapture={onClickCapture}
      className={cn("shrink-0 cursor-grab", bottom ? "border-b-[0.5px]" : "border-t-[0.5px]", "border-hud-edge")}
      tools={
        <>
          <HudIconButton title="Break away" aria-label="Break away" onClick={press(actions.tearOff)}>
            <SquareArrowOutUpRight aria-hidden />
          </HudIconButton>
          <HudIconButton title="Collapse" aria-label="Collapse" onClick={press(actions.collapse)}>
            {bottom ? <ChevronDown aria-hidden /> : <ChevronUp aria-hidden />}
          </HudIconButton>
        </>
      }
    />
  );
  return (
    <div
      data-drawer
      // A pinned drawer keeps its clicks; a peek lets them reach the surface,
      // where a click pins it open.
      onClick={peek ? undefined : (e) => e.stopPropagation()}
      style={{ maxHeight: DRAWER_BODY_MAX }}
      className={cn("flex min-h-0 flex-col px-4 font-normal", bottom ? "flex-col-reverse pt-2.5" : "pb-3.5")}
    >
      {header}
      <div
        className={cn(
          "hud-scroll min-h-0 flex-1 overflow-y-auto select-text",
          bottom ? "pb-2.5" : "pt-1.5",
        )}
      >
        {picking ? (
          <InsightPicker insight={insight} actions={pickerActions} />
        ) : (
          <InsightContent insight={insight} actions={actions} />
        )}
      </div>
    </div>
  );
}
