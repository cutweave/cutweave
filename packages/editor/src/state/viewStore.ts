// SPDX-License-Identifier: GPL-3.0-or-later
import type {
  ItemId,
  MediaId,
  SelectionRef,
  SequenceId,
  SourceMarks,
  UiState,
} from "@cutweave/protocol";
import type { SerializedDockview } from "dockview-react";
import { useStore } from "zustand";
import { createJSONStorage, persist, type StateStorage } from "zustand/middleware";
import { createStore } from "zustand/vanilla";
import type { TKey } from "../i18n/index.ts";

// The theme and the saving preferences are app preferences, not view state: they live in the
// preferences store (src/prefs, WP-1M.11). The persisted blob this store wrote before that may
// still hold them; `migrateLegacyView` (src/prefs/legacy.ts) moves them once and removes them.

/** The workspaces that ship with the app: always there, never renamed or deleted. */
export const BUILTIN_WORKSPACES = ["short-form", "long-form"] as const;
export type BuiltinWorkspaceId = (typeof BUILTIN_WORKSPACES)[number];

/** A built-in workspace id, or the id of a custom one (`custom-…`, see `CustomWorkspace`). */
export type WorkspaceId = string;

export const ASSET_TABS = [
  "media",
  "audio",
  "text",
  "stickers",
  "effects",
  "transitions",
  "filters",
  "templates",
  "captions",
  "ai-studio",
] as const;
export type AssetTabId = (typeof ASSET_TABS)[number];

export interface AspectDef {
  id: string;
  width: number;
  height: number;
  labelKey: TKey;
}

export const ASPECTS = [
  { id: "9:16", width: 9, height: 16, labelKey: "preview.aspect.r9x16" },
  { id: "1:1", width: 1, height: 1, labelKey: "preview.aspect.r1x1" },
  { id: "4:5", width: 4, height: 5, labelKey: "preview.aspect.r4x5" },
  { id: "16:9", width: 16, height: 9, labelKey: "preview.aspect.r16x9" },
] as const satisfies readonly AspectDef[];
export type AspectId = (typeof ASPECTS)[number]["id"];

/** A built-in workspace: where the panels sit (ratios, never pixels) and the preview it opens with. */
export interface WorkspaceDef {
  id: BuiltinWorkspaceId;
  labelKey: TKey;
  defaultAspect: AspectId;
  /** Share of the dock width given to the asset browser and the inspector. */
  assetsWidth: number;
  inspectorWidth: number;
  /** Share of the dock height given to the timeline. */
  timelineHeight: number;
}

export const WORKSPACE_DEFS: Record<BuiltinWorkspaceId, WorkspaceDef> = {
  "short-form": {
    id: "short-form",
    labelKey: "workspace.short-form",
    defaultAspect: "9:16",
    assetsWidth: 0.24,
    inspectorWidth: 0.22,
    timelineHeight: 0.32,
  },
  "long-form": {
    id: "long-form",
    labelKey: "workspace.long-form",
    defaultAspect: "16:9",
    assetsWidth: 0.2,
    inspectorWidth: 0.22,
    timelineHeight: 0.42,
  },
};

/**
 * A workspace the person saved with "Save layout as…" (WP-2H.01b). It lives with the person, in
 * the persisted view state (localStorage), because a layout is a taste, not project data: it is
 * there in every project. The project's `panel_layout` carries a copy of each one the project
 * uses (`PanelLayout.customWorkspaces`), so the project opens the same on another machine.
 */
export interface CustomWorkspace {
  /** `custom-` and a token; stable across renames, so a project's reference survives one. */
  readonly id: WorkspaceId;
  readonly name: string;
  /** The preview aspect it opens with: the one showing when it was saved. */
  readonly defaultAspect: AspectId;
  /**
   * The layout as it was saved: what "Reset layout" returns the workspace to. The layout being
   * edited is `ViewState.layouts[id]`, per project, like the built-ins'.
   */
  readonly layout: SerializedDockview;
}

export const CUSTOM_WORKSPACE_PREFIX = "custom-";
/** The most custom workspaces kept; the engine caps `panel_layout` at 256 KiB. */
export const MAX_CUSTOM_WORKSPACES = 16;
export const MAX_WORKSPACE_NAME = 40;
/** The tombstones kept; the oldest go first. */
export const MAX_DELETED_WORKSPACES = 200;

