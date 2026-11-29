// SPDX-License-Identifier: GPL-3.0-or-later
// @vitest-environment jsdom
// Issue #274: a save sends the view changes still waiting before it writes the file, so a mark
// set a moment earlier cannot be left out of the saved project. Every save path goes through
// `ProjectController`, so the ordering is pinned there, over the fake engine.
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { docStore } from "../state/docStore.ts";
import { toastStore } from "../state/toastStore.ts";
import { createFakeEngine, type FakeEngine } from "../testing/fakeEngine.ts";
import { EMPTY_STACKS, initialSessionState, sessionStore } from "./sessionStore.ts";
import { sessionUiStore } from "./sessionUiStore.ts";
import { projectController, resetProjectController } from "./useProject.ts";

let engine: FakeEngine;
/** What the engine and the view mirror did, in the order they did it. */
let order: string[];

beforeEach(() => {
  engine = createFakeEngine();
  engine.install();
  order = [];
  sessionStore.setState({
    ...initialSessionState,
    known: true,
    path: "C:\\p\\Film\\Film.cutweave",
    name: "Film",
    stacks: EMPTY_STACKS,
  });
  sessionUiStore.setState({ unsaved: null, naming: null, recent: [], busy: false });
  docStore.setState({ status: "empty", rev: 0, committedRev: 0, project: null });
  toastStore.getState().clear();
  resetProjectController();
  engine.answer("project.save", () => {
    order.push("save");
    return {};
  });
  engine.answer("project.save_as", () => {
    order.push("save_as");
    return { path: "C:\\p\\Other\\Other.cutweave" };
  });
});

afterEach(() => {
  engine.uninstall();
  resetProjectController();
});

/** A view mirror with `pending` changes waiting: flushing it takes a turn, as a real send does. */
function mirror(pending: boolean) {
  let waiting = pending;
  return async (): Promise<void> => {
    if (!waiting) return;
    await new Promise((r) => setTimeout(r, 5));
    waiting = false;
    order.push("view");
  };
}

describe("a save and the view mirror", () => {
  it("sends a waiting view change before it saves", async () => {
    projectController().setFlushView(mirror(true));
    expect(await projectController().save()).toBe(true);
    expect(order).toEqual(["view", "save"]);
  });

  it("sends nothing extra when no view change is waiting", async () => {
    projectController().setFlushView(mirror(false));
    expect(await projectController().save()).toBe(true);
    expect(order).toEqual(["save"]);
  });

  it("sends a waiting view change before Save As writes the new folder", async () => {
    projectController().setFlushView(mirror(true));
    const flow = projectController().saveAs();
    for (let i = 0; i < 100 && sessionUiStore.getState().naming === null; i++) {
      await new Promise((r) => setTimeout(r, 10));
    }
    const naming = sessionUiStore.getState().naming;
    if (naming === null) throw new Error("the editor did not ask where to save");
    naming.resolve(projectController().target("Other", "C:\\p"));
    expect(await flow).toBe(true);
    expect(order).toEqual(["view", "save_as"]);
  });

  it("saves all the same when the view could not be sent", async () => {
    projectController().setFlushView(() => Promise.reject(new Error("gone")));
    expect(await projectController().save()).toBe(true);
    expect(order).toEqual(["save"]);
  });
});
