// SPDX-License-Identifier: GPL-3.0-or-later
// Voiceover takes a crash left behind (issue #380, ADR-0060). A take is written to the project's
// `generated/recordings/` while it records and registered only when it stops, so an engine that
// died in between leaves a file the project never mentions. The engine looks for those when a
// project opens and lists them in the project status (`orphaned_takes`), which the editor gets
// with every handshake (`rpc.hello`) and every `project.opened` (`engine/runtime.ts` feeds this
// store). `shell/TakesNotice.tsx` offers them: Import, the media import every file goes
// through, or Not now, which leaves the files where they are; the engine lists them again the
// next time the project opens.
//
// What the person answered is remembered for the project open in this editor, so a reconnect,
// or an engine that restarted and reopened the same project, does not ask again about takes
// they already answered; a take found since is offered. Closing the project forgets it.
import type { OrphanedTake, ProjectStatus } from "@cutweave/protocol";
import { FLICKS_PER_SECOND } from "@cutweave/timeline";
import { type StoreApi, useStore } from "zustand";
import { createStore } from "zustand/vanilla";
import { type ImportDeps, type ImportSummary, importMedia } from "./import.ts";

export interface TakesState {
  /** The project the takes are in (its document path); `null` without one. */
  readonly project: string | null;
  /** The takes to offer now: found by the engine, not answered in this editor yet. */
  readonly offered: readonly OrphanedTake[];
  /** A project status, from a handshake or `project.opened`. */
  applyStatus(status: Pick<ProjectStatus, "path" | "orphaned_takes">): void;
  /** Import or Not now: what is offered now is not offered again while the project stays open. */
  answer(): void;
  /** `project.closed`: forgets the takes and the answers. */
  clear(): void;
}

export function createTakesStore(): StoreApi<TakesState> {
  // The paths answered for `project`. Nothing renders from it, so it is not state.
  let answered = new Set<string>();
  return createStore<TakesState>()((set, get) => ({
    project: null,
    offered: [],
    applyStatus(status) {
      if (status.path !== get().project) answered = new Set();
      const offered = (status.orphaned_takes ?? []).filter((take) => !answered.has(take.path));
      if (offered.length === 0 && get().offered.length === 0 && status.path === get().project) {
        return;
      }
      set({ project: status.path, offered });
    },
    answer() {
      const { offered } = get();
      if (offered.length === 0) return;
      for (const take of offered) answered.add(take.path);
      set({ offered: [] });
    },
    clear() {
      answered = new Set();
      set({ project: null, offered: [] });
    },
  }));
}

export const takesStore = createTakesStore();

export function useTakesStore<T>(selector: (state: TakesState) => T): T {
  return useStore(takesStore, selector);
}

/** How long `takes` are together, in whole seconds; `null` when none of them could be read. */
export function takesSeconds(takes: readonly OrphanedTake[]): number | null {
  let flicks = 0;
  let known = false;
  for (const take of takes) {
    if (take.duration === null || take.duration === undefined) continue;
    flicks += take.duration;
    known = true;
  }
  return known ? Math.round(flicks / FLICKS_PER_SECOND) : null;
}

/**
 * Import: one `media.import` of the takes' paths, with the import's own progress and result
 * notices, so they land in the media panel like any import (no copy: they are in the project
 * folder already). They are answered first, so the offer does not come back while it runs.
 * Resolves with the import's summary, or `null` when nothing was sent.
 */
export function importTakes(
  deps: ImportDeps,
  takes: readonly OrphanedTake[],
  store: StoreApi<TakesState> = takesStore,
): Promise<ImportSummary | null> {
  store.getState().answer();
  return importMedia(
    deps,
    takes.map((take) => take.path),
  );
}
