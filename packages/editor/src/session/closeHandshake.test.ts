// SPDX-License-Identifier: GPL-3.0-or-later
// Issue #367: main holds a window close while the project is dirty and waits for the editor's
// answer. `requestClose` used to return without answering whenever settling the changes failed —
// a dead or blocked engine refusing `project.close` is the reported case — and the close guard
// then held the window open for good, with nothing to retry and nothing said to the person.
//
// So the property under test is not one failure mode but the absence of silence: every path out
// of `requestClose` sends main exactly one answer, `confirmClose` or `cancelClose` with a reason
// code. The table below is the enumeration; a new way to fail that forgets to answer fails here.
//
// The reported state — unsaved edits, no engine — no longer ends in a refusal: the person
// is shown "The engine stopped" and closes on their word (the product owner's "tell me, then
// close"), so that path ends in `confirmClose` with no command sent. The invariant is unchanged
// by it: still exactly one answer, whichever way the notice is answered.
import { type ProjectStatus, type RpcClient, RpcError } from "@cutweave/protocol";
import { describe, expect, it } from "vitest";
import { createStore } from "zustand/vanilla";
import { createEngineStore } from "../engine/engineStore.ts";
import { createDocStore } from "../state/docStore.ts";
import type { Notice, ToastStore } from "../state/toastStore.ts";
import type { Translate } from "../timeline/errors.ts";
import { CLOSE_CANCEL_REASONS, type CloseCancelReason, type DesktopBridge } from "./desktop.ts";
import { ProjectController } from "./projectController.ts";
import { createSessionStore } from "./sessionStore.ts";
import {
  createSessionUiStore,
  type EngineStoppedChoice,
  type ProjectTarget,
  type UnsavedChoice,
} from "./sessionUiStore.ts";

/** What main was told. No entry at all is the defect this file exists for: an unanswered close. */
type Answer =
  | { readonly kind: "confirm" }
  | { readonly kind: "cancel"; readonly reason: CloseCancelReason; readonly detail?: string };

interface Setup {
  /** The project has unsaved changes (dirty, or untitled with work in it). */
  readonly dirty?: boolean;
  /** The project has never been saved, so Save asks where first. */
  readonly untitled?: boolean;
  /** The engine refused the project as read-only. */
  readonly readOnly?: boolean;
  /** What the person chose in "Save changes to …?". */
  readonly choice?: UnsavedChoice;
  /** What they chose in "Save project as"; `null` is backing out of it. */
  readonly target?: ProjectTarget | null;
  /**
   * `none`: no engine is connected at all. `failed`: the supervisor gave up on it, so nothing can
   * answer. `mismatch`: one is running but speaks another command schema — blocked, not gone.
   */
  readonly engine?: "ready" | "none" | "failed" | "mismatch";
  /** What the person chose in the "The engine stopped" notice. */
  readonly stopped?: EngineStoppedChoice;
  /** Commands the engine refuses, by name. */
  readonly refuse?: Readonly<Record<string, RpcError>>;
  /** The editor's own settle flow is broken (a defect, not a refusal). */
  readonly broken?: boolean;
  /** Main's bridge is an older build with no `cancelClose`, or one that rejects the answer. */
  readonly bridge?: "full" | "no-cancel" | "rejects";
}

const STATUS = {
  path: "/work/Film",
  name: "Film",
  dirty: false,
  read_only: null,
  recovery: null,
} as unknown as ProjectStatus;

