// SPDX-License-Identifier: GPL-3.0-or-later
// F76 Save layout as… (docs/user-flows.md, WP-2H.01b): a person closes the Inspector, saves the
// layout as "Review" from View > Save layout as…, switches to Long-form and back through the
// workspace menu, renames it, saves the project, quits, and finds the workspace as they left it;
// then deletes it. Real clicks on the real menu bar, the app's own dialogs and its workspace menu.
import type { Locator, Page } from "@playwright/test";
import { editorCall, expect, hasRealEngine, test } from "../fixtures.ts";
import {
  chooseMenu,
  createProject,
  dirtyDot,
  launchFlowApp,
  openRecent,
  profileDir,
  removeDir,
  shortcut,
  snapshot,
  workspace,
} from "./helpers.ts";

const BOUND = { timeout: 20_000 };

const panel = (page: Page, name: string): Locator =>
  page.getByRole("tabpanel", { name, exact: true });
const closeButton = (page: Page, name: string): Locator =>
  page.getByRole("button", { name: `Close ${name} panel`, exact: true });
/**
 * The title bar's workspace menu: an icon button named "Workspaces" until a workspace of the
 * person's own is showing, then a button named by that workspace (its visible name, with no
 * `aria-label` over it). The layout-grid icon finds it under either name.
 */
const workspaceMenu = (page: Page): Locator =>
  page
    .locator(".cw-topbar__group--center")
    .getByRole("button")
    .filter({ has: page.locator('[data-icon="layout-grid"]') });

/** View > `item`, with real clicks on the page's menu bar. */
async function viewMenu(page: Page, item: string): Promise<void> {
  await page
    .getByRole("menubar", { name: "Application menu" })
    .getByRole("menuitem", { name: "View", exact: true })
    .click();
  await page.getByRole("menu", { name: "View" }).getByRole("menuitem", { name: item }).click();
}

/** What the engine holds of the project's panel layout (`view.get`), read back. */
const storedLayout = async (page: Page) =>
  (
    await editorCall<{
      panel_layout: {
        v?: number;
        workspaceId?: string;
        customWorkspaces?: { id: string; name: string }[];
      } | null;
    }>(page, "view.get")
  ).panel_layout;

test.describe("F76 save layout as", () => {
  test.skip(!hasRealEngine, "cutweave-engine-serve is not built");
  // macOS keeps the native application menu, which Playwright cannot open (the same as F33).
  test.skip(process.platform === "darwin", "the page's menu bar is not shown on macOS");

  test("a layout is saved under a name, switched to, renamed, kept with the project and deleted", async () => {
    const info = test.info();
    const work = workspace();
    const home = profileDir();
    try {
      const first = await launchFlowApp(work, home);
      try {
        const { app, page } = first;
        await createProject(app, page, "Promo", work.dir);
        await expect(panel(page, "Inspector")).toBeVisible();

        // 1. Close the Inspector and save the layout as "Review".
        await closeButton(page, "Inspector").click();
        await expect(panel(page, "Inspector")).toHaveCount(0);
        await viewMenu(page, "Save layout as…");
        const dialog = page.getByRole("dialog", { name: "Save layout as…" });
        await expect(dialog).toBeVisible();
        // A name another workspace has is refused where the person can read it.
        await dialog.getByRole("textbox", { name: "Workspace name" }).fill("Long-form");
        await expect(dialog.getByRole("alert")).toContainText("already exists");
        await expect(dialog.getByRole("button", { name: "Save" })).toBeDisabled();
        await dialog.getByRole("textbox", { name: "Workspace name" }).fill("Review");
        await dialog.getByRole("button", { name: "Save" }).click();
        await expect(dialog).toBeHidden();
        // It is showing: its name is on the workspace menu, and the Inspector is still closed.
        await expect(workspaceMenu(page)).toHaveText("Review");
        await expect(panel(page, "Inspector")).toHaveCount(0);

        // 2. Long-form is the built-in with every panel; Review comes back from the menu.
        const builtins = page.getByRole("radiogroup", { name: "Workspace" });
        await builtins.getByRole("radio", { name: "Long-form" }).click();
        await expect(panel(page, "Inspector")).toBeVisible();
        await expect(workspaceMenu(page)).not.toHaveText("Review");
        await workspaceMenu(page).click();
        await page.getByRole("menuitemradio", { name: "Review" }).click();
        await expect(workspaceMenu(page)).toHaveText("Review");
        await expect(panel(page, "Inspector")).toHaveCount(0);
        await expect(panel(page, "Timeline")).toBeVisible();
        await snapshot(page, info, "Review showing");

        // 3. Rename it from the menu.
        await workspaceMenu(page).click();
        await page.getByRole("menuitem", { name: "Rename “Review”…" }).click();
        const rename = page.getByRole("dialog", { name: "Rename workspace" });
        await rename.getByRole("textbox", { name: "Workspace name" }).fill("Grade");
        await rename.getByRole("button", { name: "Rename" }).click();
        await expect(rename).toBeHidden();
        await expect(workspaceMenu(page)).toHaveText("Grade");

        // 4. The project carries it: the engine's panel layout names the workspace, still v1.
        await expect
          .poll(async () => (await storedLayout(page))?.customWorkspaces?.map((c) => c.name), BOUND)
          .toEqual(["Grade"]);
        const stored = await storedLayout(page);
        expect(stored?.v).toBe(1);
        expect(stored?.workspaceId).toMatch(/^custom-/);

        // 5. Save, quit, relaunch: the workspace is where it was left.
        await shortcut(app, "Control+S");
        await expect(dirtyDot(page)).toBeHidden();
        const closed = app.waitForEvent("close");
        await chooseMenu(page, app, "File", "Exit");
        await closed;
      } finally {
        await first.close();
      }

      const second = await launchFlowApp(work, home);
      try {
        const { page } = second;
        await openRecent(page, "Promo.cutweave");
        await expect(page).toHaveTitle("Promo — Cutweave");
        await expect(panel(page, "Timeline")).toBeVisible();
        await expect(workspaceMenu(page)).toHaveText("Grade", BOUND);
        await expect(panel(page, "Inspector")).toHaveCount(0);

        // 6. Delete it: after the question, Long-form shows and the name is gone from the menu.
        await workspaceMenu(page).click();
        await page.getByRole("menuitem", { name: "Delete “Grade”…" }).click();
        const sure = page.getByRole("dialog", { name: "Delete “Grade”?" });
        await expect(sure).toBeVisible();
        await sure.getByRole("button", { name: "Delete" }).click();
        await expect(sure).toBeHidden();
        await expect(
          page.getByRole("radiogroup", { name: "Workspace" }).getByRole("radio", {
            name: "Long-form",
          }),
        ).toBeChecked();
        await expect(panel(page, "Inspector")).toBeVisible();
        await workspaceMenu(page).click();
        await expect(page.getByRole("menuitemradio")).toHaveCount(0);
        await expect(page.getByRole("menuitem", { name: "Save layout as…" })).toBeVisible();
        await page.keyboard.press("Escape");
        await snapshot(page, info, "deleted");
      } finally {
        await second.close();
      }
    } finally {
      work.remove();
      removeDir(home);
    }
  });
});
