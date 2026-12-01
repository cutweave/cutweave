// SPDX-License-Identifier: GPL-3.0-or-later
// What the compound clip menu rows, the keys and the breadcrumb do (WP-2B.05). The document
// changes are the catalog commands `compound.create` and `compound.break_apart`, so MCP and the
// CLI have the same call and each is one undo step. Going into a compound clip is a view change
// (`view.enter_compound` shows the sequence the clip plays); coming back is the editor's own,
// because the engine keeps no "parent": which sequence a person came from is `compoundTrail` in
// the view store, kept with the project's view so that a reload still shows the breadcrumb. The
// engine is the authority on every refusal; `reasons.ts` puts what it says into the person's
// words.
import { type ItemId, RpcError, type SelectionRef, type SequenceId } from "@cutweave/protocol";
import type { StoreApi } from "zustand";
import { type EngineStoreState, engineStore } from "../engine/engineStore.ts";
import { i18n } from "../i18n/index.ts";
import { reopened } from "../sequences/tabs.ts";
import { type DocStore, docStore } from "../state/docStore.ts";
import { selectActiveSequenceId } from "../state/selectors.ts";
import { type ToastStore, toastStore } from "../state/toastStore.ts";
import { type ViewStore, viewStore } from "../state/viewStore.ts";
import { type Translate, translator } from "../timeline/errors.ts";
import {
  breakApartReason,
  type CompoundClip,
  compoundClip,
  fitReason,
  fittedEnd,
  playsSequence,
  validTrail,
} from "./model.ts";
import { BREAK_APART_REASON, describeCompoundRefusal, FIT_REASON } from "./reasons.ts";

export interface CompoundDeps {
  readonly engine: StoreApi<EngineStoreState>;
  readonly doc: StoreApi<DocStore>;
  readonly view: StoreApi<ViewStore>;
  readonly toasts: StoreApi<ToastStore>;
  readonly t: Translate;
}

/** The app's own stores. */
export function compoundDeps(): CompoundDeps {
  return {
    engine: engineStore,
    doc: docStore,
    view: viewStore,
    toasts: toastStore,
    t: translator(i18n.t.bind(i18n)),
  };
}

/** Says why a compound command did not happen, as a toast: the reason in plain words. */
function refused(deps: CompoundDeps, title: Parameters<Translate>[0], error: unknown): void {
  const text = error instanceof Error ? error.message : String(error);
  const known = error instanceof RpcError ? describeCompoundRefusal(error, deps.t) : null;
  const locked = error instanceof RpcError && error.code === "locked";
  deps.toasts.getState().push({
    tone: "warning",
    title: deps.t(title),
    message: known ?? (locked ? deps.t("compoundClip.reason.locked") : text),
  });
}

/** A sequence entered or shown from elsewhere gets its tab back if it was closed. */
function reopenTab(deps: CompoundDeps, sequence: SequenceId): void {
  const view = deps.view.getState();
  const tabs = reopened(view.sequenceTabs, sequence);
  if (tabs !== view.sequenceTabs) view.setSequenceTabs(tabs);
}

const selectItems = (deps: CompoundDeps, ids: readonly string[]): void => {
  deps.view
    .getState()
    .setSelection(ids.map((id) => ({ kind: "item", id: id as ItemId }) as SelectionRef));
};

// ----- create and break apart -----------------------------------------------------------------

/**
 * Packs the clips into a new sequence and puts one compound clip where they were
 * (`compound.create`). The new clip is selected. Resolves to whether it happened; a refusal is
 * a toast saying why.
 */
export async function createCompound(
  items: readonly string[],
  deps: CompoundDeps = compoundDeps(),
): Promise<boolean> {
  const rpc = deps.engine.getState().rpc;
  if (rpc === null) return false;
  if (items.length === 0) {
    deps.toasts.getState().push({
      tone: "info",
      title: deps.t("compoundClip.failed.create"),
      message: deps.t("compoundClip.reason.noSelection"),
    });
    return false;
  }
  try {
    const out = await rpc.call("compound.create", { items: items as ItemId[] });
    selectItems(deps, out.clips);
    return true;
  } catch (error) {
    refused(deps, "compoundClip.failed.create", error);
    return false;
  }
}

/**
 * Puts a compound clip's clips back on the timeline (`compound.break_apart`) and selects them.
 * A clip the engine would refuse (trimmed, retimed, reversed, frozen) is not sent: the person is
 * told which of those it is, the same words the menu row gives as the reason it is off.
 */
export async function breakApart(
  item: string,
  deps: CompoundDeps = compoundDeps(),
): Promise<boolean> {
  const rpc = deps.engine.getState().rpc;
  if (rpc === null) return false;
  const project = deps.doc.getState().project;
  const why =
    compoundClip(project, item) === null ? "notCompound" : breakApartReason(project, item);
  if (why !== null) {
    deps.toasts.getState().push({
      tone: "warning",
      title: deps.t("compoundClip.failed.breakApart"),
      message: deps.t(
        why === "notCompound" ? "compoundClip.reason.notCompound" : BREAK_APART_REASON[why],
      ),
    });
    return false;
  }
  try {
    const out = await rpc.call("compound.break_apart", { item: item as ItemId });
    selectItems(deps, out.items);
    return true;
  } catch (error) {
    refused(deps, "compoundClip.failed.breakApart", error);
    return false;
  }
}

/**
 * Makes a compound clip as long as the sequence it plays (issue #303): one `clip.trim` of its end
 * edge, so it is one undo step and the linked sound follows. There is no command of its own for
 * it, and none is needed. A clip that cannot be fitted without moving something else, or that is
 * retimed, is not sent: the person is told why.
 */
