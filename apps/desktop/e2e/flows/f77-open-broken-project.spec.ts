// SPDX-License-Identifier: GPL-3.0-or-later
// F77 Open a project whose file is broken (docs/user-flows.md, ADR-0058, issue #391): a project
// file can come from anyone (a collaborator, a template, a tool or an agent that wrote it), so
// the engine checks it when it opens. Save a project, then change its file on disk the way a
// tool might (a canvas 0 pixels wide, which this version never writes) and open it with File >
// Open project…. It opens, read-only: the banner says the file breaks Cutweave's rules, Save is
// off, and the file on disk is left byte for byte as it was. The OS folder picker is stubbed.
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
});