export const isBuiltinWorkspace = (id: string): id is BuiltinWorkspaceId =>
  (BUILTIN_WORKSPACES as readonly string[]).includes(id);

/** The built-in a workspace is shaped like: its own, or for a custom one the closest by aspect. */
export function workspaceShape(
  id: WorkspaceId,
  customs: readonly CustomWorkspace[] = viewStore.getState().customWorkspaces,
): WorkspaceDef {
  if (isBuiltinWorkspace(id)) return WORKSPACE_DEFS[id];
  const aspect = ASPECTS.find((a) => a.id === customs.find((c) => c.id === id)?.defaultAspect);
  return aspect !== undefined && aspect.height > aspect.width
    ? WORKSPACE_DEFS["short-form"]
    : WORKSPACE_DEFS["long-form"];
}

/** The layout to show for `id`: the one being edited, else the saved one of a custom workspace. */
export function layoutToShow(
  s: Pick<ViewState, "layouts" | "customWorkspaces">,
  id: WorkspaceId,
): SerializedDockview | undefined {
  return s.layouts[id] ?? s.customWorkspaces.find((c) => c.id === id)?.layout;
}

export const TOOL_MODES = ["select", "razor", "ripple"] as const;
export type ToolMode = (typeof TOOL_MODES)[number];

/**
 * The part of the view the engine keeps per project (`view.get` / `view.set`, WP-1C.04):
 * playhead, zoom, scroll and selection; the panel layout rides along as `panel_layout` (see
 * `viewSync.ts`). It is kept out of localStorage: the engine is the source. The project's
 * `preview_quality` is not restored: the preview's quality is the person's preference
 * (`playback.quality_playing`, WP-2H.10).
 */
export interface EngineViewState {
  /** Playhead position, flicks. */
  playhead: number;
  /** Timeline zoom in pixels per second; `null` until set (the timeline picks a default). */
  zoom: number | null;
  /** Timeline scroll offset. */
  scroll: { x: number; y: number };
  /** Selected entities, in selection order. */
  selection: SelectionRef[];
  /**
   * The Source view's in and out marks per media asset (WP-2A.14), flicks in the media's own
   * time. Only assets with a mark are listed. The engine keeps them with the project's view
   * state (`ui-state.json`), so they survive a reopen; they are not part of the document.
   */
  sourceMarks: SourceMarksMap;
  /**
   * The sequence the editor shows (WP-2B.03): the timeline, the preview and playback are its.
   * `null` until one is chosen: the first sequence then shows. The engine keeps it with the
   * project's view state (`active_sequence`) and plays that sequence.
   */
  activeSequence: SequenceId | null;
}

/**
 * The sequence tabs above the timeline (WP-2B.03): the order the person gave them and the ones
 * they closed (a closed sequence stays in the project). Sequences in neither list follow in
 * their own order. Kept with the project's panel layout (`panel_layout`).
 */
export interface SequenceTabs {
  readonly order: readonly SequenceId[];
  readonly closed: readonly SequenceId[];
}

export const NO_SEQUENCE_TABS: SequenceTabs = { order: [], closed: [] };

/**
 * The sequences a person came through to reach the one they are editing (WP-2B.05), outermost
 * first: the breadcrumb of an entered compound clip. It is a record of the way in, not a
 * promise: `compound/model.ts` `validTrail` keeps only the part of it that is still true of the
 * document, so an undo that removes a compound clip, a deleted sequence or a tab clicked
 * meanwhile can leave a stale list behind without it ever being shown.
 */
export type CompoundTrail = readonly SequenceId[];

export const NO_COMPOUND_TRAIL: CompoundTrail = [];

/** The marks of every marked asset, by media id. */
export type SourceMarksMap = Readonly<Partial<Record<MediaId, SourceMarks>>>;

const NO_MARKS: SourceMarksMap = {};

export const initialEngineView: EngineViewState = {
  playhead: 0,
  zoom: null,
  scroll: { x: 0, y: 0 },
  selection: [],
  sourceMarks: NO_MARKS,
  activeSequence: null,
};

