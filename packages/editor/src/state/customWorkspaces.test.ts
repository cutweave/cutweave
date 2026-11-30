// SPDX-License-Identifier: GPL-3.0-or-later
// Named custom workspaces (WP-2H.01b): the model in the view store, what is persisted, and what
// the project's `panel_layout` carries. The panel_layout blob stays version 1: the new field is
// optional and read with a default, so a project saved before it opens as it always did.
import type { SerializedDockview } from "dockview-react";
import { describe, expect, it } from "vitest";
import type { StateStorage } from "zustand/middleware";
import {
  type CustomWorkspace,
  cleanWorkspaceName,
  createViewStore,
  layoutToShow,
  MAX_CUSTOM_WORKSPACES,
  MAX_WORKSPACE_NAME,
  PANEL_LAYOUT_VERSION,
  panelLayoutFrom,
  panelLayoutOf,
  VIEW_STORAGE_KEY,
  workspaceShape,
} from "./viewStore.ts";

const layout = (tag: string) => ({ tag }) as unknown as SerializedDockview;
const custom = (id: string, name = id, aspect: CustomWorkspace["defaultAspect"] = "16:9") =>
  ({
    id: `custom-${id}`,
    name,
    defaultAspect: aspect,
    layout: layout(id),
  }) satisfies CustomWorkspace;

function memory(): StateStorage & { data: Map<string, string> } {
  const data = new Map<string, string>();
  return {
    data,
    getItem: (k) => data.get(k) ?? null,
    setItem: (k, v) => void data.set(k, v),
    removeItem: (k) => void data.delete(k),
  };
}

