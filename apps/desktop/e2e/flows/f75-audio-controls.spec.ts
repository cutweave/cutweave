// SPDX-License-Identifier: GPL-3.0-or-later
// F75 Audio controls: fade handles, the volume line and the mixer (docs/user-flows.md; WP-2E.05).
// A sound clip selected shows a fade handle at each top corner and a volume line: a handle dragged
// to one second is a fade in of one second, the line dragged makes two keys, each one undo step,
// and a drag that ends where it began is none. Their menus (fade shape, Remove fade, Reset to
// 0 dB) run the commands. The Mixer opens from View > Panels with a strip for the sound track:
// the fader and mute are undoable, the meters move while the project plays and fall back after,
// and the same strip works from a window of its own.
import type { Page } from "@playwright/test";
import { editorCall, expect, test } from "../fixtures.ts";
import {
  clickClip,
  createProject,
  dropCard,
  editorCaughtUp,
  FLICKS,
  freeMainTrack,
  hasRealEngine,
  importWithButton,
  item,
  launchFlowApp,
  layout,
  sec,
  sequence,
  snapshot,
  timelineCanvas,
  timelineGeometry,
  workspace,
  xAt,
} from "./helpers.ts";

const BOUND = { timeout: 15_000 };
const FRAME = FLICKS / 30;

/** View > Panels > Mixer, with real clicks (it toggles). */
async function toggleMixer(page: Page): Promise<void> {
  await page
    .getByRole("menubar", { name: "Application menu" })
    .getByRole("menuitem", { name: "View", exact: true })
    .click();
  await page.getByRole("menu", { name: "View" }).getByRole("menuitem", { name: "Panels" }).click();
  await page
    .getByRole("menu", { name: "Panels" })
    .getByRole("menuitemcheckbox", { name: "Mixer", exact: true })
    .click();
  await expect(page.getByRole("menu")).toHaveCount(0);
}

/** What an undo would undo now: how many steps there are (a drag that did nothing adds none). */
const undoDepth = async (page: Page): Promise<number> =>
  (await editorCall<{ latest: { undo_depth: number } }>(page, "edit.history", { limit: 0 })).latest
    .undo_depth;

/** The clip's volume as the document has it: a number, or the keys of a rubber band. */
const gainOf = async (page: Page, id: string) =>
  (await item(page, id)).audio.gain as unknown as number | { keyframes: { t: number }[] };

/** The sound track's gain, mute and solo as the engine has them. */
const soundTrack = async (page: Page) => {
  const seq = await sequence(page);
  const track = seq.tracks.find((t) => t.name === "A1");
  if (track === undefined) throw new Error("no sound track");
  const listed = await editorCall<{
    tracks: { name: string; gain: number | { keyframes: unknown[] }; muted: boolean }[];
  }>(page, "track.list", {});
  return listed.tracks.find((t) => t.name === "A1");
};

/** A handle's centre on screen. */
async function centre(page: Page, name: RegExp | string) {
  const box = await page.getByRole("slider", { name }).first().boundingBox();
  if (box === null) throw new Error(`no ${String(name)} on screen`);
  return { x: box.x + box.width / 2, y: box.y + box.height / 2 };
}

/** A person's drag with the real mouse: press, move in steps, release. */
async function dragBy(page: Page, from: { x: number; y: number }, to: { x: number; y: number }) {
  await page.mouse.move(from.x, from.y);
  await page.mouse.down();
  for (let i = 1; i <= 8; i++) {
    await page.mouse.move(from.x + ((to.x - from.x) * i) / 8, from.y + ((to.y - from.y) * i) / 8);
  }
  await page.mouse.up();
}

