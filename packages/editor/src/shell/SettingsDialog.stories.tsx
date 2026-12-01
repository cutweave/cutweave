// SPDX-License-Identifier: GPL-3.0-or-later
// File > Settings… (WP-1M.11): the search over a list of pages, one page of rows at a time, opened
// on a page as a deep link does. The pages are the registered ones, on the preferences' defaults.
import { settingsStore } from "../settings/settingsStore.ts";
import { EditorStory } from "../stories/EditorStory.tsx";
import { SettingsDialog } from "./SettingsDialog.tsx";

export default {
  title: "Editor/Settings",
};

/** The dialog open on the page `id`. */
const openOn = (id: string) => ({
  render: () => (
    <EditorStory seed={() => settingsStore.getState().openAt({ page: id })}>
      <SettingsDialog />
    </EditorStory>
  ),
});

/** Appearance: theme, interface scale, density and reduce motion, each a segmented choice. */
export const Appearance = openOn("appearance");

/** Timeline: snapping and its targets, follow the playhead, the main track, thumbnails. */
export const Timeline = openOn("timeline");

/** Playback: rows the engine applies, so with no engine connected they are off and say why. */
export const Playback = openOn("playback");
