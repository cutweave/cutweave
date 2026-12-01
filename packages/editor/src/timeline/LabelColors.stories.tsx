// SPDX-License-Identifier: GPL-3.0-or-later
// Colour labels (issue #222): the swatch picker of a marker's Edit… dialog, one swatch per
// `label-*` token (`labelColors.ts`). The project stores the token's value, so the stored colour
// picks its swatch again when the dialog opens. Clips take the same colours from their menu's
// Color label ▸.
import {
  EditorStory,
  type SequenceSpec,
  sec,
  showProject,
  storyProject,
} from "../stories/EditorStory.tsx";
import { type LabelColor, labelColorValue } from "./labelColors.ts";
import { MarkerDialog } from "./MarkerDialog.tsx";

export default {
  title: "Editor/Labels",
};

/** A sequence with one marker labelled `color`; a range `seconds` long, or a point. */
function withMarker(color: LabelColor, label: string, seconds: number | null) {
  const marker = {
    id: "mrk_one",
    t: sec(4),
    duration: seconds === null ? null : sec(seconds),
    label,
    // The token's value in this document, as the dialog writes it.
    color: labelColorValue(color) ?? "",
    kind: "user",
  };
  const sequence: SequenceSpec = {
    id: "seq_main",
    name: "Launch teaser",
    tracks: [],
    with: { markers: { mrk_one: marker } },
  };
  return storyProject([], [sequence]);
}

/** Edit… on the marker's pin: its name, its colour among the swatches, its length. */
const edit = (color: LabelColor, label: string, seconds: number | null) => ({
  render: () => (
    <EditorStory seed={() => showProject(withMarker(color, label, seconds))}>
      <MarkerDialog marker="mrk_one" />
    </EditorStory>
  ),
});

/** A range marker labelled teal: the teal swatch is checked and the length is filled in. */
export const RangeMarker = edit("teal", "Fix the jump cut", 2.5);

/** A point marker labelled red: the red swatch is checked and the length is empty. */
export const PointMarker = edit("red", "Chapter 2", null);
