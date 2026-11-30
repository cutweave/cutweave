// SPDX-License-Identifier: GPL-3.0-or-later
// F72 Record a voiceover (docs/user-flows.md; WP-2E.04, and the transport lock of issue #296):
// a saved project with a clip, the playhead at 2 s, then the record button like a person uses
// it — the 3-2-1 countdown, the level meter and the take clock while it records, the transport
// greyed out and Space doing nothing until it stops, Stop putting the take in the bin and its
// clip on an audio track as one undo step, Ctrl+Z and Ctrl+Y taking both back together, a
// second click during the count-in throwing that take away, and the WAV still in
// `generated/recordings/` after a save, a quit and a reopen.
//
// No microphone is involved: the engine records from its silent input (the flow launches with
// `CUTWEAVE_AUDIO=null`, which is `CUTWEAVE_AUDIO_INPUT=null` too), so the take is digital
// silence. What that cannot show is left out of the assertions: the meter is checked for being
// there and reading its floor, never for a level, and the `permission_denied` path of the row
// has no assertion here (it needs an operating system that refuses a real device).
//
// Recording is the audio subsystem's, so this needs the full engine (`realMedia: true`): the
// dev stub answers `audio.record_start` with "recording needs the audio subsystem". That means
// the corpus and an engine built with FFmpeg, as F13 and F14 do, and (issue #305) that the
// project is saved before the app is told to quit.

import { existsSync, readdirSync } from "node:fs";
import path from "node:path";
import type { Locator, Page } from "@playwright/test";
import { editorCall, expect, hasRealEngine, test } from "../fixtures.ts";
import { copyCorpusClips, corpusDir } from "./export-helpers.ts";
import {
  createProject,
  dirtyDot,
  dropCard,
  editorCaughtUp,
  FLICKS,
  launchFlowApp,
  mediaCards,
  movePlayhead,
  openRecent,
  pickFiles,
  profileDir,
  removeDir,
  rulerY,
  sec,
  sequence,
  shortcut,
  snapshot,
  timecode,
  timelineGeometry,
  toolbar,
  workspace,
  xAt,
} from "./helpers.ts";

const BOUND = { timeout: 30_000 };

/** The clip the take is recorded against: a corpus file, like F13's.  */
const CLIP = "sintel_trailer_480p.mp4";

/** The record button, by the name it has when idle or while a take runs. */
const recordButton = (page: Page, recording = false): Locator =>
  page.getByRole("button", { name: recording ? "Stop recording" : "Record a voiceover" });

const countdown = (page: Page): Locator => page.locator(".cw-record__countdown");
const levelMeter = (page: Page): Locator => page.getByRole("progressbar", { name: "Input level" });
const takeClock = (page: Page): Locator => page.getByRole("timer", { name: "Recorded so far" });

/** How long the take is, as the toolbar's clock says (`m:ss`), in seconds. */
async function clockSeconds(page: Page): Promise<number> {
  const [m, ss] = ((await takeClock(page).textContent()) ?? "").split(":").map(Number);
  return (m ?? 0) * 60 + (ss ?? 0);
}

/** The transport controls a take locks out, by the names the bar gives them. */
const LOCKED = ["Go to start", "Step back one frame", "Step forward one frame", "Go to end"];

/** The take's name in the bin: `Voiceover` and the timecode it starts at. */
const TAKE = "Voiceover 00:00:02:00";

interface Asset {
  id: string;
  name: string;
  path: string | null;
}

/** The media of the project, as the engine has them. */
async function media(page: Page): Promise<Asset[]> {
  const out = await editorCall<{ media: Asset[] }>(page, "media.list", {});
  return out.media;
}

/** The take's asset, or `undefined` while the project has none. */
const takeAsset = async (page: Page): Promise<Asset | undefined> =>
  (await media(page)).find((m) => m.name === TAKE);

/** Where the clips of `asset` are: the track's name and `[start, duration]` in seconds. */
async function clipsOf(
  page: Page,
  assetId: string | undefined,
): Promise<{ track: string; start: number; duration: number }[]> {
  if (assetId === undefined) return [];
  const seq = await sequence(page);
  return seq.tracks.flatMap((t) =>
    t.items
      .filter((i) => i.media === assetId)
      .map((i) => ({ track: t.name, start: i.start / FLICKS, duration: i.duration / FLICKS })),
  );
}

