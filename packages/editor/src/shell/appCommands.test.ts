// SPDX-License-Identifier: GPL-3.0-or-later
// @vitest-environment jsdom
// WP-1M.09: the edit commands of the application menu. Cut, Copy and Paste go to the focused
// element wherever it is, because the window turns them into clipboard events the panels listen
// for. Select all has no such event, so it belongs to a text field alone: the Edit menu's item
// used to highlight the whole window's text with the timeline or the bin focused (issue #270).
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ProjectController } from "../session/projectController.ts";
import { runAppCommand } from "./appCommands.ts";

/** Menu deps whose edit bridge is a spy, as main's allowlisted IPC is. */
function deps(run: (action: string) => Promise<void>) {
  return {
    controller: {} as ProjectController,
    desktop: { edit: { run } } as unknown as Parameters<typeof runAppCommand>[1]["desktop"],
  };
}

afterEach(() => {
  document.body.replaceChildren();
});

describe("the Edit menu's commands", () => {
  it("selects all in the field that has the focus, and nothing at all without one", () => {
    const run = vi.fn(async () => undefined);
    const field = document.createElement("input");
    document.body.append(field);
    field.focus();
    runAppCommand("selectAll", deps(run));
    expect(run).toHaveBeenCalledWith("selectAll");

    // The timeline or the bin has the focus: the item has nothing to act on, and the window's
    // own text is never the answer.
    run.mockClear();
    field.blur();
    runAppCommand("selectAll", deps(run));
    expect(run).not.toHaveBeenCalled();
  });

  it("leaves Cut, Copy and Paste to the focused element either way", () => {
    const run = vi.fn(async () => undefined);
    for (const command of ["cut", "copy", "paste"] as const) {
      run.mockClear();
      runAppCommand(command, deps(run));
      expect(run, command).toHaveBeenCalledWith(command);
    }
  });
});
