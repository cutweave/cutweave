// SPDX-License-Identifier: GPL-3.0-or-later
// F15 An agent edits while the UI is open (docs/user-flows.md): the `cutweave` CLI attaches to
// the engine the app runs (through its run-file, as the actor `agent:cli`), adds a clip and trims
// it. The UI shows each change live, and Ctrl+Z in the UI undoes it. An agent opening another
// project switches the window to it, each project keeping its own view: a zoom the person made
// comes back with the project. The last half second before the switch is no longer lost
// (issue #253, ADR-0050), but the window is too short to drive from here: a `cutweave` run takes
// longer to reach the engine than the interval it would have to land inside, so what proves it is
// at the engine (`cutweave-ops`, `cutweave-engine`) and in `viewSync.test.ts`.
import { execFile } from "node:child_process";
import path from "node:path";
import { promisify } from "node:util";
import type { ElectronApplication, Page } from "@playwright/test";
import { editorCall, expect, test } from "../fixtures.ts";
import {
  cliBin,
  clickClip,
  createProject,
  dirtyDot,
  editorCaughtUp,
  freeMainTrack,
  hasCli,
  hasRealEngine,
  importWithButton,
  inspector,
  launchFlowApp,
  layout,
  mediaCards,
  sec,
  sequence,
  shortcut,
  snapshot,
  timelineGeometry,
  timelineTools,
  toolbar,
  workspace,
} from "./helpers.ts";

const run = promisify(execFile);

/**
 * `cutweave exec <step>` attached to the app's engine: its run-file is in the app's HOME, and
 * the engine's pid picks it. Resolves with the step's output.
 */
async function agent(
  app: ElectronApplication,
  home: string,
  step: { cmd: string; args: Record<string, unknown> },
): Promise<Record<string, unknown>> {
  const pid = await app.evaluate(() => globalThis.__cutweaveTest?.enginePid() ?? null);
  if (pid === null) throw new Error("no engine is running");
  // Dev stub media in the CLI's own environment would make it spawn an engine of its own.
  const { CUTWEAVE_DEV_STUB_MEDIA: _stub, ...inherited } = process.env;
  const env = { ...inherited, HOME: home, USERPROFILE: home };
  const { stdout } = await run(
    cliBin,
    [
      "exec",
      "--run-dir",
      path.join(home, ".cutweave", "run"),
      "--pid",
      String(pid),
      JSON.stringify(step),
    ],
    { env, timeout: 30_000 },
  );
  return JSON.parse(stdout) as Record<string, unknown>;
}

/** The media id of the project's only asset. */
async function onlyMedia(page: Page): Promise<string> {
  const out = await editorCall<{ media: { id: string }[] }>(page, "media.list", {});
  const id = out.media[0]?.id;
  if (id === undefined) throw new Error("no media");
  return id;
}

/**
 * The agent adds the interview at 2 s on Video 1, then trims it to 4 s; after each step the UI
 * shows it (the timeline, and the inspector of the clip the person clicked). Returns the clip.
 */
async function agentEdits(app: ElectronApplication, page: Page, home: string): Promise<string> {
  const seq = await sequence(page);
  const media = await onlyMedia(page);
  const inserted = await agent(app, home, {
    cmd: "timeline.insert",
    args: { sequence: seq.id, track: seq.tracks[0]?.id, media, at: sec(2) },
  });
  expect(inserted).toBeTruthy();
  await expect
    .poll(() => layout(page))
    .toEqual([
      { track: "V1", clips: [[2, 10]] },
      { track: "A1", clips: [[2, 10]] },
    ]);
  await editorCaughtUp(page);
  await expect(page.getByText("Your timeline is empty")).toBeHidden();
  const id = (await sequence(page)).tracks[0]?.items[0]?.id ?? "";
  // It is on the timeline where the person can click it.
  await clickClip(page, id);
  await expect(inspector(page).start).toHaveValue("00:00:02:00");

  await agent(app, home, { cmd: "clip.trim", args: { item: id, edge: "end", to: sec(6) } });
  await expect(inspector(page).duration).toHaveValue("00:00:04:00");
  await expect.poll(async () => (await layout(page))[0]?.clips).toEqual([[2, 4]]);
  return id;
}

