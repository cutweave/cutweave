// SPDX-License-Identifier: GPL-3.0-or-later
// F65 Your own export preset, Open file and the finished-export notification (docs/user-flows.md,
// WP-2G.04b): put a clip on the timeline; File > Export…: a MOV preset makes the save dialog offer
// MOV; change the size and quality under Advanced and save them as a preset under a name (the
// picker lists it under "Your presets" and chooses it); export with it and minimize the window:
// the OS notification says the export is complete; back in the app, the Exports panel opens the
// file from its row and from the row's menu, and the file has the preset's size; with
// Settings > Notifications > Finished exports off, the next export is not announced; an export
// queued into a folder that is then removed fails, and its row shows the engine's error code
// before the message (ADR-0038); "Copy error" on that row puts the code and the message on the
// OS clipboard, which is read back here (#248); delete the preset in the dialog and bring
// it back with Undo; save, quit and start the app again: the preset is still under "Your
// presets" and the failed export still shows its code.
// Needs the FFmpeg engine and the corpus (`just corpus`); without them the flow skips and says
// why. Stubbed, in main, at the edge of the OS only: the save dialog, the shell's "open with the
// default app" and the notification the OS would draw.
import { mkdirSync, rmSync } from "node:fs";
import path from "node:path";
import type { ElectronApplication, Locator, Page } from "@playwright/test";
import { expect, test } from "../fixtures.ts";
import { copyCorpusClips, corpusDir, ffprobePath, probe } from "./export-helpers.ts";
import {
  chooseMenu,
  closeSettings,
  createProject,
  dropCard,
  editorCaughtUp,
  hasRealEngine,
  launchFlowApp,
  layout,
  mediaCards,
  openRecent,
  openSettingsPage,
  pickFiles,
  profileDir,
  removeDir,
  shortcut,
  snapshot,
  timelineCanvas,
  toast,
  windowDirty,
  workspace,
} from "./helpers.ts";
import { chooseOption, expectSelected, openSelect, selectTrigger } from "./select.ts";

const CLIP = "h264_1080p60.mp4";
const BOUND = { timeout: 15_000 };
const EXPORT_BOUND = { timeout: 120_000 };

interface SaveAsk {
  defaultPath: string | undefined;
  filters: { name: string; extensions: string[] }[];
}

declare global {
  /** What the stubbed OS edges of this flow were asked to do (installed by `stubOs`). */
  var __cutweaveFlowF65:
    | { opened: string[]; notices: { title: string; body: string }[]; saves: SaveAsk[] }
    | undefined;
}

/**
 * The OS is not ours: the save dialog answers with the path it was offered, `shell.openPath`
 * records the file instead of starting a player, and a notification is recorded instead of drawn
 * (the app still decides whether to show one).
 */
async function stubOs(app: ElectronApplication) {
  await app.evaluate(({ dialog, shell, Notification }) => {
    const seen = { opened: [], notices: [], saves: [] } as NonNullable<
      typeof globalThis.__cutweaveFlowF65
    >;
    globalThis.__cutweaveFlowF65 = seen;
    dialog.showSaveDialog = (async (...args: unknown[]) => {
      const options = (args.length > 1 ? args[1] : args[0]) as SaveAsk;
      seen.saves.push({ defaultPath: options.defaultPath, filters: options.filters });
      return { canceled: false, filePath: options.defaultPath ?? "" };
    }) as typeof dialog.showSaveDialog;
    shell.openPath = async (target: string) => {
      seen.opened.push(target);
      return "";
    };
    Notification.isSupported = () => true;
    Notification.prototype.show = function show(this: { title: string; body: string }) {
      seen.notices.push({ title: this.title, body: this.body });
    };
  });
  const read = () =>
    app.evaluate(() => globalThis.__cutweaveFlowF65 ?? { opened: [], notices: [], saves: [] });
  return {
    opened: async () => (await read()).opened,
    notices: async () => (await read()).notices,
    saves: async () => (await read()).saves,
  };
}

/** The person minimizes the editor window (the OS's own button), or brings it back. */
async function minimize(app: ElectronApplication, minimized: boolean): Promise<void> {
  await app.evaluate(({ BrowserWindow }, minimized) => {
    const win = BrowserWindow.getAllWindows().find(
      (w) => !w.webContents.getURL().endsWith("/popout.html"),
    );
    if (win === undefined) throw new Error("no editor window");
    if (minimized) {
      win.minimize();
    } else {
      win.restore();
      win.focus();
    }
  }, minimized);
  await expect
    .poll(() =>
      app.evaluate(({ BrowserWindow }) =>
        BrowserWindow.getAllWindows().some(
          (w) => !w.webContents.getURL().endsWith("/popout.html") && w.isMinimized(),
        ),
      ),
    )
    .toBe(minimized);
}

