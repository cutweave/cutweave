// SPDX-License-Identifier: GPL-3.0-or-later
// F15 An agent edits while the UI is open (docs/user-flows.md): the `cutweave` CLI attaches to
// the engine the app runs (through its run-file, as the actor `agent:cli`), adds a clip and trims
// it. The UI shows each change live, and Ctrl+Z in the UI undoes it. An agent opening another
// project switches the window to it, each project keeping its own view: a zoom the person made
// comes back with the project. The last half second before the switch is no longer lost
// (issue #253, ADR-0050), but the window is too short to drive from here: a `cutweave` run takes
// longer to reach the engine than the interval it would have to land inside, so what proves it is
// at the engine (`cutweave-ops`, `cutweave-engine`) and in `viewSync.test.ts`.
//
// Issue #429 (a fourth test, real media): a title the agent adds while the person is paused is
// on the paused frame at once, in the agent's own `render.frame` too, and on the frame playback
// stops on; Ctrl+Z takes it off that frame and Ctrl+Y puts it back.
import { execFile } from "node:child_process";
import { createHash } from "node:crypto";
import path from "node:path";
import { promisify } from "node:util";
import type { ElectronApplication, Page } from "@playwright/test";
import { editorCall, expect, test } from "../fixtures.ts";
import { copyCorpusClips, corpusDir } from "./export-helpers.ts";
import {
  cliBin,
  clickClip,
  createProject,
  dirtyDot,
  dropCard,
  editorCaughtUp,
  freeMainTrack,
  hasCli,
  hasRealEngine,
  importWithButton,
  inspector,
  launchFlowApp,
  layout,
  mediaCards,
  pickFiles,
  rulerY,
  sec,
  sequence,
  shortcut,
  snapshot,
  timecode,
  timelineGeometry,
  timelineTools,
  toolbar,
  workspace,
  xAt,
} from "./helpers.ts";

const run = promisify(execFile);

/**
 * `cutweave <kind> ...` attached to the app's engine: its run-file is in the app's HOME, and the
 * engine's pid picks it. Resolves with the parsed result.
 */
async function cli(
  app: ElectronApplication,
  home: string,
  kind: "exec" | "query",
  args: string[],
): Promise<Record<string, unknown>> {
  const pid = await app.evaluate(() => globalThis.__cutweaveTest?.enginePid() ?? null);
  if (pid === null) throw new Error("no engine is running");
  // Dev stub media in the CLI's own environment would make it spawn an engine of its own.
  const { CUTWEAVE_DEV_STUB_MEDIA: _stub, ...inherited } = process.env;
  const env = { ...inherited, HOME: home, USERPROFILE: home };
  const { stdout } = await run(
    cliBin,
    [kind, "--run-dir", path.join(home, ".cutweave", "run"), "--pid", String(pid), ...args],
    { env, timeout: 90_000, maxBuffer: 16 << 20 },
  );
  return JSON.parse(stdout) as Record<string, unknown>;
}

/** `cutweave exec <step>` attached to the app's engine. */
async function agent(
  app: ElectronApplication,
  home: string,
  step: { cmd: string; args: Record<string, unknown> },
): Promise<Record<string, unknown>> {
  return cli(app, home, "exec", [JSON.stringify(step)]);
}

/** `cutweave query <name> <params>` attached to the app's engine: the query's output. */
async function agentQuery(
  app: ElectronApplication,
  home: string,
  name: string,
  params: Record<string, unknown>,
): Promise<Record<string, unknown>> {
  const out = await cli(app, home, "query", [name, JSON.stringify(params)]);
  return (out.output ?? out) as Record<string, unknown>;
}

/**
 * A hash of what the preview shows where a centred title sits: a 64 × 36 screenshot just left of
 * the canvas's centre (a WebGPU canvas cannot be read back from script reliably; F13 reads it the
 * same way). It stays clear of the overlay a selected clip draws, whose anchor is the centre, and
 * the notifications over the preview are closed first, as a person would.
 */
async function previewHash(page: Page): Promise<string> {
  const notes = page.locator(".cw-toast");
  for (let i = 0; i < 10 && (await notes.count()) > 0; i += 1) {
    await notes.first().getByRole("button", { name: "Dismiss" }).click();
  }
  const box = await page.locator("canvas.cw-preview__canvas").boundingBox();
  if (box === null) throw new Error("no preview canvas");
  const png = await page.screenshot({
    clip: {
      x: Math.round(box.x + box.width / 2 - 84),
      y: Math.round(box.y + box.height / 2 - 18),
      width: 64,
      height: 36,
    },
    animations: "allow",
    caret: "initial",
  });
  return createHash("sha1").update(png).digest("hex");
}

