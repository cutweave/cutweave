// SPDX-License-Identifier: GPL-3.0-or-later
// The words for the length mark of a compound clip (issue #303). The mark itself, a triangle in
// the warning colour, is drawn on the canvas; a status comes with a word, so this lays a small
// target over it, as "In use by" does for its badge (`InUseMarks.tsx`): a tooltip on hover and a
// name for assistive technology, focusable so the keyboard reaches it. The target sits where the
// renderer puts the mark (after the linked badge and the layers badge, in the label band); it
// is a little larger than the triangle and lets the pointer through everywhere else.
import { Tooltip } from "@cutweave/ui";
import { memo, type ReactElement, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { useDocStore } from "../state/docStore.ts";
import { selectTimelineItems } from "../state/selectors.ts";
import { useViewStore } from "../state/viewStore.ts";
import type { TimelineHost } from "./host.ts";

/** Which compound clips of the shown sequence differ in length, as one stable string. */
const marksKey = (project: Parameters<typeof selectTimelineItems>[0]): string =>
  selectTimelineItems(project)
    .filter((i) => i.innerLength !== undefined)
    .map((i) => `${i.id}:${i.innerLength}:${i.linkedGroup === undefined ? "" : "l"}`)
    .join(",");

export const LengthMarks = memo(function LengthMarks({
  controller,
}: {
  readonly controller: TimelineHost;
}) {
  const key = useDocStore((s) => marksKey(s.project));
  if (key === "") return null;
  return <Marks controller={controller} marks={key.split(",")} />;
});

function Marks({
  controller,
  marks,
}: {
  readonly controller: TimelineHost;
  readonly marks: readonly string[];
}) {
  const { t } = useTranslation();
  // Follow the clips when the timeline scrolls, zooms or the document changes.
  useViewStore((s) => s.scroll);
  useViewStore((s) => s.zoom);
  useDocStore((s) => s.project);
  // The canvas lays its clips out in an effect of its own that runs before this one, so the first
  // render has no box for a new clip: render again once the effects have run.
  const [, again] = useState(0);
  const sig = marks.join();
  useEffect(() => again((n) => n + 1), [sig]);
  const out: ReactElement[] = [];
  for (const mark of marks) {
    const [item = "", length = "", linked = ""] = mark.split(":");
    const rect = controller.itemRect(item);
    if (rect === null) continue;
    const label = t(
      length === "shorter" ? "compoundClip.length.shorter" : "compoundClip.length.longer",
    );
    // The renderer's layout: the clip's padding, the linked badge when it has one, the layers
    // badge, then the mark, which is `space-2` wide; the target is as wide as the mark, so it takes the pointer from the clip only there.
    const linkedBadge =
      linked === "l"
        ? "(var(--space-1-5) + var(--space-2) + var(--space-0-5) + var(--space-1))"
        : "0px";
    out.push(
      <div
        key={item}
        className="cw-timeline__length"
        style={{
          left: `calc(${rect.x}px + var(--space-2) + ${linkedBadge} + var(--space-2) + var(--space-1) + var(--space-1))`,
          top: rect.y + 0,
        }}
      >
        <Tooltip label={label}>
          {/* biome-ignore lint/a11y/noNoninteractiveTabindex: focusable so the tooltip also reaches keyboard users */}
          <span className="cw-timeline__length-mark" role="img" aria-label={label} tabIndex={0} />
        </Tooltip>
      </div>,
    );
  }
  return <>{out}</>;
}
