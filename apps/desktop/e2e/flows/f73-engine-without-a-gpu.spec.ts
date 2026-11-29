// SPDX-License-Identifier: GPL-3.0-or-later
// F73 A machine that cannot use the graphics card (docs/user-flows.md, ADR-0051, issue #232):
// the engine serves without a GPU device instead of exiting 11 during launch, so the editor opens
// and edits as usual and the title bar says why preview and export will be slow. The machine is
// made GPU-less the way the engine's own launch test does it — `CUTWEAVE_GPU` naming no adapter
// and `WGPU_BACKEND` naming another platform's backend, so the adapter search fails without
// loading a driver. Fault injection, like F11's kill; nothing about the app is stubbed.
import { editorState, expect, launchApp, test } from "../fixtures.ts";
import {
  DEMO_FILES,
  dropCard,
  editorCaughtUp,
  engineChip,
  flowAppEnv,
  hasRealEngine,
  importWithButton,
  layout,
  logProblems,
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
      ...flowAppEnv(work),
      CUTWEAVE_GPU: "no-adapter-is-called-this",
      WGPU_BACKEND: NO_BACKEND_HERE,
    });
    try {
      // The engine is up and the editor is connected: a start without a device is still a start.
      // (`launchFlowApp` is not used here because it waits for the "Engine connected" chip, and
      // this engine is connected with a warning instead.)
      await expect
        .poll(async () => (await editorState(page)).connection, { timeout: 60_000 })
        .toBe("ready");
      await expect(page).toHaveTitle("Untitled — Cutweave");

      // The title bar warns, in the words that say why preview and export will be slow. It is
      // the engine's state, so it stays: nothing to dismiss, and nothing lost by reading it late.
      await expect(engineChip(page)).toHaveText(
        "No graphics card: preview and export render on the processor, slowly",
      );
      await snapshot(page, info, "engine without a gpu");

      // And the person gets on with the work.
      await importWithButton(
        app,
        page,
        DEMO_FILES.map((f) => work.file(f)),
      );
      await dropCard(page, "interview.mp4", "V1", 1);
      await expect
        .poll(() => layout(page))
        .toEqual([
          { track: "V1", clips: [[1, 10]] },
          { track: "A1", clips: [[1, 10]] },
        ]);
      await editorCaughtUp(page);
      await expect(toolbar(page).getByRole("button", { name: "Undo" })).toBeEnabled();

      // Nothing crashed on the way: a missing GPU is a warning, not an error.
      expect(logProblems(mainLog)).toEqual([]);
    } finally {
      await close();
      work.remove();
    }
  });
});