export interface ViewState extends EngineViewState {
  /** Session only: the active timeline tool. */
  toolMode: ToolMode;
  /** Session only: timeline snapping to playhead and clip edges (`N`, WP-1M.06). */
  snapping: boolean;
  /**
   * Master output gain (linear, `0..=4`, 1 = unity): the transport bar's volume (WP-1M.04). The
   * engine keeps it per project (`master_gain`); the transport sends it as the slider moves
   * (`view.set`), so `viewSync` only restores it.
   */
  masterGain: number;
  /** Session only: the output is muted (the engine gets `master_gain` 0, WP-1M.04). */
  muted: boolean;
  /** Session only: safe-area guides over the preview (WP-1M.04). */
  safeAreas: boolean;
  /**
   * Session only: the clips whose keyframe lanes are open on the timeline (WP-2C.05), by item
   * ID. View state, not project data: nothing here is saved or sent to the engine.
   */
  keyframeLanes: readonly string[];
  /**
   * Session only: the clip last clicked on the timeline (plain, Shift or Ctrl), which the
   * preview's transform handles follow when several clips are selected. It is `null` once that
   * clip leaves the selection. View state: nothing here is saved or sent to the engine.
   */
  lastClicked: ItemId | null;
  workspaceId: WorkspaceId;
  assetTab: AssetTabId;
  aspect: AspectId;
  /** Last dockview layout per workspace; absent means "use the workspace default". */
  layouts: Partial<Record<WorkspaceId, SerializedDockview>>;
  /** The workspaces the person saved (WP-2H.01b), in the order they were made. */
  customWorkspaces: readonly CustomWorkspace[];
  /**
   * Ids of custom workspaces the person deleted (a tombstone each), newest last. A project that
   * was saved while using one carries a copy of it; without this the copy would bring it back on
   * this computer. Ids are random, so saving a new workspace with the same name is a new id and
   * is not held back. Persisted with the person's list.
   */
  deletedWorkspaces: readonly string[];
  /** Bumped when a layout must be rebuilt from its default (reset). */
  layoutRevision: number;
  /** The project's sequence tabs: their order and the closed ones (WP-2B.03). */
  sequenceTabs: SequenceTabs;
  /** The way into the shown sequence through compound clips (WP-2B.05); empty: opened directly. */
  compoundTrail: CompoundTrail;
}

export interface ViewActions {
  switchWorkspace: (id: WorkspaceId) => void;
  saveLayout: (id: WorkspaceId, layout: SerializedDockview) => void;
  resetWorkspace: (id: WorkspaceId) => void;
  /**
   * Adds a saved workspace and shows it: its layout is also the one being edited, so the project
   * carries it from now on. Refused (`false`) over the limit or for an id already taken.
   */
  addCustomWorkspace: (workspace: CustomWorkspace) => boolean;
  /** Changes a custom workspace's name; the built-ins cannot be renamed. */
  renameCustomWorkspace: (id: WorkspaceId, name: string) => void;
  /**
   * Removes a custom workspace and its layout. When it is the one showing, the dock goes to
   * `fallback` (a built-in). The built-ins cannot be deleted.
   */
  deleteCustomWorkspace: (id: WorkspaceId, fallback?: BuiltinWorkspaceId) => void;
  setAssetTab: (tab: AssetTabId) => void;
  setAspect: (aspect: AspectId) => void;
  setToolMode: (mode: ToolMode) => void;
  setSnapping: (on: boolean) => void;
  setPlayhead: (flicks: number) => void;
  setZoom: (pxPerSec: number | null) => void;
  setScroll: (x: number, y: number) => void;
  setSelection: (selection: SelectionRef[]) => void;
  setLastClicked: (id: ItemId | null) => void;
  /**
   * Shows another sequence (WP-2B.03). The selection is of the sequence before, so it is
   * emptied; `viewSync` tells the engine at once, and playback follows. `trail` is the way in
   * through compound clips (WP-2B.05); a sequence shown any other way, a tab or the keys, has
   * none, so the breadcrumb goes away with the switch.
   */
  setActiveSequence: (sequence: SequenceId | null, trail?: CompoundTrail) => void;
  /** Replaces the order and the closed list of the sequence tabs. */
  setSequenceTabs: (tabs: SequenceTabs) => void;
  /** Replaces the marks of `media`; `null` (or marks with neither end) clears them. */
  setSourceMarks: (media: MediaId, marks: SourceMarks | null) => void;
  setMasterGain: (gain: number) => void;
  setMuted: (muted: boolean) => void;
  setSafeAreas: (on: boolean) => void;
  /** Replaces the clips whose keyframe lanes are open. */
  setKeyframeLanes: (items: readonly string[]) => void;
  /**
   * Takes the engine's view state (`view.get` on open, `view.changed` from another client)
   * and, when it carries a panel layout, the workspace, aspect and layouts. `viewSync` calls it;
   * nothing it sets is sent back.
   */
  applyEngineView: (ui: Partial<UiState>) => void;
  /**
   * Another project is open, or none (issue #233): everything that belonged to the one before
   * goes back to what a launch starts with (playhead, zoom, scroll, selection, source marks,
   * open keyframe lanes, master gain and mute). The panels stay: the project's own layout, when
   * it has one, comes with its view (`applyEngineView`).
   */
  resetProjectView: () => void;
}

