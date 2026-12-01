// SPDX-License-Identifier: GPL-3.0-or-later
// F5 Edit on the timeline (docs/user-flows.md): select, move by dragging, trim by an edge, split
// at the playhead (key and button), delete, zoom in and out. Linked audio follows its video.
// Ctrl+wheel zoom eases anchored at the pointer, and an agent's marker and in/out show on the
// ruler (WP-2A.09). The razor, the other tools and the zoom buttons are F61 and the ripple,
// roll, slip and slide tools F38 (WP-2A.10).
import type { Page } from "@playwright/test";
import { editorCall, expect, test } from "../fixtures.ts";
import {
  clipAt,
  createProject,
  drag,
  dropCard,
  editorCaughtUp,
  freeMainTrack,
  hasRealEngine,
  importWithButton,
  inspector,
  laneY,
  launchFlowApp,
  layout,
  rulerY,
  sec,
  sequence,
  shortcut,
  snapshot,
  timecode,
  timelineCanvas,
  timelineGeometry,
  timelineTools,
  toolbar,
  workspace,
  xAt,
} from "./helpers.ts";

/**
 * How many pixels of `region` (page CSS px) the person sees in colour `rgb` (within a small
 * tolerance for anti-aliasing): a screenshot of the window, decoded and counted.
 */
async function colourCount(
  page: Page,
  region: { x: number; y: number; width: number; height: number },
  rgb: readonly [number, number, number],
): Promise<number> {
  const png = await page.screenshot({
    clip: {
      x: Math.round(region.x),
      y: Math.round(region.y),
      width: Math.max(1, Math.round(region.width)),
      height: Math.max(1, Math.round(region.height)),
    },
    animations: "allow",
    caret: "initial",
  });
  // Decoded in the page (the test has no PNG decoder); only reads the screenshot's bytes.
  return page.evaluate(
    async ({ base64, rgb }) => {
      const bytes = Uint8Array.from(atob(base64), (c) => c.charCodeAt(0));
      const bitmap = await createImageBitmap(new Blob([bytes], { type: "image/png" }));
      const canvas = new OffscreenCanvas(bitmap.width, bitmap.height);
      const ctx = canvas.getContext("2d");
      if (ctx === null) throw new Error("no 2D context");
      ctx.drawImage(bitmap, 0, 0);
      const { data } = ctx.getImageData(0, 0, bitmap.width, bitmap.height);
      let n = 0;
      for (let i = 0; i < data.length; i += 4) {
        const d =
          Math.abs((data[i] ?? 0) - rgb[0]) +
          Math.abs((data[i + 1] ?? 0) - rgb[1]) +
          Math.abs((data[i + 2] ?? 0) - rgb[2]);
        if (d < 60) n++;
      }
      return n;
    },
    { base64: png.toString("base64"), rgb },
  );
}

/** The selection as the engine's view has it. */
const selection = async (page: Page) =>
  (await editorCall<{ selection: { kind: string; id: string }[] }>(page, "view.get")).selection;

/** The text the window itself highlights, as a web page would on Ctrl+A (issue #270). */
const pageText = (page: Page): Promise<string> =>
  page.evaluate(() => document.getSelection()?.toString() ?? "");

/** The focused field's text and the part of it that is selected. */
const fieldText = (page: Page) =>
  page.evaluate(() => {
    const el = document.activeElement as HTMLInputElement | null;
    return {
      value: el?.value ?? null,
      start: el?.selectionStart ?? null,
      end: el?.selectionEnd ?? null,
    };
  });