/** Resolves once `read` gives the same answer twice in a row (the value settled). */
async function settled<T>(read: () => Promise<T>): Promise<T> {
  let last: T | undefined;
  let value: T | undefined;
  await expect
    .poll(
      async () => {
        value = await read();
        const same = value === last;
        last = value;
        return same;
      },
      { intervals: [150, 250, 400] },
    )
    .toBe(true);
  return value as T;
}

/** A key to the page (the keymap), not to a focused control. */
async function press(page: Page, key: string): Promise<void> {
  await page.evaluate(() => (document.activeElement as HTMLElement | null)?.blur());
  await page.keyboard.press(key);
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

  // Issue #429: the title was drawn while playing but not on a paused frame, nor in the agent's
  // render_frame, in the app's engine (a build without the bundled fonts, as this one is).
  test("an agent's title shows on the paused frame", async () => {
    test.setTimeout(240_000);
    const info = test.info();
    const corpus = corpusDir();
    test.skip(corpus === null, "the corpus is not fetched (just corpus)");
    const work = workspace();
    const { app, page, home, close } = await launchFlowApp(work, undefined, { realMedia: true });
    try {
      const caps = await editorCall<{ available?: boolean }>(page, "media.capabilities");
      test.skip(
        caps.available !== true,
        "this engine has no media backend; build it with --features cutweave-engine/ffmpeg",
      );
      const clip = "h264_1080p60.mp4";
      await createProject(app, page, "Titles", work.dir);
      await pickFiles(app, copyCorpusClips(corpus ?? "", work.media, [clip]));
      await page.getByRole("button", { name: "Import", exact: true }).click();
      await expect(mediaCards(page)).toHaveCount(1);
      await dropCard(page, clip, "V1", 0);
      await expect.poll(async () => (await layout(page))[0]?.clips.length ?? 0).toBe(1);
      await editorCaughtUp(page);
      const surface = page.locator(".cw-preview__surface");
      await expect(surface).toHaveAttribute("data-path", /^(gpu|jpeg)$/, { timeout: 20_000 });
      test.skip(
        (await surface.getAttribute("data-path")) !== "gpu",
        `the preview fell back to still frames (${await surface.getAttribute("data-reason")}); ` +
          "the paused frame is checked on the frame ring",
      );
      await expect(surface).toHaveAttribute("data-live", "true", { timeout: 30_000 });

      // The person stops at 2 s.
      const g = await timelineGeometry(page);
      await page.mouse.click(xAt(g, sec(2)), rulerY(g));
      await expect(timecode(page)).toHaveText("00:00:02:00");
      const bare = await settled(() => previewHash(page));

      // An agent attached to the app's engine adds a title over it, as the site recording did.
      const seq = await sequence(page);
      const added = await agent(app, home, {
        cmd: "text.add",
        args: {
          sequence: seq.id,
          text: "Edited live\nby an agent",
          at: "1s",
          duration: "4s",
          style_name: "title",
        },
      });
      const item = (added.output as { item?: string } | undefined)?.item;
      expect(item).toMatch(/^itm_/);
      // The paused frame shows it, with nothing touched, and the playhead stays where it was.
      await expect.poll(() => previewHash(page), { timeout: 30_000 }).not.toBe(bare);
      const titled = await settled(() => previewHash(page));
      expect(titled).not.toBe(bare);
      await expect(timecode(page)).toHaveText("00:00:02:00");
      // So does the agent's own frame.
      const frame = await agentQuery(app, home, "render.frame", { t: "2s", max_size: 256 });
      const visible = (frame.items_visible as { item: string }[]).map((v) => v.item);
      expect(visible).toContain(item);
      await snapshot(page, info, "agent title on the paused frame");

      // Space plays and Space pauses: the frame playback stops on has the title. Ctrl+Z takes
      // the agent's title off that very frame and Ctrl+Y puts it back.
      await press(page, "Space");
      await expect(page.getByRole("button", { name: "Pause", exact: true })).toBeVisible();
      await expect
        .poll(async () => (await timecode(page).textContent()) ?? "", { timeout: 20_000 })
        .not.toBe("00:00:02:00");
      await press(page, "Space");
      await expect(page.getByRole("button", { name: "Play", exact: true })).toBeVisible();
      const stoppedAt = await settled(async () => (await timecode(page).textContent()) ?? "");
      expect(stoppedAt < "00:00:05:00", stoppedAt).toBe(true);
      const stopped = await settled(() => previewHash(page));
      const undo = toolbar(page).getByRole("button", { name: /^Undo/ });
      await expect(undo).toHaveAccessibleName(/\(cli\)$/);
      await shortcut(app, "Control+Z");
      await expect.poll(() => previewHash(page), { timeout: 30_000 }).not.toBe(stopped);
      await expect(timecode(page)).toHaveText(stoppedAt);
      await shortcut(app, "Control+Y");
      await expect.poll(() => previewHash(page), { timeout: 30_000 }).toBe(stopped);
    } finally {
      await close();
      work.remove();
    }
  });
});
