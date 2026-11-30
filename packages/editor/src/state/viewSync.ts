// SPDX-License-Identifier: GPL-3.0-or-later
// Mirrors the persisted part of `viewStore` to the engine (`view.set`) and restores it from
// `view.get` (WP-1C.04): playhead, zoom, scroll, selection, panel layout (with the sequence
// tabs), the sequence shown (WP-2B.03, sent at once: the engine plays it), and the Source view's
// marks (WP-2A.14, sent at once: a mark is a deliberate act and must survive a quit). The preview
// quality is a preference, not part of it (WP-2H.10). `view.*` commands never touch the document
// and are not undoable.
//
// A change goes on the leading edge (ADR-0050, issue #253): the first one is sent at once and
// the rest of the burst follows when the interval ends, so a zoom or a scroll is never waiting
// half a second to be mirrored and is not lost when a project changes in that half second. What
// makes that safe is that every patch names the project it is for: a patch still in flight when
// another project opens arrives for a project the engine has left, and the engine refuses it
// whole (`conflict`, `wrong_project`) instead of landing it on the project now open. Only the
// sender knows what a patch was meant for, so this editor names it in every patch.
//
// The view is the project's: when another project opens in the running app, or the project
// closes (`project.opened`, `project.closed`), the store is emptied of the one before at once
// and the view of what is open now is read, exactly as after a handshake (issue #233).

import {
  type MediaId,
  type RpcClient,
  RpcError,
  type SelectionRef,
  type UiState,
  type ViewPatch,
} from "@cutweave/protocol";
import type { StoreApi } from "zustand/vanilla";
import {
  type EngineViewState,
  type PanelLayout,
  panelLayoutOf,
  type SourceMarksMap,
  type ViewStore,
} from "./viewStore.ts";

/**
 * How often the engine mirror is written at most (WP-1M.02). A change is sent at once; another
 * one made within this interval of that send waits out the rest of it and goes then, so a drag
 * costs two round trips rather than one per frame (ADR-0050).
 */
export const VIEW_SYNC_DEBOUNCE_MS = 500;

/**
 * How often a "show this sequence" the engine would not take is sent again on its own
 * (WP-2B.03). The engine's view learns of a new sequence a moment after the command that made it
 * answers, so the choice of a sequence just created can arrive too early; the engine must end up
 * playing what the timeline shows, so this one field does not wait for the next change. The
 * answer to `view.set` is what says it was not taken — under `on_missing: "drop"` the call
 * itself succeeds and the sequence is simply left as it was (issue #268).
 */
export const ACTIVE_SEQUENCE_RETRIES = 3;

/**
 * How many sends `settle` will make before it gives up waiting for the mirror to be quiet
 * (WP-2A.14, issue #274). Two is the ordinary worst case — one for the send already on its way,
 * one for the change made while it was — and the third is there for a field the engine dropped;
 * a field it keeps dropping must not hold a save forever.
 */
export const SETTLE_ROUNDS = 3;

/**
 * Whether the engine refused a patch because it was for another project (`conflict`,
 * `wrong_project`; ADR-0050). It is read from the code and the reason, never from the message:
 * `view.set` refuses three ways — a bad value, a reference the project does not have under
 * `refuse`, and a patch for a project that is not open — and only this one is the engine doing
 * exactly what it was asked to do, so only this one is not an error worth telling anyone about.
 */
export function isWrongProject(error: unknown): boolean {
  return (
    error instanceof RpcError && error.code === "conflict" && error.data?.reason === "wrong_project"
  );
}

export interface ViewSyncTimers {
  setTimeout(callback: () => void, ms: number): unknown;
  clearTimeout(handle: unknown): void;
}

export interface ViewSyncOptions {
  readonly store: StoreApi<ViewStore>;
  readonly rpc: RpcClient;
  readonly debounceMs?: number;
  readonly timers?: ViewSyncTimers;
  /** A failed `view.get` / `view.set`; the change is retried with the next one. */
  readonly onError?: (error: unknown) => void;
  /**
   * Resolves once the document of what is open now is in the editor's mirror. When a project
   * opens or closes in the running app, its view is read only after that, the order a handshake
   * has (document, then view): the view names clips, and the timeline drops a selection whose
   * clips are not in the document it has.
   */
  readonly documentReady?: () => Promise<unknown>;
}

