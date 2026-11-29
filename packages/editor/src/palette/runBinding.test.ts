// SPDX-License-Identifier: GPL-3.0-or-later
// @vitest-environment jsdom
// WP-2H.04b: a menu item for a command that needs input opens the palette's form; the same command
// from a key keeps telling the person where to find it.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { KeyBinding } from "../keymap/model.ts";
import { menuServices } from "../menus/defaults.ts";
import { toastStore } from "../state/toastStore.ts";
import { paletteStore } from "./paletteStore.ts";
import { runBinding } from "./runBinding.ts";

const binding = (command: string): KeyBinding => ({
  id: command,
  command,
  context: "global",
  keys: [],
  unverified: false,
  fixed: false,
});

beforeEach(() => {
  vi.spyOn(menuServices, "baseKeys").mockReturnValue({
    "engine.live": true,
    "project.readOnly": false,
  });
  paletteStore.setState({ open: false, pendingRun: null, askOnlyMissing: false });
});

afterEach(() => vi.restoreAllMocks());

describe("running a command that needs input", () => {
  it("from a menu opens the form for it, asking only for what is missing", async () => {
    const toasts = vi.spyOn(toastStore.getState(), "push");
    await runBinding(binding("track.add"), { fromMenu: true });
    expect(paletteStore.getState()).toMatchObject({
      open: true,
      askOnlyMissing: true,
      pendingRun: "track.add",
    });
    expect(toasts).not.toHaveBeenCalled();
  });

  it("from a key still says where to find it", async () => {
    const toasts = vi.spyOn(toastStore.getState(), "push");
    await runBinding(binding("track.add"));
    expect(paletteStore.getState().open).toBe(false);
    expect(toasts).toHaveBeenCalled();
  });
});
