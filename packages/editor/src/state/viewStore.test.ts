// SPDX-License-Identifier: GPL-3.0-or-later
import type { SerializedDockview } from "dockview-react";
import { describe, expect, it } from "vitest";
import type { StateStorage } from "zustand/middleware";
import {
  ASPECTS,
  BUILTIN_WORKSPACES,
  createViewStore,
  panelLayoutOf,
  VIEW_STORAGE_KEY,
  WORKSPACE_DEFS,
} from "./viewStore.ts";

const layout = (tag: string) => ({ tag }) as unknown as SerializedDockview;

function memory(
  initial: Record<string, string> = {},
): StateStorage & { data: Map<string, string> } {
  const data = new Map(Object.entries(initial));
  return {
    data,
    getItem: (k) => data.get(k) ?? null,
    setItem: (k, v) => void data.set(k, v),
    removeItem: (k) => void data.delete(k),
  };
}

describe("viewStore", () => {
  it("starts in the Short-form workspace, on the Media tab", () => {
    const s = createViewStore().getState();
    expect(s.workspaceId).toBe("short-form");
    expect(s.assetTab).toBe("media");
    expect(s.aspect).toBe("9:16");
    expect(s.layouts).toEqual({});
  });

  it("remembers the clip last clicked while it is selected, and forgets it when it leaves", () => {
    const store = createViewStore();
    const ref = (id: string) => ({ kind: "item" as const, id: id as never });
    store.getState().setSelection([ref("a"), ref("b")]);
    store.getState().setLastClicked("b" as never);
    // Select all again, or add a clip: it is still selected, so still the one last clicked.
    store.getState().setSelection([ref("a"), ref("b"), ref("c")]);
    expect(store.getState().lastClicked).toBe("b");
    store.getState().setSelection([ref("b")]);
    expect(store.getState().lastClicked).toBe("b");
    // It left the selection: forgotten, and selecting it again does not bring it back.
    store.getState().setSelection([ref("a")]);
    expect(store.getState().lastClicked).toBeNull();
    store.getState().setSelection([ref("a"), ref("b")]);
    expect(store.getState().lastClicked).toBeNull();
    // Another sequence empties the selection.
    store.getState().setLastClicked("a" as never);
    store.getState().setActiveSequence("seq_2" as never);
    expect(store.getState().lastClicked).toBeNull();
  });

  it("defines exactly the two saved workspaces with distinct proportions", () => {
    expect([...BUILTIN_WORKSPACES]).toEqual(["short-form", "long-form"]);
    expect(WORKSPACE_DEFS["short-form"].defaultAspect).toBe("9:16");
    expect(WORKSPACE_DEFS["long-form"].defaultAspect).toBe("16:9");
    expect(WORKSPACE_DEFS["long-form"].timelineHeight).toBeGreaterThan(
      WORKSPACE_DEFS["short-form"].timelineHeight,
    );
  });

  it("switching workspace changes it and adopts that workspace's preview aspect", () => {
    const store = createViewStore();
    store.getState().switchWorkspace("long-form");
    expect(store.getState().workspaceId).toBe("long-form");
    expect(store.getState().aspect).toBe("16:9");
    store.getState().setAspect("1:1");
    store.getState().switchWorkspace("long-form"); // same workspace: no change
    expect(store.getState().aspect).toBe("1:1");
    store.getState().switchWorkspace("short-form");
    expect(store.getState().aspect).toBe("9:16");
  });

  it("keeps a separate saved layout per workspace", () => {
    const store = createViewStore();
    store.getState().saveLayout("short-form", layout("a"));
    store.getState().saveLayout("long-form", layout("b"));
    store.getState().switchWorkspace("long-form");
    expect(store.getState().layouts["short-form"]).toEqual(layout("a"));
    expect(store.getState().layouts["long-form"]).toEqual(layout("b"));
  });

  it("reset drops only that workspace's layout and bumps the revision", () => {
    const store = createViewStore();
    store.getState().saveLayout("short-form", layout("a"));
    store.getState().saveLayout("long-form", layout("b"));
    const before = store.getState().layoutRevision;
    store.getState().resetWorkspace("short-form");
    expect(store.getState().layouts["short-form"]).toBeUndefined();
    expect(store.getState().layouts["long-form"]).toEqual(layout("b"));
    expect(store.getState().layoutRevision).toBe(before + 1);
  });

  it("the layout the store already holds does not rebuild the dock", () => {
    const store = createViewStore();
    store.getState().saveLayout("short-form", layout("a"));
    const before = store.getState().layoutRevision;
    // What every `view.changed` carries once the editor has sent its layout: the same blob,
    // again. Rebuilding on it remounts every panel and takes the keyboard focus with it.
    store.getState().applyEngineView({ panel_layout: panelLayoutOf(store.getState()) });
    expect(store.getState().layoutRevision).toBe(before);
    expect(store.getState().layouts["short-form"]).toEqual(layout("a"));
    // A layout that differs is still taken, and the dock is rebuilt for it.
    store
      .getState()
      .applyEngineView({ panel_layout: panelLayoutOf({ ...store.getState(), aspect: "4:5" }) });
    expect(store.getState().aspect).toBe("4:5");
    expect(store.getState().layoutRevision).toBe(before + 1);
  });

  it("offers every preview aspect the switcher shows", () => {
    expect(ASPECTS.map((a) => a.id)).toEqual(["9:16", "1:1", "4:5", "16:9"]);
    const store = createViewStore();
    store.getState().setAspect("4:5");
    expect(store.getState().aspect).toBe("4:5");
  });

  it("persists workspace and layouts, and restores them", () => {
    const storage = memory();
    const first = createViewStore(storage);
    first.getState().switchWorkspace("long-form");
    first.getState().saveLayout("long-form", layout("kept"));
    expect(storage.data.has(VIEW_STORAGE_KEY)).toBe(true);

    const second = createViewStore(storage);
    expect(second.getState().workspaceId).toBe("long-form");
    expect(second.getState().layouts["long-form"]).toEqual(layout("kept"));
    // The reset counter is session state, not persisted.
    expect(second.getState().layoutRevision).toBe(0);
  });

  it("no longer keeps the theme or the autosave preference (they are app preferences)", () => {
    const storage = memory();
    const store = createViewStore(storage);
    store.getState().switchWorkspace("long-form");
    const saved = JSON.parse(storage.data.get(VIEW_STORAGE_KEY) ?? "{}") as {
      state: Record<string, unknown>;
    };
    expect(Object.keys(saved.state).sort()).toEqual([
      "aspect",
      "assetTab",
      "customWorkspaces",
      "deletedWorkspaces",
      "layouts",
      "workspaceId",
    ]);
  });

  it("ignores malformed persisted values instead of breaking startup", () => {
    const blob = JSON.stringify({
      state: { workspaceId: "nope", assetTab: 7, aspect: "3:2", layouts: "x" },
      version: 1,
    });
    const s = createViewStore(memory({ [VIEW_STORAGE_KEY]: blob })).getState();
    expect(s.workspaceId).toBe("short-form");
    expect(s.assetTab).toBe("media");
    expect(s.aspect).toBe("9:16");
    expect(s.layouts).toEqual({});
  });
});
