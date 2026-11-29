// SPDX-License-Identifier: GPL-3.0-or-later
// @vitest-environment jsdom
// What a copy row writes with (#248). In the desktop app the page is granted no permission at
// all, so `navigator.clipboard.writeText` is refused there and nothing reached the clipboard;
// main's bridge writes it instead. A plain `vite` run has no bridge and the page's own clipboard
// is what there is, so both paths are checked here.
import { describe, expect, it, vi } from "vitest";
import type { DesktopBridge } from "../../session/desktop.ts";
import { copyText } from "./uiCommands.ts";

/** The page's clipboard, as the desktop shell answers it: refused, with nothing written. */
function deniedPageClipboard() {
  const writeText = vi.fn(async () => {
    throw new Error("Write permission denied");
  });
  vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText } });
  return writeText;
}

describe("copyText (#248)", () => {
  it("asks main's bridge when the desktop app offers one, and never the page", async () => {
    const page = deniedPageClipboard();
    const writeText = vi.fn(async () => undefined);
    const desktop = { clipboard: { writeText } } as unknown as DesktopBridge;
    await copyText("output_unwritable: writing the output failed", desktop);
    expect(writeText).toHaveBeenCalledWith("output_unwritable: writing the output failed");
    expect(page).not.toHaveBeenCalled();
    vi.unstubAllGlobals();
  });

  it("uses the page's own clipboard with no desktop shell and with an older bridge", async () => {
    const writeText = vi.fn(async () => undefined);
    vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText } });
    await copyText("00:00:04:12", null);
    // A desktop build from before this channel existed: the bridge is there, the clipboard is not.
    await copyText("D:/Footage/a.mp4", {} as DesktopBridge);
    expect(writeText.mock.calls).toEqual([["00:00:04:12"], ["D:/Footage/a.mp4"]]);
    vi.unstubAllGlobals();
  });

  it("lets a refusal from main through rather than reporting a copy that did not happen", async () => {
    const page = deniedPageClipboard();
    const writeText = vi.fn(async () => {
      throw new Error("invalid IPC call on clipboard:writeText");
    });
    const desktop = { clipboard: { writeText } } as unknown as DesktopBridge;
    await expect(copyText("x".repeat(10), desktop)).rejects.toThrow(/clipboard:writeText/);
    expect(page).not.toHaveBeenCalled();
    vi.unstubAllGlobals();
  });
});
