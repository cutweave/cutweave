// SPDX-License-Identifier: GPL-3.0-or-later
// The offer of the voiceover takes a crash left behind (issue #380, ADR-0060): a warning notice
// at the top right of the preview, with Import and Not now, which waits to be answered. Without
// an engine here, Import sends nothing.
import type { OrphanedTake } from "@cutweave/protocol";
import { ToastProvider } from "@cutweave/ui";
import { useTranslation } from "react-i18next";
import { takesStore } from "../media/takes.ts";
import { EditorStory, sec } from "../stories/EditorStory.tsx";
import { TakesNotice } from "./TakesNotice.tsx";
import { TOAST_VIEWPORT_CLASS } from "./Toasts.tsx";

export default {
  title: "Editor/Voiceover takes",
};

const PROJECT = "/Users/sam/Videos/Launch teaser/Launch teaser.cutweave";

/** A take the engine lists, `seconds` long (`null`: it could not be read). */
function take(n: number, seconds: number | null): OrphanedTake {
  const name = `med_0193a1f2c4d87e10b6a5${String(n).padStart(12, "0")}.wav`;
  return {
    path: `/Users/sam/Videos/Launch teaser/generated/recordings/${name}`,
    path_rel: `generated/recordings/${name}`,
    duration: seconds === null ? null : sec(seconds),
    size: 44 + 4 * 48_000 * Math.round(seconds ?? 1),
  } as OrphanedTake;
}

function Notice() {
  const { t } = useTranslation();
  return (
    <ToastProvider label={t("app.notifications")} viewportClassName={TOAST_VIEWPORT_CLASS}>
      <TakesNotice />
    </ToastProvider>
  );
}

/** The notice for `takes`, offered in a project that just opened. */
const offering = (takes: OrphanedTake[]) => ({
  render: () => (
    <EditorStory
      seed={() => {
        takesStore.getState().clear();
        takesStore.getState().applyStatus({ path: PROJECT, orphaned_takes: takes });
      }}
    >
      <Notice />
    </EditorStory>
  ),
});

/** One take of 1:12, cut off when the engine stopped mid-recording. */
export const OneTake = offering([take(1, 72.4)]);

/** Two takes from two interrupted recordings: how many, and how long together. */
export const SeveralTakes = offering([take(1, 72.4), take(2, 18.1)]);
