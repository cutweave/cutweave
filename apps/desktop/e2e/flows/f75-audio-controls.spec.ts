// SPDX-License-Identifier: GPL-3.0-or-later
// F75 Audio controls: fade handles, the volume line and the mixer (docs/user-flows.md; WP-2E.05).
// A sound clip selected shows a fade handle at each top corner and a volume line: a handle dragged
// to one second is a fade in of one second, the line dragged makes two keys, each one undo step,
// and a drag that ends where it began is none. Their menus (fade shape, Remove fade, Reset to
// 0 dB) run the commands. The Mixer opens from View > Panels with a strip for the sound track:
// the fader and mute are undoable, the meters move while the project plays and fall back after,
// the loudness readout reads a number while they move (what checks the `playback.meters` payload
// wiring, #363), and the same strip works from a window of its own.
import type { Locator, Page } from "@playwright/test";
import { editorCall, expect, test } from "../fixtures.ts";
import { copyCorpusClips, corpusDir } from "./export-helpers.ts";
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
  mediaCards,
  pickFiles,
  sec,
  sequence,
  snapshot,
  timelineGeometry,
  workspace,
  xAt,
} from "./helpers.ts";

const BOUND = { timeout: 15_000 };
const FRAME = FLICKS / 30;

/** The corpus clip the meter steps play: it has sound a meter can read (the demo media does not). */
const CLIP = "sintel_trailer_480p.mp4";

/** The level bar of a strip, as the stylesheet's custom property the meter writes (100%: empty). */
const cutOf = (strip: Locator) =>
  strip
    .locator("[data-bar='l']")
    .evaluate((el) => (el as HTMLElement).style.getPropertyValue("--cut") || "100%");

/** A project with the corpus clip at 0 s, played through real media; skips without them. */
async function realProject(name: string) {
  const corpus = corpusDir();
  test.skip(corpus === null, "the corpus is not fetched (just corpus)");
  const work = workspace();
  const launched = await launchFlowApp(work, undefined, { realMedia: true });
  const { app, page } = launched;
  const caps = await editorCall<{ available?: boolean }>(page, "media.capabilities");
  test.skip(
    caps.available !== true,
    "this engine has no media backend; build it with --features cutweave-engine/ffmpeg",
  );
  await createProject(app, page, name, work.dir);
  await pickFiles(app, copyCorpusClips(corpus ?? "", work.media, [CLIP]));
  await page.getByRole("button", { name: "Import", exact: true }).click();
  await expect(mediaCards(page)).toHaveCount(1);
  await dropCard(page, CLIP, "V1", 0);
  await expect.poll(async () => (await layout(page))[0]?.clips.length ?? 0).toBe(1);
  await editorCaughtUp(page);
  return { work, ...launched };
}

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
  const info = await editorCall<{ sequences: { id: string }[] }>(page, "project.info");
  const listed = await editorCall<{
    tracks: {
      name: string;
      gain: number | { keyframes: unknown[] };
      muted: boolean;
      pan: number;
    }[];
  }>(page, "track.list", { sequence: info.sequences[0]?.id });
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
      // The line is a stretch with no area of its own (it is hit on its stroke): attached, not "visible".
      await expect(page.getByRole("slider", { name: /^Volume of / })).toBeAttached();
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
      await page.mouse.move(home.x, home.y);
      await page.mouse.down();
      await page.mouse.move(home.x + 80, home.y, { steps: 6 });
      await page.mouse.move(home.x, home.y, { steps: 6 });
      await page.mouse.up();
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
      // The line has no area for a locator to click: right-click where it is, as a person would.
      const onLine = await centre(page, /^Volume of /);
      await page.mouse.click(onLine.x, onLine.y, { button: "right" });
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

      // The pan knob: dragged up with the pointer it turns right, in one undo step; a
      // double-click puts it back in the centre.
      const knob = strip.getByRole("slider", { name: "A1 pan" });
      await expect(knob).toHaveAttribute("aria-valuetext", "Centre");
      const box = await knob.boundingBox();
      if (box === null) throw new Error("the pan knob has no box");
      const panDepth = await undoDepth(page);
      await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
      await page.mouse.down();
      await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2 - 40, { steps: 8 });
      await page.mouse.up();
      await expect.poll(async () => (await soundTrack(page))?.pan ?? 0, BOUND).toBeGreaterThan(0);
      await expect(knob).toHaveAttribute("aria-valuetext", / R$/);
      await editorCaughtUp(page);
      expect(await undoDepth(page)).toBe(panDepth + 1);
      await knob.dblclick();
      await expect.poll(async () => (await soundTrack(page))?.pan, BOUND).toBe(0);
      await expect(knob).toHaveAttribute("aria-valuetext", "Centre");

      // R arms the track for the next voiceover take, and a second click disarms it. Arming is a
      // choice for the take, not an edit: the undo history does not grow.
      const arm = strip.getByRole("button", { name: "Record voiceover on A1" });
      const armDepth = await undoDepth(page);
      await arm.click();
      await expect(arm).toHaveAttribute("aria-pressed", "true");
      await arm.click();
      await expect(arm).toHaveAttribute("aria-pressed", "false");
      expect(await undoDepth(page)).toBe(armDepth);
      await snapshot(page, info, "mixer");
    } finally {
      await close();
      work.remove();
    }
  });

  test("the meters move while the project plays and fall back when it stops", async () => {
    test.setTimeout(240_000);
    const { work, page, close } = await realProject("Meters");
    try {
      await toggleMixer(page);
      const strip = page.getByRole("group", { name: "A1", exact: true });
      await expect(strip).toBeVisible(BOUND);
      expect(await cutOf(strip)).toBe("100%");
      // The first seconds of the clip are silent: play from 20 s.
      await editorCall(page, "view.seek", { t: "20s" });
      await page.getByRole("button", { name: "Play", exact: true }).click();
      await expect.poll(async () => Number.parseFloat(await cutOf(strip)), BOUND).toBeLessThan(100);
      // #363: the loudness readout reads the master's integrated loudness out of the
      // `playback.meters` payload, which the level bars do not. A field renamed on one side of
      // the Rust/TypeScript boundary would leave it at `formatLufs(null)` ("–") while the bars
      // still moved, so this asserts it reads a number.
      await expect
        .poll(
          async () => (await page.locator("[data-cell='integrated']").textContent()) ?? "",
          BOUND,
        )
        .toMatch(/\d/);
      await page.getByRole("button", { name: "Pause", exact: true }).click();
      await expect.poll(() => cutOf(strip), { timeout: 10_000 }).toBe("100%");
    } finally {
      await close();
      work.remove();
    }
  });

  test("the mixer in a window of its own edits the same project and keeps its meters", async () => {
    test.setTimeout(240_000);
    const { work, app, page, close } = await realProject("Mixer window");
    try {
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
      // The first seconds of the clip are silent: play from 20 s.
      await editorCall(page, "view.seek", { t: "20s" });
      await page.getByRole("button", { name: "Play", exact: true }).click();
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
      await page.getByRole("button", { name: "Pause", exact: true }).click();
    } finally {
      await close();
      work.remove();
    }
  });
});