describe("custom workspaces in the view store", () => {
  it("adds one, shows it with its aspect, and keeps its layout as the one being edited", () => {
    const store = createViewStore();
    expect(store.getState().addCustomWorkspace(custom("a", "Colour", "9:16"))).toBe(true);
    const s = store.getState();
    expect(s.workspaceId).toBe("custom-a");
    expect(s.aspect).toBe("9:16");
    expect(s.customWorkspaces.map((c) => c.name)).toEqual(["Colour"]);
    expect(s.layouts["custom-a"]).toEqual(layout("a"));
  });

  it("refuses a taken id, a blank name, a bad id and one over the limit", () => {
    const store = createViewStore();
    const s = () => store.getState();
    expect(s().addCustomWorkspace(custom("a"))).toBe(true);
    expect(s().addCustomWorkspace(custom("a", "Other"))).toBe(false);
    expect(s().addCustomWorkspace({ ...custom("b"), name: "   " })).toBe(false);
    expect(s().addCustomWorkspace({ ...custom("c"), id: "long-form" })).toBe(false);
    for (let i = 1; i < MAX_CUSTOM_WORKSPACES; i += 1) s().addCustomWorkspace(custom(`n${i}`));
    expect(s().customWorkspaces).toHaveLength(MAX_CUSTOM_WORKSPACES);
    expect(s().addCustomWorkspace(custom("over"))).toBe(false);
  });

  it("renames a custom workspace, tidying the name, and never a built-in", () => {
    const store = createViewStore();
    store.getState().addCustomWorkspace(custom("a", "Colour"));
    store.getState().renameCustomWorkspace("custom-a", "  Colour   and\taudio ");
    expect(store.getState().customWorkspaces[0]?.name).toBe("Colour and audio");
    store.getState().renameCustomWorkspace("custom-a", "   ");
    expect(store.getState().customWorkspaces[0]?.name).toBe("Colour and audio");
    store.getState().renameCustomWorkspace("long-form", "Mine");
    expect(store.getState().customWorkspaces).toHaveLength(1);
    expect(cleanWorkspaceName("x".repeat(100))).toHaveLength(MAX_WORKSPACE_NAME);
  });

  it("deleting the one showing goes to Long-form and drops its layout", () => {
    const store = createViewStore();
    store.getState().addCustomWorkspace(custom("a", "Colour", "9:16"));
    store.getState().deleteCustomWorkspace("custom-a");
    const s = store.getState();
    expect(s.customWorkspaces).toEqual([]);
    expect(s.workspaceId).toBe("long-form");
    expect(s.aspect).toBe("16:9");
    expect(s.layouts).toEqual({});
  });

  it("deleting one that is not showing leaves the workspace alone", () => {
    const store = createViewStore();
    store.getState().addCustomWorkspace(custom("a"));
    store.getState().addCustomWorkspace(custom("b"));
    store.getState().deleteCustomWorkspace("custom-a");
    expect(store.getState().workspaceId).toBe("custom-b");
    expect(store.getState().customWorkspaces.map((c) => c.id)).toEqual(["custom-b"]);
    // A built-in id is not a custom workspace: nothing happens.
    store.getState().deleteCustomWorkspace("short-form");
    expect(store.getState().customWorkspaces).toHaveLength(1);
  });

  it("ignores a switch to a workspace that does not exist", () => {
    const store = createViewStore();
    store.getState().switchWorkspace("custom-ghost");
    expect(store.getState().workspaceId).toBe("short-form");
  });

  it("switches between built-in and custom, adopting each aspect", () => {
    const store = createViewStore();
    store.getState().addCustomWorkspace(custom("a", "Square", "1:1"));
    store.getState().switchWorkspace("long-form");
    expect(store.getState().aspect).toBe("16:9");
    store.getState().switchWorkspace("custom-a");
    expect(store.getState().aspect).toBe("1:1");
  });

  it("Reset layout returns a custom workspace to the layout it was saved with", () => {
    const store = createViewStore();
    store.getState().addCustomWorkspace(custom("a"));
    store.getState().saveLayout("custom-a", layout("edited"));
    expect(layoutToShow(store.getState(), "custom-a")).toEqual(layout("edited"));
    const before = store.getState().layoutRevision;
    store.getState().resetWorkspace("custom-a");
    expect(store.getState().layoutRevision).toBe(before + 1);
    expect(layoutToShow(store.getState(), "custom-a")).toEqual(layout("a"));
    // A built-in has no saved layout: its default is built from the registry.
    expect(layoutToShow(store.getState(), "long-form")).toBeUndefined();
  });

  it("a custom workspace is shaped like the built-in nearest its aspect", () => {
    const tall = [custom("t", "Tall", "9:16")];
    const wide = [custom("w", "Wide", "16:9")];
    expect(workspaceShape("custom-t", tall).id).toBe("short-form");
    expect(workspaceShape("custom-w", wide).id).toBe("long-form");
    expect(workspaceShape("custom-gone", []).id).toBe("long-form");
  });
});

describe("custom workspaces persist on this computer", () => {
  it("restores them, their layouts and the one showing after a relaunch", () => {
    const storage = memory();
    const first = createViewStore(storage);
    first.getState().addCustomWorkspace(custom("a", "Colour"));
    first.getState().saveLayout("custom-a", layout("edited"));

    const second = createViewStore(storage);
    expect(second.getState().workspaceId).toBe("custom-a");
    expect(second.getState().customWorkspaces.map((c) => c.name)).toEqual(["Colour"]);
    expect(second.getState().layouts["custom-a"]).toEqual(layout("edited"));
  });

  it("falls back to the default when the showing workspace is not in the saved list", () => {
    const storage = memory();
    storage.setItem(
      VIEW_STORAGE_KEY,
      JSON.stringify({
        version: 1,
        state: {
          workspaceId: "custom-gone",
          layouts: { "custom-gone": layout("x"), "long-form": layout("kept") },
          customWorkspaces: [],
        },
      }),
    );
    const s = createViewStore(storage).getState();
    expect(s.workspaceId).toBe("short-form");
    expect(s.layouts).toEqual({ "long-form": layout("kept") });
  });

  it("drops malformed, duplicate and unknown entries instead of failing", () => {
    const storage = memory();
    const good = custom("ok", "Fine");
    storage.setItem(
      VIEW_STORAGE_KEY,
      JSON.stringify({
        version: 1,
        state: {
          customWorkspaces: [
            good,
            good,
            { id: "custom-x", name: 4, layout: {} },
            { id: "not-custom", name: "Nope", defaultAspect: "16:9", layout: {} },
            { id: "custom-y", name: "No layout", defaultAspect: "16:9" },
            { id: "custom-z", name: "Odd aspect", defaultAspect: "2:1", layout: {} },
            "text",
            null,
          ],
        },
      }),
    );
    const list = createViewStore(storage).getState().customWorkspaces;
    expect(list.map((c) => c.id)).toEqual(["custom-ok", "custom-z"]);
    expect(list[1]?.defaultAspect).toBe("16:9");
  });

  it("still reads a blob written before custom workspaces", () => {
    const storage = memory();
    storage.setItem(
      VIEW_STORAGE_KEY,
      JSON.stringify({
        version: 1,
        state: { workspaceId: "long-form", aspect: "16:9", layouts: {} },
      }),
    );
    const s = createViewStore(storage).getState();
    expect(s.workspaceId).toBe("long-form");
    expect(s.customWorkspaces).toEqual([]);
  });
});