function harness(setup: Setup) {
  const answers: Answer[] = [];
  const toasted: Omit<Notice, "id">[] = [];
  const calls: { name: string; input: unknown }[] = [];
  /** Which question the person was asked, in order ("unsaved" or "engineStopped"). */
  const asked: string[] = [];

  const engine = createEngineStore();
  const rpc = {
    call(name: string, input: unknown): Promise<unknown> {
      calls.push({ name, input });
      const refusal = setup.refuse?.[name];
      if (refusal !== undefined) return Promise.reject(refusal);
      return Promise.resolve(name === "project.close" ? { project: STATUS } : {});
    },
  };
  const connected = setup.engine ?? "ready";
  if (connected !== "none") {
    engine.setState({
      connection: "ready",
      rpc: rpc as unknown as RpcClient,
      // `failed`: the supervisor gave up, so no command can be answered and the editor treats
      // the engine as gone. `mismatch`: it is there and may be fixed by an update, so commands
      // are refused but the ordinary prompt still applies.
      blocked:
        connected === "failed"
          ? { kind: "engine-failed", message: "the engine stopped" }
          : connected === "mismatch"
            ? { kind: "schema-mismatch", engineVersion: "0.9.2" }
            : null,
    });
  }

  const session = createSessionStore();
  session.setState({
    known: true,
    path: setup.untitled === true ? null : "/work/Film",
    name: "Film",
    dirty: setup.dirty ?? false,
    readOnly: setup.readOnly === true ? "newer format" : null,
  });

  // The dialogs answer themselves: a flow awaits the prompt's `resolve`, which `ProjectDialogs`
  // calls for a person. A broken store stands in for a defect inside the settle flow.
  const ui = createSessionUiStore();
  ui.setState({
    setUnsaved: (prompt) => {
      if (setup.broken === true) throw new Error("the unsaved dialog is broken");
      if (prompt === null) return;
      asked.push("unsaved");
      setTimeout(() => prompt.resolve(setup.choice ?? "cancel"), 0);
    },
    setNaming: (prompt) => {
      if (prompt !== null) setTimeout(() => prompt.resolve(setup.target ?? null), 0);
    },
    setEngineStopped: (prompt) => {
      if (prompt === null) return;
      asked.push("engineStopped");
      setTimeout(() => prompt.resolve(setup.stopped ?? "cancel"), 0);
    },
  });

  const toasts = createStore<ToastStore>()(() => ({
    notices: [],
    push: (notice) => {
      toasted.push(notice);
      return 1;
    },
    update: () => undefined,
    dismiss: () => undefined,
    clear: () => undefined,
  }));

  const bridge = setup.bridge ?? "full";
  /** Message keys stand in for their text, so a toast is checked by the key it chose. */
  const t: Translate = (key) => key;
  const controller = new ProjectController({
    engine,
    session,
    doc: createDocStore(),
    ui,
    toasts,
    t,
    desktop: {
      dialog: { openProjectFolder: () => Promise.resolve(null) },
      window: {
        setDirty: () => Promise.resolve(),
        onCloseRequested: () => () => undefined,
        confirmClose: () => {
          answers.push({ kind: "confirm" });
          return bridge === "rejects" ? Promise.reject(new Error("gone")) : Promise.resolve();
        },
        ...(bridge === "no-cancel"
          ? {}
          : {
              cancelClose: (reason: CloseCancelReason, detail?: string) => {
                answers.push(
                  detail === undefined
                    ? { kind: "cancel", reason }
                    : { kind: "cancel", reason, detail },
                );
                return bridge === "rejects" ? Promise.reject(new Error("gone")) : Promise.resolve();
              },
            }),
      },
    } as unknown as DesktopBridge,
  });
  return { controller, answers, toasted, calls, asked };
}

/** One row per way out of `requestClose`, with the single answer main must get. */
const PATHS: readonly (Setup & { readonly what: string; readonly answer: Answer })[] = [
  { what: "nothing is unsaved", answer: { kind: "confirm" } },
  {
    what: "the person chose Cancel",
    dirty: true,
    choice: "cancel",
    answer: { kind: "cancel", reason: "cancelled" },
  },
  {
    what: "Save saved the project",
    dirty: true,
    choice: "save",
    answer: { kind: "confirm" },
  },
  {
    what: "Save was refused by the engine",
    dirty: true,
    choice: "save",
    refuse: { "project.save": new RpcError("unsupported", "the engine is not available") },
    answer: { kind: "cancel", reason: "not_saved" },
  },
  {
    what: "Save asked where and the person backed out",
    dirty: true,
    untitled: true,
    choice: "save",
    target: null,
    answer: { kind: "cancel", reason: "not_saved" },
  },
  {
    what: "Save cannot run because the project is read-only",
    dirty: true,
    readOnly: true,
    choice: "save",
    answer: { kind: "cancel", reason: "not_saved" },
  },
  {
    what: "Discard closed the project without saving",
    dirty: true,
    choice: "discard",
    answer: { kind: "confirm" },
  },
  {
    what: "Discard was refused by a live engine",
    dirty: true,
    choice: "discard",
    refuse: { "project.close": new RpcError("conflict", "a transaction is open") },
    answer: { kind: "cancel", reason: "not_discarded", detail: "conflict" },
  },
  {
    // The engine is there and may be fixed by an update, so it is blocked rather than gone: the
    // ordinary prompt still applies, and Discard ends in an honest refusal.
    what: "Discard was refused because the engine speaks another schema",
    dirty: true,
    choice: "discard",
    engine: "mismatch",
    answer: { kind: "cancel", reason: "not_discarded", detail: "unsupported" },
  },
  // The reported state, with the product owner's answer: tell the person, then close.
  {
    what: "the engine failed and the person chose Close window",
    dirty: true,
    engine: "failed",
    stopped: "close",
    answer: { kind: "confirm" },
  },
  {
    what: "no engine is connected and the person chose Close window",
    dirty: true,
    engine: "none",
    stopped: "close",
    answer: { kind: "confirm" },
  },
  {
    what: "the engine failed and the person chose Restart engine",
    dirty: true,
    engine: "failed",
    stopped: "restart",
    answer: { kind: "cancel", reason: "engine_restart" },
  },
  {
    what: "the engine failed and the notice was dismissed",
    dirty: true,
    engine: "failed",
    stopped: "cancel",
    answer: { kind: "cancel", reason: "cancelled" },
  },
  {
    what: "the editor's own settle flow threw",
    dirty: true,
    broken: true,
    // `internal_error` carries the truncated exception text for main's quit log, as
    // `CloseCancelRequest.detail` documents; main never shows it to anyone.
    answer: { kind: "cancel", reason: "internal_error", detail: "the unsaved dialog is broken" },
  },
];

