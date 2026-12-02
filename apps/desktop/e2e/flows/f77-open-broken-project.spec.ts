// SPDX-License-Identifier: GPL-3.0-or-later
// F77 Open a project whose file is broken (docs/user-flows.md, ADR-0058, issue #391): a project
// file can come from anyone (a collaborator, a template, a tool or an agent that wrote it), so
// the engine checks it when it opens. Save a project, then change its file on disk the way a
// tool might (a canvas 0 pixels wide, which this version never writes) and open it with File >
// Open project…. It opens, read-only: the banner says the file breaks Cutweave's rules, Save is
// off, and the file on disk is left byte for byte as it was. Then (#400) a project another
// computer has open, whose lock record a synced folder brings: refused, in words. The OS folder
// picker is stubbed.
import { readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { expect, test } from "../fixtures.ts";
import {
  chooseMenu,
  createProject,
  dirtyDot,
  hasRealEngine,
  importWithButton,
  launchFlowApp,
  mediaCards,
  pickFiles,
  recoveryDialog,
  shortcut,
  snapshot,
  toast,
  toolbar,
  workspace,
} from "./helpers.ts";

test.describe("F77 open a broken project", () => {
  test.skip(!hasRealEngine, "cutweave-engine-serve is not built");

  test("a project whose file breaks Cutweave's rules opens read-only and is left as it was", async () => {
    const info = test.info();
    const work = workspace();
    const { app, page, close } = await launchFlowApp(work);
    try {
      // A saved project with one file in it, then another project, so it is closed.
      const sent = await createProject(app, page, "Sent", work.dir);
      await importWithButton(app, page, [work.file("interview.mp4")]);
      await shortcut(app, "Control+S");
      await expect(dirtyDot(page)).toBeHidden();
      await createProject(app, page, "Mine", work.dir);

      // The file changes on disk the way another tool might write it: the default canvas is 0
      // pixels wide, which no version of Cutweave saves.
      const doc = JSON.parse(readFileSync(sent, "utf8")) as {
        settings: { default_format: { width: number } };
      };
      doc.settings.default_format.width = 0;
      writeFileSync(sent, `${JSON.stringify(doc, null, 2)}\n`);
      const broken = readFileSync(sent);

      // File > Open project…: the OS picker returns Sent's folder. It opens, not refused.
      await pickFiles(app, [path.join(work.dir, "Sent")]);
      await chooseMenu(page, app, "File", "Open project…");
      await expect(page).toHaveTitle("Sent — Cutweave");
      await expect(recoveryDialog(page).dialog).toBeHidden();
      // The project is shown as it is in the file.
      await expect(mediaCards(page)).toHaveCount(1);

      // The banner says it is read-only and why: the file, not a newer version.
      const banner = page.getByRole("status").filter({ hasText: "Read-only project" });
      await expect(banner).toBeVisible();
      await expect(banner).toContainText("This project file breaks rules Cutweave relies on");
      await expect(banner).not.toContainText("newer version");
      await expect(banner.getByRole("button", { name: "Save as…" })).toBeVisible();
      await snapshot(page, info, "broken project read-only");

      // Editing is off: Undo in the top bar, and Save in the File menu.
      await expect(toolbar(page).getByRole("button", { name: "Undo" })).toBeDisabled();
      if (process.platform !== "darwin") {
        await page
          .getByRole("menubar", { name: "Application menu" })
          .getByRole("menuitem", { name: "File", exact: true })
          .click();
        const file = page.getByRole("menu", { name: "File" });
        await expect(file.getByRole("menuitem", { name: /^Save(\s+Ctrl\+S)?$/ })).toBeDisabled();
        await expect(file.getByRole("menuitem", { name: /^Save as…/ })).toBeEnabled();
        await page.keyboard.press("Escape");
        await expect(file).toBeHidden();
      }

      // Ctrl+S does nothing: the file on disk is byte for byte what was opened.
      await shortcut(app, "Control+S");
      await expect(dirtyDot(page)).toBeHidden();
      await expect(banner).toBeVisible();
      expect(readFileSync(sent).equals(broken)).toBe(true);
    } finally {
      await close();
      work.remove();
    }
  });

  // #400: a project in a folder synced between two computers carries the other computer's lock
  // while it is open there. Opening it here is refused, and the toast says so in words: no
  // process id, computer name or time, and no "take over the lock" the toast cannot offer.
  test("a project another computer has open is not opened, and the toast says why in words", async () => {
    const info = test.info();
    const work = workspace();
    const { app, page, close } = await launchFlowApp(work);
    try {
      // A saved project, then another, so the first is closed and its lock released.
      const synced = await createProject(app, page, "Synced", work.dir);
      await createProject(app, page, "Mine", work.dir);

      // The other computer opens it: its lock record arrives in the synced folder.
      const lock = path.join(path.dirname(synced), ".cutweave", "lock");
      writeFileSync(lock, JSON.stringify({ pid: 4182, host: "OFFICE-PC", started: 1767225600 }));

      // File > Open project…: the OS picker returns Synced's folder. It is refused.
      await pickFiles(app, [path.dirname(synced)]);
      await chooseMenu(page, app, "File", "Open project…");
      const note = toast(page, "Project not opened");
      await expect(note).toBeVisible();
      await expect(note).toContainText(
        "It is open on another computer, or was not closed there. Close it on that computer, then try again.",
      );
      for (const leaked of ["OFFICE-PC", "4182", "1767225600", "take over", "The engine said"]) {
        await expect(note).not.toContainText(leaked);
      }
      await snapshot(page, info, "project locked elsewhere");
      // Nothing changed here: Mine is still the open project.
      await expect(page).toHaveTitle("Mine — Cutweave");
    } finally {
      await close();
      work.remove();
    }
  });
});
