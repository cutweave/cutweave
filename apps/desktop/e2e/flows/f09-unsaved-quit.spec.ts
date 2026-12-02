// SPDX-License-Identifier: GPL-3.0-or-later
// F9 Unsaved changes on quit (docs/user-flows.md; WP-1M.07's close guard), as a person does it:
// edit, quit with File > Exit, and answer the editor's "Save changes to …?" dialog. Cancel keeps
// the app and the edit; Save quits with the edit on disk; Discard quits without it. The same
// dialog handling is what every e2e teardown uses (`quitApp` in fixtures.ts), so a test that
// leaves a project dirty never leaves a window waiting for someone to click.
//
// The last test is the state issue #367 reported, which no flow covered because it needs F9's
// unsaved quit and F11's dying engine at once: the engine has failed for good, so neither Save
// nor Discard can run, and the close used to be dropped in silence — the window could not be
// closed at all. The person is now told and closes on their word, and the edits come back from
// the recovery journal the next time the project opens (the F12 mechanism).
import { readFileSync } from "node:fs";
import type { ElectronApplication, Page } from "@playwright/test";
import {
  engineStatus,
  engineStoppedPrompt,
  expect,
  killEngine,
  quitApp,
  test,
  unsavedPrompt,
} from "../fixtures.ts";
import {
  chooseMenu,
  createProject,
  dirtyDot,
  hasRealEngine,
  importWithButton,
  launchFlowApp,
  mediaCards,
  openRecent,
  profileDir,
  recoveryDialog,
  removeDir,
  snapshot,
  type Workspace,
  waitProfileFree,
  windowDirty,
  workspace,
} from "./helpers.ts";

/** Media in the project document on disk. */
function mediaOnDisk(doc: string): number {
  const saved = JSON.parse(readFileSync(doc, "utf8")) as { media: Record<string, unknown> };
  return Object.keys(saved.media).length;
}

/** One edit (an import from the media bin); waits until the dot shows it and main knows. */
async function editUnsaved(app: ElectronApplication, page: Page, work: Workspace) {
  await importWithButton(app, page, [work.file("interview.mp4")]);
  await expect(dirtyDot(page)).toBeVisible();
  await expect.poll(() => windowDirty(app)).toBe(true);
}

test.describe("F9 unsaved changes on quit", () => {
  test.skip(!hasRealEngine, "cutweave-engine-serve is not built");

  test("the dialog asks; Cancel keeps the app and the edit; Save quits with the edit saved", async () => {
    const work = workspace();
    const { app, page, mainLog, close } = await launchFlowApp(work);
    try {
      const doc = await createProject(app, page, "Unsaved quit", work.dir);
      expect(mediaOnDisk(doc)).toBe(0);
      await editUnsaved(app, page, work);

      // File > Exit: the editor asks instead of closing.
      await chooseMenu(page, app, "File", "Exit");
      const prompt = unsavedPrompt(page);
      await expect(prompt.dialog).toBeVisible();
      await expect(prompt.dialog).toHaveAccessibleName("Save changes to Unsaved quit?");
      await expect(prompt.save).toBeVisible();
      await expect(prompt.discard).toBeVisible();

      // Cancel: nothing closes and the edit is still unsaved.
      await prompt.cancel.click();
      await expect(prompt.dialog).toBeHidden();
      expect(app.process().exitCode).toBeNull();
      await expect(dirtyDot(page)).toBeVisible();
      expect(mediaOnDisk(doc)).toBe(0);

      // Quit again and Save: the app exits and the document on disk has the media.
      await quitApp(app, page, "save", mainLog);
      expect(mediaOnDisk(doc)).toBe(1);
    } finally {
      await close();
      work.remove();
    }
  });

  test("Discard quits without writing the edit to the document", async () => {
    const work = workspace();
    const { app, page, mainLog, close } = await launchFlowApp(work);
    try {
      const doc = await createProject(app, page, "Discard quit", work.dir);
      await editUnsaved(app, page, work);

      await quitApp(app, page, "discard", mainLog);
      expect(mediaOnDisk(doc)).toBe(0);
    } finally {
      await close();
      work.remove();
    }
  });

  /**
   * The engine dies until the supervisor gives up on it (more than three crashes in 60 s, as
   * e2e/supervisor.spec.ts drives it), so `project.save` and `project.close` both have nobody to
   * answer them. Issue #367: the close used to be held for an answer that never came.
   */
  async function failEngineForGood(app: ElectronApplication): Promise<void> {
    // Main's own Restart / Quit message box is recorded instead of shown (a native dialog would
    // block the test); it is left unanswered, which is what a person ignoring it does.
    await app.evaluate(() => globalThis.__cutweaveTest?.captureEngineDialog());
    for (let generation = 2; generation <= 4; generation++) {
      await killEngine(app);
      await expect.poll(async () => (await engineStatus(app))?.generation).toBe(generation);
    }
    await killEngine(app);
    await expect.poll(async () => (await engineStatus(app))?.state).toBe("failed");
  }

  test("the engine stopped for good: closing says so, and the edits come back", async () => {
    const info = test.info();
    const work = workspace();
    const home = profileDir();
    try {
      const first = await launchFlowApp(work, home);
      try {
        const doc = await createProject(first.app, first.page, "Engine gone", work.dir);
        await editUnsaved(first.app, first.page, work);
        await failEngineForGood(first.app);
        // The edit is still unsaved, and main still holds a close for it.
        await expect(dirtyDot(first.page)).toBeVisible();
        await expect.poll(() => windowDirty(first.app)).toBe(true);

        // The blocked-editing dialog ("The engine stopped", WP-1L.03) covers the window, menu bar
        // included, so the person closes the window with its close button, which stays on top of the
        // page. Closing asks the notice, not "Save changes to …?": neither Save nor Discard could
        // be honoured with no engine to run them. This is the OS close request that button sends.
        await first.app.evaluate(({ BrowserWindow }) => {
          BrowserWindow.getAllWindows()
            .find((w) => !w.webContents.getURL().endsWith("/popout.html"))
            ?.close();
        });
        const notice = engineStoppedPrompt(first.page);
        await expect(notice.dialog).toBeVisible();
        await expect(notice.dialog).toContainText("Cutweave cannot save Engine gone");
        await expect(notice.dialog).toContainText("offered the next time you open this project");
        await expect(notice.restart).toBeVisible();
        await expect(unsavedPrompt(first.page).dialog).toBeHidden();
        await snapshot(first.page, info, "the engine stopped");
        expect(first.app.process().exitCode).toBeNull();

        // Close window closes it — which is the whole point: this window could not be closed.
        await notice.close.click();
        await expect.poll(() => first.page.isClosed()).toBe(true);
        // Nothing was saved on the way out; the edit lives in the journal, not in the document.
        expect(mediaOnDisk(doc)).toBe(0);
      } finally {
        await first.close();
      }

      // Open it again: the unsaved edit is offered back, and Restore brings it.
      await waitProfileFree(home);
      const second = await launchFlowApp(work, home);
      try {
        await openRecent(second.page, "Engine gone.cutweave");
        const recovery = recoveryDialog(second.page);
        await expect(recovery.dialog).toBeVisible();
        await expect(recovery.dialog).toContainText("Cutweave closed before Engine gone was saved");
        await snapshot(second.page, info, "the edits offered back");
        await recovery.restore.click();
        await expect(recovery.dialog).toBeHidden();
        await expect(mediaCards(second.page)).toHaveCount(1);
        await expect(dirtyDot(second.page)).toBeVisible();
      } finally {
        await second.close();
      }
    } finally {
      work.remove();
      removeDir(home);
    }
  });
});
