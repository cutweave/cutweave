// SPDX-License-Identifier: GPL-3.0-or-later
// F78 A voiceover take a crash left behind (docs/user-flows.md; issue #380, ADR-0060): a saved
// project with a clip, then the record button, and while the take records the engine dies (fault
// injection, `killEngine`, as in F11). The supervisor restarts it and reopens the project, which
// finds the take in `generated/recordings/` that no asset refers to, repairs its header and says
// so: a warning notice with Import and Not now. The editor forgets the take that died with the
// engine, so its toolbar offers a new one, and says the recording stopped (#419). Not now leaves
// the file and nothing in the bin, and the next time the project opens the take is offered
// again; Import puts it in the media bin like any import, and once that is saved the project
// offers nothing more.
//
// Like F72 this needs the full engine (`realMedia: true`): recording is the audio subsystem's, so
// the flow skips without the corpus or an engine built with FFmpeg. No microphone is involved:
// the engine records from its silent input (`CUTWEAVE_AUDIO=null`), so the take is silence.

import { existsSync, readdirSync, readFileSync } from "node:fs";
import path from "node:path";
import type { Locator, Page } from "@playwright/test";
import { editorCall, expect, hasRealEngine, killEngine, test } from "../fixtures.ts";
import { copyCorpusClips, corpusDir } from "./export-helpers.ts";
import {
  createProject,
  dirtyDot,
  dropCard,
  editorCaughtUp,
  engineChip,
  launchFlowApp,
  mediaCards,
  movePlayhead,
  openRecent,
  pickFiles,
  profileDir,
  removeDir,
  shortcut,
  snapshot,
  timecode,
  toast,
  workspace,
} from "./helpers.ts";

const BOUND = { timeout: 30_000 };

/** The clip the take is recorded against: a corpus file, like F72's. */
const CLIP = "sintel_trailer_480p.mp4";

/** The notice's title for one take. */
const FOUND = "1 voiceover take from an interrupted recording was found";

const recordButton = (page: Page): Locator =>
  page.getByRole("button", { name: "Record a voiceover" });
const takeClock = (page: Page): Locator => page.getByRole("timer", { name: "Recorded so far" });
const offer = (page: Page): Locator => toast(page, FOUND);

/** How long the take is, as the toolbar's clock says (`m:ss`), in seconds. */
async function clockSeconds(page: Page): Promise<number> {
  const [m, ss] = ((await takeClock(page).textContent()) ?? "").split(":").map(Number);
  return (m ?? 0) * 60 + (ss ?? 0);
}

/** The project's recordings folder. */
const recordings = (projectFolder: string): string =>
  path.join(projectFolder, "generated", "recordings");

/** The `.wav` files in the project's `generated/recordings/`. */
function takeFiles(projectFolder: string): string[] {
  const dir = recordings(projectFolder);
  return existsSync(dir) ? readdirSync(dir).filter((f) => f.endsWith(".wav")) : [];
}

/** Whether a WAV's header declares every whole frame the file holds (what the repair does). */
function headerDescribesTheFile(file: string): boolean {
  const bytes = readFileSync(file);
  const frame = bytes.readUInt16LE(22) * 4;
  const declared = bytes.readUInt32LE(40);
  return declared > 0 && declared === Math.floor((bytes.length - 44) / frame) * frame;
}

interface Asset {
  id: string;
  name: string;
  path: string | null;
}

/** The media of the project, as the engine has them. */
async function media(page: Page): Promise<Asset[]> {
  return (await editorCall<{ media: Asset[] }>(page, "media.list", {})).media;
}

/** The assets that play a file in the project's recordings folder. */
async function takeAssets(page: Page): Promise<Asset[]> {
  const dir = path.join("generated", "recordings");
  return (await media(page)).filter((m) => (m.path ?? "").includes(dir));
}

