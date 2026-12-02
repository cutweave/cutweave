// SPDX-License-Identifier: GPL-3.0-or-later
// @vitest-environment jsdom
// The toast after Restore in the recovery dialog (#394): it says what came back, what did not,
// and whether the project needs a look, and it is a warning, which waits for the person, whenever
// either of the last two applies. `shell/EngineNotices.test.ts` holds the restart notice to the
// same rule, so the two ways recovery reaches the person cannot disagree.
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { docStore } from "../state/docStore.ts";
import { toastStore } from "../state/toastStore.ts";
import { createFakeEngine, type FakeEngine } from "../testing/fakeEngine.ts";
import { initialSessionState, sessionStore } from "./sessionStore.ts";
import { sessionUiStore } from "./sessionUiStore.ts";
import { projectController, resetProjectController } from "./useProject.ts";

let engine: FakeEngine;

const status = {
  state: "open",
  path: "C:\\p\\Film\\Film.cutweave",
  name: "Film",
  rev: 4,
  saved_rev: 1,
  dirty: true,
  read_only: null,
  recovery: null,
};

beforeEach(() => {
  engine = createFakeEngine();
  engine.install();
  sessionStore.setState({ ...initialSessionState, known: true, name: "Film" });
  sessionUiStore.setState({ unsaved: null, naming: null, recent: [], busy: false });
  docStore.setState({ status: "empty", rev: 0, committedRev: 0, project: null });
  toastStore.getState().clear();
  resetProjectController();
});

afterEach(() => {
  engine.uninstall();
  resetProjectController();
});

/** Restores with the engine answering `result`, and returns the one toast it raised. */
async function restore(result: { applied: number; records_lost: boolean; invalid?: number }) {
  engine.answer("project.recover", () => ({ project: status, ...result }));
  expect(await projectController().recover()).toBe(true);
  const notices = toastStore.getState().notices;
  expect(notices).toHaveLength(1);
  return notices[0];
}

const BACK = "3 unsaved edits are back. They are not saved to the project file yet.";
const LOST = "Some edits could not be read, so they are missing. Everything before them is back.";
const LOOK_TWO =
  "2 of those edits left the project in a state Cutweave did not expect. Nothing is lost, but look the project over when you can.";

describe("the toast after Restore", () => {
  it("is a success that goes by itself when everything came back sound", async () => {
    const toast = await restore({ applied: 3, records_lost: false, invalid: 0 });
    expect(toast).toMatchObject({ tone: "success", title: "Changes restored", message: BACK });
    expect(toast?.duration).toBeUndefined();
  });

  it("treats an engine without `invalid` as one that found no invariant break", async () => {
    const toast = await restore({ applied: 3, records_lost: false });
    expect(toast).toMatchObject({ tone: "success", message: BACK });
  });

  it("says one edit in the singular", async () => {
    const toast = await restore({ applied: 1, records_lost: false, invalid: 0 });
    expect(toast?.message).toBe(
      "1 unsaved edit is back. It is not saved to the project file yet.",
    );
  });

  // #394: the field was typed and never read, so a restore that lost records read as a success.
  it("warns, and waits, when records were lost, and says they are missing", async () => {
    const toast = await restore({ applied: 3, records_lost: true, invalid: 0 });
    expect(toast).toMatchObject({
      tone: "warning",
      title: "Changes restored",
      message: `${BACK} ${LOST}`,
    });
    // No duration of its own: a warning stays until the person dismisses it.
    expect(toast?.duration).toBeUndefined();
  });

  it("warns when restored edits broke an invariant, and says nothing is lost", async () => {
    const toast = await restore({ applied: 3, records_lost: false, invalid: 2 });
    expect(toast).toMatchObject({
      tone: "warning",
      title: "Changes restored",
      message: `${BACK} ${LOOK_TWO}`,
    });
    expect(toast?.duration).toBeUndefined();
    const one = await (async () => {
      toastStore.getState().clear();
      return restore({ applied: 3, records_lost: false, invalid: 1 });
    })();
    expect(one?.message).toBe(
      `${BACK} One of those edits left the project in a state Cutweave did not expect. Nothing is lost, but look the project over when you can.`,
    );
  });

  // Both at once: "Nothing is lost" would contradict the sentence before it, so the caveat about
  // the invariant break drops it and says which edits it means.
  it("says both when records were lost and restored edits broke an invariant", async () => {
    const toast = await restore({ applied: 3, records_lost: true, invalid: 2 });
    expect(toast).toMatchObject({
      tone: "warning",
      title: "Changes restored",
      message: `${BACK} ${LOST} 2 of the edits that came back left the project in a state Cutweave did not expect. Look the project over when you can.`,
    });
    expect(toast?.message).not.toContain("Nothing is lost");
    toastStore.getState().clear();
    const one = await restore({ applied: 3, records_lost: true, invalid: 1 });
    expect(one?.message).toBe(
      `${BACK} ${LOST} One of the edits that came back left the project in a state Cutweave did not expect. Look the project over when you can.`,
    );
  });

  it("says the project is as last saved when nothing needed restoring", async () => {
    const toast = await restore({ applied: 0, records_lost: false, invalid: 0 });
    expect(toast).toMatchObject({
      tone: "success",
      title: "Changes restored",
      message: "The project is as you last saved it.",
    });
  });

  // Nothing came back and something was lost: the title must not say "restored", and "Everything
  // before them is back" would be empty comfort.
  it("says nothing came back when the first record could not be read", async () => {
    const toast = await restore({ applied: 0, records_lost: true, invalid: 0 });
    expect(toast).toMatchObject({
      tone: "warning",
      title: "Changes not restored",
      message:
        "The project is as you last saved it. None of the unsaved edits could be read, so they are missing.",
    });
    expect(toast?.message).not.toContain("is back");
  });
});
