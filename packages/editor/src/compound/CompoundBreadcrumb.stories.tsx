// SPDX-License-Identifier: GPL-3.0-or-later
// The breadcrumb above the timeline while a compound clip is open (WP-2B.05): the way in, from the
// sequence the person started in to the one they are editing. Each earlier segment goes back up.
import type { SequenceId } from "@cutweave/protocol";
import { viewStore } from "../state/viewStore.ts";
import { EditorStory, showProject, storyProject } from "../stories/EditorStory.tsx";
import { CompoundBreadcrumb } from "./CompoundBreadcrumb.tsx";

export default {
  title: "Editor/Compound breadcrumb",
};

/**
 * Launch teaser holds a compound clip that plays Interview cut, which holds one that plays Lower
 * third: two levels of compound clips.
 */
const NESTED = storyProject(
  [
    { id: "med_interview", kind: "video", file: "interview_A.mov", seconds: 40 },
    { id: "med_cut", kind: "sequence_ref", sequence: "seq_cut" },
    { id: "med_third", kind: "sequence_ref", sequence: "seq_third" },
  ],
  [
    {
      id: "seq_main",
      name: "Launch teaser",
      tracks: [
        {
          id: "trk_main",
          kind: "video",
          name: "Video 1",
          clips: [{ id: "itm_cut", media: "med_cut", start: 0, duration: 6 }],
        },
      ],
    },
    {
      id: "seq_cut",
      name: "Interview cut",
      tracks: [
        {
          id: "trk_cut",
          kind: "video",
          name: "Video 1",
          clips: [
            { id: "itm_answer", media: "med_interview", start: 0, duration: 4 },
            { id: "itm_third", media: "med_third", start: 4, duration: 2 },
          ],
        },
      ],
    },
    {
      id: "seq_third",
      name: "Lower third",
      tracks: [
        {
          id: "trk_third",
          kind: "video",
          name: "Video 1",
          clips: [{ id: "itm_name", media: "med_interview", start: 0, duration: 2 }],
        },
      ],
    },
  ],
);

/** Shows `sequence`, reached through the compound clips of `trail` (outermost first). */
const opened = (sequence: string, trail: readonly string[]) => ({
  render: () => (
    <EditorStory
      seed={() => {
        showProject(NESTED, sequence);
        viewStore.setState({ compoundTrail: trail.map((id) => id as SequenceId) });
      }}
      size={{ width: "var(--layer-width-lg)" }}
    >
      <div className="cw-timeline">
        <CompoundBreadcrumb />
      </div>
    </EditorStory>
  ),
});

/** Two levels in: Launch teaser › Interview cut › Lower third. */
export const TwoLevelsDeep = opened("seq_third", ["seq_main", "seq_cut"]);

/** One level in: Launch teaser › Interview cut. */
export const OneLevelDeep = opened("seq_cut", ["seq_main"]);
