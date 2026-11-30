// SPDX-License-Identifier: GPL-3.0-or-later
// F74 Compound clips: create, enter, trim inside, leave, break apart (docs/user-flows.md; WP-2B.05).
// A person with a cut of two clips and their sounds selects it all, makes it one compound clip from
// the clip menu, double-clicks it to edit inside (the breadcrumb says where they are), trims a clip
// there, undoes and redoes the trim without leaving, presses Esc to come back, sees why Break apart
// is off now that the sequence inside is shorter than the clip, undoes the trim, breaks the clip
// apart with its key and gets the cut back, undoes that, goes in again and undoes the creation from
// inside, then redoes it and drops the compound clip's own bin card onto its inner timeline.
//
// Real clicks, keys and the app's own menus; nothing is stubbed. The document is read back from the
// engine (`project.info`, `timeline.get`, `view.get`).
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import path from "node:path";
import type { Locator, Page } from "@playwright/test";
import { desktopDir, editorCall, expect, hasRealEngine, test } from "../fixtures.ts";
import {
  clipBox,
  createProject,
  dropCard,
  editorCaughtUp,
  FLICKS,
  freeMainTrack,
  importWithButton,
  launchFlowApp,
  layout,
  mediaCard,
  shortcut,
  snapshot,
  type TimelineGeometry,
  type TrackView,
  timelineGeometry,
  toast,
  workspace,
} from "./helpers.ts";

const BOUND = { timeout: 20_000 };

interface Brief {
  id: string;
  name: string;
  item_count: number;
}

const sequences = async (page: Page): Promise<Brief[]> =>
  (await editorCall<{ sequences: Brief[] }>(page, "project.info")).sequences;

/** The sequence the engine shows (`view.get`): what the timeline, the preview and playback are of. */
const shownId = async (page: Page): Promise<string | null> =>
  (await editorCall<{ active_sequence: string | null }>(page, "view.get")).active_sequence;

/** A sequence's tracks as the engine has them, items in time order. */
async function tracksOf(page: Page, id: string): Promise<TrackView[]> {
  const seq = await editorCall<{ tracks: TrackView[] }>(page, "timeline.get", {
    sequence: id,
    depth: 2,
  });
  for (const track of seq.tracks) track.items.sort((a, b) => a.start - b.start);
  return seq.tracks;
}

/** The geometry of the sequence that shows, which `timelineGeometry` reads as the first one. */
async function geometryOf(page: Page, id: string): Promise<TimelineGeometry> {
  return { ...(await timelineGeometry(page)), tracks: await tracksOf(page, id) };
}

const breadcrumb = (page: Page): Locator =>
  page.getByRole("navigation", { name: "Compound clip path" });
const undoButton = (page: Page): Locator => page.getByRole("button", { name: /^Undo/ });

/** axe's findings inside the first element `selector` names, as `rule: first node`. */
async function violations(page: Page, selector: string): Promise<string[]> {
  const source = readFileSync(
    createRequire(path.join(desktopDir, "..", "..", "packages", "editor", "package.json")).resolve(
      "axe-core/axe.min.js",
    ),
    "utf8",
  );
  await page.evaluate(source);
  return page.evaluate(async (sel) => {
    interface AxeResult {
      violations: { id: string; nodes: { html: string; failureSummary?: string }[] }[];
    }
    const axe = (globalThis as unknown as { axe: { run(context: Element): Promise<AxeResult> } })
      .axe;
    const root = document.querySelector(sel);
    if (root === null) return [`nothing matches ${sel}`];
    await Promise.all(root.getAnimations({ subtree: true }).map((a) => a.finished));
    const results = await axe.run(root);
    return results.violations.map(
      (v) => `${v.id}: ${v.nodes[0]?.html ?? ""} ${v.nodes[0]?.failureSummary ?? ""}`,
    );
  }, selector);
}

/**
 * The reason a disabled menu row gives: the row's label is described by it (the row itself is
 * not), so it is read the way a screen reader reaches it.
 */