export type ViewStore = ViewState & ViewActions;

export const initialViewState: ViewState = {
  ...initialEngineView,
  toolMode: "select",
  snapping: true,
  masterGain: 1,
  muted: false,
  safeAreas: false,
  keyframeLanes: [],
  lastClicked: null,
  workspaceId: "short-form",
  assetTab: "media",
  aspect: WORKSPACE_DEFS["short-form"].defaultAspect,
  layouts: {},
  customWorkspaces: [],
  deletedWorkspaces: [],
  layoutRevision: 0,
  sequenceTabs: NO_SEQUENCE_TABS,
  compoundTrail: NO_COMPOUND_TRAIL,
};

export const VIEW_STORAGE_KEY = "cutweave.view";

const isOneOf = <T extends string>(list: readonly T[], value: unknown): value is T =>
  typeof value === "string" && (list as readonly string[]).includes(value);

const isAspect = (value: unknown): value is AspectId =>
  typeof value === "string" && ASPECTS.some((a) => a.id === value);

const isRecord = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);

/** The name a custom workspace keeps: trimmed, one line, at most `MAX_WORKSPACE_NAME` letters. */
export function cleanWorkspaceName(name: string): string {
  return name.replace(/\s+/g, " ").trim().slice(0, MAX_WORKSPACE_NAME).trim();
}

/** The well-formed custom workspaces of a persisted or stored list; the rest is dropped. */
export function customWorkspacesFrom(value: unknown): CustomWorkspace[] {
  if (!Array.isArray(value)) return [];
  const seen = new Set<string>();
  const out: CustomWorkspace[] = [];
  for (const item of value) {
    if (!isRecord(item) || typeof item.id !== "string" || typeof item.name !== "string") continue;
    const name = cleanWorkspaceName(item.name);
    if (
      !item.id.startsWith(CUSTOM_WORKSPACE_PREFIX) ||
      item.id.length <= CUSTOM_WORKSPACE_PREFIX.length ||
      name === "" ||
      !isRecord(item.layout) ||
      seen.has(item.id) ||
      out.length >= MAX_CUSTOM_WORKSPACES
    ) {
      continue;
    }
    seen.add(item.id);
    out.push({
      id: item.id,
      name,
      defaultAspect: isAspect(item.defaultAspect) ? item.defaultAspect : "16:9",
      layout: item.layout as unknown as SerializedDockview,
    });
  }
  return out;
}

/** The layouts of a stored map that belong to a workspace in `known`; the rest is dropped. */
function layoutsFrom(
  value: unknown,
  known: (id: string) => boolean,
): Partial<Record<WorkspaceId, SerializedDockview>> {
  const layouts: Partial<Record<WorkspaceId, SerializedDockview>> = {};
  if (!isRecord(value)) return layouts;
  for (const [id, layout] of Object.entries(value)) {
    if (known(id) && isRecord(layout)) layouts[id] = layout as unknown as SerializedDockview;
  }
  return layouts;
}