test.describe("F75 audio controls", () => {
  test.skip(!hasRealEngine, "cutweave-engine-serve is not built");
  // macOS keeps the native application menu, which Playwright cannot open (View > Panels there
  // is the native menu's job).
  test.skip(process.platform === "darwin", "the page's menu bar is not shown on macOS");

  test("a fade handle, the volume line and the mixer edit the sound, each in one undo step", async () => {
    const info = test.info();
    const work = workspace();
    const { app, page, close } = await launchFlowApp(work);
    try {
      await freeMainTrack(app, page);
      await createProject(app, page, "Audio controls", work.dir);
      await importWithButton(app, page, [work.file("interview.mp4")]);
      await dropCard(page, "interview.mp4", "V1", 1);
      await expect.poll(async () => (await layout(page))[0]?.clips).toEqual([[1, 10]]);
      await editorCaughtUp(page);
      const sound = (await sequence(page)).tracks.find((t) => t.name === "A1")?.items[0];
      if (sound === undefined) throw new Error("expected a clip with sound");
      const undo = () => page.getByRole("button", { name: /^Undo/ }).click();

      // 1. Select the sound: a handle at each top corner and a volume line, each with a name.
      await clickClip(page, sound.id);
      const fadeIn = page.getByRole("slider", { name: /^Fade in of / });
      await expect(fadeIn).toBeVisible(BOUND);
      await expect(page.getByRole("slider", { name: /^Fade out of / })).toBeVisible();
      await expect(page.getByRole("slider", { name: /^Volume of / })).toBeVisible();
      await snapshot(page, info, "handles shown");

      // 2. Drag the fade in handle from the clip's start (1 s) to 2 s: a fade of one second.
      const g = await timelineGeometry(page);
      const start = await centre(page, /^Fade in of /);
      const before = await undoDepth(page);
      await dragBy(page, start, { x: start.x + (xAt(g, sec(2)) - xAt(g, sec(1))), y: start.y });
      await expect
        .poll(
          async () =>
            Math.abs(((await item(page, sound.id)).audio.fade_in?.duration ?? 0) - FLICKS),
          BOUND,
        )
        .toBeLessThanOrEqual(FRAME);
      await editorCaughtUp(page);
      expect(await undoDepth(page)).toBe(before + 1);

      // 3. Drag it away and back to where it was: nothing was committed, so the depth is as it was.
      const home = await centre(page, /^Fade in of /);
      await dragBy(page, home, { x: home.x + 80, y: home.y });
      await dragBy(page, { x: home.x + 80, y: home.y }, home);
      await editorCaughtUp(page);
      expect(await undoDepth(page)).toBe(before + 1);
      expect(
        Math.abs(((await item(page, sound.id)).audio.fade_in?.duration ?? 0) - FLICKS),
      ).toBeLessThanOrEqual(FRAME);

      // 4. One undo takes the fade away.
      await undo();
      await expect
        .poll(async () => (await item(page, sound.id)).audio.fade_in?.duration ?? 0, BOUND)
        .toBe(0);

      // 5. Drag the volume line up: the clip's volume is now two keys, in one step.
      const depth = await undoDepth(page);
      const line = await centre(page, /^Volume of /);
      await dragBy(page, line, { x: line.x, y: line.y - 14 });
      await expect
        .poll(async () => {
          const gain = await gainOf(page, sound.id);
          return typeof gain === "number" ? 0 : gain.keyframes.length;
        }, BOUND)
        .toBe(2);
      await editorCaughtUp(page);
      expect(await undoDepth(page)).toBe(depth + 1);
      await undo();
      await expect.poll(async () => await gainOf(page, sound.id), BOUND).toBe(0);

      // 6. The fade handle's menu: the shape, then Remove fade. Give the clip a fade first.
      await editorCall(page, "audio.set_fade", { item: sound.id, in: "1s" });
      await expect(fadeIn).toBeVisible(BOUND);
      await fadeIn.click({ button: "right" });
      const fadeMenu = page.getByRole("menu", { name: "Fade actions" });
      await fadeMenu.getByRole("menuitemradio", { name: "Logarithmic" }).click();
      await expect
        .poll(async () => (await item(page, sound.id)).audio.fade_in?.curve, BOUND)
        .toBe("log");
      await fadeIn.click({ button: "right" });
      await page
        .getByRole("menu", { name: "Fade actions" })
        .getByRole("menuitem", { name: "Remove fade" })
        .click();
      await expect
        .poll(async () => (await item(page, sound.id)).audio.fade_in?.duration ?? 0, BOUND)
        .toBe(0);

      // 7. The volume line's menu: with a rubber band on the clip, Reset to 0 dB makes it flat.
      await dragBy(page, await centre(page, /^Volume of /), {
        x: (await centre(page, /^Volume of /)).x,
        y: (await centre(page, /^Volume of /)).y - 14,
      });
      await expect.poll(async () => typeof (await gainOf(page, sound.id)), BOUND).toBe("object");
      await page
        .getByRole("slider", { name: /^Volume of / })
        .first()
        .click({ button: "right" });
      await page
        .getByRole("menu", { name: "Volume actions" })
        .getByRole("menuitem", { name: "Reset to 0 dB" })
        .click();
      await expect.poll(async () => await gainOf(page, sound.id), BOUND).toBe(0);

      // 8. The Mixer: View > Panels > Mixer. A strip for the sound track and the master.
      await toggleMixer(page);
      const strip = page.getByRole("group", { name: "A1", exact: true });
      await expect(strip).toBeVisible(BOUND);
      await expect(page.getByRole("group", { name: "Master" })).toBeVisible();
      const fader = strip.getByRole("slider", { name: "A1 level" });
      const level = async () => {
        const gain = (await soundTrack(page))?.gain;
        return typeof gain === "number" ? gain : Number.NaN;
      };
      const mixerDepth = await undoDepth(page);
      await fader.focus();
      await page.keyboard.press("ArrowDown");
      await expect.poll(level, BOUND).toBeLessThan(0);
      await editorCaughtUp(page);
      expect(await undoDepth(page)).toBe(mixerDepth + 1);
      await fader.dblclick();
      await expect.poll(level, BOUND).toBe(0);
      await strip.getByRole("button", { name: "Mute A1" }).click();
      await expect.poll(async () => (await soundTrack(page))?.muted, BOUND).toBe(true);
      await editorCaughtUp(page);
      await undo();
      await expect.poll(async () => (await soundTrack(page))?.muted, BOUND).toBe(false);
      await snapshot(page, info, "mixer");

      // 9. The meters move while the project plays and are still afterwards.
      const cut = () =>
        strip
          .locator("[data-bar='l']")
          .evaluate((el) => (el as HTMLElement).style.getPropertyValue("--cut"));
      await timelineCanvas(page).locator("canvas").focus();
      await page.keyboard.press("Space");
      await expect.poll(async () => parseFloat(await cut()), BOUND).toBeLessThan(100);
      await page.keyboard.press("Space");
      await expect.poll(cut, { timeout: 10_000 }).toBe("100%");
    } finally {
      await close();
      work.remove();
    }
  });

  test("the mixer in a window of its own edits the same project and keeps its meters", async () => {
    const work = workspace();
    const { app, page, close } = await launchFlowApp(work);
    try {
      await freeMainTrack(app, page);
      await createProject(app, page, "Mixer window", work.dir);
      await importWithButton(app, page, [work.file("interview.mp4")]);
      await dropCard(page, "interview.mp4", "V1", 1);
      await editorCaughtUp(page);
      await toggleMixer(page);
      await expect(page.getByRole("tabpanel", { name: "Mixer", exact: true })).toBeVisible(BOUND);

      // Right-click the tab, Move to new window.
      const opened = app.waitForEvent("window");
      await page.getByRole("tab", { name: "Mixer", exact: true }).click({ button: "right" });
      await page
        .getByRole("menu", { name: "Panel actions for Mixer" })
        .getByRole("menuitem", { name: /^Move to new window/ })
        .click();
      const popout = await opened;
      await popout.waitForLoadState("domcontentloaded");
      const strip = popout.getByRole("group", { name: "A1", exact: true });
      await expect(strip).toBeVisible(BOUND);

      // A fader pressed there changes the project here.
      await strip.getByRole("slider", { name: "A1 level" }).focus();
      await popout.keyboard.press("ArrowDown");
      await expect
        .poll(async () => {
          const gain = (await soundTrack(page))?.gain;
          return typeof gain === "number" ? gain : 0;
        }, BOUND)
        .toBeLessThan(0);

      // Played from the main window, the meters in the detached one move.
      await timelineCanvas(page).locator("canvas").focus();
      await page.keyboard.press("Space");
      await expect
        .poll(
          async () =>
            parseFloat(
              await strip
                .locator("[data-bar='l']")
                .evaluate((el) => (el as HTMLElement).style.getPropertyValue("--cut") || "100"),
            ),
          BOUND,
        )
        .toBeLessThan(100);
      await page.keyboard.press("Space");
    } finally {
      await close();
      work.remove();
    }
  });
});
