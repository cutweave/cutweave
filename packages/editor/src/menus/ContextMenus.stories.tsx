// SPDX-License-Identifier: GPL-3.0-or-later
// Context menus (WP-2H.12, WP-2H.13): built by the editor's menu host from the surface tables, the
// commands' labels and the live keymap, then drawn by the design system's `Menu` at the point of
// the right-click. A row that cannot run stays, dimmed, and says why (hover it, or read it as the
// row's description); a row with ▸ opens one nested list.
import { viewStore } from "../state/viewStore.ts";
import {
  connectEngine,
  EditorStory,
  sec,
  showProject,
  storyProject,
} from "../stories/EditorStory.tsx";
import { ContextMenuHost, type OpenRequest, openContextMenu } from "./host.tsx";

export default {
  title: "Editor/Menus",
};

const PROJECT = storyProject(
  [
    { id: "med_interview", kind: "video", file: "interview_A.mov", seconds: 40 },
    { id: "med_music", kind: "audio", file: "music_bed.wav", seconds: 90 },
  ],
  [
    {
      id: "seq_main",
      name: "Launch teaser",
      tracks: [
        {
          id: "trk_video",
          kind: "video",
          name: "Video 1",
          with: { magnetic: true },
          clips: [
            {
              id: "itm_video",
              media: "med_interview",
              start: 0.5,
              duration: 6,
              with: { linked_group: "grp_interview" },
            },
          ],
        },
        {
          id: "trk_dialogue",
          kind: "audio",
          name: "Dialogue",
          clips: [
            {
              id: "itm_dialogue",
              media: "med_interview",
              start: 0.5,
              duration: 6,
              with: { linked_group: "grp_interview" },
            },
          ],
        },
        {
          id: "trk_music",
          kind: "audio",
          name: "Music",
          clips: [{ id: "itm_music", media: "med_music", start: 0, duration: 9 }],
        },
      ],
    },
  ],
);

/** Where the right-click was, in the window. */
const POINT = { x: 320, y: 40 };

/** The project open with an engine connected and the playhead at 3 s, then the right-click. */
const rightClick = (request: Omit<OpenRequest, "point">) => ({
  render: () => (
    <EditorStory
      seed={() => {
        showProject(PROJECT);
        connectEngine();
        viewStore.setState({ playhead: sec(3) });
        openContextMenu({ ...request, point: POINT });
      }}
    >
      <ContextMenuHost />
    </EditorStory>
  ),
});

/**
 * A right-click on a video clip (it and its sound are selected): Split at the playhead and the
 * edits with their shortcuts, Speed ▸ and Color label ▸, and rows that cannot run here dimmed
 * with their reason (Paste attributes with nothing copied, Link on a clip already linked).
 */
export const Clip = rightClick({ surface: "timeline.clip", target: { ids: ["itm_video"] } });

/**
 * A right-click on the bottom track's header: its switches as checks, Track height ▸ with the
 * three sizes, and Move down and Main track dimmed with their reasons (it is the bottom track,
 * and the main track holds video).
 */
export const Track = rightClick({ surface: "timeline.track", target: { ids: ["trk_music"] } });