/** Keeps only well-formed persisted values so a stale or hand-edited blob cannot break startup. */
function sanitize(persisted: unknown): Partial<ViewState> {
  if (!isRecord(persisted)) return {};
  const p = persisted;
  const out: Partial<ViewState> = {};
  const customs = customWorkspacesFrom(p.customWorkspaces);
  const known = (id: string) => isBuiltinWorkspace(id) || customs.some((c) => c.id === id);
  if (p.customWorkspaces !== undefined) out.customWorkspaces = customs;
  if (Array.isArray(p.deletedWorkspaces)) {
    out.deletedWorkspaces = [
      ...new Set(
        p.deletedWorkspaces.filter(
          (id): id is string => typeof id === "string" && id.startsWith(CUSTOM_WORKSPACE_PREFIX),
        ),
      ),
    ].slice(-MAX_DELETED_WORKSPACES);
  }
  // A workspace that is gone (deleted, or never saved on this machine) falls back to the default.
  if (typeof p.workspaceId === "string" && known(p.workspaceId)) out.workspaceId = p.workspaceId;
  if (isOneOf(ASSET_TABS, p.assetTab)) out.assetTab = p.assetTab;
  if (isAspect(p.aspect)) out.aspect = p.aspect;
  if (isRecord(p.layouts)) out.layouts = layoutsFrom(p.layouts, known);
  return out;
}

/** The panel layout as stored in the engine's `panel_layout` (opaque to it). */
export interface PanelLayout {
  workspaceId: WorkspaceId;
  aspect: AspectId;
  layouts: Partial<Record<WorkspaceId, SerializedDockview>>;
  /**
   * The custom workspaces this project uses (the one showing, and any with a layout here), with
   * their saved layouts. Absent in a blob written before custom workspaces: none then. Optional
   * and read with a default, so the blob's version does not change (WP-2H.01b).
   */
  customWorkspaces: readonly CustomWorkspace[];
  /** Absent in a blob written before there were tabs: every sequence then has a tab. */
  sequenceTabs: SequenceTabs;
  /** Absent in a blob written before compound clips could be entered: no way in. */
  compoundTrail: CompoundTrail;
}

/** Version tag of the `panel_layout` blob; bump when its shape changes. */
export const PANEL_LAYOUT_VERSION = 1;

/** The custom workspaces a project uses: the one showing and those with a layout of its own. */
function usedCustoms(
  s: Pick<ViewState, "workspaceId" | "layouts"> & {
    customWorkspaces?: readonly CustomWorkspace[] | undefined;
  },
): CustomWorkspace[] {
  return (s.customWorkspaces ?? []).filter((c) => c.id === s.workspaceId || c.id in s.layouts);
}

/** The `panel_layout` value to store in the engine for the current view state. */
export function panelLayoutOf(
  s: Pick<ViewState, "workspaceId" | "aspect" | "layouts"> & {
    customWorkspaces?: readonly CustomWorkspace[] | undefined;
    sequenceTabs?: SequenceTabs;
    compoundTrail?: CompoundTrail;
  },
): unknown {
  const tabs = s.sequenceTabs ?? NO_SEQUENCE_TABS;
  const trail = s.compoundTrail ?? NO_COMPOUND_TRAIL;
  const customs = usedCustoms(s);
  return {
    v: PANEL_LAYOUT_VERSION,
    workspaceId: s.workspaceId,
    aspect: s.aspect,
    layouts: s.layouts,
    // Left out while the project uses none, so a blob without custom workspaces reads as before.
    ...(customs.length > 0 && { customWorkspaces: customs }),
    // Left out while the person never ordered or closed a tab, so the blob reads as before.
    ...((tabs.order.length > 0 || tabs.closed.length > 0) && {
      sequenceTabs: { order: tabs.order, closed: tabs.closed },
    }),
    // Kept with the project so that a reload shows the breadcrumb of the compound clip it was
    // inside, not just the inner sequence with no way back to the one above.
    ...(trail.length > 0 && { compoundTrail: [...trail] }),
  };
}

const idList = (value: unknown): SequenceId[] =>
  Array.isArray(value)
    ? [...new Set(value.filter((id): id is SequenceId => typeof id === "string"))]
    : [];