/** What `viewSync` compares and sends: the engine view plus the layout part of the store. */
interface Mirrored extends EngineViewState {
  readonly panel: Omit<PanelLayout, "customWorkspaces"> & {
    /** The person's workspaces (WP-2H.01b); left out, none. */
    readonly customWorkspaces?: PanelLayout["customWorkspaces"] | undefined;
  };
}

const sameSelection = (a: readonly SelectionRef[], b: readonly SelectionRef[]) =>
  a.length === b.length && a.every((ref, i) => ref.kind === b[i]?.kind && ref.id === b[i]?.id);

function mirrored(state: ViewStore): Mirrored {
  return {
    playhead: state.playhead,
    zoom: state.zoom,
    scroll: state.scroll,
    selection: state.selection,
    sourceMarks: state.sourceMarks,
    activeSequence: state.activeSequence,
    panel: {
      workspaceId: state.workspaceId,
      aspect: state.aspect,
      layouts: state.layouts,
      customWorkspaces: state.customWorkspaces,
      sequenceTabs: state.sequenceTabs,
      compoundTrail: state.compoundTrail,
    },
  };
}

/** The fields of `now` that differ from `sent`, as a `view.set` patch (`null` when none). */
export function diffView(sent: Mirrored | null, now: Mirrored): ViewPatch | null {
  const patch: ViewPatch = {};
  if (sent === null || sent.playhead !== now.playhead) patch.playhead = now.playhead;
  if (sent === null || sent.zoom !== now.zoom) {
    // `view.set` treats null as "absent": a cleared zoom cannot be sent, so only values go.
    if (now.zoom !== null) patch.zoom = now.zoom;
  }
  if (sent === null || sent.scroll.x !== now.scroll.x || sent.scroll.y !== now.scroll.y) {
    patch.scroll = { x: now.scroll.x, y: now.scroll.y };
  }
  if (sent === null || !sameSelection(sent.selection, now.selection)) {
    patch.selection = [...now.selection];
  }
  if (
    sent === null ||
    sent.panel.workspaceId !== now.panel.workspaceId ||
    sent.panel.aspect !== now.panel.aspect ||
    sent.panel.layouts !== now.panel.layouts ||
    sent.panel.customWorkspaces !== now.panel.customWorkspaces ||
    sent.panel.sequenceTabs !== now.panel.sequenceTabs ||
    sent.panel.compoundTrail !== now.panel.compoundTrail
  ) {
    patch.panel_layout = panelLayoutOf(now.panel);
  }
  // `view.set` treats null as "absent": "none chosen" cannot be sent, and need not be (the
  // engine forgets a deleted sequence itself).
  if ((sent?.activeSequence ?? null) !== now.activeSequence && now.activeSequence !== null) {
    patch.active_sequence = now.activeSequence;
  }
  const marks = diffMarks(sent?.sourceMarks ?? {}, now.sourceMarks);
  if (marks !== null) patch.source_marks = marks;
  return Object.keys(patch).length === 0 ? null : patch;
}

/**
 * What the engine holds after a `view.set`: the patch that was sent, with the three fields it
 * is allowed to drop taken from the state it answered with (`on_missing: "drop"`, ADR-0046).
 * Whatever it dropped is therefore a difference again, and goes with the next change.
 *
 * Only those three, and only when the patch carried them. A value is either applied whole or
 * the patch is refused, so for the others what was sent is what the engine has; and a field
 * nobody sent must keep the store's value, or the next flush would push it over a change
 * another client made meanwhile. The panel layout is read back as a fresh object every time,
 * which `diffView` compares by identity, so it would never stop looking changed.
 */
export function appliedView(sent: Mirrored, patch: ViewPatch, state: Partial<UiState>): Mirrored {
  const marks: SourceMarksMap | undefined = state.source_marks;
  return {
    ...sent,
    ...(patch.selection !== undefined && { selection: [...(state.selection ?? [])] }),
    ...(patch.active_sequence !== undefined && { activeSequence: state.active_sequence ?? null }),
    ...(patch.source_marks !== undefined && marks != null && { sourceMarks: marks }),
  };
}

