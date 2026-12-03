// SPDX-License-Identifier: GPL-3.0-or-later
// Issue #366: the window never reports unsaved work for a project it has just closed.
//
// Closing a project (File > New, File > Open, an agent's open) tells the editor twice: the
// `project.closed` event and, for this app's own close, the answer to `project.close`, whichever
// comes first (the engine sends answers before events). Both leave the session untitled at once,
// but the document mirror still holds the closed project's media and clips until the snapshot
// `doc.reset` asks for lands. An untitled document with content counts as unsaved, so for that
// gap the editor reported `false → true → false`, and the `true` reached main as
// `window:setDirty(true)`, which re-arms the close guard: a window close then asked "Save changes
// to …?" about a project with nothing unsaved.
//
// The gap is short, so these tests drive the events in each order the engine can send them
// rather than wait for them, and check every value the controller reported to main.
import type { Project, ProjectSnapshot, ProjectStatus, RpcClient } from "@cutweave/protocol";
import { describe, expect, it } from "vitest";
import { createStore } from "zustand/vanilla";
import { createEngineStore } from "../engine/engineStore.ts";
import { createDocStore } from "../state/docStore.ts";
import type { ToastStore } from "../state/toastStore.ts";
import type { Translate } from "../timeline/errors.ts";
import type { DesktopBridge } from "./desktop.ts";
import { ProjectController } from "./projectController.ts";
import { createSessionStore, hasUnsavedWork } from "./sessionStore.ts";
import { SessionSync } from "./sessionSync.ts";
import { createSessionUiStore } from "./sessionUiStore.ts";

const FILM = "/work/Film/Film.cutweave";

function fakeRpc() {
  const handlers = new Map<string, Set<(payload: unknown) => void>>();
  const rpc = {
    on: (name: string, fn: (payload: unknown) => void) => {
      const set = handlers.get(name) ?? new Set();
      set.add(fn);
      handlers.set(name, set);
      return () => set.delete(fn);
    },
    call: async () => ({ latest: undefined }),
  } as unknown as RpcClient;
  const emit = (name: string, payload: unknown): void => {
    for (const fn of handlers.get(name) ?? []) fn(payload);
  };
  return { rpc, emit };
}

function status(path: string | null, name = "Film"): ProjectStatus {
  return {
    state: path === null ? "no_project" : "open",
    path,
    name,
    rev: 3,
    saved_rev: path === null ? null : 3,
    dirty: false,
    read_only: null,
    recovery: null,
  } as unknown as ProjectStatus;
}

/** A document; with `media` it holds an asset, which an untitled one counts as unsaved work. */
function snapshot(name: string, media: boolean): ProjectSnapshot {
  return {
    rev: 3,
    committed_rev: 3,
    project: {
      version: 2,
      meta: { name },
      settings: {},
      media: media ? { med_1: { id: "med_1", name: "a.mp4" } } : {},
      folders: {},
      sequences: {},
    } as unknown as Project,
  } as unknown as ProjectSnapshot;
}

const RESET = { rev: 1, prev_rev: 9, committed_rev: 1 };

/** A saved, clean project with media in it, open in an editor wired to a desktop window. */
function setup() {
  const { rpc, emit } = fakeRpc();
  const session = createSessionStore();
  const doc = createDocStore();
  const sync = new SessionSync({ store: session, rpc, doc });
  sync.start();
  // A handshake: the status, then the document (`afterHandshake`).
  sync.applyHello({ project: status(FILM) });
  doc.getState().resync(snapshot("Film", true));
  // What the editor told main, in order (`window:setDirty`).
  const reported: boolean[] = [];
  const t: Translate = (key) => key;
  const controller = new ProjectController({
    engine: createEngineStore(),
    session,
    doc,
    ui: createSessionUiStore(),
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
        setDirty: (dirty: boolean) => {
          reported.push(dirty);
          return Promise.resolve();
        },
        onCloseRequested: () => () => undefined,
        confirmClose: () => Promise.resolve(),
      },
    } as unknown as DesktopBridge,
  });
  controller.attach();
  return { emit, session, doc, reported, controller };
}