const undoButton = (page: Page): Locator => toolbar(page).getByRole("button", { name: /^Undo/ });

/** Presses `key` with nothing focused, so the window keymap sees it (as in F13). */
async function press(page: Page, key: string): Promise<void> {
  await page.evaluate(() => (document.activeElement as HTMLElement | null)?.blur());
  await page.keyboard.press(key);
}

/** The `.wav` files in the project's `generated/recordings/`. */
function takeFiles(projectFolder: string): string[] {
  const dir = path.join(projectFolder, "generated", "recordings");
  return existsSync(dir) ? readdirSync(dir).filter((f) => f.endsWith(".wav")) : [];
}

test.describe("F72 record a voiceover", () => {
  test.skip(!hasRealEngine, "cutweave-engine-serve is not built");

  test("the countdown, the meter, the locked transport, the take and its undo", async () => {
    test.setTimeout(300_000);
    const info = test.info();
    const corpus = corpusDir();
    test.skip(corpus === null, "the corpus is not fetched (just corpus)");
    const work = workspace();
    const home = profileDir();
    const folder = path.join(work.dir, "Voiceover");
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
        await createProject(app, page, "Voiceover", work.dir);
        await pickFiles(app, copyCorpusClips(corpus ?? "", work.media, [CLIP]));
        await page.getByRole("button", { name: "Import", exact: true }).click();
        await expect(mediaCards(page)).toHaveCount(1);
        await dropCard(page, CLIP, "V1", 0);
        await editorCaughtUp(page);
        await shortcut(app, "Control+S");
        await expect(dirtyDot(page)).toBeHidden();
        await movePlayhead(page, 2);
        await expect(timecode(page)).toHaveText("00:00:02:00");
        // The clip's own sound is linked on A1 already: the take goes on a track of its own
        // (`new_track`, which never cuts anything), so every check below is of the take's
        // asset and of the clips that play it.
        const tracksBefore = (await sequence(page)).tracks.map((t) => t.name);
        expect(await takeAsset(page)).toBeUndefined();

        // 1. Record a voiceover: the button counts 3, 2, 1.
        await expect(recordButton(page)).toBeEnabled();
        await recordButton(page).click();
        await expect(countdown(page)).toBeVisible(BOUND);
        const counted = new Set<string>();
        await expect
          .poll(
            async () => {
              const text = (
                await countdown(page)
                  .textContent({ timeout: 1_000 })
                  .catch(() => "")
              )?.trim();
              if (text !== undefined && text !== "") counted.add(text);
              return counted.size;
            },
            { timeout: 10_000, intervals: [100] },
          )
          .toBeGreaterThanOrEqual(2);
        await snapshot(page, info, "counting in");

        // 2. Then the level and how long the take is, and playback runs with it. The silent
        // input reads the meter's floor: that it is there and says so is what is checked.
        await expect(countdown(page)).toBeHidden(BOUND);
        await expect(levelMeter(page)).toBeVisible();
        await expect(levelMeter(page)).toHaveAttribute("aria-valuenow", "0");
        await expect(takeClock(page)).toHaveText(/^\d+:[0-5]\d$/);
        await expect(page.getByRole("button", { name: "Pause", exact: true })).toBeVisible(BOUND);
        const recorded = await clockSeconds(page);
        await expect.poll(async () => clockSeconds(page), BOUND).toBeGreaterThan(recorded);
        await snapshot(page, info, "recording");

        // 3. The transport is locked (issue #296): every control it refuses is greyed out, the
        // hover says why, and Space does not pause — the take and playback carry on.
        const playPause = page.getByRole("button", { name: "Pause", exact: true });
        await expect(playPause).toBeDisabled();
        for (const name of LOCKED) {
          await expect(page.getByRole("button", { name })).toBeDisabled();
        }
        await playPause.hover();
        await expect(
          page.getByText("Locked while a voiceover records. Stop the recording to move the"),
        ).toBeVisible(BOUND);
        const at = (await editorCall<{ playhead: number }>(page, "view.get")).playhead;
        await press(page, "Space");
        await press(page, "Home");
        const g = await timelineGeometry(page);
        await page.mouse.click(xAt(g, sec(4)), rulerY(g));
        // Space did not pause and Home did not go to 0: playback and the take carry on from
        // where they were. (That the engine refuses each of those commands with a reason of its
        // own is asserted in `audio_record_lock.rs`; here it is the person's view of it.)
        await expect(playPause).toBeVisible();
        const stillRecording = await clockSeconds(page);
        await expect.poll(async () => clockSeconds(page), BOUND).toBeGreaterThan(stillRecording);
        await expect
          .poll(
            async () => (await editorCall<{ playhead: number }>(page, "view.get")).playhead,
            BOUND,
          )
          .toBeGreaterThan(at);
        await expect(recordButton(page, true)).toBeEnabled();

        // 4. Stop: the take is in the bin, named for where it starts, and its clip is on a new
        // audio track at 2 s — one undo step.
        await recordButton(page, true).click();
        await expect(levelMeter(page)).toBeHidden(BOUND);
        await expect.poll(async () => (await takeAsset(page))?.name, BOUND).toBe(TAKE);
        const take = await takeAsset(page);
        expect(take?.path ?? "").toContain(path.join("generated", "recordings"));
        const placed = await clipsOf(page, take?.id);
        expect(placed).toHaveLength(1);
        expect(placed[0]?.start ?? 0).toBeCloseTo(2, 1);
        expect(placed[0]?.duration ?? 0).toBeGreaterThan(0);
        expect(tracksBefore).not.toContain(placed[0]?.track);
        await expect(undoButton(page)).toHaveAccessibleName("Undo Record voiceover");
        await expect(page.getByRole("option", { name: new RegExp(TAKE) })).toBeVisible();
        await snapshot(page, info, "the take is placed");

        // The transport is the person's again: the controls answer and Space pauses.
        await expect(page.getByRole("button", { name: /^(Play|Pause)$/ })).toBeEnabled();
        for (const name of LOCKED) {
          await expect(page.getByRole("button", { name })).toBeEnabled();
        }
        await press(page, "Space");
        await expect(page.getByRole("button", { name: "Play", exact: true })).toBeVisible(BOUND);

        // 5. One Ctrl+Z takes the asset and the clip back together; Ctrl+Y brings them back.
        await shortcut(app, "Control+Z");
        await expect.poll(async () => await takeAsset(page), BOUND).toBeUndefined();
        expect(await clipsOf(page, take?.id)).toHaveLength(0);
        await shortcut(app, "Control+Y");
        await expect.poll(async () => (await takeAsset(page))?.name, BOUND).toBe(TAKE);
        await expect.poll(async () => (await clipsOf(page, take?.id)).length).toBe(1);

        // 6. A second click during the count-in stops that take and leaves no clip.
        const takesBefore = takeFiles(folder).length;
        await movePlayhead(page, 6);
        await recordButton(page).click();
        await expect(countdown(page)).toBeVisible(BOUND);
        await recordButton(page, true).click();
        await expect(countdown(page)).toBeHidden(BOUND);
        await expect(recordButton(page)).toBeVisible();
        // Nothing of it is left: no second asset, no clip at 6 s and no file.
        await expect
          .poll(async () => (await media(page)).filter((m) => m.name === TAKE).length)
          .toBe(1);
        expect(await clipsOf(page, (await takeAsset(page))?.id)).toHaveLength(1);
        expect(takeFiles(folder)).toHaveLength(takesBefore);

        // 7. Saved, then quit. (#305: the full engine must save before it is told to stop.)
        await shortcut(app, "Control+S");
        await expect(dirtyDot(page)).toBeHidden(BOUND);
        expect(takeFiles(folder)).toHaveLength(1);
        await snapshot(page, info, "before quitting");
      } finally {
        await first.close();
      }

      // 8. Launched again and reopened: the asset is in the bin, its clip is on the timeline
      // and its WAV is where the take was written.
      const second = await launchFlowApp(work, home, { realMedia: true });
      try {
        const { page } = second;
        await openRecent(page, "Voiceover.cutweave");
        await expect.poll(async () => (await takeAsset(page))?.name, BOUND).toBe(TAKE);
        const kept = await takeAsset(page);
        expect(await clipsOf(page, kept?.id)).toHaveLength(1);
        expect(takeFiles(folder)).toHaveLength(1);
        await snapshot(page, info, "reopened");
      } finally {
        await second.close();
      }
    } finally {
      removeDir(work.dir);
      removeDir(home);
    }
  });
});
