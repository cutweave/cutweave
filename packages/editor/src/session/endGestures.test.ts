// SPDX-License-Identifier: GPL-3.0-or-later
// Issue #409: quitting mid-drag never finished. The drag held the pointer, so the click meant for
// Discard went to the timeline, and "Save changes to …?" took it for a click outside, which is
// Cancel. The editor now ends every gesture before it asks (`state/openGestures.ts`); the flow
// with a real drag and a real quit is F46's second test.
import type { ProjectStatus, RpcClient } from "@cutweave/protocol";
import { afterEach, describe, expect, it } from "vitest";
import { createStore } from "zustand/vanilla";
import { createEngineStore } from "../engine/engineStore.ts";
import { createDocStore } from "../state/docStore.ts";
import { endGestures, onEndGestures } from "../state/openGestures.ts";
import type { ToastStore } from "../state/toastStore.ts";
import type { Translate } from "../timeline/errors.ts";
import type { DesktopBridge } from "./desktop.ts";
import { ProjectController } from "./projectController.ts";
import { createSessionStore } from "./sessionStore.ts";
import { createSessionUiStore, type UnsavedChoice } from "./sessionUiStore.ts";

const offs: (() => void)[] = [];
afterEach(() => {
  for (const off of offs.splice(0)) off();
});

/** A dirty project; what happened, in order, goes to `log`. */
function harness(log: string[], choice: UnsavedChoice) {
  const engine = createEngineStore();
  const rpc = {
    call: (name: string) => {
      log.push(name);
      return Promise.resolve(name === "project.close" ? { project: { path: null } } : {});
    },
  };
  engine.setState({ connection: "ready", rpc: rpc as unknown as RpcClient, blocked: null });
  const session = createSessionStore();
  session.getState().applyStatus({
    path: "/work/Film",
    name: "Film",
    dirty: true,
    read_only: null,
    recovery: null,
  } as unknown as ProjectStatus);
  const ui = createSessionUiStore();
  ui.setState({
    setUnsaved: (prompt) => {
      if (prompt === null) return;
      log.push("asked");
      setTimeout(() => prompt.resolve(choice), 0);
    },
  });
  const t: Translate = (key) => key;
  return new ProjectController({
    engine,
    session,
    doc: createDocStore(),
    ui,
    toasts: createStore<ToastStore>()(() => ({
      notices: [],
      push: () => 1,
      update: () => undefined,
      dismiss: () => undefined,
      clear: () => undefined,
    })),
    t,
    desktop: {
      dialog: { openProjectFolder: () => Promise.resolve(null) },
      window: {
        setDirty: () => Promise.resolve(),
        onCloseRequested: () => () => undefined,
        confirmClose: () => {
          log.push("confirmClose");
          return Promise.resolve();
        },
        cancelClose: () => {
          log.push("cancelClose");
          return Promise.resolve();
        },
      },
    } as unknown as DesktopBridge,
  });
}

describe("a window close mid-drag (#409)", () => {
  it("ends the gesture before it asks, and Discard closes", async () => {
    const log: string[] = [];
    offs.push(onEndGestures(() => log.push("gesture ended")));
    await harness(log, "discard").requestClose();
    expect(log).toEqual(["gesture ended", "asked", "project.close", "confirmClose"]);
  });

  it("ends it before File > New asks too", async () => {
    const log: string[] = [];
    offs.push(onEndGestures(() => log.push("gesture ended")));
    expect(await harness(log, "cancel").settleUnsaved()).toBe(false);
    expect(log).toEqual(["gesture ended", "asked"]);
  });
});

describe("endGestures", () => {
  it("ends every registered gesture, even when one of them throws", () => {
    const ended: string[] = [];
    offs.push(
      onEndGestures(() => ended.push("timeline")),
      onEndGestures(() => {
        throw new Error("broken");
      }),
      onEndGestures(() => ended.push("graph")),
    );
    endGestures();
    expect(ended).toEqual(["timeline", "graph"]);
  });

  it("forgets a panel that unregistered", () => {
    const ended: string[] = [];
    const off = onEndGestures(() => ended.push("timeline"));
    off();
    endGestures();
    expect(ended).toEqual([]);
  });
});