export async function fitToContents(
  item: string,
  deps: CompoundDeps = compoundDeps(),
): Promise<boolean> {
  const rpc = deps.engine.getState().rpc;
  if (rpc === null) return false;
  const project = deps.doc.getState().project;
  const end = fittedEnd(project, item);
  const why = end === null ? "notCompound" : fitReason(project, item);
  if (why !== null || end === null) {
    deps.toasts.getState().push({
      tone: "warning",
      title: deps.t("compoundClip.failed.fit"),
      message: deps.t(
        why === "notCompound" || why === null ? "compoundClip.reason.notCompound" : FIT_REASON[why],
      ),
    });
    return false;
  }
  try {
    await rpc.call("clip.trim", { item: item as ItemId, edge: "end", to: end });
    return true;
  } catch (error) {
    refused(deps, "compoundClip.failed.fit", error);
    return false;
  }
}

// ----- going in and coming back ---------------------------------------------------------------

/** The sequence shown now and the way into it that is still true of the document. */
export function shownTrail(deps: CompoundDeps = compoundDeps()): {
  readonly shown: SequenceId | null;
  readonly trail: readonly SequenceId[];
} {
  const project = deps.doc.getState().project;
  const shown = selectActiveSequenceId(project);
  return { shown, trail: validTrail(project, deps.view.getState().compoundTrail, shown) };
}

/**
 * Shows the sequence a compound clip plays (`view.enter_compound`), remembering the sequence it
 * was in so the breadcrumb can lead back. Its tab comes back if it was closed. Resolves to
 * whether it was entered.
 */
export async function enterCompound(
  item: string,
  deps: CompoundDeps = compoundDeps(),
): Promise<boolean> {
  const found: CompoundClip | null = compoundClip(deps.doc.getState().project, item);
  if (found === null) return false;
  const { shown: here, trail } = shownTrail(deps);
  // The way in leads through the sequence the clip is in; a clip of another sequence than the
  // one shown (a key pressed with the selection somewhere else) starts a way of its own.
  const next = [...(here === found.outer.id ? trail : []), found.outer.id];
  const rpc = deps.engine.getState().rpc;
  try {
    // The engine says so when the clip is not a compound clip any more (an agent just changed
    // it); the editor follows its answer, not its own reading of the mirror.
    const shown =
      rpc === null
        ? found.inner
        : (await rpc.call("view.enter_compound", { item: item as ItemId })).sequence;
    reopenTab(deps, shown);
    deps.view.getState().setActiveSequence(shown, next);
    return true;
  } catch (error) {
    refused(deps, "compoundClip.failed.enter", error);
    return false;
  }
}

/**
 * Shows the sequence `levels` steps up the breadcrumb (1: the one the compound clip is in) and
 * selects the compound clip that was entered. Nothing happens when there is no way back.
 */
export function leaveCompound(levels = 1, deps: CompoundDeps = compoundDeps()): boolean {
  const { shown, trail } = shownTrail(deps);
  if (shown === null || levels < 1 || trail.length === 0) return false;
  const at = Math.max(0, trail.length - levels);
  const target = trail[at];
  if (target === undefined) return false;
  const project = deps.doc.getState().project;
  const came = at === trail.length - 1 ? shown : (trail[at + 1] as SequenceId);
  const view = deps.view.getState();
  view.setActiveSequence(target, trail.slice(0, at));
  // The clip that was entered is the natural thing to have selected on the way out.
  const outer = project?.sequences[target];
  if (project !== null && outer !== undefined && playsSequence(project, target, came)) {
    for (const track of Object.values(outer.tracks)) {
      for (const clip of Object.values(track.items)) {
        if (clip.kind === "clip" && project.media[clip.media]?.sequence === came) {
          selectItems(deps, [clip.id]);
          return true;
        }
      }
    }
  }
  return true;
}

/**
 * Shows `sequence` with the compound clip `item` selected: where a "Show the clip" button leads.
 * The sequence is shown as a tab would show it, with no breadcrumb: how the person got there is
 * not through the clip.
 */
export function showCompoundClip(
  sequence: SequenceId,
  item: string,
  deps: CompoundDeps = compoundDeps(),
): void {
  const view = deps.view.getState();
  reopenTab(deps, sequence);
  view.setActiveSequence(sequence);
  selectItems(deps, [item]);
}

/**
 * An undo, a deleted sequence or another client can take the sequence a person is inside away
 * while the breadcrumb still names the ones above it. The engine then shows the first sequence,
 * which is nowhere the person was: this follows the breadcrumb back to the nearest one that is
 * still there instead. It is cheap to leave bound: it looks at nothing while there is no trail.
 */
export function bindCompoundTrail(view: StoreApi<ViewStore>, doc: StoreApi<DocStore>): () => void {
  const check = (): void => {
    const { compoundTrail, activeSequence } = view.getState();
    const project = doc.getState().project;
    if (compoundTrail.length === 0 || project === null) return;
    // Settled when the sequence shown is the one chosen and the project has it.
    if (activeSequence !== null && project.sequences[activeSequence] !== undefined) return;
    for (let i = compoundTrail.length - 1; i >= 0; i--) {
      const outer = compoundTrail[i] as SequenceId;
      if (project.sequences[outer] !== undefined) {
        view.getState().setActiveSequence(outer, compoundTrail.slice(0, i));
        return;
      }
    }
    // None of them is here: another project is open, and the view's own reset is on its way.
    // Writing to the view now would send the old project's view to the new one.
  };
  const offDoc = doc.subscribe((state, previous) => {
    if (state.project !== previous.project) check();
  });
  const offView = view.subscribe((state, previous) => {
    if (state.activeSequence !== previous.activeSequence) check();
  });
  return () => {
    offDoc();
    offView();
  };
}