/** The tabs of a `panel_layout` blob; anything malformed reads as "every sequence has a tab". */
function sequenceTabsFrom(value: unknown): SequenceTabs {
  if (typeof value !== "object" || value === null) return NO_SEQUENCE_TABS;
  const v = value as Record<string, unknown>;
  const order = idList(v.order);
  const closed = idList(v.closed);
  return order.length === 0 && closed.length === 0 ? NO_SEQUENCE_TABS : { order, closed };
}

/**
 * Narrows the engine's opaque `panel_layout` (`unknown`, `null` until the UI first sets it) to
 * what this build understands; `null` when it is absent, from another version or malformed.
 */
export function panelLayoutFrom(value: unknown): PanelLayout | null {
  if (typeof value !== "object" || value === null) return null;
  const v = value as Record<string, unknown>;
  if (v.v !== PANEL_LAYOUT_VERSION) return null;
  const clean = sanitize({
    workspaceId: v.workspaceId,
    aspect: v.aspect,
    layouts: v.layouts,
    customWorkspaces: v.customWorkspaces,
  });
  // A workspace this blob names but does not carry (a custom one it lost) is a layout this build
  // cannot show: the project then opens with the editor's own.
  if (clean.workspaceId === undefined || clean.aspect === undefined) return null;
  return {
    workspaceId: clean.workspaceId,
    aspect: clean.aspect,
    layouts: clean.layouts ?? {},
    customWorkspaces: clean.customWorkspaces ?? [],
    sequenceTabs: sequenceTabsFrom(v.sequenceTabs),
    compoundTrail: idList(v.compoundTrail),
  };
}

const sameIds = (a: readonly string[], b: readonly string[]): boolean =>
  a.length === b.length && a.every((id, i) => id === b[i]);

/** Whether a layout read from the engine is, field for field, the one the store already holds. */
function samePanelLayout(
  layout: PanelLayout,
  s: Pick<ViewState, "workspaceId" | "aspect" | "layouts" | "sequenceTabs" | "customWorkspaces">,
): boolean {
  return (
    layout.workspaceId === s.workspaceId &&
    layout.aspect === s.aspect &&
    JSON.stringify(layout.layouts) === JSON.stringify(s.layouts) &&
    JSON.stringify(layout.sequenceTabs) === JSON.stringify(s.sequenceTabs) &&
    // A workspace the project carries and this person lacks is news; their own copy of one the
    // project also carries wins (see `fillInWorkspaces`), so that is not a difference.
    layout.customWorkspaces.every((c) => s.customWorkspaces.some((own) => own.id === c.id))
  );
}

/**
 * `layout` without the workspaces this person deleted: their copies, their layouts, and, when the
 * project was showing one, the workspace (Long-form shows instead, keeping the project's aspect).
 */
function withoutDeleted(layout: PanelLayout, deleted: readonly string[]): PanelLayout {
  if (deleted.length === 0) return layout;
  const gone = (id: string) => deleted.includes(id);
  if (
    !gone(layout.workspaceId) &&
    !layout.customWorkspaces.some((c) => gone(c.id)) &&
    !Object.keys(layout.layouts).some(gone)
  ) {
    return layout;
  }
  return {
    ...layout,
    workspaceId: gone(layout.workspaceId) ? "long-form" : layout.workspaceId,
    layouts: Object.fromEntries(Object.entries(layout.layouts).filter(([id]) => !gone(id))),
    customWorkspaces: layout.customWorkspaces.filter((c) => !gone(c.id)),
  };
}

/** `own` plus the project's workspaces that `own` lacks: the person's copy of one wins. */
function fillInWorkspaces(
  own: readonly CustomWorkspace[],
  fromProject: readonly CustomWorkspace[],
): readonly CustomWorkspace[] {
  const missing = fromProject.filter((c) => !own.some((o) => o.id === c.id));
  return missing.length === 0 ? own : [...own, ...missing].slice(0, MAX_CUSTOM_WORKSPACES);
}

/** The browser's localStorage when it works; `undefined` (no persistence) when it does not. */
function browserStorage(): StateStorage | undefined {
  try {
    const probe = `${VIEW_STORAGE_KEY}.probe`;
    globalThis.localStorage.setItem(probe, "1");
    globalThis.localStorage.removeItem(probe);
    return globalThis.localStorage;
  } catch {
    return undefined;
  }
}