test.describe("F78 a voiceover take a crash left behind", () => {
  test.skip(!hasRealEngine, "cutweave-engine-serve is not built");

  test("the restarted engine offers the take; Not now keeps it, Import brings it in", async () => {
    test.setTimeout(300_000);
    const info = test.info();
    const corpus = corpusDir();
    test.skip(corpus === null, "the corpus is not fetched (just corpus)");
    const work = workspace();
    const home = profileDir();
    const folder = path.join(work.dir, "Takes");
    try {
      const first = await launchFlowApp(work, home, { realMedia: true });
      try {
        const { app, page } = first;
        const caps = await editorCall<{ available?: boolean }>(page, "media.capabilities");
        test.skip(
          caps.available !== true,
          "this engine has no media backend; build it with --features cutweave-engine/ffmpeg",
        );

        // A saved project with a clip on the timeline, and the playhead at 2 s.
        await createProject(app, page, "Takes", work.dir);
        await pickFiles(app, copyCorpusClips(corpus ?? "", work.media, [CLIP]));
        await page.getByRole("button", { name: "Import", exact: true }).click();
        await expect(mediaCards(page)).toHaveCount(1);
        await dropCard(page, CLIP, "V1", 0);
        await editorCaughtUp(page);
        await shortcut(app, "Control+S");
        await expect(dirtyDot(page)).toBeHidden();
        await movePlayhead(page, 2);
        await expect(timecode(page)).toHaveText("00:00:02:00");

        // 1. Record a voiceover, past the count-in and for a couple of seconds.
        await recordButton(page).click();
        await expect.poll(async () => clockSeconds(page), BOUND).toBeGreaterThanOrEqual(2);
        expect(takeFiles(folder)).toHaveLength(1);
        await snapshot(page, info, "recording");

        // 2. The engine dies while the take records. It comes back with the project open.
        await killEngine(app);
        await expect(engineChip(page)).toHaveText("Reconnecting");
        await expect(engineChip(page)).toHaveText("Engine connected", BOUND);
        // #419: the take ended with the engine that recorded it. The toolbar offers a new take
        // again, and the person is told why the recording stopped.
        await expect(page.getByRole("button", { name: "Stop recording" })).toHaveCount(0);
        await expect(recordButton(page)).toBeEnabled();
        await expect(toast(page, "Recording stopped")).toContainText(
          "The engine restarted during the take.",
        );

        // 3. It found the take the crash left behind and says so, waiting for an answer.
        await expect(offer(page)).toBeVisible(BOUND);
        await expect(offer(page)).toContainText("of audio that is not in the project yet");
        const importTake = offer(page).getByRole("button", { name: "Import", exact: true });
        await expect(importTake).toBeVisible();
        await snapshot(page, info, "the take is offered");
        // The open repaired the take: its header describes all the audio in it.
        const [take] = takeFiles(folder);
        expect(headerDescribesTheFile(path.join(recordings(folder), take ?? ""))).toBe(true);
        expect(await takeAssets(page)).toHaveLength(0);

        // 4. Not now: the notice goes, the file stays and the bin is as it was.
        await offer(page).getByRole("button", { name: "Not now" }).click();
        await expect(offer(page)).toBeHidden();
        expect(takeFiles(folder)).toEqual([take]);
        await expect(mediaCards(page)).toHaveCount(1);
      } finally {
        await first.close();
      }

      // 5. Launched again and reopened: the take is offered again, and Import brings it in.
      const second = await launchFlowApp(work, home, { realMedia: true });
      try {
        const { app, page } = second;
        await openRecent(page, "Takes.cutweave");
        await expect(offer(page)).toBeVisible(BOUND);
        await offer(page).getByRole("button", { name: "Import", exact: true }).click();
        await expect(offer(page)).toBeHidden();
        await expect(mediaCards(page)).toHaveCount(2, BOUND);
        await expect.poll(async () => (await takeAssets(page)).length, BOUND).toBe(1);
        await shortcut(app, "Control+S");
        await expect(dirtyDot(page)).toBeHidden(BOUND);
        await snapshot(page, info, "the take is in the bin");
      } finally {
        await second.close();
      }

      // 6. Once more: the take is in the project now, so nothing is offered, and it is still
      // the one file the recording left.
      const third = await launchFlowApp(work, home, { realMedia: true });
      try {
        const { page } = third;
        await openRecent(page, "Takes.cutweave");
        await expect(mediaCards(page)).toHaveCount(2, BOUND);
        await editorCaughtUp(page);
        await expect(offer(page)).toHaveCount(0);
        expect(takeFiles(folder)).toHaveLength(1);
        await snapshot(page, info, "reopened");
      } finally {
        await third.close();
      }
    } finally {
      removeDir(work.dir);
      removeDir(home);
    }
  });
});
