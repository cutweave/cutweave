// SPDX-License-Identifier: GPL-3.0-or-later
// @vitest-environment jsdom
// WP-2H.01b: "Save layout as…", switching to, renaming and deleting a person's own workspaces,
// through the real shell: the View menu, the dialogs, the title bar's workspace menu.
import { defaultPreferences } from "@cutweave/preferences";
import { cleanup, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { createElement as h } from "react";
import { afterEach, beforeAll, beforeEach, describe, expect, it } from "vitest";
import { LAYOUT_SAVE_DELAY_MS } from "../dock/Dock.tsx";
import { binStore, initialBinState } from "../media/binStore.ts";
import { menuDialogStore } from "../menus/dialogs.ts";
import { prefsStore } from "../prefs/prefsStore.ts";
import { EditorShell } from "../shell/EditorShell.tsx";
import { toastStore } from "../state/toastStore.ts";
import { initialViewState, panelLayoutFrom, panelLayoutOf, viewStore } from "../state/viewStore.ts";
import { runWorkspaceCommand } from "./commands.ts";
import {
  deleteWorkspace,
  renameWorkspace,
  saveLayoutAs,
  workspaceNameProblem,
} from "./customWorkspaces.ts";
import { currentDock, openPanelsStore, resetDockHost } from "./dockHost.ts";

beforeAll(() => {
  class ResizeObserverStub {
    observe() {}
    unobserve() {}
    disconnect() {}
  }
  globalThis.ResizeObserver ??= ResizeObserverStub as unknown as typeof ResizeObserver;
  globalThis.matchMedia ??= ((query: string) => ({
    matches: false,
    media: query,
    addEventListener() {},
    removeEventListener() {},
    addListener() {},
    removeListener() {},
    dispatchEvent: () => false,
    onchange: null,
  })) as unknown as typeof matchMedia;
  Element.prototype.scrollIntoView ??= () => {};
});

beforeEach(() => {
  viewStore.setState({ ...initialViewState, layouts: {}, customWorkspaces: [] });
  prefsStore.setState({ values: defaultPreferences() });
  binStore.setState(initialBinState);
  toastStore.getState().clear();
  menuDialogStore.getState().close();
});

afterEach(() => {
  cleanup();
  resetDockHost();
  menuDialogStore.getState().close();
});

const region = (name: string) => screen.queryByRole("region", { name });
const closeButton = (name: string) => screen.getByRole("button", { name: `Close ${name} panel` });

async function allPanelsShown() {
  for (const name of ["Assets", "Preview", "Inspector", "Timeline"]) {
    expect(await screen.findByRole("region", { name })).toBeTruthy();
  }
}

type User = ReturnType<typeof userEvent.setup>;

/** View > Save layout as…, typing `name`, then Save. */
async function saveLayoutAsThroughMenu(user: User, name: string) {
  await user.click(screen.getByRole("menuitem", { name: "View" }));
  await user.click(await screen.findByRole("menuitem", { name: "Save layout as…" }));
  const dialog = await screen.findByRole("dialog", { name: "Save layout as…" });
  await user.type(within(dialog).getByRole("textbox", { name: "Workspace name" }), name);
  await user.click(within(dialog).getByRole("button", { name: "Save" }));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
}

/** The trigger is named "Workspaces" on a built-in, and by the workspace's own name on a saved one. */
async function openWorkspaceMenu(user: User, name = "Workspaces") {
  const trigger = screen.getAllByRole("button", { name })[0];
  if (trigger === undefined) throw new Error("no workspace menu");
  await user.click(trigger);
}

/** The flows mount the whole shell, and the first one also pays for cold imports. */
const SHELL_TEST_MS = 20_000;

describe("saving a layout as a workspace", () => {
  it(
    "keeps the panels as they are under a name, and switching away and back returns to them",
    async () => {
      const user = userEvent.setup();
      render(h(EditorShell));
      await allPanelsShown();
      await user.click(closeButton("Inspector"));
      await waitFor(() => expect(region("Inspector")).toBeNull());

      await saveLayoutAsThroughMenu(user, "Review");
      // The workspace is showing, with the layout it was saved from: Inspector still closed.
      expect(viewStore.getState().workspaceId).toMatch(/^custom-/);
      expect(viewStore.getState().customWorkspaces.map((c) => c.name)).toEqual(["Review"]);
      // Its accessible name is the visible one (WCAG 2.5.3, label in name), not "Workspaces".
      const trigger = await screen.findByRole("button", { name: "Review" });
      expect(trigger.getAttribute("aria-label")).toBeNull();
      expect(trigger.textContent).toContain("Review");
      expect(screen.queryByRole("button", { name: "Workspaces" })).toBeNull();
      expect(region("Inspector")).toBeNull();

      // Long-form is the built-in with every panel open.
      await user.click(screen.getByRole("radio", { name: "Long-form" }));
      expect(await screen.findByRole("region", { name: "Inspector" })).toBeTruthy();
      // A custom workspace is none of the segmented control's choices while it shows.

      await openWorkspaceMenu(user);
      await user.click(await screen.findByRole("menuitemradio", { name: "Review" }));
      await waitFor(() => expect(region("Inspector")).toBeNull());
      expect(region("Preview")).toBeTruthy();
    },
    SHELL_TEST_MS,
  );

  it(
    "saves the layout it was given, not the default, and a relaunch keeps it",
    async () => {
      const user = userEvent.setup();
      const first = render(h(EditorShell));
      await allPanelsShown();
      await user.click(closeButton("Assets"));
      await waitFor(() => expect(region("Assets")).toBeNull());
      await saveLayoutAsThroughMenu(user, "No bin");
      await waitFor(
        () => expect(Object.keys(viewStore.getState().layouts)).toContain(workspaceId()),
        {
          timeout: LAYOUT_SAVE_DELAY_MS * 10,
        },
      );
      first.unmount();
      resetDockHost();

      // A relaunch: the persisted part of the view store, read back.
      const { workspaceId: id, layouts, customWorkspaces, aspect } = viewStore.getState();
      const persisted = JSON.parse(
        JSON.stringify({ workspaceId: id, layouts, customWorkspaces, aspect }),
      );
      viewStore.setState({ ...initialViewState, ...persisted });
      render(h(EditorShell));
      await screen.findByRole("region", { name: "Timeline" });
      expect(region("Assets")).toBeNull();
      expect(openPanelsStore.getState().closed).toEqual(["assets"]);
      expect(screen.getByText("No bin")).toBeTruthy();
    },
    SHELL_TEST_MS,
  );

  it(
    "Reset layout returns a workspace of the person's own to the layout it was saved with",
    async () => {
      const user = userEvent.setup();
      render(h(EditorShell));
      await allPanelsShown();
      await user.click(closeButton("Inspector"));
      await waitFor(() => expect(region("Inspector")).toBeNull());
      await saveLayoutAsThroughMenu(user, "Review");

      // Edit it further, then reset: back to "Inspector closed", not to the built-in default.
      await user.click(closeButton("Assets"));
      await waitFor(() => expect(region("Assets")).toBeNull());
      await user.click(screen.getByRole("button", { name: "Reset layout" }));
      expect(await screen.findByRole("region", { name: "Assets" })).toBeTruthy();
      expect(region("Inspector")).toBeNull();
    },
    SHELL_TEST_MS,
  );

  it(
    "is carried by the project: another machine without it gets it from panel_layout",
    async () => {
      const user = userEvent.setup();
      render(h(EditorShell));
      await allPanelsShown();
      await saveLayoutAsThroughMenu(user, "Review");
      const blob = JSON.parse(JSON.stringify(panelLayoutOf(viewStore.getState())));
      expect(blob.v).toBe(1);
      expect(blob.customWorkspaces).toHaveLength(1);
      expect(panelLayoutFrom(blob)?.customWorkspaces[0]?.name).toBe("Review");

      // The other machine: it has no such workspace; the project's view arrives.
      viewStore.setState({ ...initialViewState, layouts: {}, customWorkspaces: [] });
      viewStore.getState().applyEngineView({ panel_layout: blob });
      expect(viewStore.getState().workspaceId).toBe(blob.workspaceId);
      expect(viewStore.getState().customWorkspaces.map((c) => c.name)).toEqual(["Review"]);
    },
    SHELL_TEST_MS,
  );
});

describe("the workspace menu", () => {
  it(
    "renames the workspace showing",
    async () => {
      const user = userEvent.setup();
      render(h(EditorShell));
      await allPanelsShown();
      await saveLayoutAsThroughMenu(user, "Review");
      await openWorkspaceMenu(user, "Review");
      await user.click(await screen.findByRole("menuitem", { name: "Rename “Review”…" }));
      const dialog = await screen.findByRole("dialog", { name: "Rename workspace" });
      const field = within(dialog).getByRole("textbox", { name: "Workspace name" });
      await user.clear(field);
      await user.type(field, "Grade");
      await user.click(within(dialog).getByRole("button", { name: "Rename" }));
      await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
      expect(viewStore.getState().customWorkspaces.map((c) => c.name)).toEqual(["Grade"]);
      expect(screen.getByText("Grade")).toBeTruthy();
    },
    SHELL_TEST_MS,
  );

  it(
    "deletes the workspace showing after asking, and Long-form takes over",
    async () => {
      const user = userEvent.setup();
      render(h(EditorShell));
      await allPanelsShown();
      await saveLayoutAsThroughMenu(user, "Review");
      await openWorkspaceMenu(user, "Review");
      await user.click(await screen.findByRole("menuitem", { name: "Delete “Review”…" }));
      const dialog = await screen.findByRole("dialog", { name: "Delete “Review”?" });
      // Nothing is gone until the person agrees.
      expect(viewStore.getState().customWorkspaces).toHaveLength(1);
      await user.click(within(dialog).getByRole("button", { name: "Delete" }));
      await waitFor(() => expect(viewStore.getState().customWorkspaces).toEqual([]));
      expect(viewStore.getState().workspaceId).toBe("long-form");
      expect(screen.getByRole("radio", { name: "Long-form" }).getAttribute("aria-checked")).toBe(
        "true",
      );
    },
    SHELL_TEST_MS,
  );

  it(
    "lists Rename and Delete off, with the reason a screen reader hears, while a built-in shows",
    async () => {
      const user = userEvent.setup();
      render(h(EditorShell));
      await allPanelsShown();
      await openWorkspaceMenu(user);
      expect(await screen.findByRole("menuitem", { name: "Save layout as…" })).toBeTruthy();
      const reason = "Short-form and Long-form stay as they are. Save a layout of your own first.";
      for (const name of ["Rename workspace…", "Delete workspace…"]) {
        const row = screen.getByRole("menuitem", { name });
        expect(row.getAttribute("aria-disabled")).toBe("true");
        const id = row.querySelector("[aria-describedby]")?.getAttribute("aria-describedby") ?? "";
        expect(document.getElementById(id)?.textContent, name).toBe(reason);
      }
      // The danger row is last, after a separator.
      const rows = screen.getAllByRole("menuitem").map((r) => r.textContent ?? "");
      expect(rows.at(-1)).toContain("Delete workspace…");
      expect(screen.getAllByRole("separator").length).toBeGreaterThan(0);
    },
    SHELL_TEST_MS,
  );

  it(
    "says why a name is refused and keeps the dialog open",
    async () => {
      const user = userEvent.setup();
      render(h(EditorShell));
      await allPanelsShown();
      await saveLayoutAsThroughMenu(user, "Review");

      await user.click(screen.getByRole("menuitem", { name: "View" }));
      await user.click(await screen.findByRole("menuitem", { name: "Save layout as…" }));
      const dialog = await screen.findByRole("dialog", { name: "Save layout as…" });
      const field = within(dialog).getByRole("textbox", { name: "Workspace name" });
      await user.type(field, "review");
      expect((await within(dialog).findByRole("alert")).textContent).toContain("already exists");
      expect(within(dialog).getByRole("button", { name: "Save" }).hasAttribute("disabled")).toBe(
        true,
      );
      await user.clear(field);
      await user.type(field, "Long-form");
      expect((await within(dialog).findByRole("alert")).textContent).toContain("already exists");
      expect(viewStore.getState().customWorkspaces).toHaveLength(1);
    },
    SHELL_TEST_MS,
  );
});

describe("the workspace commands", () => {
  it(
    "save, rename and delete by name, for scripts and the palette",
    async () => {
      render(h(EditorShell));
      await allPanelsShown();
      expect(currentDock()).not.toBeNull();
      expect(runWorkspaceCommand("workspace.save_layout_as", { name: "Edit" })).toBe(true);
      const id = viewStore.getState().workspaceId;
      expect(id).toMatch(/^custom-/);
      expect(
        runWorkspaceCommand("workspace.rename_workspace", { workspace: id, name: "Cut" }),
      ).toBe(true);
      expect(viewStore.getState().customWorkspaces.map((c) => c.name)).toEqual(["Cut"]);
      // A name another workspace has is refused, and nothing changes.
      expect(runWorkspaceCommand("workspace.save_layout_as", { name: "cut" })).toBe(false);
      expect(runWorkspaceCommand("workspace.save_layout_as", { name: "Short-form" })).toBe(false);
      expect(viewStore.getState().customWorkspaces).toHaveLength(1);
      // Built-ins and unknown ids cannot be renamed or deleted.
      expect(
        runWorkspaceCommand("workspace.rename_workspace", { workspace: "long-form", name: "X" }),
      ).toBe(false);
      expect(
        runWorkspaceCommand("workspace.delete_workspace", {
          workspace: "custom-nope",
          confirmed: true,
        }),
      ).toBe(false);
      // Delete asks first unless told it was asked.
      expect(runWorkspaceCommand("workspace.delete_workspace", { workspace: id })).toBe(true);
      expect(menuDialogStore.getState().dialog).toEqual({
        kind: "delete-workspace",
        workspace: id,
      });
      expect(viewStore.getState().customWorkspaces).toHaveLength(1);
      expect(
        runWorkspaceCommand("workspace.delete_workspace", { workspace: id, confirmed: true }),
      ).toBe(true);
      expect(viewStore.getState().customWorkspaces).toEqual([]);
    },
    SHELL_TEST_MS,
  );
});

describe("naming rules", () => {
  it("refuses blank names and the names of other workspaces in any case", () => {
    const customs = [
      { id: "custom-a", name: "Review", defaultAspect: "16:9" as const, layout: {} as never },
    ];
    expect(workspaceNameProblem("   ", customs)).toBe("empty");
    expect(workspaceNameProblem("review", customs)).toBe("taken");
    expect(workspaceNameProblem("REVIEW", customs, "custom-a")).toBeNull();
    expect(workspaceNameProblem("long-form", customs)).toBe("taken");
    expect(workspaceNameProblem("Colour", customs)).toBeNull();
  });

  it("does nothing without a dock", () => {
    expect(saveLayoutAs("Edit")).toEqual({ ok: false, problem: "no-dock" });
    expect(renameWorkspace("custom-a", "X")).toEqual({ ok: false, problem: "no-dock" });
    expect(deleteWorkspace("custom-a")).toBe(false);
  });
});

function workspaceId(): string {
  return viewStore.getState().workspaceId;
}