function memoryStorage(): StateStorage {
  const data = new Map<string, string>();
  return {
    getItem: (key) => data.get(key) ?? null,
    setItem: (key, value) => void data.set(key, value),
    removeItem: (key) => void data.delete(key),
  };
}

/**
 * Builds a view store. Pass `storage` to persist (the app uses localStorage); omit it for an
 * in-memory store. The persisted subset is workspace, asset tab, preview aspect
 * and per-workspace layouts; WP-1M.02 later mirrors the layout part to the engine (`view.set`).
 */
export function createViewStore(storage?: StateStorage) {
  const medium = storage ?? memoryStorage();
  return createStore<ViewStore>()(
    persist(
      (set, get) => ({
        ...initialViewState,
        switchWorkspace: (id) =>
          set((s) => {
            if (s.workspaceId === id) return {};
            const custom = s.customWorkspaces.find((c) => c.id === id);
            if (custom === undefined && !isBuiltinWorkspace(id)) return {};
            return {
              workspaceId: id,
              aspect: custom?.defaultAspect ?? workspaceShape(id, s.customWorkspaces).defaultAspect,
            };
          }),
        saveLayout: (id, layout) => set((s) => ({ layouts: { ...s.layouts, [id]: layout } })),
        resetWorkspace: (id) =>
          set((s) => {
            const { [id]: _dropped, ...layouts } = s.layouts;
            return { layouts, layoutRevision: s.layoutRevision + 1 };
          }),
        addCustomWorkspace: (workspace) => {
          const [clean] = customWorkspacesFrom([workspace]);
          const s = get();
          if (
            clean === undefined ||
            s.customWorkspaces.length >= MAX_CUSTOM_WORKSPACES ||
            s.customWorkspaces.some((c) => c.id === clean.id) ||
            s.deletedWorkspaces.includes(clean.id)
          ) {
            return false;
          }
          set({
            customWorkspaces: [...s.customWorkspaces, clean],
            layouts: { ...s.layouts, [clean.id]: clean.layout },
            workspaceId: clean.id,
            aspect: clean.defaultAspect,
          });
          return true;
        },
        renameCustomWorkspace: (id, name) =>
          set((s) => {
            const clean = cleanWorkspaceName(name);
            if (clean === "" || !s.customWorkspaces.some((c) => c.id === id && c.name !== clean)) {
              return {};
            }
            return {
              customWorkspaces: s.customWorkspaces.map((c) =>
                c.id === id ? { ...c, name: clean } : c,
              ),
            };
          }),
        deleteCustomWorkspace: (id, fallback = "long-form") =>
          set((s) => {
            if (!s.customWorkspaces.some((c) => c.id === id)) return {};
            const { [id]: _dropped, ...layouts } = s.layouts;
            return {
              customWorkspaces: s.customWorkspaces.filter((c) => c.id !== id),
              deletedWorkspaces: [...s.deletedWorkspaces, id].slice(-MAX_DELETED_WORKSPACES),
              layouts,
              ...(s.workspaceId === id && {
                workspaceId: fallback,
                aspect: WORKSPACE_DEFS[fallback].defaultAspect,
              }),
            };
          }),
        setAssetTab: (assetTab) => set(() => ({ assetTab })),
        setAspect: (aspect) => set(() => ({ aspect })),
        setToolMode: (toolMode) => set(() => ({ toolMode })),
        setSnapping: (snapping) => set(() => ({ snapping })),
        setPlayhead: (playhead) => set(() => ({ playhead: Math.max(0, Math.round(playhead)) })),
        setZoom: (zoom) => set(() => ({ zoom })),
        setScroll: (x, y) => set(() => ({ scroll: { x: Math.max(0, x), y: Math.max(0, y) } })),
        setSelection: (selection) =>
          set((s) => ({
            selection,
            // The clip last clicked is forgotten once it is no longer selected.
            lastClicked:
              s.lastClicked !== null &&
              selection.some((r) => r.kind === "item" && r.id === s.lastClicked)
                ? s.lastClicked
                : null,
          })),
        setLastClicked: (lastClicked) => set(() => ({ lastClicked })),
        setActiveSequence: (activeSequence, trail = NO_COMPOUND_TRAIL) =>
          set((s) =>
            s.activeSequence === activeSequence
              ? sameIds(s.compoundTrail, trail)
                ? {}
                : { compoundTrail: trail }
              : {
                  activeSequence,
                  compoundTrail: trail,
                  selection: s.selection.length === 0 ? s.selection : [],
                  lastClicked: null,
                },
          ),
        setSequenceTabs: (sequenceTabs) => set(() => ({ sequenceTabs })),
        setSourceMarks: (media, marks) =>
          set((s) => {
            const { [media]: _old, ...rest } = s.sourceMarks;
            const empty = marks === null || (marks.in == null && marks.out == null);
            if (empty) return _old === undefined ? {} : { sourceMarks: rest };
            return {
              sourceMarks: { ...rest, [media]: { in: marks.in ?? null, out: marks.out ?? null } },
            };
          }),
        setMasterGain: (gain) =>
          set(() => (Number.isFinite(gain) ? { masterGain: Math.min(4, Math.max(0, gain)) } : {})),
        setMuted: (muted) => set(() => ({ muted })),
        setSafeAreas: (safeAreas) => set(() => ({ safeAreas })),
        setKeyframeLanes: (keyframeLanes) => set(() => ({ keyframeLanes })),
        applyEngineView: (ui) =>
          set((s) => {
            const next: Partial<ViewState> = {};
            if (typeof ui.playhead === "number") next.playhead = ui.playhead;
            if (ui.zoom !== undefined) next.zoom = ui.zoom;
            if (ui.scroll !== undefined) {
              next.scroll = { x: ui.scroll.x ?? s.scroll.x, y: ui.scroll.y ?? s.scroll.y };
            }
            if (ui.selection !== undefined) next.selection = ui.selection;
            if (typeof ui.master_gain === "number") next.masterGain = ui.master_gain;
            if (typeof ui.source_marks === "object" && ui.source_marks !== null) {
              next.sourceMarks = ui.source_marks;
            }
            // `null`: none chosen, or the chosen one was deleted (the first sequence shows).
            if (ui.active_sequence !== undefined) next.activeSequence = ui.active_sequence;
            // The dock is rebuilt for a layout that really differs, and only then: rebuilding
            // remounts every panel, which costs what they hold and the keyboard focus with it.
            // `view.changed` carries the whole state after any change, the engine's own pruning
            // of a deleted selection included, so the layout the editor already has arrives
            // again and again while someone works (issue #276).
            const read = panelLayoutFrom(ui.panel_layout);
            // What this person deleted stays deleted, whatever the project still carries.
            const layout = read === null ? null : withoutDeleted(read, s.deletedWorkspaces);
            if (layout !== null && !samePanelLayout(layout, s)) {
              const { customWorkspaces: theirs, ...rest } = layout;
              Object.assign(next, rest, {
                customWorkspaces: fillInWorkspaces(s.customWorkspaces, theirs),
                layoutRevision: s.layoutRevision + 1,
              });
            } else if (layout !== null && !sameIds(layout.compoundTrail, s.compoundTrail)) {
              // The way into a compound clip is no reason to rebuild the dock.
              next.compoundTrail = layout.compoundTrail;
            }
            return next;
          }),
        resetProjectView: () =>
          set(() => ({
            ...initialEngineView,
            keyframeLanes: initialViewState.keyframeLanes,
            masterGain: initialViewState.masterGain,
            muted: initialViewState.muted,
            sequenceTabs: NO_SEQUENCE_TABS,
            compoundTrail: NO_COMPOUND_TRAIL,
          })),
      }),
      {
        name: VIEW_STORAGE_KEY,
        version: 1,
        storage: createJSONStorage(() => medium),
        partialize: (s) => ({
          workspaceId: s.workspaceId,
          assetTab: s.assetTab,
          aspect: s.aspect,
          layouts: s.layouts,
          customWorkspaces: s.customWorkspaces,
          deletedWorkspaces: s.deletedWorkspaces,
        }),
        merge: (persisted, current) => ({ ...current, ...sanitize(persisted) }),
      },
    ),
  );
}

export const viewStore = createViewStore(browserStorage());

export function useViewStore<T>(selector: (state: ViewStore) => T): T {
  return useStore(viewStore, selector);
}