/**
 * View > Panels > Exports, with real clicks. The item is a checkbox: when the panel is already
 * open (the layout came back with the project), the menu is closed again instead.
 */
async function openExportsPanel(page: Page): Promise<Locator> {
  await page
    .getByRole("menubar", { name: "Application menu" })
    .getByRole("menuitem", { name: "View", exact: true })
    .click();
  await page.getByRole("menu", { name: "View" }).getByRole("menuitem", { name: "Panels" }).click();
  const item = page
    .getByRole("menu", { name: "Panels" })
    .getByRole("menuitemcheckbox", { name: "Exports", exact: true });
  await expect(item).toBeVisible();
  if ((await item.getAttribute("aria-checked")) === "true") {
    await page.keyboard.press("Escape");
    await page.keyboard.press("Escape");
    await expect(item).toBeHidden();
  } else {
    await item.click();
  }
  const panel = page.getByTestId("export-queue");
  await expect(panel).toBeVisible();
  return panel;
}

/** A failed row's reason: the engine's error code as code text, then the message. */
async function expectFailure(row: Locator, code: string): Promise<void> {
  const why = row.getByRole("alert");
  await expect(why.locator("code")).toHaveText(code);
  await expect(why).toContainText(/Failed: .*lost\.mp4/);
}

const norm = (p: string) => p.replace(/\\/g, "/").toLowerCase();