test.describe("F5 edit on the timeline", () => {
  test.skip(!hasRealEngine, "cutweave-engine-serve is not built");

  test("move, trim both edges, split at the playhead, delete and zoom with the pointer and keys", async () => {
    const info = test.info();
    const work = workspace();
    const { app, page, close } = await launchFlowApp(work);
    try {
      await freeMainTrack(app, page); // clips stay where they are dropped
      await createProject(app, page, "Edits", work.dir);
      await importWithButton(app, page, [work.file("interview.mp4")]);
      await dropCard(page, "interview.mp4", "V1", 1);
      await expect
        .poll(() => layout(page))
        .toEqual([
          { track: "V1", clips: [[1, 10]] },
          { track: "A1", clips: [[1, 10]] },
        ]);
      await editorCaughtUp(page);
      const fields = inspector(page);
      const undo = toolbar(page).getByRole("button", { name: /^Undo/ });

      // Zoom out (- twice on the focused timeline) so the whole clip and room after it show.
      const zoom = async () =>
        (await editorCall<{ zoom: number | null }>(page, "view.get")).zoom ?? 100;
      await timelineCanvas(page).locator("canvas").focus();
      await page.keyboard.press("-");
      await expect.poll(zoom).toBe(80);
      await page.keyboard.press("-");
      await expect.poll(zoom).toBeCloseTo(64, 6);

      // Move: drag the clip's body 2 s to the right. Its audio follows.
      let g = await timelineGeometry(page);
      const px = (seconds: number) => seconds * g.pxPerSec;
      let clip = clipAt(g, "V1", 1);
      await drag(
        page,
        { x: xAt(g, clip.start) + px(1), y: laneY(g, "V1") },
        { x: xAt(g, clip.start) + px(3), y: laneY(g, "V1") },
      );
      await expect
        .poll(() => layout(page))
        .toEqual([
          { track: "V1", clips: [[3, 10]] },
          { track: "A1", clips: [[3, 10]] },
        ]);
      await expect(undo).toHaveAccessibleName("Undo Move clip");
      await expect(fields.start).toHaveValue("00:00:03:00");

      // Trim the end: drag the right edge 4 s to the left.
      g = await timelineGeometry(page);
      clip = clipAt(g, "V1", 3);
      const end = xAt(g, clip.start + clip.duration);
      await drag(
        page,
        { x: end - 2, y: laneY(g, "V1") },
        { x: end - 2 - px(4), y: laneY(g, "V1") },
      );
      await expect
        .poll(() => layout(page))
        .toEqual([
          { track: "V1", clips: [[3, 6]] },
          { track: "A1", clips: [[3, 6]] },
        ]);
      await expect(undo).toHaveAccessibleName("Undo Trim clip");
      await expect(fields.duration).toHaveValue("00:00:06:00");

      // Trim the start: drag the left edge 1 s to the right.
      g = await timelineGeometry(page);
      const start = xAt(g, sec(3));
      await drag(
        page,
        { x: start + 2, y: laneY(g, "V1") },
        { x: start + 2 + px(1), y: laneY(g, "V1") },
      );
      await expect
        .poll(() => layout(page))
        .toEqual([
          { track: "V1", clips: [[4, 5]] },
          { track: "A1", clips: [[4, 5]] },
        ]);
      await expect(fields.start).toHaveValue("00:00:04:00");
      await expect(fields.duration).toHaveValue("00:00:05:00");

      // Split at the playhead: click the ruler at 6 s, then S. The selected clip splits in two.
      g = await timelineGeometry(page);
      await page.mouse.click(xAt(g, sec(6)), rulerY(g));
      await expect(timecode(page)).toHaveText("00:00:06:00");
      await page.keyboard.press("s");
      await expect
        .poll(() => layout(page))
        .toEqual([
          {
            track: "V1",
            clips: [
              [4, 2],
              [6, 3],
            ],
          },
          {
            track: "A1",
            clips: [
              [4, 2],
              [6, 3],
            ],
          },
        ]);
      await editorCaughtUp(page);

      // Split again with the toolbar's button at 7.5 s (nothing selected: the clip under it).
      g = await timelineGeometry(page);
      await page.mouse.click(xAt(g, sec(0.5)), laneY(g, "V1")); // empty lane: clears selection
      await expect(page.getByText("Nothing selected")).toBeVisible();
      await page.mouse.click(xAt(g, sec(7.5)), rulerY(g));
      await expect(timecode(page)).toHaveText("00:00:07:15");
      await timelineTools(page).getByRole("button", { name: "Split at playhead" }).click();
      await expect
        .poll(() => layout(page))
        .toEqual([
          {
            track: "V1",
            clips: [
              [4, 2],
              [6, 1.5],
              [7.5, 1.5],
            ],
          },
          {
            track: "A1",
            clips: [
              [4, 2],
              [6, 1.5],
              [7.5, 1.5],
            ],
          },
        ]);
      await editorCaughtUp(page);
      await snapshot(page, info, "split in three");

      // Ctrl+A on the timeline selects every clip of the sequence, and highlights none of the
      // window's text as a web page would (issue #270). One clip and its sound are selected
      // first, so the count has to change for the key to have done it.
      g = await timelineGeometry(page);
      await page.mouse.click(xAt(g, sec(4.5)), laneY(g, "V1"));
      await expect.poll(async () => (await selection(page)).length).toBe(2);
      await shortcut(app, "Control+A");
      await expect.poll(async () => (await selection(page)).length).toBe(6);
      expect(await pageText(page)).toBe("");
      await snapshot(page, info, "every clip selected");

      // Delete: click the middle clip and press Delete. Its audio goes with it; no ripple.
      g = await timelineGeometry(page);
      await page.mouse.click(xAt(g, sec(6.75)), laneY(g, "V1"));
      await expect(fields.start).toHaveValue("00:00:06:00");
      await page.keyboard.press("Delete");
      await expect
        .poll(() => layout(page))
        .toEqual([
          {
            track: "V1",
            clips: [
              [4, 2],
              [7.5, 1.5],
            ],
          },
          {
            track: "A1",
            clips: [
              [4, 2],
              [7.5, 1.5],
            ],
          },
        ]);
      await editorCaughtUp(page);
      // Backspace deletes too.
      g = await timelineGeometry(page);
      await page.mouse.click(xAt(g, sec(8)), laneY(g, "A1"));
      await page.keyboard.press("Backspace");
      await expect
        .poll(() => layout(page))
        .toEqual([
          { track: "V1", clips: [[4, 2]] },
          { track: "A1", clips: [[4, 2]] },
        ]);
      await editorCaughtUp(page);

      // Zoom in: + on the timeline, then Ctrl+wheel over it.
      await timelineCanvas(page).locator("canvas").focus();
      await page.keyboard.press("+");
      await expect.poll(zoom).toBeCloseTo(80, 6);
      g = await timelineGeometry(page);
      const pointerX = xAt(g, sec(5));
      await page.mouse.move(pointerX, laneY(g, "V1"));
      await page.keyboard.down("Control");
      await page.mouse.wheel(0, -200);
      await page.keyboard.up("Control");
      // A wheel notch eases to its zoom (e^0.4 more) over a few frames, anchored at the pointer:
      // the moment under it stays under it.
      await expect.poll(zoom).toBeCloseTo(80 * Math.exp(0.4), 6);
      await expect
        .poll(async () => Math.abs(xAt(await timelineGeometry(page), sec(5)) - pointerX))
        .toBeLessThan(1.5);
      await snapshot(page, info, "zoomed in");

      // An agent marks the cut: its marker (in the color it chose) and the in/out show on the
      // ruler (WP-2A.09). Placed away from the playhead, whose line and flag are marigold too.
      g = await timelineGeometry(page);
      const { playhead } = await editorCall<{ playhead: number }>(page, "view.get");
      const firstSec = g.scrollX / sec(1) + 0.5;
      const spots = [1, 2, 3, 4, 5, 6].map((n) => firstSec + n);
      const free = spots.filter((t) => Math.abs(sec(t) - playhead) > sec(1));
      const [markAt, inAt] = free;
      if (markAt === undefined || inAt === undefined) throw new Error("no room on the ruler");
      const seqId = (await sequence(page)).id;
      await editorCall(page, "timeline.add_marker", {
        sequence: seqId,
        t: sec(markAt),
        label: "Cut here",
        color: "#00e5ff",
      });
      await editorCall(page, "timeline.set_in_out", {
        sequence: seqId,
        start: sec(inAt),
        end: sec(inAt + 0.5),
      });
      await editorCaughtUp(page);
      const rulerBottom = g.box.y + g.rulerHeight;
      await expect
        .poll(() =>
          colourCount(
            page,
            { x: xAt(g, sec(markAt)) - 5, y: rulerBottom - 14, width: 10, height: 12 },
            [0x00, 0xe5, 0xff],
          ),
        )
        .toBeGreaterThan(10);
      // The in point's marigold edge.
      await expect
        .poll(() =>
          colourCount(
            page,
            { x: xAt(g, sec(inAt)) - 2, y: g.box.y + 4, width: 5, height: g.rulerHeight - 8 },
            [0xf2, 0xb3, 0x3d],
          ),
        )
        .toBeGreaterThan(3);
      await snapshot(page, info, "marker and in-out");

      // The tools and the zoom buttons are live (WP-2A.10; F38 and F61 use them).
      for (const tool of ["Razor", "Ripple", "Zoom in", "Zoom out"]) {
        await expect(timelineTools(page).getByRole("button", { name: tool })).toBeEnabled();
      }
    } finally {
      await close();
      work.remove();
    }
  });

  test("rename a track: double-click its name or F2, Enter commits, Esc keeps, one Ctrl+Z undoes", async () => {
    const info = test.info();
    const work = workspace();
    const { app, page, close } = await launchFlowApp(work);
    try {
      await freeMainTrack(app, page); // clips stay where they are dropped
      await createProject(app, page, "Rename", work.dir);
      await importWithButton(app, page, [work.file("interview.mp4")]);
      await dropCard(page, "interview.mp4", "V1", 1);
      await expect
        .poll(() => layout(page))
        .toEqual([
          { track: "V1", clips: [[1, 10]] },
          { track: "A1", clips: [[1, 10]] },
        ]);
      await editorCaughtUp(page);
      const names = async () => (await sequence(page)).tracks.map((t) => t.name);
      const field = page.getByRole("textbox", { name: "Track name" });
      const undo = toolbar(page).getByRole("button", { name: /^Undo/ });

      // A point inside a track's name in its header (right of the kind icon, left of the toggles).
      const onName = async (trackName: string) => {
        const g = await timelineGeometry(page);
        const tokens = await page.evaluate(() => {
          const cs = getComputedStyle(document.documentElement);
          const px = (name: string) => Number.parseFloat(cs.getPropertyValue(name));
          return { space2: px("--space-2"), iconSm: px("--icon-sm") };
        });
        const nameX = tokens.space2 + tokens.iconSm + tokens.space2;
        return { x: g.box.x + nameX + 6, y: laneY(g, trackName) };
      };

      // Double-click V1's name, type B-roll, Enter: the header shows it.
      let at = await onName("V1");
      await page.mouse.dblclick(at.x, at.y);
      await expect(field).toBeFocused();
      await expect(field).toHaveValue("V1");
      await page.keyboard.type("B-roll");
      await snapshot(page, info, "renaming V1");
      await page.keyboard.press("Enter");
      await expect(field).toBeHidden();
      await expect.poll(names).toEqual(["B-roll", "A1"]);
      await editorCaughtUp(page);
      await expect(undo).toHaveAccessibleName("Undo Change track");
      await snapshot(page, info, "V1 renamed to B-roll");

      // One Ctrl+Z restores V1 (the rename was one undo step).
      await shortcut(app, "Control+Z");
      await expect.poll(names).toEqual(["V1", "A1"]);
      await editorCaughtUp(page);

      // Esc in the middle of typing keeps the old name; no timeline key fired while typing.
      at = await onName("V1");
      await page.mouse.dblclick(at.x, at.y);
      await expect(field).toBeFocused();
      await page.keyboard.type("Draft s");
      await expect(field).toHaveValue("Draft s");
      await page.keyboard.press("Escape");
      await expect(field).toBeHidden();
      expect(await names()).toEqual(["V1", "A1"]);
      expect(await layout(page)).toEqual([
        { track: "V1", clips: [[1, 10]] },
        { track: "A1", clips: [[1, 10]] },
      ]);

      // A blank name is refused: the input stays, says why, and Esc leaves the old name.
      at = await onName("V1");
      await page.mouse.dblclick(at.x, at.y);
      await expect(field).toBeFocused();
      // The same Ctrl+A in a text field is still the field's own Select all (issue #270): the
      // name is selected, and the highlight reaches no further — the window reports a field's
      // selection as its own, so what it highlights is exactly the name.
      await shortcut(app, "Control+A");
      await expect.poll(() => fieldText(page)).toEqual({ value: "V1", start: 0, end: 2 });
      expect(await pageText(page)).toBe("V1");
      await page.keyboard.type("   ");
      await page.keyboard.press("Enter");
      await expect(
        page.getByRole("alert").filter({ hasText: "A track needs a name" }),
      ).toBeVisible();
      await expect(field).toHaveValue("V1");
      await page.keyboard.press("Escape");
      await expect(field).toBeHidden();
      expect(await names()).toEqual(["V1", "A1"]);

      // F2 on a selected track opens the same input: click A1's header, F2, rename, Enter.
      at = await onName("A1");
      await page.mouse.click(at.x, at.y);
      await page.keyboard.press("F2");
      await expect(field).toBeFocused();
      await expect(field).toHaveValue("A1");
      await page.keyboard.press("Control+A");
      await page.keyboard.type("  Music ");
      await page.keyboard.press("Enter");
      await expect(field).toBeHidden();
      await expect.poll(names).toEqual(["V1", "Music"]);
    } finally {
      await close();
      work.remove();
    }
  });

  test("drag a track header to reorder the tracks: a drop line, one undo step, groups kept, Esc cancels, buttons unchanged (issue #332)", async () => {
    const info = test.info();
    const work = workspace();
    const { app, page, close } = await launchFlowApp(work);
    try {
      await freeMainTrack(app, page); // clips stay where they are dropped
      await createProject(app, page, "Reorder", work.dir);
      await importWithButton(app, page, [work.file("interview.mp4")]);
      await dropCard(page, "interview.mp4", "V1", 1);
      await expect.poll(async () => (await sequence(page)).tracks.length).toBe(2);
      // A second video track, from the "Add track" button (all three lanes fit the window).
      await page.getByRole("button", { name: "Add track", exact: true }).click();
      await page.getByRole("menuitem", { name: "Video track" }).click();
      await expect.poll(async () => (await sequence(page)).tracks.length).toBe(3);
      await editorCaughtUp(page);

      const names = async () => (await sequence(page)).tracks.map((t) => t.name);
      const kinds = async () => (await sequence(page)).tracks.map((t) => t.kind);
      const undo = toolbar(page).getByRole("button", { name: /^Undo/ });
      const dropLine = page.locator(".cw-timeline__drop-line");

      // The tracks as they are: two video tracks above the audio track.
      const start = await names();
      expect(await kinds()).toEqual(["video", "video", "audio"]);
      const [v0, v1, a0] = start as [string, string, string];
      const undoBefore = (await undo.getAttribute("aria-label")) ?? "";

      // A point on a track's icon in its header: left of the name and clear of its buttons.
      const onHeader = async (trackName: string) => {
        const g = await timelineGeometry(page);
        const tokens = await page.evaluate(() => {
          const cs = getComputedStyle(document.documentElement);
          const px = (name: string) => Number.parseFloat(cs.getPropertyValue(name));
          return { space2: px("--space-2"), iconSm: px("--icon-sm") };
        });
        const nameX = tokens.space2 + tokens.iconSm + tokens.space2;
        return { g, x: g.box.x + nameX + 6, y: laneY(g, trackName) };
      };
      // The top edge of lane `i` in the canvas's own px (where the drop line sits).
      const laneEdge = (g: Awaited<ReturnType<typeof timelineGeometry>>, i: number) =>
        g.rulerHeight + i * g.laneHeight - g.scrollY;

      // 1. Within a group: pull the lower video track up over the upper one. The line shows at
      // the top of the upper lane, and the drop is one undo step.
      {
        const at = await onHeader(v1);
        await page.mouse.move(at.x, at.y);
        await page.mouse.down();
        await page.mouse.move(at.x, at.y - 6, { steps: 3 });
        await page.mouse.move(at.x, laneY(at.g, v0) - 4, { steps: 8 });
        await expect(dropLine).toBeVisible();
        expect(Number(await dropLine.getAttribute("data-y"))).toBeCloseTo(laneEdge(at.g, 0), 0);
        await snapshot(page, info, "dragging the lower video track above the upper one");
        await page.mouse.up();
        await expect(dropLine).toBeHidden();
        await expect.poll(names).toEqual([v1, v0, a0]);
        await editorCaughtUp(page);
        await expect(undo).toHaveAccessibleName("Undo Reorder tracks");
        await shortcut(app, "Control+Z");
        await expect.poll(names).toEqual([v0, v1, a0]);
        await editorCaughtUp(page);
        // One Ctrl+Z took the whole drag back: what is left to undo is what was before it.
        await expect(undo).toHaveAttribute("aria-label", undoBefore);
      }

      // 2. Past the boundary: the top video track pulled down into the audio lanes lands at the
      // bottom of the video tracks; the line is pinned there while the pointer is far below.
      {
        const at = await onHeader(v0);
        await page.mouse.move(at.x, at.y);
        await page.mouse.down();
        await page.mouse.move(at.x, at.y + 6, { steps: 3 });
        await page.mouse.move(at.x, laneY(at.g, a0) + 4, { steps: 12 });
        await expect(dropLine).toBeVisible();
        expect(Number(await dropLine.getAttribute("data-y"))).toBeCloseTo(laneEdge(at.g, 2), 0);
        await snapshot(page, info, "top video track dragged into the audio lanes, line pinned");
        await page.mouse.up();
        await expect.poll(names).toEqual([v1, v0, a0]);
        expect(await kinds()).toEqual(["video", "video", "audio"]);
        await editorCaughtUp(page);
        await shortcut(app, "Control+Z");
        await expect.poll(names).toEqual([v0, v1, a0]);
        await editorCaughtUp(page);
      }

      // 3. Esc in the middle of a drag leaves the order, and nothing is left to undo.
      {
        const at = await onHeader(v0);
        await page.mouse.move(at.x, at.y);
        await page.mouse.down();
        await page.mouse.move(at.x, at.y + 6, { steps: 3 });
        await page.mouse.move(at.x, laneY(at.g, v1) + 10, { steps: 8 });
        await expect(dropLine).toBeVisible();
        await page.keyboard.press("Escape");
        await expect(dropLine).toBeHidden();
        await page.mouse.up();
        await editorCaughtUp(page);
        expect(await names()).toEqual([v0, v1, a0]);
        await expect(undo).toHaveAttribute("aria-label", undoBefore);
      }

      // 4. A press on a header button is the button's, not a reorder: carried down the lanes
      // and let go elsewhere it does nothing (as before); a click on it toggles it.
      {
        const unmute = page.getByRole("button", { name: new RegExp(`^Unmute.*${a0}`) });
        const mute = page.getByRole("button", { name: new RegExp(`^Mute.*${a0}`) });
        const box = await mute.boundingBox();
        if (box === null) throw new Error("the mute button is not visible");
        const from = { x: box.x + box.width / 2, y: box.y + box.height / 2 };
        const laneHeight = (await timelineGeometry(page)).laneHeight;
        await page.mouse.move(from.x, from.y);
        await page.mouse.down();
        await page.mouse.move(from.x, from.y + 6, { steps: 3 });
        await page.mouse.move(from.x, from.y + 2 * laneHeight, { steps: 10 });
        await expect(dropLine).toBeHidden();
        await page.mouse.up();
        await editorCaughtUp(page);
        expect(await names()).toEqual([v0, v1, a0]);
        await expect(undo).toHaveAttribute("aria-label", undoBefore);
        await expect(unmute).toHaveCount(0);

        // A plain click still does the button's job.
        await mute.click();
        await expect(unmute).toBeVisible();
        expect(await names()).toEqual([v0, v1, a0]);
        await snapshot(page, info, "audio track muted from its header button");
      }
    } finally {
      await close();
      work.remove();
    }
  });
});
