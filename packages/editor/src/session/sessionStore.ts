// SPDX-License-Identifier: GPL-3.0-or-later
// What the editor knows about the engine's project session (WP-1M.07): the file it is bound to,
// whether it has unsaved changes, a pending crash-recovery decision, read-only state, and the
// undo/redo stacks of the user. Read-only projection of engine events (`SessionSync` is the
// only writer); every change goes through a command.
//
// "Dirty" is the engine's `project.dirty` event, never `rev != committed_rev`: after an
// `edit.cancel_tx` the live revision stays ahead of the committed one although the content is
// the committed document (WP-1M.06 handoff).

import type { Invariant, Project, ProjectStatus, RecoveryInfo } from "@cutweave/protocol";
import { useStore } from "zustand";
import { createStore } from "zustand/vanilla";
import { hasAnyItem } from "../state/docIndex.ts";

export interface UndoStacks {
  readonly undoDepth: number;
  readonly redoDepth: number;
  /** The label "Undo <label>" would revert, as the engine logged it (a command name or a tx label). */
  readonly nextUndo: string | null;
  readonly nextRedo: string | null;
  /** Who made the change `nextUndo` names (an actor id such as `user` or `agent:claude`). */
  readonly nextUndoActor: string | null;
  /** Who undid the change `nextRedo` names. */
  readonly nextRedoActor: string | null;
}

export const EMPTY_STACKS: UndoStacks = {
  undoDepth: 0,
  redoDepth: 0,
  nextUndo: null,
  nextRedo: null,
  nextUndoActor: null,
  nextRedoActor: null,
};

/** A project open under way (`project.opening`, ADR-0029): edits wait until it is done. */
export interface OpeningProject {
  /** The project being opened, as the caller named it: its folder or its `.cutweave` file. */
  readonly path: string;
  /** Who opens it: `user` (this app), `agent:<label>` or `plugin:<id>`. */
  readonly actor: string;
}

export interface SessionState {
  /** False until the first status (`rpc.hello`) arrived: the title and menus say nothing yet. */
  readonly known: boolean;
  /** The project document path, or `null` for an untitled document. */
  readonly path: string | null;
  /** The engine's project name (the document's own name wins when it is loaded). */
  readonly name: string;
  readonly dirty: boolean;
  /** Why edits are refused (a project from a newer version, or a broken one), or `null`. */
  readonly readOnly: string | null;
  /**
   * What the project's file breaks when that is why it is read-only (ADR-0058, #391): the
   * engine's first 100 problems, empty otherwise. Their text is the file's own words.
   */
  readonly violations: readonly Invariant[];
  /** Unsaved work from a crashed session, waiting for Restore / Discard. */
  readonly recovery: RecoveryInfo | null;
  readonly stacks: UndoStacks;
  /** The engine's last autosave failed and nothing was saved since (`project.autosave_failed`). */
  readonly autosaveFailed: boolean;
  /** A project is opening, until its document is in the mirror (or the open failed). */
  readonly opening: OpeningProject | null;
  /**
   * The engine left a project for an untitled document (`project.closed`, or a status without a
   * path after one with a path) and the document mirror still holds the closed project's
   * document, because the snapshot `doc.reset` asks for has not landed yet (`SessionSync` clears
   * this when it has). That document is not the untitled one, so its media and clips are not
   * unsaved work (issue #366).
   */
  readonly staleDocument: boolean;
}

export interface SessionStore extends SessionState {
  applyStatus(status: ProjectStatus): void;
  /** `project.closed`: the engine continues with an untitled document. */
  applyClosed(): void;
  /** `project.save_as` answered: the session is bound to `path` and has nothing unsaved. */
  applySaved(path: string): void;
  setDirty(dirty: boolean): void;
  setRecovery(recovery: RecoveryInfo | null): void;
  setStacks(stacks: UndoStacks): void;
  setAutosaveFailed(failed: boolean): void;
  setOpening(opening: OpeningProject | null): void;
  /** The mirror holds the engine's document again: the one that came after a close. */
  setDocumentCurrent(): void;
}

export const initialSessionState: SessionState = {
  known: false,
  path: null,
  name: "",
  dirty: false,
  readOnly: null,
  violations: [],
  recovery: null,
  stacks: EMPTY_STACKS,
  autosaveFailed: false,
  opening: null,
  staleDocument: false,
};

export function createSessionStore() {
  return createStore<SessionStore>()((set) => ({
    ...initialSessionState,
    applyStatus: (s) =>
      set((state) => ({
        known: true,
        path: s.path,
        name: s.name,
        dirty: s.dirty,
        readOnly: s.read_only,
        violations: s.violations ?? [],
        recovery: s.recovery,
        autosaveFailed: false,
        // The answer to this app's own `project.close` can come before `project.closed` does.
        staleDocument: state.staleDocument || (state.path !== null && s.path === null),
      })),
    applyClosed: () =>
      set({
        known: true,
        path: null,
        dirty: false,
        readOnly: null,
        violations: [],
        recovery: null,
        autosaveFailed: false,
        staleDocument: true,
      }),
    applySaved: (path) => set({ known: true, path, dirty: false, autosaveFailed: false }),
    setDirty: (dirty) => set({ dirty }),
    setRecovery: (recovery) => set({ recovery }),
    setStacks: (stacks) => set({ stacks }),
    setAutosaveFailed: (autosaveFailed) => set({ autosaveFailed }),
    setOpening: (opening) => set({ opening }),
    setDocumentCurrent: () => set({ staleDocument: false }),
  }));
}

export const sessionStore = createSessionStore();

export function useSessionStore<T>(selector: (state: SessionStore) => T): T {
  return useStore(sessionStore, selector);
}

/** Whether the document holds media or clips (an untitled document with work in it is unsaved). */
export function documentHasContent(project: Project | null): boolean {
  if (project === null) return false;
  if (Object.keys(project.media).length > 0) return true;
  return Object.values(project.sequences).some((sequence) => hasAnyItem(sequence));
}

/**
 * Whether leaving now would lose work: the engine says the project has unsaved changes
 * (`project.dirty`), or the document is untitled (never saved, not journaled) and has content.
 * The document of a project the engine has just closed is not the untitled one, even while the
 * mirror still holds it (`staleDocument`): counting it made the window report unsaved work for a
 * project it had just closed, and that report re-armed main's close guard (issue #366).
 */
export function hasUnsavedWork(session: SessionState, project: Project | null): boolean {
  if (session.dirty) return true;
  return (
    session.known && session.path === null && !session.staleDocument && documentHasContent(project)
  );
}

/**
 * The project a path names, for messages: the folder's name, or the document's without
 * `.cutweave` ("/work/Film" and "/work/Film/Film.cutweave" are both "Film").
 */
export function projectNameOfPath(path: string): string {
  return projectFileName(path).replace(/\.cutweave$/i, "");
}

/** The file name of a project path, for titles and messages ("film.cutweave"). */
export function projectFileName(path: string): string {
  return path.split(/[\\/]/).filter(Boolean).at(-1) ?? path;
}