test.describe("F65 your own export preset, Open file and the notification", () => {
  test.skip(!hasRealEngine, "cutweave-engine-serve is not built");

  test("save the dialog's settings as a preset, export in the background, open the file", async () => {
    test.setTimeout(420_000);
    const info = test.info();
    const corpus = corpusDir();
    test.skip(corpus === null, "the corpus is not fetched (just corpus)");
    const ffprobe = ffprobePath();
    const work = workspace();
    const home = profileDir();
    const launched = await launchFlowApp(work, home, { realMedia: true });
    const { app, page } = launched;
    let close = launched.close;
    try {
      const dialog = page.getByRole("dialog", { name: "Export video" });
      /** The presets under "Your presets" in the open preset list. */
      const yours = (list: Locator): Locator =>
        list.getByRole("group", { name: "Your presets", exact: true }).getByRole("menuitemradio");
      await createProject(app, page, "Own", work.dir);
      const os = await stubOs(app);

      // One clip on the timeline.
      const files = copyCorpusClips(corpus ?? "", work.media, [CLIP]);
      await pickFiles(app, files);
      await page.getByRole("button", { name: "Import", exact: true }).click();
      const refused = page.getByText(/not imported/).first();
      await expect(mediaCards(page).first().or(refused)).toBeVisible();
      test.skip(
        await refused.isVisible(),
        "this engine cannot read media; build it with FFmpeg and the real media wiring (WP-1I.05)",
      );
      await timelineCanvas(page).locator("canvas").focus();
      await dropCard(page, CLIP, "V1", 0);
      await expect.poll(async () => ((await layout(page))[0]?.clips ?? []).length, BOUND).toBe(1);
      await editorCaughtUp(page);

      // File > Export…: a preset that writes MOV makes the save dialog offer MOV.
      await chooseMenu(page, app, "File", "Export…");
      await expect(dialog).toBeVisible();
      await chooseOption(dialog, "Preset", "ProRes 422 HQ");
      await expect(dialog.getByLabel("Save to")).toHaveValue(/\.mov$/);
      await dialog.getByRole("button", { name: "Choose…" }).click();
      await expect.poll(async () => (await os.saves()).length, BOUND).toBe(1);
      const asked = (await os.saves())[0];
      expect(asked?.filters).toEqual([{ name: "QuickTime movie", extensions: ["mov"] }]);
      expect(norm(asked?.defaultPath ?? "")).toBe(norm(path.join(work.dir, "Own", "Own.mov")));
      await expect(dialog.getByLabel("Save to")).toHaveValue(/Own\.mov$/);

      // The general preset at 1280 × 720 and Low quality, saved as "Review copy".
      await chooseOption(dialog, "Preset", "H.264 MP4 1080p");
      await dialog.getByRole("button", { name: "Advanced" }).click();
      await dialog.getByLabel("Width", { exact: true }).fill("1280");
      await dialog.getByLabel("Height", { exact: true }).fill("720");
      await dialog.getByRole("radio", { name: "Low" }).click();
      await dialog.getByRole("button", { name: "Save as preset…" }).click();
      const name = dialog.getByLabel("Preset name");
      await expect(name).toBeFocused();
      // Enter with no name asks for one; it does not start the export.
      await page.keyboard.press("Enter");
      await expect(dialog.getByText("Type a name for the preset.")).toBeVisible();
      const box = await dialog.boundingBox();
      const view = await page.evaluate(() => window.innerHeight);
      expect(box?.height ?? 0).toBeLessThanOrEqual(view * 0.6 + 1);
      await snapshot(page, info, "save as preset");
      await page.keyboard.type("Review copy");
      await page.keyboard.press("Enter");
      await expect(toast(page, "Preset saved")).toContainText(
        "Review copy is under Your presets.",
        BOUND,
      );
      await expect(name).toBeHidden();
      await expectSelected(dialog, "Preset", "Review copy");
      const list = await openSelect(dialog, "Preset");
      await expect(yours(list)).toHaveText(["Review copy"]);
      await page.keyboard.press("Escape");
      await expect(list).toBeHidden();
      await expect(dialog.getByTestId("export-summary")).toContainText("1280 × 720", BOUND);
      await expect(dialog.getByRole("button", { name: "Delete this preset" })).toBeVisible();
      await snapshot(page, info, "own preset chosen");

      // Export with it and minimize the window: the OS notification says it is complete.
      const first = path.join(work.dir, "Own", "review.mp4");
      await dialog.getByLabel("Save to").fill(first);
      await dialog.getByRole("button", { name: "Export", exact: true }).click();
      await minimize(app, true);
      await expect
        .poll(os.notices, EXPORT_BOUND)
        .toEqual([{ title: "Export complete", body: "review.mp4" }]);
      await minimize(app, false);

      // The Exports panel: open the file from its row's button and from the row's menu.
      const panel = await openExportsPanel(page);
      const row = panel.getByRole("listitem", { name: "review.mp4, Done" });
      await expect(row).toBeVisible(BOUND);
      await row.getByRole("button", { name: "Open file" }).click();
      await expect.poll(async () => (await os.opened()).map(norm), BOUND).toEqual([norm(first)]);
      await row.click({ button: "right" });
      await page
        .getByRole("menu", { name: "Export actions for review.mp4" })
        .getByRole("menuitem", { name: "Open file" })
        .click();
      await expect
        .poll(async () => (await os.opened()).map(norm), BOUND)
        .toEqual([norm(first), norm(first)]);
      await snapshot(page, info, "open file");
      if (ffprobe === null) {
        info.annotations.push({ type: "note", description: "ffprobe is not on this machine" });
      } else {
        const probed = probe(ffprobe, first);
        expect(probed.video).toMatchObject({ codec: "h264", width: 1280, height: 720 });
        info.annotations.push({ type: "ffprobe", description: JSON.stringify(probed) });
      }

      // Settings > Notifications: the two export rows; with Finished exports off, the next
      // export is not announced.
      const settings = await openSettingsPage(page, app, "Notifications");
      const announce = settings.getByRole("switch", { name: "Finished exports" });
      await expect(announce).toHaveAttribute("aria-checked", "true");
      await expect(settings.getByRole("switch", { name: "Export sound" })).toHaveAttribute(
        "aria-checked",
        "false",
      );
      await announce.click();
      await expect(announce).toHaveAttribute("aria-checked", "false");
      await snapshot(page, info, "notification settings");
      await closeSettings(settings);
      await shortcut(app, "Control+M");
      await expect(dialog).toBeVisible();
      // The dialog starts at the preset used last: the person's own.
      await expectSelected(dialog, "Preset", "Review copy");
      const second = path.join(work.dir, "Own", "quiet.mp4");
      await dialog.getByLabel("Save to").fill(second);
      await dialog.getByRole("button", { name: "Export", exact: true }).click();
      await minimize(app, true);
      // The panel's rows are read while the window is minimized: no click, no paint needed.
      await expect
        .poll(() => panel.locator('li[data-state="succeeded"]').count(), EXPORT_BOUND)
        .toBe(2);
      await minimize(app, false);
      await expect(panel.getByRole("listitem", { name: "quiet.mp4, Done" })).toBeVisible(BOUND);
      expect(await os.notices()).toHaveLength(1);

      // An export that cannot be written: queue it into a folder while the queue is paused,
      // remove the folder (as in the file manager) and resume. The row says why: the engine's
      // error code, then the message.
      const drafts = path.join(work.dir, "Own", "drafts");
      mkdirSync(drafts);
      await panel.getByRole("button", { name: "Pause the queue" }).click();
      await expect(panel.getByRole("button", { name: "Resume the queue" })).toBeVisible(BOUND);
      await shortcut(app, "Control+M");
      await expect(dialog).toBeVisible();
      await dialog.getByLabel("Save to").fill(path.join(drafts, "lost.mp4"));
      await dialog.getByRole("button", { name: "Add to queue" }).click();
      await expect(dialog).toBeHidden();
      await expect(panel.getByRole("listitem", { name: "lost.mp4, Waiting" })).toBeVisible(BOUND);
      rmSync(drafts, { recursive: true });
      await panel.getByRole("button", { name: "Resume the queue" }).click();
      const lost = panel.getByRole("listitem", { name: "lost.mp4, Failed" });
      await expect(lost).toBeVisible(EXPORT_BOUND);
      await expectFailure(lost, "output_unwritable");
      await expect(lost.getByRole("button", { name: "Retry export" })).toBeVisible();
      await snapshot(page, info, "failed export with its code");

      // "Copy error" on that row, and the clipboard read back (#248). The clipboard is the OS's,
      // not a stub, and it starts with something else on it, so nothing here passes on an
      // untouched clipboard: the app denies the page every permission, and the text lands only
      // because main writes it over `clipboard:writeText`.
      await app.evaluate(({ clipboard }) => clipboard.writeText("not copied yet"));
      await lost.click({ button: "right" });
      await page
        .getByRole("menu", { name: "Export actions for lost.mp4" })
        .getByRole("menuitem", { name: "Copy error" })
        .click();
      await expect
        .poll(() => app.evaluate(({ clipboard }) => clipboard.readText()), BOUND)
        .toMatch(/^output_unwritable: .*lost\.mp4/);

      // Delete the preset in the dialog; Undo brings it back.
      await shortcut(app, "Control+M");
      await expect(dialog).toBeVisible();
      await expectSelected(dialog, "Preset", "Review copy");
      await dialog.getByRole("button", { name: "Delete this preset" }).click();
      const deleted = dialog.getByTestId("export-preset-deleted");
      await expect(deleted).toContainText("Deleted your preset “Review copy”.", BOUND);
      await expectSelected(dialog, "Preset", "H.264 MP4 1080p");
      const after = await openSelect(dialog, "Preset");
      await expect(after.getByRole("group", { name: "Your presets", exact: true })).toHaveCount(0);
      await page.keyboard.press("Escape");
      await expect(after).toBeHidden();
      await expect(dialog.getByRole("button", { name: "Delete this preset" })).toBeHidden();
      await deleted.getByRole("button", { name: "Undo" }).click();
      await expectSelected(dialog, "Preset", "Review copy", BOUND);
      const back = await openSelect(dialog, "Preset");
      await expect(yours(back)).toHaveText(["Review copy"]);
      await page.keyboard.press("Escape");
      await expect(back).toBeHidden();
      await expect(deleted).toBeHidden();

      // Save, quit and start again on the same profile: the preset is still the person's.
      await dialog.getByRole("button", { name: "Cancel", exact: true }).click();
      await expect(dialog).toBeHidden();
      await shortcut(app, "Control+S");
      await expect.poll(() => windowDirty(app), BOUND).toBe(false);
      const closed = app.waitForEvent("close");
      await chooseMenu(page, app, "File", "Exit");
      await closed;
      await launched.close();
      const relaunched = await launchFlowApp(work, home, { realMedia: true });
      close = relaunched.close;
      await openRecent(relaunched.page, "Own.cutweave");
      await expect(relaunched.page).toHaveTitle("Own — Cutweave");
      await expect
        .poll(async () => ((await layout(relaunched.page))[0]?.clips ?? []).length, BOUND)
        .toBe(1);
      await editorCaughtUp(relaunched.page);
      await shortcut(relaunched.app, "Control+M");
      const again = relaunched.page.getByRole("dialog", { name: "Export video" });
      await expect(again).toBeVisible();
      // The preset is still under "Your presets": choose it.
      await expect(selectTrigger(again, "Preset")).toBeVisible(BOUND);
      const kept = await openSelect(again, "Preset");
      await expect(
        kept.getByRole("group", { name: "Your presets", exact: true }).getByRole("menuitemradio"),
      ).toHaveText(["Review copy"], BOUND);
      await kept.getByRole("menuitemradio", { name: "Review copy", exact: true }).click();
      await expect(kept).toBeHidden();
      await expectSelected(again, "Preset", "Review copy");
      await expect(again.getByTestId("export-summary")).toContainText("1280 × 720", BOUND);
      await snapshot(relaunched.page, info, "preset after relaunch");
      // The queue is the project's: the failed export is still listed, with its code.
      await again.getByRole("button", { name: "Cancel", exact: true }).click();
      await expect(again).toBeHidden();
      const reopened = await openExportsPanel(relaunched.page);
      const still = reopened.getByRole("listitem", { name: "lost.mp4, Failed" });
      await expect(still).toBeVisible(BOUND);
      await expectFailure(still, "output_unwritable");
    } finally {
      await close();
      work.remove();
      removeDir(home);
    }
  });
});