const reasonOf = (row: Locator): Promise<string | null> =>
  row.evaluate((el) => {
    const id = el.querySelector("[aria-describedby]")?.getAttribute("aria-describedby");
    return id == null ? null : (el.ownerDocument.getElementById(id)?.textContent ?? null);
  });

/** Right-clicks a clip of the shown sequence and returns its open menu. */
async function clipMenu(page: Page, id: string, itemId: string): Promise<Locator> {
  const box = clipBox(await geometryOf(page, id), itemId);
  // Clear of the length mark's target, which takes the pointer where it is drawn.
  await page.mouse.click(box.x + 120, box.y, { button: "right" });
  const menu = page.getByRole("menu", { name: /^Clip actions/ });
  await expect(menu).toBeVisible();
  return menu;
}

test.describe("F74 compound clips", () => {
  test.skip(!hasRealEngine, "cutweave-engine-serve is not built");

  test("create from the clip menu, enter, trim inside, undo, Esc, why Break apart is off, break apart, undo from inside, the cycle toast", async () => {
    test.setTimeout(300_000);
    const info = test.info();
    const work = workspace();
    const { app, page, close } = await launchFlowApp(work);
    try {
      await freeMainTrack(app, page); // clips stay where they are dropped
      await createProject(app, page, "Compound", work.dir);
      await importWithButton(app, page, [work.file("interview.mp4"), work.file("broll-city.mp4")]);
      await dropCard(page, "interview.mp4", "V1", 1);
      await expect.poll(async () => (await layout(page))[0]?.clips.length).toBe(1);
      await dropCard(page, "broll-city.mp4", "V1", 12);
      await expect.poll(async () => (await layout(page))[0]?.clips.length).toBe(2);
      await editorCaughtUp(page);
      const original = await layout(page);
      const [outer] = await sequences(page);
      if (outer === undefined) throw new Error("the project has no sequence");

      // 1. Select everything (the pictures and their sounds) and make one compound clip from the
      //    clip menu. One sequence more, one clip where there were two, and a badge on the clip.
      const first = (await tracksOf(page, outer.id))[0]?.items[0];
      if (first === undefined) throw new Error("no clip on the first track");
      const at = clipBox(await geometryOf(page, outer.id), first.id);
      await page.mouse.click(at.x + 40, at.y);
      await page.keyboard.press("Control+a");
      let menu = await clipMenu(page, outer.id, first.id);
      await menu.getByRole("menuitem", { name: "Compound clip" }).click();
      await expect.poll(async () => (await sequences(page)).length, BOUND).toBe(2);
      const inner = (await sequences(page)).find((s) => s.id !== outer.id);
      if (inner === undefined) throw new Error("no inner sequence");
      await expect.poll(() => layout(page).then((l) => l[0]?.clips.length), BOUND).toBe(1);
      await editorCaughtUp(page);
      const wholeLength = (await layout(page))[0]?.clips[0]?.[1] ?? 0;
      await expect(undoButton(page)).toHaveAccessibleName("Undo Compound clip");
      // The inner sequence's tab says how many compound clips play it (the tab's own name takes
      // the count's words: a tab's children are not exposed on their own).
      await expect(
        page
          .getByRole("tablist", { name: "Sequences" })
          .getByRole("tab", { name: /Compound clips using it: 1/ }),
      ).toHaveCount(1);
      // Its card in the bin is named after the sequence.
      await expect(mediaCard(page, inner.name)).toBeVisible();
      await snapshot(page, info, "the compound clip");

      // 2. Double-click it: the timeline shows what it plays, and the breadcrumb says so.
      const compound = (await tracksOf(page, outer.id))[0]?.items[0];
      if (compound === undefined) throw new Error("no compound clip");
      const onIt = clipBox(await geometryOf(page, outer.id), compound.id);
      await page.mouse.dblclick(onIt.x + 40, onIt.y);
      await expect.poll(() => shownId(page), BOUND).toBe(inner.id);
      await expect(breadcrumb(page).getByRole("button")).toHaveText([outer.name, inner.name]);
      await expect(breadcrumb(page).getByRole("button", { name: inner.name })).toHaveAttribute(
        "aria-current",
        "page",
      );
      expect(await violations(page, ".cw-compound-crumb")).toEqual([]);

      // 3. Trim the last clip inside by two seconds from its end (its linked sound follows).
      const insideBefore = await tracksOf(page, inner.id);
      const lastBefore = insideBefore[0]?.items.at(-1);
      if (lastBefore === undefined) throw new Error("no clip inside");
      // Not a drag, on purpose, and measured: at the default zoom (100 px/s) the last clip inside
      // ends at 21 s, so its end edge is at page x 2295 while the canvas ends at x 1435, and
      // `elementFromPoint` there is nothing. The edge cannot be grabbed without scrolling the
      // timeline first. The command is the one the drag sends; what the flow tests is what follows.
      await editorCall(page, "clip.trim", {
        item: lastBefore.id,
        edge: "end",
        delta: -2 * FLICKS,
      });
      await expect
        .poll(async () => (await tracksOf(page, inner.id))[0]?.items.at(-1)?.duration, BOUND)
        .toBeLessThan(lastBefore.duration);
      const trimmed = (await tracksOf(page, inner.id))[0]?.items.at(-1)?.duration ?? 0;

      // 4. Undo and redo with the keys: the trim goes and comes back, and the person stays inside.
      await shortcut(app, "Control+Z");
      await expect
        .poll(async () => (await tracksOf(page, inner.id))[0]?.items.at(-1)?.duration, BOUND)
        .toBe(lastBefore.duration);
      expect(await shownId(page)).toBe(inner.id);
      await expect(breadcrumb(page)).toBeVisible();
      await shortcut(app, "Control+Y");
      await expect
        .poll(async () => (await tracksOf(page, inner.id))[0]?.items.at(-1)?.duration, BOUND)
        .toBe(trimmed);
      expect(await shownId(page)).toBe(inner.id);

      // 5. Esc leaves: the outer sequence shows, the breadcrumb is gone, the compound clip is
      //    selected, and the clip has kept its length (it plays what is left of the sequence).
      await page.keyboard.press("Escape");
      await expect.poll(() => shownId(page), BOUND).toBe(outer.id);
      await expect(breadcrumb(page)).toHaveCount(0);
      expect((await layout(page))[0]?.clips[0]?.[1]).toBe(wholeLength);

      // 6. Break apart is off, and says why in words, because the sequence inside is now shorter
      //    than the clip. The menu passes axe.
      menu = await clipMenu(page, outer.id, compound.id);
      const row = menu.getByRole("menuitem", { name: "Break apart" });
      await expect(row).toBeDisabled();
      expect(await reasonOf(row)).toBe(
        "The sequence inside it is now shorter than the clip. Trim the clip to the sequence's length, or double-click it to edit inside.",
      );
      await expect(menu.getByRole("menuitem", { name: "Enter compound clip" })).toBeEnabled();
      expect(await violations(page, '[role="menu"]')).toEqual([]);
      await page.keyboard.press("Escape");
      await expect(page.getByRole("menu")).toHaveCount(0);

      // 6b. The compound clip kept its length and shows the mark for a sequence that ends early
      //     (a screenshot: the canvas is not readable). Fit to contents is on, is one undo step
      //     and makes the clip as long as the sequence; afterwards it is off ("already plays
      //     exactly"), and Break apart is on. Ctrl+Z puts the length back and the mark returns.
      await snapshot(page, info, "the length mark: the sequence ends before the clip");
      // The mark has its words: a named target over it, shown as a tooltip on hover.
      const word = page.getByRole("img", { name: /^The contents are shorter than the clip/ });
      // One on the picture's compound clip and one on its sound's.
      await expect(word).toHaveCount(2);
      await word.first().hover();
      await expect(page.getByRole("tooltip")).toContainText("Fit to contents");
      await page.keyboard.press("Escape");
      await expect(page.getByRole("tooltip")).toHaveCount(0);
      const insideLength = async () =>
        (await tracksOf(page, inner.id)).reduce(
          (end, t) => Math.max(end, ...t.items.map((i) => i.start + i.duration)),
          0,
        );
      menu = await clipMenu(page, outer.id, compound.id);
      await menu.getByRole("menuitem", { name: "Fit to contents" }).click();
      await expect
        .poll(async () => (await layout(page))[0]?.clips[0]?.[1], BOUND)
        .toBeCloseTo((await insideLength()) / FLICKS, 3);
      await expect(undoButton(page)).toHaveAccessibleName(/^Undo Trim clip/);
      await snapshot(page, info, "fitted: no length mark");
      await expect(word).toHaveCount(0);
      menu = await clipMenu(page, outer.id, compound.id);
      await expect(menu.getByRole("menuitem", { name: "Fit to contents" })).toBeDisabled();
      expect(await reasonOf(menu.getByRole("menuitem", { name: "Fit to contents" }))).toBe(
        "It already plays exactly the sequence inside it.",
      );
      await expect(menu.getByRole("menuitem", { name: "Break apart" })).toBeEnabled();
      await page.keyboard.press("Escape");
      await shortcut(app, "Control+Z");
      await expect
        .poll(async () => (await layout(page))[0]?.clips[0]?.[1], BOUND)
        .toBeCloseTo(wholeLength, 3);

      // 7. Undo the trim (it is the last step), and Break apart works: its key puts the two clips
      //    and their sounds back where they were, and the inner sequence goes with the clip.
      await shortcut(app, "Control+Z");
      await expect
        .poll(async () => (await tracksOf(page, inner.id))[0]?.items.at(-1)?.duration, BOUND)
        .toBe(lastBefore.duration);
      await page.mouse.click(onIt.x + 40, onIt.y);
      await page.keyboard.press("Alt+Shift+g");
      await expect.poll(() => layout(page), BOUND).toEqual(original);
      await expect.poll(async () => (await sequences(page)).length, BOUND).toBe(1);
      await expect(undoButton(page)).toHaveAccessibleName("Undo Break apart");

      // 8. Undo brings the compound clip back; go in again and undo its creation from inside:
      //    the sequence the person was in is gone, so they are back in the one it was made in.
      await shortcut(app, "Control+Z");
      await expect.poll(async () => (await sequences(page)).length, BOUND).toBe(2);
      const again = (await tracksOf(page, outer.id))[0]?.items[0];
      if (again === undefined) throw new Error("no compound clip after undo");
      const backOn = clipBox(await geometryOf(page, outer.id), again.id);
      await page.mouse.dblclick(backOn.x + 40, backOn.y);
      await expect.poll(() => shownId(page), BOUND).toBe(inner.id);
      await expect(breadcrumb(page)).toBeVisible();
      await shortcut(app, "Control+Z");
      await expect.poll(async () => (await sequences(page)).length, BOUND).toBe(1);
      await expect.poll(() => shownId(page), BOUND).toBe(outer.id);
      await expect(breadcrumb(page)).toHaveCount(0);
      await expect.poll(() => layout(page), BOUND).toEqual(original);

      // 9. Redo, enter, and drop the compound clip's own card on the timeline it plays: a
      //    sequence cannot play itself, and the person is told so.
      await shortcut(app, "Control+Y");
      await expect.poll(async () => (await sequences(page)).length, BOUND).toBe(2);
      const third = (await tracksOf(page, outer.id))[0]?.items[0];
      if (third === undefined) throw new Error("no compound clip after redo");
      const last = clipBox(await geometryOf(page, outer.id), third.id);
      await page.mouse.dblclick(last.x + 40, last.y);
      await expect.poll(() => shownId(page), BOUND).toBe(inner.id);
      const innerName = (await sequences(page)).find((s) => s.id === inner.id)?.name ?? inner.name;
      const before = await tracksOf(page, inner.id);
      await dropCard(page, innerName, "V1", 0);
      await expect(toast(page, "Clip not added")).toContainText("cannot play itself");
      expect(await tracksOf(page, inner.id)).toEqual(before);
      await snapshot(page, info, "a sequence dropped onto itself");
    } finally {
      await close();
      work.remove();
    }
  });
});