describe("a project the editor has just closed is never unsaved work (#366)", () => {
  it("starts from a clean saved project with media", () => {
    const { reported, controller } = setup();
    expect(controller.hasUnsavedWork()).toBe(false);
    expect(reported).toEqual([false]);
  });

  it("File > New: project.closed, then the answer, then doc.reset and the new document", () => {
    const { emit, session, doc, reported, controller } = setup();
    emit("project.closed", { path: FILM });
    expect(controller.hasUnsavedWork()).toBe(false);
    session.getState().applyStatus(status(null, "")); // the answer to `project.close`
    emit("doc.reset", RESET);
    expect(controller.hasUnsavedWork()).toBe(false);
    doc.getState().resync(snapshot("", false));
    expect(session.getState().staleDocument).toBe(false);
    expect(reported).toEqual([false]);
  });

  it("File > New: the answer to project.close first, then the events", () => {
    const { emit, session, doc, reported } = setup();
    session.getState().applyStatus(status(null, ""));
    expect(session.getState().staleDocument).toBe(true);
    emit("project.closed", { path: FILM });
    emit("doc.reset", RESET);
    doc.getState().resync(snapshot("", false));
    expect(reported).toEqual([false]);
  });

  it("File > Open: opening, closed, reset, opened, and the opened project's document", () => {
    const { emit, session, doc, reported } = setup();
    const second = "/work/Second/Second.cutweave";
    emit("project.opening", { path: second, actor: "user" });
    emit("project.closed", { path: FILM });
    emit("doc.reset", RESET);
    emit("project.opened", status(second, "Second"));
    doc.getState().resync(snapshot("Second", true));
    expect(session.getState().path).toBe(second);
    expect(reported).toEqual([false]);
  });

  it("a change of the closed project's document before doc.reset is still that document", () => {
    const { emit, session, doc, reported } = setup();
    emit("project.closed", { path: FILM });
    // A resync of the old document that was already on its way.
    doc.getState().resync(snapshot("Film", true));
    expect(session.getState().staleDocument).toBe(true);
    emit("doc.reset", RESET);
    doc.getState().resync(snapshot("", false));
    expect(reported).toEqual([false]);
  });

  it("still counts work in the untitled document once it is the one in the mirror", () => {
    const { emit, doc, reported, controller } = setup();
    emit("project.closed", { path: FILM });
    emit("doc.reset", RESET);
    // An agent imported a file into the new untitled document before its snapshot was read.
    doc.getState().resync(snapshot("", true));
    expect(controller.hasUnsavedWork()).toBe(true);
    expect(reported).toEqual([false, true]);
  });

  it("a new handshake reads the document again, which ends the wait too", () => {
    const { emit, session, doc } = setup();
    emit("project.closed", { path: FILM });
    expect(session.getState().staleDocument).toBe(true);
    // The engine restarted before the snapshot landed: the handshake's own resync replaces it.
    const { rpc } = fakeRpc();
    const restarted = new SessionSync({ store: session, rpc, doc });
    restarted.start();
    restarted.applyHello({ project: status(null, "") });
    doc.getState().resync(snapshot("", false));
    expect(session.getState().staleDocument).toBe(false);
  });
});

describe("hasUnsavedWork and a closed project's document", () => {
  it("ignores the untitled term only while the mirror holds the closed document", () => {
    const content = snapshot("Film", true).project;
    const untitled = { ...createSessionStore().getState(), known: true, path: null };
    expect(hasUnsavedWork(untitled, content)).toBe(true);
    expect(hasUnsavedWork({ ...untitled, staleDocument: true }, content)).toBe(false);
    // The engine's own dirty flag always counts.
    expect(hasUnsavedWork({ ...untitled, staleDocument: true, dirty: true }, content)).toBe(true);
  });
});