/**
 * The view state carried by a `view.changed` payload (`{view_rev, state}`: `ViewChanged`), or
 * `null` when the payload has none. A payload that cannot be read must change nothing at all:
 * adopting one would also record it as what the engine holds, and a field the editor has not
 * sent would then look sent for the rest of the session (issue #276).
 *
 * `view_rev` counts the engine's view changes and is deliberately not read. Events of one
 * source arrive in order (rpc.md), and a subscriber that falls behind is closed and resyncs
 * rather than quietly missing one, so one `view.changed` can never arrive behind a newer one.
 * What has no order is a response against the events its call caused — but `view.get` and
 * `view.set` answer with a bare state, so the editor holds no rev for what it adopts from a
 * call and has nothing to compare an event's against. A high-water mark over the events alone
 * would buy nothing and could only drop a change the editor needs, the more so as the engine's
 * count restarts with each project. It becomes useful the day those two calls carry their rev.
 */
export function viewChangedState(payload: unknown): Partial<UiState> | null {
  if (typeof payload !== "object" || payload === null) return null;
  const { state } = payload as { state?: unknown };
  if (typeof state !== "object" || state === null || Array.isArray(state)) return null;
  return state as Partial<UiState>;
}

/**
 * The fields of `keep` that `patch` names, as engine-side state: what the editor changed and
 * has not sent yet, ready to put back into the store after another client's state was taken in
 * (see `#adoptChanged`).
 */
function keptLocally(keep: Mirrored, patch: ViewPatch): Partial<UiState> {
  return {
    ...(patch.playhead !== undefined && { playhead: keep.playhead }),
    ...(patch.zoom !== undefined && { zoom: keep.zoom }),
    ...(patch.scroll !== undefined && { scroll: keep.scroll }),
    ...(patch.selection !== undefined && { selection: [...keep.selection] }),
    ...(patch.panel_layout !== undefined && { panel_layout: panelLayoutOf(keep.panel) }),
    ...(patch.active_sequence !== undefined && { active_sequence: keep.activeSequence }),
    // The store's map leaves an asset out instead of holding `undefined`; the engine's type
    // spells every asset, so the same value needs saying so here.
    ...(patch.source_marks !== undefined && {
      source_marks: keep.sourceMarks as UiState["source_marks"],
    }),
  };
}

type MarksPatch = NonNullable<ViewPatch["source_marks"]>;

/** The assets whose marks differ, as `view.set`'s per-asset entries (`{}` clears an asset's). */
function diffMarks(sent: SourceMarksMap, now: SourceMarksMap): MarksPatch | null {
  if (sent === now) return null;
  const out: Record<string, { in?: number; out?: number }> = {};
  for (const id of new Set([...Object.keys(sent), ...Object.keys(now)]) as Set<MediaId>) {
    const a = sent[id];
    const b = now[id];
    if ((a?.in ?? null) === (b?.in ?? null) && (a?.out ?? null) === (b?.out ?? null)) continue;
    out[id] = {
      ...(b?.in != null && { in: b.in }),
      ...(b?.out != null && { out: b.out }),
    };
  }
  return Object.keys(out).length === 0 ? null : (out as MarksPatch);
}

export class ViewSync {
  readonly #store: StoreApi<ViewStore>;
  readonly #rpc: RpcClient;
  readonly #debounceMs: number;
  readonly #timers: ViewSyncTimers;
  readonly #onError: (error: unknown) => void;
  readonly #documentReady: (() => Promise<unknown>) | null;
  /**
   * What the engine is known to hold; changes against it are what gets sent. After a send it is
   * what the engine answered, not what was sent: a reference it dropped is a difference again
   * and goes with the next change (`appliedView`, issue #268).
   */
  #sent: Mirrored | null = null;
  /**
   * The interval opened by the last send (`VIEW_SYNC_DEBOUNCE_MS`). While it runs, a change
   * waits for its end instead of being sent; with no interval running, a change is sent at
   * once. That is the leading edge of ADR-0050.
   */
  #interval: unknown = null;
  /** A change arrived during the interval and goes when it ends. */
  #waiting = false;
  #flushing: Promise<void> | null = null;
  #dirtyAgain = false;
  /** The engine's own state is being taken in: nothing of it is sent back. */
  #adopting = false;
  #unsubscribe: (() => void) | null = null;
  #offChanged: (() => void) | null = null;
  #offProject: (() => void)[] = [];
  /** Grows with every project change: what was asked of the project before is not taken. */
  #project = 0;
  /**
   * The project the view in the store is of, as the engine names it (`project.status`'s `path`,
   * which `project.opened` carries): what every patch says it is for. `null` for an untitled
   * document, which has no path, so no patch can name it and nothing is sent for it to name.
   */
  #projectPath: string | null = null;
  /** Refused sends of the sequence shown since the last accepted one. */
  #activeRetries = 0;