describe("the window-close handshake always answers main (issue #367)", () => {
  for (const path of PATHS) {
    it(`answers once when ${path.what}`, async () => {
      const { controller, answers } = harness(path);
      await controller.requestClose();
      expect(answers).toEqual([path.answer]);
    });
  }

  it("covers every reason code the editor can send", () => {
    // A new code has to join the table above, so the enumeration cannot quietly fall behind.
    const reasons = new Set(
      PATHS.flatMap((p) => (p.answer.kind === "cancel" ? [p.answer.reason] : [])),
    );
    expect([...reasons].sort()).toEqual([...CLOSE_CANCEL_REASONS].sort());
    expect(PATHS.some((p) => p.answer.kind === "confirm")).toBe(true);
  });

  it("tells the person why the window stayed open when Discard was refused", async () => {
    const { controller, toasted } = harness({
      dirty: true,
      choice: "discard",
      refuse: { "project.close": new RpcError("conflict", "a transaction is open") },
    });
    await controller.requestClose();
    // The existing project-failure toast, titled for discarding rather than for saving: Discard
    // is what was asked for, and nothing tried to save.
    expect(toasted).toEqual([
      { tone: "danger", title: "projectUi.failed.discard", message: "projectUi.reason.other" },
    ]);
  });

  it("tells the person when the settle flow itself failed", async () => {
    const { controller, toasted } = harness({ dirty: true, broken: true });
    await controller.requestClose();
    expect(toasted).toEqual([
      {
        tone: "danger",
        title: "projectUi.failed.close",
        message: "projectUi.reason.closeInternal",
      },
    ]);
  });

  it("does not throw when main's bridge cannot take the answer", async () => {
    const older = harness({ dirty: true, choice: "cancel", bridge: "no-cancel" });
    await expect(older.controller.requestClose()).resolves.toBeUndefined();
    const broken = harness({ dirty: true, choice: "cancel", bridge: "rejects" });
    await expect(broken.controller.requestClose()).resolves.toBeUndefined();
    expect(broken.answers).toEqual([{ kind: "cancel", reason: "cancelled" }]);
  });

  it("asks the engine-stopped notice, not Save / Discard, when nothing can answer", async () => {
    const { controller, asked, calls, toasted } = harness({
      dirty: true,
      engine: "failed",
      stopped: "close",
    });
    await controller.requestClose();
    expect(asked).toEqual(["engineStopped"]);
    // Nothing is sent: there is no engine, and Save and Discard were never offered. The edits
    // stay in the journal, which is what the notice promises.
    expect(calls).toEqual([]);
    // The notice itself is the telling, so no failure toast is raised on the way out.
    expect(toasted).toEqual([]);
  });

  it("keeps the ordinary prompt for an engine that is blocked but not gone", async () => {
    const { controller, asked } = harness({ dirty: true, engine: "mismatch", choice: "cancel" });
    await controller.requestClose();
    expect(asked).toEqual(["unsaved"]);
  });

  it("still sends `project.close` with save: false when Discard can run", async () => {
    const { controller, calls, answers } = harness({ dirty: true, choice: "discard" });
    await controller.requestClose();
    expect(calls).toEqual([{ name: "project.close", input: { save: false } }]);
    expect(answers).toEqual([{ kind: "confirm" }]);
  });
});
