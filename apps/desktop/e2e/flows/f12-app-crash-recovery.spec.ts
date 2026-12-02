// SPDX-License-Identifier: GPL-3.0-or-later
// F12 App crash and recovery (docs/user-flows.md): edit without saving, the whole app dies (the
// window and the engine at once: fault injection, a forced kill of the process tree), relaunch.
// Opening the project offers the unsaved edits back: Restore brings them, Discard keeps the
// project as last saved.
//
// The last test is about an engine that exited *in order* rather than dying: closing a project
// saves nothing and leaves unsaved work in the journal for the next open to offer
// (`ProjectStore::close`, project_io/mod.rs), which is the promise the "Save changes to …?"
// dialog already makes in words ("they stay in the recovery journal and can be offered the next
// time you open this project"). A crash cannot show that, because a killed engine runs no close
// at all; and the recovery after a close reached by a *command* is F10's. What was never shown in
// the app is a close reached by an engine's own shutdown, which is what #343 leaves work to.
//
// The limit of that test, stated so nobody reads more into it: it shows that work already in the
// journal is offered back. Whether an edit committed in the *instant* a quit stops the engine
// reaches the journal before `journal.close()` syncs is not shown here, and is unproven — #343's
// residual rests on it. What is proved is the half after it: if it is in the journal, the person
// is offered it.
import { execFile } from "node:child_process";
import { readdirSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { promisify } from "node:util";
import type { ElectronApplication, Page } from "@playwright/test";
import { editorCall, expect, killTree, quitApp, test } from "../fixtures.ts";
import {
  chooseMenu,
  cliBin,
  clickClip,
  clipAt,
  createProject,
  dirtyDot,
  dropCard,
  editorCaughtUp,
  freeMainTrack,
  hasCli,
  hasRealEngine,
  importWithButton,
  inspector,
  item,
  launchFlowApp,
  layout,
  mediaCards,
  openRecent,
  profileDir,
  projectDoc,
  recoveryDialog,
  removeDir,
  sequence,
  shortcut,
  snapshot,
  timelineGeometry,
  toast,
  waitProfileFree,
  windowDirty,
  workspace,
} from "./helpers.ts";

const run = promisify(execFile);

/** The whole app dies at once, as in a power cut or a crash: nothing gets to save or ask. */
async function crash(app: ElectronApplication): Promise<void> {
  const child = app.process();
  const exited = new Promise<void>((resolve) => {
    if (child.exitCode !== null || child.signalCode !== null) resolve();
    else child.once("exit", () => resolve());
  });
  killTree(child.pid);
  await exited;
}

/**
 * One edit through a one-shot `cutweave` engine of its own, which then exits in order. Without
 * `--save` it "leaves its changes in the journal only" (`cutweave exec --save`'s own help), so
 * this is a real, supported way to leave journaled work behind with nothing to race: the engine
 * exits through `Engine::shutdown` → `Session::close` → `ProjectStore::close`, the same close
 * the app's own quit drives through `supervisor.stop()` (stdin EOF, launch.rs).
 */
async function editWithAnEngineThatExits(
  home: string,
  folder: string,
  name: string,
): Promise<unknown> {
  // Dev stub media in the CLI's own environment would make it spawn an engine of its own.
  const { CUTWEAVE_DEV_STUB_MEDIA: _stub, ...inherited } = process.env;
  const env = { ...inherited, HOME: home, USERPROFILE: home };
  const step = JSON.stringify({ cmd: "project.rename", args: { name } });
  // The engine's own log says where it got to if the command ever fails or stalls (#420).
  const logs = path.join(home, "cli-logs");
  try {
    const { stdout } = await run(
      cliBin,
      ["exec", "--project", folder, "--log-dir", logs, step],
      { env, timeout: 60_000 },
    );
    return JSON.parse(stdout) as unknown;
  } catch (error) {
    throw new Error(`cutweave exec failed: ${String(error)}\n${engineLog(logs)}`);
  }
}

/** The one-shot engine's log lines (JSON), for a failure report. */
function engineLog(dir: string): string {
  try {
    return readdirSync(dir)
      .filter((f) => f.endsWith(".log"))
      .map((f) => readFileSync(path.join(dir, f), "utf8"))
      .join("\n");
  } catch {
    return `(no engine log in ${dir})`;
  }
}

/** The project name in the document on disk (what was last saved). */
const nameOnDisk = (doc: string): string =>
  (JSON.parse(readFileSync(doc, "utf8")) as { meta: { name: string } }).meta.name;

/**
 * The project's newest journal segment, read into frames. The journal's frames are
 * `len:u32le payload[len] crc:u32le` after an 8-byte magic, and the first frame of a segment is
 * its header, which carries the segment's `generation` (the newest is the one being written to).
 */
function newestSegment(projectFolder: string) {
  const dir = path.join(projectFolder, ".cutweave", "journal");
  const frames = (bytes: Buffer) => {
    const out: { start: number; entry: { type?: string; generation?: number } }[] = [];
    // A torn last frame (the crash cut a write short) ends the walk.
    for (let pos = 8; pos + 8 <= bytes.length; ) {
      const len = bytes.readUInt32LE(pos);
      if (pos + len + 8 > bytes.length) break;
      out.push({
        start: pos,
        entry: JSON.parse(bytes.subarray(pos + 4, pos + 4 + len).toString()),
      });
      pos += len + 8;
    }
    return out;
  };
  const segments = readdirSync(dir)
    .filter((f) => f.endsWith(".jnl"))
    .map((f) => {
      const file = path.join(dir, f);
      const bytes = readFileSync(file);
      return { file, bytes, frames: frames(bytes) };
    })
    .sort((a, b) => (a.frames[0]?.entry.generation ?? 0) - (b.frames[0]?.entry.generation ?? 0));
  const newest = segments.at(-1);
  if (newest === undefined) throw new Error(`no journal segment in ${dir}`);
  return newest;
}

/**
 * Flips one byte inside the payload of `frame`, as a bad sector would: past the 4-byte length,
 * so the length stays whole and the checksum fails.
 */
function flipInside(segment: ReturnType<typeof newestSegment>, frame: { start: number }): void {
  const at = frame.start + 4 + 16;
  segment.bytes[at] = (segment.bytes[at] ?? 0) ^ 0x55;
  writeFileSync(segment.file, segment.bytes);
}

/** Damages the newest committed edit in the project's journal, so recovery cannot read it. */
function damageNewestRecord(projectFolder: string): void {
  const newest = newestSegment(projectFolder);
  const last = newest.frames.filter((f) => f.entry.type === "commit").at(-1);
  if (last === undefined) throw new Error(`no commit in ${newest.file}`);
  flipInside(newest, last);
}

/**
 * Damages the header of the project's newest journal segment. Nothing then says which saved
 * project the segment continues, so none of the edits in it can be read (#398).
 */
function damageNewestHeader(projectFolder: string): void {
  const newest = newestSegment(projectFolder);
  const header = newest.frames[0];
  if (header === undefined) throw new Error(`no header in ${newest.file}`);
  flipInside(newest, header);
}

/** Media and clips the editor shows for the open project. */
async function contents(page: Page) {
  return { media: await mediaCards(page).count(), layout: await layout(page) };
}

test.describe("F12 app crash and recovery", () => {
  test.skip(!hasRealEngine, "cutweave-engine-serve is not built");

  test("after a crash, Restore brings the unsaved edits back; after another, Discard does not", async () => {
    const info = test.info();
    const work = workspace();
    const home = profileDir();
    try {
      // Saved empty, then three edits that are never saved: an import, a drop, a rename.
      const first = await launchFlowApp(work, home);
      await freeMainTrack(first.app, first.page); // clips stay where they are dropped
      await createProject(first.app, first.page, "Crashy", work.dir);
      await importWithButton(first.app, first.page, [work.file("interview.mp4")]);
      await dropCard(first.page, "interview.mp4", "V1", 1);
      await expect.poll(async () => (await layout(first.page))[0]?.clips).toEqual([[1, 10]]);
      await editorCaughtUp(first.page);
      const id = clipAt(await timelineGeometry(first.page), "V1", 1).id;
      await clickClip(first.page, id);
      await inspector(first.page).name.fill("Before the crash");
      await first.page.keyboard.press("Enter");
      await expect.poll(async () => (await item(first.page, id)).name).toBe("Before the crash");
      await expect(dirtyDot(first.page)).toBeVisible();
      const edited = await sequence(first.page);
      await crash(first.app);
      await first.close();

      // Relaunch, open it from Recent: the editor offers the three edits back.
      await waitProfileFree(home);
      const second = await launchFlowApp(work, home);
      await openRecent(second.page, "Crashy.cutweave");
      const recovery = recoveryDialog(second.page);
      await expect(recovery.dialog).toBeVisible();
      await expect(recovery.dialog).toContainText("Cutweave closed before Crashy was saved.");
      await expect(recovery.restore).toContainText("3 edits");
      // Every edit will come back, so there is nothing to warn about (#396).
      await expect(recovery.lostWarning).toBeHidden();
      await snapshot(second.page, info, "recovery offered");
      await recovery.restore.click();
      await expect(recovery.dialog).toBeHidden();
      // Two things at once, because two issues meet here. The tone: all three came back sound, so
      // the toast is a success (#394) -- a warning would mean edits are missing or the project
      // needs a look. And the text in full: the message is one ICU `plural`, so both forms want
      // pinning and the singular is the last test's (#343). One locator for both, as a success
      // goes by itself after a few seconds.
      await expect(
        toast(second.page, "Changes restored").and(second.page.locator('[data-tone="success"]')),
      ).toContainText("3 unsaved edits are back. They are not saved to the project file yet.");
      // Back as they were, ids included, and still unsaved.
      expect(await sequence(second.page)).toEqual(edited);
      expect(await contents(second.page)).toEqual({
        media: 1,
        layout: [
          { track: "V1", clips: [[1, 10]] },
          { track: "A1", clips: [[1, 10]] },
        ],
      });
      expect((await item(second.page, id)).name).toBe("Before the crash");
      await expect(dirtyDot(second.page)).toBeVisible();
      await snapshot(second.page, info, "restored");

      // Crash again before saving; this time Discard: the project as it was last saved.
      await crash(second.app);
      await second.close();
      await waitProfileFree(home);
      const third = await launchFlowApp(work, home);
      try {
        await openRecent(third.page, "Crashy.cutweave");
        const again = recoveryDialog(third.page);
        await expect(again.dialog).toBeVisible();
        await again.discard.click();
        await expect(again.dialog).toBeHidden();
        await expect(third.page).toHaveTitle("Crashy — Cutweave");
        await expect(third.page.getByText("No media yet")).toBeVisible();
        expect(await contents(third.page)).toEqual({
          media: 0,
          layout: [
            { track: "V1", clips: [] },
            { track: "A1", clips: [] },
          ],
        });
        await expect(dirtyDot(third.page)).toBeHidden();
      } finally {
        await third.close();
      }
    } finally {
      work.remove();
      removeDir(home);
    }
  });

  // #396: the dialog promises only what a restore brings back. The disk is damaged after the
  // crash (the test flips a byte in the journal's newest record, as a bad sector would), so the
  // last of the three edits cannot be read: the dialog offers two, warns that the newest edits
  // will not come back and where they are kept, and Restore brings back exactly the two.
  test("after a crash that damaged the newest edit, the dialog offers only what comes back", async () => {
    const info = test.info();
    const work = workspace();
    const home = profileDir();
    try {
      const first = await launchFlowApp(work, home);
      await freeMainTrack(first.app, first.page);
      await createProject(first.app, first.page, "Damaged", work.dir);
      await importWithButton(first.app, first.page, [work.file("interview.mp4")]);
      await dropCard(first.page, "interview.mp4", "V1", 1);
      await expect.poll(async () => (await layout(first.page))[0]?.clips).toEqual([[1, 10]]);
      await editorCaughtUp(first.page);
      const id = clipAt(await timelineGeometry(first.page), "V1", 1).id;
      await clickClip(first.page, id);
      const before = (await item(first.page, id)).name;
      await inspector(first.page).name.fill("Lost to the damage");
      await first.page.keyboard.press("Enter");
      await expect.poll(async () => (await item(first.page, id)).name).toBe("Lost to the damage");
      await crash(first.app);
      await first.close();
      damageNewestRecord(path.dirname(projectDoc(work.dir, "Damaged")));

      await waitProfileFree(home);
      const second = await launchFlowApp(work, home);
      try {
        await openRecent(second.page, "Damaged.cutweave");
        const recovery = recoveryDialog(second.page);
        await expect(recovery.dialog).toBeVisible();
        await expect(recovery.dialog).toContainText("2 edits from");
        await expect(recovery.restore).toContainText("2 edits");
        await expect(recovery.lostWarning).toBeVisible();
        await expect(recovery.lostWarning).toContainText(
          "They are kept in the project's backups folder.",
        );
        await snapshot(second.page, info, "recovery offered with edits lost");
        await recovery.restore.click();
        await expect(recovery.dialog).toBeHidden();
        // The import and the drop are back; the rename is not.
        expect(await contents(second.page)).toEqual({
          media: 1,
          layout: [
            { track: "V1", clips: [[1, 10]] },
            { track: "A1", clips: [[1, 10]] },
          ],
        });
        expect((await item(second.page, id)).name).toBe(before);
        // What the warning said: the unrestorable record is in the project's backups folder.
        const backups = path.join(
          path.dirname(projectDoc(work.dir, "Damaged")),
          ".cutweave",
          "backups",
        );
        expect(readdirSync(backups).some((f) => f.startsWith("journal-replaced-"))).toBe(true);
      } finally {
        await quitApp(second.app, second.page, "discard", second.mainLog);
        await second.close();
      }
    } finally {
      work.remove();
      removeDir(home);
    }
  });

  // #398: the disk damaged the journal's header after the crash, so none of the unsaved edits can
  // be read. The project used to open as last saved with no word, and the journal went to the
  // backups folder unannounced. The dialog now says, in one sentence, that the edits could not be
  // read and where they are kept, and offers Discard alone.
  test("after a crash that left the journal unreadable, the dialog says so and offers Discard alone", async () => {
    const info = test.info();
    const work = workspace();
    const home = profileDir();
    try {
      const first = await launchFlowApp(work, home);
      await createProject(first.app, first.page, "Unreadable", work.dir);
      await importWithButton(first.app, first.page, [work.file("interview.mp4")]);
      await expect(dirtyDot(first.page)).toBeVisible();
      await crash(first.app);
      await first.close();
      const folder = path.dirname(projectDoc(work.dir, "Unreadable"));
      damageNewestHeader(folder);

      await waitProfileFree(home);
      const second = await launchFlowApp(work, home);
      try {
        await openRecent(second.page, "Unreadable.cutweave");
        const recovery = recoveryDialog(second.page);
        await expect(recovery.dialog).toBeVisible();
        await expect(recovery.dialog).toContainText("Cutweave closed before Unreadable was saved.");
        await expect(
          recovery.dialog.getByText(
            "Your unsaved edits could not be read and are kept in the project's backups folder.",
          ),
        ).toBeVisible();
        await expect(recovery.restore).toHaveCount(0);
        await snapshot(second.page, info, "recovery offered with nothing readable");
        await recovery.discard.click();
        await expect(recovery.dialog).toBeHidden();
        // The project as it was last saved, and the unreadable journal where the dialog said.
        await expect(second.page.getByText("No media yet")).toBeVisible();
        await expect(dirtyDot(second.page)).toBeHidden();
        const backups = path.join(folder, ".cutweave", "backups");
        expect(readdirSync(backups).some((f) => f.startsWith("journal-unreadable-"))).toBe(true);
      } finally {
        await quitApp(second.app, second.page, "discard", second.mainLog);
        await second.close();
      }
    } finally {
      work.remove();
      removeDir(home);
    }
  });

  test("after Restore, Save clears the unsaved dot and quitting does not ask to save again", async () => {
    const work = workspace();
    const home = profileDir();
    try {
      const first = await launchFlowApp(work, home);
      const doc = projectDoc(work.dir, "Saved after");
      await createProject(first.app, first.page, "Saved after", work.dir);
      await importWithButton(first.app, first.page, [work.file("interview.mp4")]);
      await expect(dirtyDot(first.page)).toBeVisible();
      await crash(first.app);
      await first.close();

      await waitProfileFree(home);
      const second = await launchFlowApp(work, home);
      try {
        await openRecent(second.page, "Saved after.cutweave");
        const recovery = recoveryDialog(second.page);
        await expect(recovery.dialog).toBeVisible();
        await recovery.restore.click();
        await expect(recovery.dialog).toBeHidden();
        await expect(dirtyDot(second.page)).toBeVisible();
        await expect.poll(() => windowDirty(second.app)).toBe(true);

        // Ctrl+S writes the restored edits; the dot goes and main no longer holds the window.
        await shortcut(second.app, "Control+S");
        await expect(dirtyDot(second.page)).toBeHidden();
        await expect.poll(() => windowDirty(second.app)).toBe(false);
        await expect
          .poll(() => Object.keys(JSON.parse(readFileSync(doc, "utf8")).media).length)
          .toBe(1);

        // Quitting does not ask to save again: the editor's prompt never shows and the app exits.
        const child = second.app.process();
        const exited = new Promise<void>((resolve) => {
          if (child.exitCode !== null || child.signalCode !== null) resolve();
          else child.once("exit", () => resolve());
        });
        await chooseMenu(second.page, second.app, "File", "Exit");
        await exited;
      } finally {
        await quitApp(second.app, second.page, "discard", second.mainLog);
        await second.close();
      }
    } finally {
      work.remove();
      removeDir(home);
    }
  });

  // An engine that exits in order, rather than dying, keeps unsaved work for the next open. The
  // one-shot `cutweave` engine is the honest way to stage that: no fault injection, no hook and
  // nothing to race (#343 leaves work behind in exactly this state, but only in a window too
  // narrow to drive from a test, so the edit is left here by an engine whose exit is the point).
  test("an engine that exits without saving leaves the edit for the next open to offer", async () => {
    const info = test.info();
    test.skip(!hasCli, "the cutweave CLI is not built (cargo build -p cutweave-cli)");
    const work = workspace();
    const home = profileDir();
    try {
      // Saved, with one media file in the document and nothing unsaved. The app then quits in
      // order, so the project is free for another engine to open.
      const first = await launchFlowApp(work, home);
      const doc = projectDoc(work.dir, "Kept");
      await createProject(first.app, first.page, "Kept", work.dir);
      await importWithButton(first.app, first.page, [work.file("interview.mp4")]);
      await shortcut(first.app, "Control+S");
      await expect(dirtyDot(first.page)).toBeHidden();
      await expect.poll(() => windowDirty(first.app)).toBe(false);
      expect(nameOnDisk(doc)).toBe("Kept");
      await quitApp(first.app, first.page, "discard", first.mainLog);
      await first.close();
      await waitProfileFree(home);

      // One edit in an engine of its own, which exits without saving it.
      await editWithAnEngineThatExits(
        home,
        path.join(work.dir, "Kept"),
        "Renamed in a one-shot engine",
      );
      expect(nameOnDisk(doc)).toBe("Kept"); // the file is still what was last saved

      // The app opens the project again: the dialog offers that one edit, and Restore brings it.
      const second = await launchFlowApp(work, home);
      try {
        await openRecent(second.page, "Kept.cutweave");
        const recovery = recoveryDialog(second.page);
        await expect(recovery.dialog).toBeVisible();
        await expect(recovery.dialog).toContainText("Cutweave closed before Kept was saved.");
        await expect(recovery.dialog).toContainText("1 edit");
        await snapshot(second.page, info, "recovery offered after an engine exited without saving");
        await recovery.restore.click();
        await expect(recovery.dialog).toBeHidden();
        // The notice's singular form, in full; its plural is the first test's.
        await expect(toast(second.page, "Changes restored")).toContainText(
          "1 unsaved edit is back. It is not saved to the project file yet.",
        );

        // What the person gets: the edit, as unsaved work they can now keep or drop.
        await expect
          .poll(async () => (await editorCall<{ name: string }>(second.page, "project.info")).name)
          .toBe("Renamed in a one-shot engine");
        await expect(dirtyDot(second.page)).toBeVisible();
        await expect.poll(() => windowDirty(second.app)).toBe(true);
        expect(await mediaCards(second.page).count()).toBe(1); // the saved import is still there
        expect(nameOnDisk(doc)).toBe("Kept"); // and nothing is written until they save
        await snapshot(second.page, info, "the edit restored");
      } finally {
        await second.close();
      }
    } finally {
      work.remove();
      removeDir(home);
    }
  });
});