test.describe("F15 an agent edits while the UI is open", () => {
  test.skip(!hasRealEngine, "cutweave-engine-serve is not built");
  test.skip(!hasCli, "the cutweave CLI is not built (cargo build -p cutweave-cli)");

  test("CLI edits show up live in the UI", async () => {
    const info = test.info();
    const work = workspace();
    const { app, page, home, close } = await launchFlowApp(work);
    try {
      await freeMainTrack(app, page); // clips stay where they are dropped
      await createProject(app, page, "Agent", work.dir);
      await importWithButton(app, page, [work.file("interview.mp4")]);
      await agentEdits(app, page, home);
      await snapshot(page, info, "agent edits");
    } finally {
      await close();
      work.remove();
    }
  });

  test("an agent opening another project switches the UI to it", async () => {
    const info = test.info();
    const work = workspace();
    const { app, page, home, close } = await launchFlowApp(work);
    try {
      // A saved project with one clip of media, then a second, empty one in the window.
      await createProject(app, page, "Saved by hand", work.dir);
      await importWithButton(app, page, [work.file("interview.mp4"), work.file("logo.png")]);
      await shortcut(app, "Control+S");
      await expect(dirtyDot(page)).toBeHidden();
      await createProject(app, page, "Second", work.dir);
      await expect(mediaCards(page)).toHaveCount(0);

      // The person zooms the second project's timeline out, and an agent takes the window away
      // from under them: the zoom is the project's, and is still there when it comes back. This
      // covers the path; the race of a change made in the moment before the open is covered at
      // the engine and in `viewSync.test.ts` (see the file header, issue #253).
      const wide = (await timelineGeometry(page)).pxPerSec;
      await timelineTools(page).getByRole("button", { name: "Zoom out", exact: true }).click();
      await expect.poll(async () => (await timelineGeometry(page)).pxPerSec).toBeLessThan(wide);
      const zoomed = (await timelineGeometry(page)).pxPerSec;

      // The agent opens the first one: the window follows, title, bin and inspector.
      await agent(app, home, {
        cmd: "project.open",
        args: { path: path.join(work.dir, "Saved by hand") },
      });
      await expect(page).toHaveTitle("Saved by hand — Cutweave");
      await expect(mediaCards(page)).toHaveCount(2);
      await editorCaughtUp(page);
      await expect(page.getByTestId("sequence-inspector")).toBeVisible();
      await expect(dirtyDot(page)).toBeHidden();
      // The opened project's own view, not the one left behind.
      await expect.poll(async () => (await timelineGeometry(page)).pxPerSec).toBeCloseTo(wide, 3);
      await snapshot(page, info, "agent opened a project");

      // Back to the second: the zoom made the moment before it was left.
      await agent(app, home, {
        cmd: "project.open",
        args: { path: path.join(work.dir, "Second") },
      });
      await expect(page).toHaveTitle("Second — Cutweave");
      await editorCaughtUp(page);
      await expect.poll(async () => (await timelineGeometry(page)).pxPerSec).toBeCloseTo(zoomed, 3);
    } finally {
      await close();
      work.remove();
    }
  });

  test("Ctrl+Z in the UI undoes the agent's change", async () => {
    const work = workspace();
    const { app, page, home, close } = await launchFlowApp(work);
    try {
      await freeMainTrack(app, page); // clips stay where they are dropped
      await createProject(app, page, "Agent undo", work.dir);
      await importWithButton(app, page, [work.file("interview.mp4")]);
      await agentEdits(app, page, home);
      // Ctrl+Z in the UI takes back the latest change, whoever made it (ADR-0019): the agent's
      // trim comes off, then its insert. The Undo button names the agent before it is pressed.
      const undo = toolbar(page).getByRole("button", { name: /^Undo/ });
      await expect(undo).toHaveAccessibleName("Undo Trim clip (cli)");
      await shortcut(app, "Control+Z");
      await expect.poll(async () => (await layout(page))[0]?.clips).toEqual([[2, 10]]);
      await expect(undo).toHaveAccessibleName("Undo Insert clip (cli)");
      await shortcut(app, "Control+Z");
      await expect.poll(async () => (await layout(page))[0]?.clips).toEqual([]);
      // The person's own import is next, and nothing refuses it now that the clip is gone.
      await expect(undo).toHaveAccessibleName("Undo Import media");
    } finally {
      await close();
      work.remove();
    }
  });
});