  constructor(options: ViewSyncOptions) {
    this.#store = options.store;
    this.#rpc = options.rpc;
    this.#debounceMs = options.debounceMs ?? VIEW_SYNC_DEBOUNCE_MS;
    this.#timers = options.timers ?? {
      setTimeout: (callback, ms) => globalThis.setTimeout(callback, ms),
      clearTimeout: (handle) => globalThis.clearTimeout(handle as number),
    };
    this.#onError = options.onError ?? (() => {});
    this.#documentReady = options.documentReady ?? null;
  }

  /**
   * Restores the view from `view.get` (on open and after a reconnect), then starts mirroring
   * changes. Safe to call again: it re-reads the engine's state.
   *
   * `project` is the project the engine has open, as it reports it in the handshake
   * (`hello.project.path`), or `null` for an untitled document. Every patch says which project
   * it is for, so the caller has to say which one this is: the guarantee of ADR-0050 is only as
   * good as this editor's honesty about it.
   */
  async restore(project: string | null): Promise<void> {
    this.#cancelInterval();
    this.#projectPath = project;
    const ui = await this.#rpc.call("view.get", {});
    this.#adopt(ui);
    this.#watch();
  }

  /** Stops mirroring; anything still waiting is sent first. */
  async stop(): Promise<void> {
    this.#unsubscribe?.();
    this.#unsubscribe = null;
    this.#offChanged?.();
    this.#offChanged = null;
    for (const off of this.#offProject) off();
    this.#offProject = [];
    if (this.#sent !== null) await this.settle();
    // Stop means stop: the interval the last send opened is not left ticking.
    this.#cancelInterval();
  }

  /**
   * Before this app leaves the project (opens another, closes it, makes a new one) and before it
   * saves: everything still waiting is sent now and the engine has it before the caller goes on,
   * so what the project keeps is what is on screen (issue #233, issue #274).
   */
  async leave(): Promise<void> {
    if (this.#sent === null) return;
    await this.settle();
  }

  /**
   * Sends every view change still waiting and comes back only once the engine has them all.
   *
   * `flush` alone is not enough for a caller that must not go on without them. A change made
   * while a send was already on its way is not part of that send, and `flush` hands it to the
   * next debounce instead — half a second away, which a save beats. That is how a marked out
   * point could be left out of a saved project while the in point, sent a moment earlier, was
   * kept (issue #274). So each round here sends what is left, until nothing is waiting.
   */
  async settle(): Promise<void> {
    for (let round = 0; round < SETTLE_ROUNDS; round += 1) {
      await this.flush();
      if (!this.waiting) return;
    }
  }

  /**
   * Whether anything of the store is not at the engine yet: a change waiting out the interval,
   * a send on its way, or a difference nothing has picked up. `settle` stops when this is false.
   */
  get waiting(): boolean {
    return (
      this.#waiting ||
      this.#flushing !== null ||
      diffView(this.#sent, mirrored(this.#store.getState())) !== null
    );
  }

  /** Sends what changed since the last flush now. */
  async flush(): Promise<void> {
    this.#waiting = false;
    if (this.#flushing !== null) {
      this.#dirtyAgain = true;
      return this.#flushing;
    }
    this.#flushing = this.#flushOnce().finally(() => {
      this.#flushing = null;
      if (this.#dirtyAgain) {
        this.#dirtyAgain = false;
        this.#schedule();
      }
    });
    return this.#flushing;
  }

  async #flushOnce(): Promise<void> {
    const now = mirrored(this.#store.getState());
    const patch = diffView(this.#sent, now);
    if (patch === null) {
      return;
    }
    // A send opens the interval, so the next change waits it out; a flush with nothing to send
    // does not, and the change after it still goes at once.
    this.#openInterval();
    const project = this.#project;
    try {
      // `on_missing: "drop"`: a clip or an asset that went while the patch was on its way costs
      // that one field, not the playhead, the zoom and the scroll it rode with (issue #268).
      // `project`: what this patch is for, so the engine can refuse it whole if it arrives after
      // another project has opened (ADR-0050). There is no name for an untitled document.
      const state = await this.#rpc.call("view.set", {
        patch,
        on_missing: "drop",
        ...(this.#projectPath !== null && { project: this.#projectPath }),
      });
      // Another project opened meanwhile: what the engine holds now is what was read from it.
      if (project !== this.#project) return;
      this.#sent = appliedView(now, patch, state);
      // The engine's answer says what it took. A sequence it would not take is sent again on
      // its own, a few times (see ACTIVE_SEQUENCE_RETRIES); under `drop` that is not an error.
      const kept =
        patch.active_sequence === undefined || state.active_sequence === patch.active_sequence;
      if (kept) {
        this.#activeRetries = 0;
      } else if (this.#activeRetries < ACTIVE_SEQUENCE_RETRIES) {
        this.#activeRetries += 1;
        this.#schedule();
      }
    } catch (error) {
      // Refused because another project had opened by the time it arrived: that is what naming
      // the project is for, and nothing is wrong. The patch belonged to the project before, so
      // it is not tried again; `#reload` has dropped what it was built from anyway.
      //
      // Only then, though. A refusal with no project change behind it means the name this
      // editor sent was wrong, and then every patch it sends is refused and the engine's view
      // quietly stops following the person — worse than the race this replaces. So that one is
      // reported like any other failure rather than shrugged off.
      if (isWrongProject(error) && project !== this.#project) return;
      this.#onError(error); // `#sent` is unchanged: the next change retries the difference
      // The sequence shown is sent again on its own, a few times (see ACTIVE_SEQUENCE_RETRIES).
      if (
        patch.active_sequence !== undefined &&
        project === this.#project &&
        this.#activeRetries < ACTIVE_SEQUENCE_RETRIES
      ) {
        this.#activeRetries += 1;
        this.#schedule();
      }
    }
  }

  #watch(): void {
    if (this.#unsubscribe === null) {
      this.#unsubscribe = this.#store.subscribe((state, previous) => {
        if (this.#adopting) return; // the engine's own state: nothing to send
        // A mark, and the sequence shown (the engine plays it: WP-2B.03), go at once, and so does
        // the way into it through a compound clip, which changes in the same step.
        if (
          state.sourceMarks !== previous.sourceMarks ||
          state.activeSequence !== previous.activeSequence ||
          state.compoundTrail !== previous.compoundTrail
        ) {
          this.flush().catch(this.#onError);
          return;
        }
        if (
          state.playhead !== previous.playhead ||
          state.zoom !== previous.zoom ||
          state.scroll !== previous.scroll ||
          state.selection !== previous.selection ||
          state.workspaceId !== previous.workspaceId ||
          state.aspect !== previous.aspect ||
          state.layouts !== previous.layouts ||
          state.sequenceTabs !== previous.sequenceTabs
        ) {
          this.#schedule();
        }
      });
    }
    if (this.#offProject.length === 0) {
      this.#offProject = [
        // The status says which project it is now: what the patches of this project will name.
        this.#rpc.on("project.opened", (status) => void this.#reload(status.path ?? null)),
        this.#rpc.on("project.closed", () => void this.#reload(null)),
      ];
    }
    if (this.#offChanged === null) {
      // Another client (an agent) moved the playhead or changed the selection.
      this.#offChanged = this.#rpc.onUntyped("view.changed", (payload) => {
        const state = viewChangedState(payload);
        if (state !== null) this.#adoptChanged(state);
      });
    }
  }

  /**
   * Another project is open, or none (the engine then holds an untitled document): the view in
   * the store belongs to the one before. It is dropped at once, with what was waiting to be
   * sent, so nothing of it reaches a project that has no such clips or assets (which under
   * `on_missing: "drop"` the engine would quietly leave out, while a playhead or a zoom of the
   * project before still landed) and nothing of it shows; then the view of what is open now is
   * read, as after a handshake, once its document is in the mirror. The panels stay until the
   * project's own layout is known: one that never saved a layout keeps them, as it does at
   * launch.
   *
   * Since ADR-0050 the engine refuses a patch for the project it has left, so dropping what was
   * waiting is no longer what keeps the old project's view off the new one — that is the
   * engine's now. What this still owes the person is the screen: between the open and the new
   * view arriving, the editor must not show the project before's playhead, zoom and selection
   * over a document that has none of its clips. So it stays, as housekeeping rather than as the
   * guard it used to be.
   */
  async #reload(path: string | null): Promise<void> {
    const project = ++this.#project;
    this.#projectPath = path;
    this.#activeRetries = 0;
    // The interval the project before opened is not this project's: its first change goes at
    // once, as a change in a project nothing has been sent to yet should.
    this.#cancelInterval();
    this.#dirtyAgain = false;
    this.#adopting = true;
    try {
      this.#store.getState().resetProjectView();
    } finally {
      this.#adopting = false;
    }
    this.#sent = mirrored(this.#store.getState());
    try {
      // The document first, as after a handshake: the engine answers `view.get` and the
      // snapshot in any order, and a selection that arrives before its clips is dropped.
      await this.#documentReady?.().catch(this.#onError);
      if (project !== this.#project) return;
      const ui = await this.#rpc.call("view.get", {});
      if (project !== this.#project) return; // yet another project: its own read is under way
      this.#adopt(ui);
    } catch (error) {
      this.#onError(error);
    }
  }

  /**
   * Another client's `view.changed`: the engine's state is taken in, except where this editor
   * has a change of its own that has not been sent yet. A change can be waiting out the send
   * interval here (`VIEW_SYNC_DEBOUNCE_MS`), so the state in the event was true when it was
   * made but may already be older than the playhead the person has just dragged or the clip
   * they have just picked. Those fields stay as they are and stay pending; every other one
   * comes from the engine. Taking the event whole would put the person's work back where it was
   * and make the editor stop sending it, which is what issue #276 was about.
   */
  #adoptChanged(state: Partial<UiState>): void {
    const before = mirrored(this.#store.getState());
    const mine = this.#sent === null ? null : diffView(this.#sent, before);
    this.#adopt(state);
    if (mine === null) return;
    const keep = keptLocally(before, mine);
    this.#adopting = true;
    try {
      this.#store.getState().applyEngineView(keep);
    } finally {
      this.#adopting = false;
    }
    // `#sent` is the engine's state, so these are a difference again: the next flush sends them.
    this.#schedule();
  }

  /** Takes engine-side state into the store without echoing it back. */
  #adopt(ui: Partial<UiState>): void {
    this.#adopting = true;
    try {
      this.#store.getState().applyEngineView(ui);
    } finally {
      this.#adopting = false;
    }
    this.#sent = mirrored(this.#store.getState());
  }

  /**
   * A change to mirror: it is sent at once unless the last send is still inside its interval,
   * in which case it waits out the rest of it (the leading edge of ADR-0050). The retry paths
   * call this too, and get what they had before: a send is always inside its own interval, so a
   * retry waits one out.
   */
  #schedule(): void {
    if (this.#interval !== null) {
      this.#waiting = true;
      return;
    }
    this.flush().catch(this.#onError);
  }

  /** Starts the interval after a send; what arrives during it goes when it ends. */
  #openInterval(): void {
    this.#cancelInterval();
    this.#interval = this.#timers.setTimeout(() => {
      this.#interval = null;
      if (this.#waiting) {
        this.#waiting = false;
        this.flush().catch(this.#onError);
      }
    }, this.#debounceMs);
  }

  #cancelInterval(): void {
    if (this.#interval !== null) {
      this.#timers.clearTimeout(this.#interval);
      this.#interval = null;
    }
    this.#waiting = false;
  }
}
