// SPDX-License-Identifier: GPL-3.0-or-later
// The breadcrumb above the timeline while a compound clip is open (WP-2B.05): "Outer › Compound".
// A click on an earlier segment goes back up to that sequence, and so does Esc in the timeline
// (`useTimelineHost`). It shows only when there is a way back: a sequence opened from its tab has
// no breadcrumb, and a trail the document no longer bears out (an undo took the compound clip
// away) shows nothing rather than a path the person never took.
//
// It renders only when the names on the path change, never on a drag update or a patch that
// leaves them alone (the same rule as the sequence tabs, issue #241).
import { MediaBreadcrumb } from "@cutweave/ui";
import { memo, useMemo } from "react";
import { useTranslation } from "react-i18next";
import { useDocStore } from "../state/docStore.ts";
import { selectActiveSequenceId } from "../state/selectors.ts";
import { useViewStore } from "../state/viewStore.ts";
import { leaveCompound } from "./actions.ts";
import { validTrail } from "./model.ts";

const FIELD = "\u0000";
const ROW = "\u0001";

/** Counts renders for the render-count test; nothing reads it in the app. */
export const breadcrumbRenders = { count: 0 };

export const CompoundBreadcrumb = memo(function CompoundBreadcrumb() {
  const { t } = useTranslation();
  const trail = useViewStore((s) => s.compoundTrail);
  // The path as one string (IDs and names, outermost first) so the selector's answer is stable.
  const key = useDocStore((s) => {
    const active = selectActiveSequenceId(s.project);
    const path = active === null ? [] : [...validTrail(s.project, trail, active), active];
    return path.length < 2
      ? ""
      : path.map((id) => `${id}${FIELD}${s.project?.sequences[id]?.name ?? ""}`).join(ROW);
  });
  breadcrumbRenders.count += 1;
  const segments = useMemo(
    () =>
      key === ""
        ? []
        : key.split(ROW).map((row) => {
            const at = row.indexOf(FIELD);
            return { id: row.slice(0, at), label: row.slice(at + 1) };
          }),
    [key],
  );
  if (segments.length === 0) return null;
  return (
    <div className="cw-compound-crumb" data-testid="compound-breadcrumb">
      <MediaBreadcrumb
        label={t("compoundClip.breadcrumb")}
        segments={segments}
        onNavigate={(id) => {
          const at = segments.findIndex((segment) => segment.id === id);
          if (at >= 0) leaveCompound(segments.length - 1 - at);
        }}
      />
    </div>
  );
});