describe("custom workspaces in the project panel_layout", () => {
  it("keeps version 1 and leaves the field out while the project uses none", () => {
    expect(PANEL_LAYOUT_VERSION).toBe(1);
    const blob = panelLayoutOf({ workspaceId: "long-form", aspect: "16:9", layouts: {} });
    expect(blob).not.toHaveProperty("customWorkspaces");
    expect(blob).toMatchObject({ v: 1 });
    // Another workspace of the person, not used in this project, is not copied into it.
    const unused = panelLayoutOf({
      workspaceId: "long-form",
      aspect: "16:9",
      layouts: {},
      customWorkspaces: [custom("a")],
    });
    expect(unused).not.toHaveProperty("customWorkspaces");
  });

  it("carries the workspace showing and those with a layout of their own", () => {
    const blob = panelLayoutOf({
      workspaceId: "custom-a",
      aspect: "16:9",
      layouts: { "custom-a": layout("a"), "custom-b": layout("b") },
      customWorkspaces: [custom("a"), custom("b"), custom("c")],
    }) as { customWorkspaces: CustomWorkspace[] };
    expect(blob.customWorkspaces.map((c) => c.id)).toEqual(["custom-a", "custom-b"]);
  });

  it("reads a blob from before the field with an empty default", () => {
    const old = { v: 1, workspaceId: "long-form", aspect: "16:9", layouts: {} };
    expect(panelLayoutFrom(old)?.customWorkspaces).toEqual([]);
  });

  it("round-trips a project that shows a custom workspace", () => {
    const blob = panelLayoutOf({
      workspaceId: "custom-a",
      aspect: "9:16",
      layouts: { "custom-a": layout("edited") },
      customWorkspaces: [custom("a", "Colour", "9:16")],
    });
    const read = panelLayoutFrom(JSON.parse(JSON.stringify(blob)));
    expect(read?.workspaceId).toBe("custom-a");
    expect(read?.layouts["custom-a"]).toEqual(layout("edited"));
    expect(read?.customWorkspaces.map((c) => c.name)).toEqual(["Colour"]);
  });

  it("does not read a blob that names a custom workspace it does not carry", () => {
    expect(
      panelLayoutFrom({ v: 1, workspaceId: "custom-lost", aspect: "16:9", layouts: {} }),
    ).toBeNull();
  });

  it("fills in the workspace of the project when this person does not have it", () => {
    const store = createViewStore();
    const blob = panelLayoutOf({
      workspaceId: "custom-a",
      aspect: "16:9",
      layouts: { "custom-a": layout("theirs") },
      customWorkspaces: [custom("a", "Colour")],
    });
    const before = store.getState().layoutRevision;
    store.getState().applyEngineView({ panel_layout: blob });
    const s = store.getState();
    expect(s.workspaceId).toBe("custom-a");
    expect(s.customWorkspaces.map((c) => c.name)).toEqual(["Colour"]);
    expect(s.layouts["custom-a"]).toEqual(layout("theirs"));
    expect(s.layoutRevision).toBe(before + 1);
  });

  it("keeps the own copy and the other workspaces of the person when a project is opened", () => {
    const store = createViewStore();
    store.getState().addCustomWorkspace(custom("a", "My name"));
    store.getState().addCustomWorkspace(custom("b", "Other"));
    store.getState().switchWorkspace("long-form");
    const blob = panelLayoutOf({
      workspaceId: "custom-a",
      aspect: "16:9",
      layouts: { "custom-a": layout("project") },
      customWorkspaces: [custom("a", "Their name")],
    });
    store.getState().applyEngineView({ panel_layout: blob });
    const s = store.getState();
    expect(s.workspaceId).toBe("custom-a");
    expect(s.customWorkspaces.map((c) => c.name)).toEqual(["My name", "Other"]);
  });

  it("the blob the store sent does not rebuild the dock when it comes back", () => {
    const store = createViewStore();
    store.getState().addCustomWorkspace(custom("a"));
    const before = store.getState().layoutRevision;
    store.getState().applyEngineView({ panel_layout: panelLayoutOf(store.getState()) });
    expect(store.getState().layoutRevision).toBe(before);
  });

  it("a workspace the person deleted does not come back from a project that carries it", () => {
    const store = createViewStore();
    store.getState().addCustomWorkspace(custom("a", "Review"));
    const blob = panelLayoutOf(store.getState());
    store.getState().deleteCustomWorkspace("custom-a");
    expect(store.getState().deletedWorkspaces).toEqual(["custom-a"]);
    store.getState().switchWorkspace("short-form");
    const before = store.getState().layoutRevision;

    // The project was showing it: Long-form shows instead, and nothing of it is taken in.
    store.getState().applyEngineView({ panel_layout: blob });
    const s = store.getState();
    expect(s.customWorkspaces).toEqual([]);
    expect(s.layouts).toEqual({});
    expect(s.workspaceId).toBe("long-form");
    expect(s.layoutRevision).toBe(before + 1);
    // The same blob again changes nothing (no rebuild on every view.changed).
    store.getState().applyEngineView({ panel_layout: blob });
    expect(store.getState().layoutRevision).toBe(before + 1);
  });

  it("keeps the other workspaces of the project when one of them was deleted here", () => {
    const store = createViewStore();
    const blob = panelLayoutOf({
      workspaceId: "custom-keep",
      aspect: "16:9",
      layouts: { "custom-gone": layout("g"), "custom-keep": layout("k") },
      customWorkspaces: [custom("gone"), custom("keep")],
    });
    store.getState().addCustomWorkspace(custom("gone"));
    store.getState().deleteCustomWorkspace("custom-gone");
    store.getState().applyEngineView({ panel_layout: blob });
    const s = store.getState();
    expect(s.customWorkspaces.map((c) => c.id)).toEqual(["custom-keep"]);
    expect(Object.keys(s.layouts)).toEqual(["custom-keep"]);
    expect(s.workspaceId).toBe("custom-keep");
  });

  it("a new workspace with the name of a deleted one is a new workspace", () => {
    const store = createViewStore();
    store.getState().addCustomWorkspace(custom("a", "Review"));
    store.getState().deleteCustomWorkspace("custom-a");
    expect(store.getState().addCustomWorkspace(custom("b", "Review"))).toBe(true);
    expect(store.getState().customWorkspaces.map((c) => c.id)).toEqual(["custom-b"]);
    // An id that was deleted is not accepted again.
    expect(store.getState().addCustomWorkspace(custom("a", "Again"))).toBe(false);
  });

  it("remembers what was deleted after a relaunch", () => {
    const storage = memory();
    const first = createViewStore(storage);
    first.getState().addCustomWorkspace(custom("a"));
    first.getState().deleteCustomWorkspace("custom-a");
    const second = createViewStore(storage);
    expect(second.getState().deletedWorkspaces).toEqual(["custom-a"]);
  });
});
