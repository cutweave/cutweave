// SPDX-License-Identifier: GPL-3.0-or-later
// F73 A machine that cannot use the graphics card (docs/user-flows.md, ADR-0051, issue #232):
// the engine serves without a GPU device instead of exiting 11 during launch, so the editor opens
// and edits as usual and the title bar says why preview and export will be slow. The machine is
// made GPU-less the way the engine's own launch test does it — `CUTWEAVE_GPU` naming no adapter
// and `WGPU_BACKEND` naming another platform's backend, so the adapter search fails without
// loading a driver. Fault injection, like F11's kill; nothing about the app is stubbed.
//
// It runs the full engine (`realMedia`), because the GPU belongs to those subsystems: the stub
// media engine the other flows use has no renderer, so there is no device to fail and nothing to
// report. The engine is not built with FFmpeg here, so the editing step is one that needs no
// decoding — the sequence's own format, as F48 edits it — rather than an import.
import { editorHandle, editorState, expect, launchApp, test } from "../fixtures.ts";
import {
  createProject,
  dirtyDot,
  editorCaughtUp,
  engineChip,
  flowAppEnv,
  hasRealEngine,
  logProblems,
  sequenceFormat,
  shortcut,
  snapshot,
  toolbar,
  workspace,
} from "./helpers.ts";

/** The wgpu backend of another platform: no backend here, hence no adapter and no driver load. */
const NO_BACKEND_HERE = process.platform === "darwin" ? "dx12" : "metal";

test.describe("F73 engine without a usable GPU", () => {
  test.skip(!hasRealEngine, "cutweave-engine-serve is not built");

  test("the editor works and the title bar says the renderer is on the processor", async () => {
    const info = test.info();
    const work = workspace();
    const { app, page, mainLog, close } = await launchApp({
      ...flowAppEnv(work, { realMedia: true }),
      CUTWEAVE_GPU: "no-adapter-is-called-this",
      WGPU_BACKEND: NO_BACKEND_HERE,
    });
    try {
      // The window and the editor's test handle first: everything below reads the editor's own
      // state through it, and `launchFlowApp`, which normally does this, is not used here
      // because it waits for the "Engine connected" chip and this engine connects with a warning.
      await editorHandle(page);
      // The engine is up and the editor is connected: a start without a device is still a start.
      await expect
        .poll(async () => (await editorState(page)).connection, { timeout: 60_000 })
        .toBe("ready");
      await expect(page).toHaveTitle("Untitled — Cutweave");

      // The title bar warns, in the words that say why preview and export will be slow. It is
      // the engine's state, so it stays: nothing to dismiss, and nothing lost by reading it late.
      // The GPU opens on its own thread, so the report arrives after the ready line.
      await expect(engineChip(page)).toHaveText(
        "No graphics card: preview and export render on the processor, slowly",
        { timeout: 30_000 },
      );
      await snapshot(page, info, "engine without a gpu");

      // And the person gets on with the work: a new project, then its sequence's frame rate in
      // the Inspector with nothing selected — an edit the engine applies and can undo, and one
      // that needs no media (an untitled document has no sequence to edit).
      await createProject(app, page, "NoGpu", work.dir);
      const panel = page.getByTestId("sequence-inspector");
      await expect(panel).toBeVisible({ timeout: 30_000 });
      await panel.getByLabel("Frame rate").selectOption({ label: "24 fps" });
      await expect
        .poll(async () => (await sequenceFormat(page)).frame_rate, { timeout: 30_000 })
        .toEqual({ num: 24, den: 1 });
      await editorCaughtUp(page);
      await expect(toolbar(page).getByRole("button", { name: "Undo" })).toBeEnabled();

      // Save before the flow ends. Not tidiness and not part of the claim: quitting with
      // unsaved changes hangs the app (issue #305 — the engine exits in a second, the Electron
      // processes stay, and it happens with a working GPU too), so a flow that left the edit
      // unsaved would fail on that bug instead of proving its own point. Leave the save in
      // until #305 is fixed.
      await shortcut(app, "Control+S");
      await expect(dirtyDot(page)).toBeHidden();

      // Nothing crashed on the way: a GPU that cannot be opened is a warning, not an error.
      expect(logProblems(mainLog)).toEqual([]);
    } finally {
      await close();
      work.remove();
    }
  });
});
