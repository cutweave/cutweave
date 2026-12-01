// SPDX-License-Identifier: GPL-3.0-or-later
// The editor side of the timeline (WP-2A.10, arch §16 and §5.1): the interaction state machine of
// WP-2A.08 (`createTimelineMachine`) fed from the canvas, the keys, the window and the bin, its
// environment kept current from the stores, and its intents carried out. Every edit is an engine
// command (gestures through `gestureTx.ts`); the document changes only when the engine's
// `doc.patched` comes back, never here. View state (selection, playhead, zoom, scroll, snapping)
// goes to `viewStore`; what only the timeline draws (snap guides, marquee, the drop ghost, the
// cursor, the tool) to `ui`. Framework-free, so the flows run against a real engine in Vitest;
// `useTimelineHost` binds it to React.
//
// The host also owns what the machine leaves to it: track headers (select, the lock, mute and hide
// toggles, rename), markers and in/out (M, I, O), replace-by-Alt-drop, selecting what an insert,
// paste or duplicate created, and the toasts.
import type { ItemId, RpcClient, SelectionRef, SequenceId, TrackId } from "@cutweave/protocol";
import {
  type Cursor,
  createSnapPort,
  createTimelineMachine,
  type DropPreview,
  type DroppedMedia,
  FLICKS_PER_SECOND,
  type FrameScheduler,
  type GestureEdit,
  type HitResult,
  type MachineAction,
  type MachineCommand,
  type MachineEnv,
  type MachineEvent,
  type MachineIntent,
  type MachineState,
  machineKeyAction,
  type Rect,
  type SnapGuide,
  type SnapOutcome,
  type SnapPort,
  type TimelineMachine,
  type TimelineMarker,
  type TimelineModel,
  type TimelinePointerEvent,
  type Tool,
} from "@cutweave/timeline";
import type { StoreApi } from "zustand";
import { createStore } from "zustand/vanilla";
import type { EngineStoreState } from "../engine/engineStore.ts";
import type { TKey } from "../i18n/index.ts";
import type { DraggedMedia } from "../media/dragStore.ts";
import { insertDurationFor } from "../media/insertDuration.ts";
import type { DocStore } from "../state/docStore.ts";
import type { RecordingStore } from "../state/recordingStore.ts";
import { selectActiveSequenceId, selectInOut, selectTimelineModel } from "../state/selectors.ts";
import type { ToastStore } from "../state/toastStore.ts";
import type { ViewStore } from "../state/viewStore.ts";
import { describeRefusal, FAILED_TITLE, heldByOther, type Translate } from "./errors.ts";
import { EngineQueue, GestureTransactions, toRpcError } from "./gestureTx.ts";
import { inOutArgs, markerArgs } from "./inOut.ts";
import {
  addKey,
  animatedProps,
  clearKeys,
  createLanesToggle,
  deleteKeys,
  findClip,
  type KeyAddress,
  keySelectionStore,
  keysAt,
  type LanesToggle,
  moveArgs,
  movedKeys,
  nudgeKeys,
  orderedKeys,
  pruneKeys,
  sameKey,
  selectKeys,
  toggleKey,
} from "./keyframes.ts";
import type { LocksState } from "./locks.ts";
import { callWithNewTrackHeight, createdTracks, setNewTrackHeights } from "./newTracks.ts";
import type { MachinePrefs } from "./prefs.ts";
import { RttProbe } from "./rttProbe.ts";

/** What the host needs from the live `TimelineView`. */
export interface TimelineGeometry {
  /** The view's zoom and scroll as it applied them (clamped). */
  getViewState(): { readonly pxPerSec: number; readonly scrollX: number; readonly scrollY: number };
  hitTest(x: number, y: number): HitResult;
  itemsInRect(rect: Rect): readonly string[];
  timeToX(t: number): number;
  visibleRange(): { t0: number; t1: number };
  trackNameRect?(trackId: string): Rect | null;
  itemRect?(itemId: string): Rect | null;
  markerAt?(x: number, y: number): TimelineMarker | null;
  zoomBy?(factor: number, anchorX?: number): void;
  zoomToRange?(t0: number, t1: number): void;
  zoomToFit?(): void;
  scrollBy?(dx: number, dy?: number): void;
}

/** The lane area in canvas CSS px (auto-scroll starts near its edges). */
export interface LaneBox {
  readonly left: number;
  readonly right: number;
  readonly top: number;
  readonly bottom: number;
}

/** What only the timeline draws and shows, and the session's tool choices. */
export interface TimelineUi {
  readonly tool: Tool;
  /** The toolbar's link toggle: a click selects a clip's whole linked group. */
  readonly linkedSelection: boolean;
  readonly snapGuides: readonly SnapGuide[];
  readonly marquee: Rect | null;
  /** Where a dragged clip or card lands (the drop ghost). */
  readonly preview: DropPreview | null;
  /** An Alt-drop would replace this clip's media (`clip.replace`). */
  readonly replaceTarget: string | null;
  readonly cursor: Cursor;
  /** The machine's state (the panel exposes it as `data-state`). */
  readonly state: MachineState["mode"]["name"];
}

/** The track whose name is being edited in place, and why the last commit was refused. */
export interface RenameState {
  readonly trackId: string | null;
  readonly reason: string | null;
}

export type RenameOutcome = "renamed" | "unchanged" | "refused" | "failed";

/** The machine's cursors as CSS cursors. */
export const CSS_CURSOR: Readonly<Record<Cursor, string>> = {
  auto: "",
  default: "default",
  move: "move",
  copy: "copy",
  "trim-start": "w-resize",
  "trim-end": "e-resize",
  "ripple-start": "w-resize",
  "ripple-end": "e-resize",
  roll: "col-resize",
  slip: "ew-resize",
  slide: "move",
  razor: "crosshair",
  grab: "grab",
  grabbing: "grabbing",
  "zoom-in": "zoom-in",
  "zoom-out": "zoom-out",
  scrub: "ew-resize",
  "not-allowed": "not-allowed",
  locked: "not-allowed",
};

export interface TimelineHostDeps {
  readonly doc: StoreApi<DocStore>;
  readonly view: StoreApi<ViewStore>;
  readonly engine: StoreApi<EngineStoreState>;
  readonly toasts: StoreApi<ToastStore>;
  readonly t: Translate;
  /** Who holds which clip (`locksStore`); absent: nobody. */
  readonly locks?: StoreApi<Pick<LocksState, "byItem">>;
  /** The canvas window's animation frames (a detached Timeline has its own). */
  readonly frames?: FrameScheduler;
  /** Shared snapping (default: the wasm index; `initMath()` must have resolved). */
  readonly snap?: SnapPort;
  /** The transport's latest-wins `view.seek`; without it the view's playhead moves alone. */
  readonly seek?: (t: number) => void;
  /**
   * Editing and Timeline preferences the machine reads (WP-2A.13); `syncPrefs()` after one
   * changed.
   */
  readonly prefs?: () => Partial<MachinePrefs>;
  /** Match frame (F, WP-2A.14): opens the clip under the playhead in the Source view. */
  readonly matchFrame?: () => void;
  /**
   * A double-click on a compound clip (WP-2B.05): shows the sequence it plays. Absent: the
   * double-click does nothing there. It is told every clip double-clicked and decides itself
   * whether the clip is a compound one.
   */
  readonly enterCompound?: (item: string) => void;
  /** "Keep video and audio linked": a placed video brings its sound (default: it does). */
  readonly linkAv?: () => boolean;
  /** "Height of new tracks" in pixels for `track.set_height`; `null`: the engine's default. */
  readonly newTrackHeight?: () => number | null;
  /**
   * The voiceover being recorded (WP-2E.04): the button's busy flag and what a stop forgets.
   * Without it the record button is idle and the commands still work.
   */
  readonly recording?: StoreApi<
    Pick<RecordingStore, "live" | "busy" | "setBusy" | "clear"> &
      Partial<Pick<RecordingStore, "armed">>
  >;
  /** Starts playback with a take (`transport.play`); without it recording leaves it alone. */
  readonly play?: () => void;
}

/** The labels of gesture undo steps. */
const HISTORY: Readonly<Record<GestureEdit, TKey>> = {
  move: "timeline.history.move",
  duplicate: "timeline.history.duplicate",
  trim: "timeline.history.trim",
  ripple_trim: "timeline.history.rippleTrim",
  roll: "timeline.history.roll",
  slip: "timeline.history.slip",
  slide: "timeline.history.slide",
  keyframe: "timeline.history.keyframe",
  insert: "timeline.history.insert",
};

/** The toast title when a gesture does not happen. */
const GESTURE_FAILED: Readonly<Record<GestureEdit, TKey>> = {
  move: FAILED_TITLE.move,
  duplicate: FAILED_TITLE.duplicate,
  trim: FAILED_TITLE.trim,
  ripple_trim: FAILED_TITLE.trim,
  roll: "timeline.failed.roll",
  slip: "timeline.failed.slip",
  slide: "timeline.failed.slide",
  keyframe: "timeline.failed.keyframe",
  insert: FAILED_TITLE.insert,
};

/** The toast title when a one-shot command is refused. */
const COMMAND_FAILED: Readonly<Record<string, TKey>> = {
  "clip.split": FAILED_TITLE.split,
  "item.delete": FAILED_TITLE.delete,
  "timeline.ripple_delete": FAILED_TITLE.delete,
  "item.move": FAILED_TITLE.move,
  "timeline.add_marker": "timeline.failed.marker",
  "timeline.set_in_out": "timeline.failed.inOut",
  "timeline.clear_in_out": "timeline.failed.inOut",
  "track.set": "timeline.failed.track",
  "track.add": "timeline.failed.track",
  "clip.replace": "timeline.failed.replace",
  "audio.record_start": "timeline.failed.record",
  "audio.record_stop": "timeline.failed.record",
};

/** The toast title when a keyframe edit from a key or a double-click is refused. */
const KEY_FAILED = {
  move: "timeline.failed.keyframe",
  delete: "timeline.failed.keyframeDelete",
  add: "timeline.failed.keyframeAdd",
} as const satisfies Record<string, TKey>;

const NO_HIT: HitResult = {
  zone: "none",
  time: 0,
  trackId: null,
  trackIndex: -1,
  itemId: null,
  itemIndex: -1,
  keyframeIndex: -1,
  keyframeTime: null,
  prop: null,
  toggle: null,
};

const NO_GUIDES: readonly SnapGuide[] = [];
/** A snap of one time (a marker), not of a span. */
const SNAP_AT: readonly number[] = [0];
const NO_ITEMS: readonly string[] = [];

type Call = (name: string, args: unknown) => Promise<unknown>;

const itemRef = (id: string): SelectionRef => ({ kind: "item", id: id as ItemId });
const trackRef = (id: string): SelectionRef => ({ kind: "track", id: id as TrackId });

/** The keys the host keeps for itself (not the machine's). */
export type HostKeyCommand =
  | "timeline.toggle_keyframe_lanes"
  | "timeline.keyframe_next"
  | "timeline.keyframe_previous"
  | "timeline.add_marker"
  | "timeline.mark_in"
  | "timeline.mark_out"
  | "timeline.match_frame"
  | "track.rename";

export class TimelineHost {
  readonly ui: StoreApi<TimelineUi> = createStore<TimelineUi>(() => ({
    tool: "select",
    linkedSelection: true,
    snapGuides: NO_GUIDES,
    marquee: null,
    preview: null,
    replaceTarget: null,
    cursor: "default",
    state: "idle",
  }));

  readonly rename: StoreApi<RenameState> = createStore<RenameState>(() => ({
    trackId: null,
    reason: null,
  }));

  /** Update round trips of drags (UI → engine → patch → UI). */
  readonly probe: RttProbe;
  readonly #deps: TimelineHostDeps;
  readonly #queue = new EngineQueue();
  readonly #tx: GestureTransactions;
  readonly #machine: TimelineMachine;
  readonly #snap: SnapPort & { dispose?(): void };
  readonly #ownsSnap: boolean;
  readonly #unsubscribe: (() => void)[] = [];
  #geometry: TimelineGeometry | null = null;
  #canvas: HTMLElement | null = null;
  #lanes: (() => LaneBox) | null = null;
  #env: Partial<MachineEnv> = {};
  #selectionRefs: readonly SelectionRef[] | null = null;
  #selectionIds: readonly string[] = NO_ITEMS;
  /** The press whose "track is locked" toast went out (one per press). */
  #lockedPress: object | null = null;
  #disposed = false;
  #started = false;
  /** What the drag over the canvas carries (a card, or the Source view's marked range). */
  #dragged: DraggedMedia | null = null;
  /**
   * The keys a keyframe drag moves, by their stored times when it began (every update names
   * them: the transaction replaces its previous update), and how far they are now.
   */
  #keyDrag: {
    readonly item: string;
    readonly at: number;
    readonly prop: string | null;
    readonly keys: readonly KeyAddress[];
    delta: number;
  } | null = null;

  constructor(deps: TimelineHostDeps) {
    this.#deps = deps;
    this.probe = new RttProbe(deps.doc);
    this.#ownsSnap = deps.snap === undefined;
    this.#snap = deps.snap ?? createSnapPort();
    this.#tx = new GestureTransactions({
      rpc: () => this.#rpc(),
      queue: this.#queue,
      label: (edit) => deps.t(HISTORY[edit]),
      answer: (event) => this.send(event),
      refused: (edit, error) => {
        if (edit === "keyframe") this.#endKeyDrag(null);
        this.#notify(GESTURE_FAILED[edit], error);
      },
      beforeCommit: async (_edit, output, tx) => {
        const rpc = this.#rpc();
        const height = deps.newTrackHeight?.() ?? null;
        if (rpc !== null) await setNewTrackHeights(rpc, tx, createdTracks(output), height);
      },
      committed: (edit, output) => this.#committed(edit, output),
      probe: this.probe,
    });
    this.#env = this.#readEnv();
    this.#machine = createTimelineMachine(
      {
        hitTest: (x, y) => this.#geometry?.hitTest(x, y) ?? NO_HIT,
        itemsInRect: (rect) => this.#geometry?.itemsInRect(rect) ?? NO_ITEMS,
        lanes: () => this.#lanes?.() ?? { left: 0, right: 0, top: 0, bottom: 0 },
        snap: this.#snap,
        keyframes: { command: (item, at, time, prop) => this.#keyCommand(item, at, time, prop) },
        ...(deps.frames !== undefined && { frames: deps.frames }),
      },
      this.#env,
    );
    this.#machine.subscribe((intents) => {
      for (const intent of intents) this.#carry(intent);
    });
  }

  /**
   * Starts following the stores and the engine (idempotent). The panel starts it when it mounts
   * and stops it when it unmounts, so a remount (React's development double effects included)
   * gets the same host back.
   */
  start(): void {
    if (this.#started || this.#disposed) return;
    this.#started = true;
    const deps = this.#deps;
    const sync = (): void => this.#syncEnv();
    this.#unsubscribe.push(deps.doc.subscribe(sync), deps.view.subscribe(sync));
    if (deps.locks !== undefined) this.#unsubscribe.push(deps.locks.subscribe(sync));
    this.#unsubscribe.push(
      deps.engine.subscribe((state, previous) => {
        if (state.rpc === previous.rpc) return;
        this.#listen(state.rpc);
      }),
    );
    this.#listen(deps.engine.getState().rpc);
    this.#syncEnv();
  }

  /** Rolls back any gesture in progress (as a lost window does) and stops following. */
  stop(): void {
    if (!this.#started) return;
    this.send({ type: "blur" });
    this.#started = false;
    for (const off of this.#unsubscribe) off();
    this.#unsubscribe.length = 0;
    this.#offEngine?.();
    this.#offEngine = null;
    // The snap index is the wasm module's; the next drag builds it again.
    if (this.#ownsSnap) this.#snap.dispose?.();
  }

  // ---- wiring ---------------------------------------------------------------------------------

  /** The machine's state (tests, debugging). */
  get state(): MachineState {
    return this.#machine.state;
  }

  /** Update requests sent so far (the engine traffic of drags). */
  get updatesSent(): number {
    return this.#tx.updates;
  }

  /** Connects the live view (null when it unmounts), its canvas and its lane box. */
  attach(
    geometry: TimelineGeometry | null,
    canvas: HTMLElement | null = null,
    lanes: (() => LaneBox) | null = null,
  ): void {
    this.#geometry = geometry;
    this.#canvas = canvas;
    this.#lanes = lanes;
    if (geometry !== null) this.#syncEnv();
  }

  /** A preference the machine reads changed (Settings > Editing, Settings > Timeline). */
  syncPrefs(): void {
    this.#syncEnv();
  }

  /** Whether a press or a gesture is under way (the ruler's marker drag stays out of its way). */
  get busy(): boolean {
    return this.#busy();
  }

  /**
   * `raw` snapped as the machine snaps a drag (issue #222, a marker dragged on the ruler):
   * `model` is the snapshot without what moves; `suspended` is Ctrl or Cmd held.
   */
  snapTime(model: TimelineModel, raw: number, suspended: boolean): SnapOutcome {
    const env = this.#machine.state.env;
    return this.#snap.snap({
      model,
      exclude: null,
      raw,
      offsets: SNAP_AT,
      pxPerSec: env.pxPerSec,
      thresholdPx: env.snapThresholdPx,
      kinds: env.snapKinds,
      suspended: suspended || !env.snapping,
      playhead: env.playhead,
      inOut: env.inOut,
    });
  }

  /** Resolves when every edit started so far has finished (tests). */
  settled(): Promise<void> {
    return this.#queue.settled();
  }

  /** Runs one machine event. */
  send(event: MachineEvent): void {
    if (this.#disposed) return;
    this.#machine.send(event);
    // Only a new state is written: every write re-renders the panel (a pointer move each frame).
    const state = this.#machine.state.mode.name;
    if (this.ui.getState().state !== state) this.ui.setState({ state });
    // The dragged keys stay marked where the drag has them.
    const drag = this.#keyDrag;
    if (drag !== null && state === "keyframe_dragging") {
      const selection = keySelectionStore.getState();
      if (selection.offset !== drag.delta) keySelectionStore.setState({ offset: drag.delta });
    }
  }

  /** For good (tests): stops, and the machine with it. */
  dispose(): void {
    if (this.#disposed) return;
    this.stop();
    this.#machine.dispose();
    this.#disposed = true;
  }

  #offEngine: (() => void) | null = null;

  /** The engine's `gesture.cancelled` (an idle gesture timed out) reaches the machine. */
  #listen(rpc: RpcClient | null): void {
    this.#offEngine?.();
    this.#offEngine = null;
    if (rpc === null) return;
    this.#offEngine = rpc.on("gesture.cancelled", (e) => {
      if (e.actor === "user") this.#tx.engineCancelled(e.tx_id, e.reason);
    });
  }

  // ---- environment ----------------------------------------------------------------------------

  #readEnv(): Partial<MachineEnv> {
    const { doc, view, locks, prefs } = this.#deps;
    const project = doc.getState().project;
    const v = view.getState();
    const live = this.#geometry?.getViewState();
    const ui = this.ui.getState();
    return {
      model: selectTimelineModel(project),
      sequence: selectActiveSequenceId(project) ?? "",
      pxPerSec: live?.pxPerSec ?? v.zoom ?? 100,
      scrollX: live?.scrollX ?? v.scroll.x,
      scrollY: live?.scrollY ?? v.scroll.y,
      playhead: v.playhead,
      selection: this.#itemSelection(v.selection),
      snapping: v.snapping,
      tool: ui.tool,
      linkedSelection: ui.linkedSelection,
      inOut: selectInOut(project),
      heldBy: locks?.getState().byItem ?? new Map(),
      ...prefs?.(),
    };
  }

  /** Sends the fields that changed since the machine last heard. */
  #syncEnv(): void {
    if (this.#disposed) return;
    if (this.#pruneSelection()) return; // the store change syncs again
    if (this.#keyDrag === null) pruneKeys(this.#deps.doc.getState().project);
    const next = this.#readEnv();
    const changed: Record<string, unknown> = {};
    let any = false;
    for (const key of Object.keys(next) as (keyof MachineEnv)[]) {
      if (next[key] !== this.#env[key] && !sameArray(next[key], this.#env[key])) {
        changed[key] = next[key];
        any = true;
      }
    }
    this.#env = next;
    if (any) this.send({ type: "env", env: changed as Partial<MachineEnv> });
  }

  #prunedFor: unknown = null;

  /**
   * After a document change the selection keeps the clips that still exist (timeline spec
   * INV-343): an undo, another actor or a delete can take selected clips away, and a selection
   * naming clips the engine no longer has is refused when the view is saved. Returns whether it
   * changed the selection.
   */
  #pruneSelection(): boolean {
    const project = this.#deps.doc.getState().project;
    if (project === null || project === this.#prunedFor) return false;
    this.#prunedFor = project;
    const view = this.#deps.view.getState();
    const items = view.selection.filter((r) => r.kind === "item");
    if (items.length === 0) return false;
    const tracks = Object.values(project.sequences).flatMap((s) => Object.values(s.tracks));
    const exists = (id: string) =>
      tracks.some((t) => (t.items as Record<string, unknown>)[id] !== undefined);
    const gone = new Set(items.filter((r) => !exists(r.id)).map((r) => r.id as string));
    if (gone.size === 0) return false;
    view.setSelection(view.selection.filter((r) => r.kind !== "item" || !gone.has(r.id)));
    return true;
  }

  #itemSelection(refs: readonly SelectionRef[]): readonly string[] {
    if (refs !== this.#selectionRefs) {
      this.#selectionRefs = refs;
      const ids = refs.filter((r) => r.kind === "item").map((r) => r.id as string);
      this.#selectionIds = sameArray(ids, this.#selectionIds) ? this.#selectionIds : ids;
    }
    return this.#selectionIds;
  }

  #model(): TimelineModel {
    return selectTimelineModel(this.#deps.doc.getState().project);
  }

  #sequence(): SequenceId | null {
    return selectActiveSequenceId(this.#deps.doc.getState().project);
  }

  // ---- input ----------------------------------------------------------------------------------

  /** A pointer event from `TimelineView.onPointer` (the menu host has the secondary button). */
  handlePointer(e: TimelinePointerEvent): void {
    const { hit } = e;
    const header = hit.zone === "header" || hit.zone === "header-name";
    if (e.type === "dblclick") {
      if (hit.zone === "header-name" && hit.trackId !== null) this.beginRename(hit.trackId);
      // On a clip's body, not its trim handles: those belong to the drag a double-click starts.
      if (hit.zone === "body" && hit.itemId !== null) this.#deps.enterCompound?.(hit.itemId);
      // A double-click on an open lane adds a key there, with the property's value there.
      if (hit.zone === "keyframe-lane" && hit.itemId !== null && hit.prop !== null) {
        this.addKeyAt(hit.itemId, hit.prop, hit.time);
      }
      return;
    }
    if (e.type === "down" && e.button === 0) this.#pressKey(e);
    if (e.type === "down" && e.button === 0 && hit.trackId !== null) {
      if (hit.zone === "header-toggle" && hit.toggle !== null) {
        this.toggleTrack(hit.trackId, hit.toggle);
      } else if (header) {
        this.#deps.view.getState().setSelection([trackRef(hit.trackId)]);
      }
    }
    const mods = { shift: e.shiftKey, alt: e.altKey, ctrl: e.ctrlKey, meta: e.metaKey };
    switch (e.type) {
      case "down":
        this.send({ type: "pointer.down", x: e.x, y: e.y, button: e.button, ...mods });
        break;
      case "move":
        this.send({ type: "pointer.move", x: e.x, y: e.y, ...mods });
        this.#lockedDrag();
        break;
      case "up":
        this.send({ type: "pointer.up", x: e.x, y: e.y, button: e.button, ...mods });
        this.#lockedPress = null;
        break;
      case "leave":
        this.send({ type: "pointer.leave" });
        break;
      case "cancel":
        this.send({ type: "pointer.cancel" });
        break;
      default:
        return;
    }
    this.#applyCursor();
  }

  /**
   * A key in the timeline panel. `action` is what the keymap made of it (`undefined`: no binding
   * there, the machine's default table decides). Returns whether it was handled.
   */
  handleKey(
    e: {
      readonly key: string;
      readonly shiftKey?: boolean;
      readonly altKey?: boolean;
      readonly ctrlKey?: boolean;
      readonly metaKey?: boolean;
    },
    down: boolean,
    action?: MachineAction | null,
  ): boolean {
    const mods = {
      shift: e.shiftKey === true,
      alt: e.altKey === true,
      ctrl: e.ctrlKey === true,
      meta: e.metaKey === true,
    };
    if (down && this.#keyAction(action === undefined ? machineKeyAction(e.key, mods) : action)) {
      return true;
    }
    if (down) {
      this.send({
        type: "key.down",
        key: e.key,
        ...mods,
        ...(action !== undefined && { action }),
      });
    } else {
      this.send({ type: "key.up", key: e.key, ...mods });
    }
    this.#applyCursor();
    // Only the timeline's own keys are taken (Ctrl+S and the rest go on to the app).
    return down && (action === undefined ? machineKeyAction(e.key, mods) : action) !== null;
  }

  /** A host key (markers, in/out, rename). Returns whether it did something. */
  runHostKey(command: HostKeyCommand): boolean {
    if (this.#busy()) return false;
    switch (command) {
      case "timeline.toggle_keyframe_lanes":
        this.toggleKeyframeLanes();
        return true;
      case "timeline.keyframe_next":
        return this.stepKey(1);
      case "timeline.keyframe_previous":
        return this.stepKey(-1);
      case "timeline.add_marker":
        this.addMarker();
        return true;
      case "timeline.mark_in":
        this.markIn();
        return true;
      case "timeline.mark_out":
        this.markOut();
        return true;
      case "timeline.match_frame":
        this.#deps.matchFrame?.();
        return true;
      case "track.rename":
        this.renameSelectedTrack();
        return true;
    }
  }

  /** A toolbar button or a menu item. */
  action(action: MachineAction): void {
    this.send({ type: "action", action });
    this.#applyCursor();
  }

  setTool(tool: Tool): void {
    this.action(`tool.${tool}`);
  }

  split(): void {
    this.action("split");
  }

  deleteSelection(ripple = false): void {
    this.action(ripple ? "ripple_delete" : "delete");
  }

  toggleSnapping(): void {
    this.action("toggle_snapping");
  }

  toggleLinkedSelection(): void {
    this.ui.setState((s) => ({ linkedSelection: !s.linkedSelection }));
    this.#syncEnv();
  }

  /** The window lost focus, or the panel goes away: roll back any gesture. */
  cancel(): void {
    this.send({ type: "blur" });
  }

  // ---- keyframes (WP-2C.05) -------------------------------------------------------------------

  /** The selected clips that have an animated property (their lanes can open). */
  #animatedSelection(): string[] {
    const project = this.#deps.doc.getState().project;
    return this.#itemSelection(this.#deps.view.getState().selection).filter((id) => {
      const clip = findClip(project, id);
      return clip !== null && animatedProps(clip).length > 0;
    });
  }

  readonly #lanesToggle = createLanesToggle();
  #lanesToggleState: LanesToggle = "none";

  /**
   * What the toolbar's Keyframe lanes button shows. While a gesture's transaction is open (a
   * clip is dragged, trimmed, placed) the answer is the one from before it: a drag changes
   * neither which clips are selected nor whether they have keyframes, so its updates do no key
   * work at all. Otherwise it is read once per document, selection and set of open lanes.
   */
  lanesToggleState(): LanesToggle {
    if ("tx" in this.#machine.state.mode) return this.#lanesToggleState;
    const view = this.#deps.view.getState();
    this.#lanesToggleState = this.#lanesToggle(
      this.#deps.doc.getState().project,
      this.#itemSelection(view.selection),
      view.keyframeLanes,
    );
    return this.#lanesToggleState;
  }

  /** Whether the lanes of every selected animated clip are open (the toolbar's pressed state). */
  lanesOpen(): boolean {
    const open = this.#deps.view.getState().keyframeLanes;
    const ids = this.#animatedSelection();
    return ids.length > 0 && ids.every((id) => open.includes(id));
  }

  /**
   * Opens the keyframe lanes of the selected clips that have keyframes, or closes them when
   * they are all open. View state only: nothing in the project changes.
   */
  toggleKeyframeLanes(): void {
    const view = this.#deps.view.getState();
    const ids = this.#animatedSelection();
    if (ids.length === 0) return;
    const open = view.keyframeLanes;
    if (ids.every((id) => open.includes(id))) {
      view.setKeyframeLanes(open.filter((id) => !ids.includes(id)));
      if (ids.includes(keySelectionStore.getState().item ?? "")) clearKeys();
    } else {
      view.setKeyframeLanes([...open, ...ids.filter((id) => !open.includes(id))]);
    }
  }

  /**
   * Selects the next (`1`) or previous (`-1`) key of the clip whose keys are selected (else of
   * the selected clip), opens its lanes and moves the playhead to it: the keyboard's way to a
   * key. Returns whether there was one.
   */
  stepKey(direction: 1 | -1): boolean {
    const view = this.#deps.view.getState();
    const selection = keySelectionStore.getState();
    const item = selection.item ?? this.#animatedSelection()[0] ?? null;
    const clip = item === null ? null : findClip(this.#deps.doc.getState().project, item);
    if (item === null || clip === null) return false;
    const keys = orderedKeys(clip);
    const current = selection.item === item ? selection.keys[0] : undefined;
    let index = current === undefined ? -1 : keys.findIndex((k) => sameKey(k, current));
    if (index < 0) {
      // From the playhead: the first key after it, or the last key before it.
      const after = keys.findIndex((k) => k.at > view.playhead);
      index =
        direction === 1
          ? after < 0
            ? keys.length
            : after
          : keys.findLastIndex((k) => k.at < view.playhead);
    } else {
      index += direction;
    }
    const next = keys[index];
    if (next === undefined) return false;
    if (!view.keyframeLanes.includes(item)) view.setKeyframeLanes([...view.keyframeLanes, item]);
    selectKeys(item, [{ prop: next.prop, t: next.t }]);
    if (this.#deps.seek !== undefined) this.#deps.seek(next.at);
    else view.setPlayhead(next.at);
    return true;
  }

  /**
   * A right-click on a key: it becomes the key selection unless it already is part of it, and
   * its clip is selected (the Inspector shows it).
   */
  contextKey(hit: HitResult): void {
    if (hit.zone !== "keyframe" || hit.itemId === null || hit.keyframeTime === null) return;
    const clip = findClip(this.#deps.doc.getState().project, hit.itemId);
    if (clip === null) return;
    const t = hit.keyframeTime - clip.start;
    const keys = hit.prop === null ? keysAt(clip, t) : [{ prop: hit.prop, t }];
    const selection = keySelectionStore.getState();
    const kept =
      selection.item === hit.itemId &&
      keys.every((key) => selection.keys.some((k) => sameKey(k, key)));
    if (!kept) selectKeys(hit.itemId, keys);
    const view = this.#deps.view.getState();
    if (!this.#itemSelection(view.selection).includes(hit.itemId)) {
      view.setSelection([itemRef(hit.itemId)]);
    }
  }

  /**
   * The clip pasted keys go onto: the one whose keys are selected, else the selected clip whose
   * lanes are open, else the one selected clip. `null` when that is not exactly one clip.
   */
  keyPasteTarget(): string | null {
    const selected = keySelectionStore.getState().item;
    if (selected !== null) return selected;
    const view = this.#deps.view.getState();
    const items = this.#itemSelection(view.selection);
    const open = items.filter((id) => view.keyframeLanes.includes(id));
    if (open.length === 1) return open[0] ?? null;
    return open.length === 0 && items.length === 1 ? (items[0] ?? null) : null;
  }

  /** Adds a key of `prop` on the clip at sequence time `at` (on its frame). */
  addKeyAt(item: string, prop: string, at: number): void {
    this.#keyEdit("add", (call) => addKey(call, item, prop, Math.max(0, Math.round(at))));
  }

  /** Deletes the selected keys (one undo step). Returns whether any were selected. */
  deleteSelectedKeys(): boolean {
    const { item, keys } = keySelectionStore.getState();
    if (item === null || keys.length === 0) return false;
    this.#keyEdit("delete", (call) => deleteKeys(call, item, keys));
    return true;
  }

  /** Moves the selected keys by `frames` frames (one undo step). */
  nudgeSelectedKeys(frames: number): boolean {
    const { item, keys } = keySelectionStore.getState();
    if (item === null || keys.length === 0) return false;
    const fps = this.#model().fps;
    const delta = Math.round((frames * FLICKS_PER_SECOND * fps.den) / fps.num);
    this.#keyEdit("move", (call) => nudgeKeys(call, item, keys, delta));
    return true;
  }

  /** One keyframe command after the panel's earlier engine work; a refusal is a toast. */
  #keyEdit(what: keyof typeof KEY_FAILED, work: (call: Call) => Promise<void>): void {
    void this.#queue.run(async () => {
      const rpc = this.#rpc();
      if (rpc === null) return;
      try {
        await work((name, args) => (rpc.call.bind(rpc) as unknown as Call)(name, args));
      } catch (error) {
        this.#notify(KEY_FAILED[what], error);
      }
    });
  }

  /**
   * A machine action while keys are selected and nothing is dragged: Delete removes them, the
   * nudge keys move them, Esc and Deselect let go of them. Returns whether it was taken.
   */
  #keyAction(action: MachineAction | null): boolean {
    if (action === null || this.#busy()) return false;
    if (keySelectionStore.getState().keys.length === 0) return false;
    switch (action) {
      case "delete":
      case "ripple_delete":
        return this.deleteSelectedKeys();
      case "nudge_left":
        return this.nudgeSelectedKeys(-1);
      case "nudge_right":
        return this.nudgeSelectedKeys(1);
      case "nudge_left_10":
        return this.nudgeSelectedKeys(-10);
      case "nudge_right_10":
        return this.nudgeSelectedKeys(10);
      case "cancel":
      case "deselect":
        clearKeys();
        return true;
      default:
        return false;
    }
  }

  /**
   * A primary press: on a key it selects it (Shift, Ctrl or Cmd adds it or takes it out; a key
   * already selected keeps the others, so they can be dragged together); anywhere else it lets
   * go of the selected keys.
   */
  #pressKey(e: TimelinePointerEvent): void {
    const { hit } = e;
    if (hit.zone !== "keyframe" || hit.itemId === null || hit.keyframeTime === null) {
      if (hit.zone !== "keyframe-lane" || !(e.shiftKey || e.ctrlKey || e.metaKey)) clearKeys();
      return;
    }
    const clip = findClip(this.#deps.doc.getState().project, hit.itemId);
    if (clip === null) return;
    const t = hit.keyframeTime - clip.start;
    if (hit.prop === null) {
      // A diamond of the clip's own key row: every property's key at that time.
      selectKeys(hit.itemId, keysAt(clip, t));
      return;
    }
    const key = { prop: hit.prop, t };
    if (e.shiftKey || e.ctrlKey || e.metaKey) {
      toggleKey(hit.itemId, key);
      return;
    }
    const selection = keySelectionStore.getState();
    const kept = selection.item === hit.itemId && selection.keys.some((k) => sameKey(k, key));
    if (!kept) selectKeys(hit.itemId, [key]);
  }

  /**
   * The update of a keyframe drag (the machine's `KeyframeDragHandler`): the pressed key, with
   * the other selected keys when it is one of them, moved to `time`. A query: the keys are read
   * once when the drag begins, and what it does to the selection happens after the step.
   */
  #keyCommand(item: string, at: number, time: number, prop: string | null): MachineCommand | null {
    let drag = this.#keyDrag;
    const dragging = this.#machine.state.mode.name === "keyframe_dragging";
    if (drag === null || !dragging || drag.item !== item || drag.at !== at || drag.prop !== prop) {
      const clip = findClip(this.#deps.doc.getState().project, item);
      if (clip === null) return null;
      const t = at - clip.start;
      const selection = keySelectionStore.getState();
      const key = prop === null ? null : { prop, t };
      const keys =
        key === null
          ? keysAt(clip, t)
          : selection.item === item && selection.keys.some((k) => sameKey(k, key))
            ? selection.keys
            : [key];
      if (keys.length === 0) return null;
      drag = { item, at, prop, keys, delta: 0 };
      this.#keyDrag = drag;
    }
    drag.delta = time - at;
    return { name: "keyframe.move", args: moveArgs(item, drag.keys, at, time) };
  }

  /** A keyframe drag ended: the keys are selected where they are now (`null`: where they were). */
  #endKeyDrag(output: unknown): void {
    const drag = this.#keyDrag;
    this.#keyDrag = null;
    if (drag === null) return;
    const moved = output === null ? [] : movedKeys(output);
    selectKeys(drag.item, moved.length > 0 ? moved : drag.keys);
  }

  // ---- the bin --------------------------------------------------------------------------------

  /**
   * A bin card is dragged over canvas point `(x, y)`. With Alt over a clip it would replace that
   * clip's media (`clip.replace`); otherwise the machine places it (a gesture: the clip shows
   * where it lands). Returns whether a drop would land here (the drag's `dropEffect`).
   */
  mediaOver(x: number, y: number, media: DraggedMedia, mods: { alt?: boolean } = {}): boolean {
    this.#dragged = media;
    const target = mods.alt === true ? this.#replaceTargetAt(x, y, media) : null;
    if (target !== null) {
      if (this.#machine.state.mode.name === "dropping") this.send({ type: "media.leave" });
      this.ui.setState({ replaceTarget: target, preview: null, snapGuides: NO_GUIDES });
      return true;
    }
    if (this.ui.getState().replaceTarget !== null) this.ui.setState({ replaceTarget: null });
    this.send({ type: "media.over", x, y, media, ...mods });
    return this.#machine.state.mode.name === "dropping";
  }

  /** The card was released over the canvas. */
  mediaDrop(x: number, y: number, media: DraggedMedia, mods: { alt?: boolean } = {}): void {
    this.#dragged = media;
    const target = mods.alt === true ? this.#replaceTargetAt(x, y, media) : null;
    if (target !== null) {
      if (this.#machine.state.mode.name === "dropping") this.send({ type: "media.leave" });
      this.ui.setState({ replaceTarget: null });
      this.#oneShot("clip.replace", { item: target, media: media.id }, () => {
        this.#deps.view.getState().setSelection([itemRef(target)]);
      });
      return;
    }
    this.ui.setState({ replaceTarget: null });
    this.send({ type: "media.drop", x, y, media, ...mods });
  }

  /** The card left the canvas or the drag ended elsewhere. */
  mediaLeave(): void {
    if (this.ui.getState().replaceTarget !== null) this.ui.setState({ replaceTarget: null });
    this.send({ type: "media.leave" });
  }

  /** The clip under `(x, y)` whose media an Alt-drop of `media` may replace, or null. */
  #replaceTargetAt(x: number, y: number, media: DroppedMedia): string | null {
    const hit = this.#geometry?.hitTest(x, y);
    if (hit === undefined || hit.itemId === null) return null;
    if (hit.zone !== "body" && hit.zone !== "left-edge" && hit.zone !== "right-edge") return null;
    const model = this.#model();
    const item = model.items.find((i) => i.id === hit.itemId);
    const track = model.tracks.find((t) => t.id === item?.trackId);
    if (item === undefined || track?.locked === true) return null;
    // Pictures replace pictures and sound replaces sound; the engine checks the rest again.
    return (media.kind === "audio") === (item.kind === "audio") ? item.id : null;
  }

  // ---- headers, markers, in and out -----------------------------------------------------------

  /** A header toggle: lock, mute or hide the track (one undo step each). */
  toggleTrack(trackId: string, flag: "lock" | "mute" | "hide"): void {
    const track = this.#model().tracks.find((t) => t.id === trackId);
    if (track === undefined) return;
    const field = flag === "lock" ? "locked" : flag === "mute" ? "muted" : "hidden";
    this.#oneShot("track.set", { track: trackId, [field]: track[field] !== true });
  }

  /** Adds a sequence marker at `at` (default: the playhead), on its frame. */
  addMarker(at = this.#deps.view.getState().playhead): void {
    const args = markerArgs(this.#deps.doc.getState().project, at);
    if (args !== null) this.#oneShot("timeline.add_marker", args);
  }

  /** Sets the in point at `at` (default: the playhead), keeping the out point after it. */
  markIn(at = this.#deps.view.getState().playhead): void {
    const args = inOutArgs(this.#deps.doc.getState().project, "in", at);
    if (args !== null) this.#oneShot("timeline.set_in_out", args);
  }

  /** Sets the out point at `at` (default: the playhead), keeping the in point before it. */
  markOut(at = this.#deps.view.getState().playhead): void {
    const args = inOutArgs(this.#deps.doc.getState().project, "out", at);
    if (args !== null) this.#oneShot("timeline.set_in_out", args);
  }

  clearInOut(): void {
    const sequence = this.#sequence();
    if (sequence === null) return;
    this.#oneShot("timeline.clear_in_out", { sequence });
  }

  /**
   * Records a voiceover (WP-2E.04): the engine opens the input device and writes the take into
   * the project; the clip will start at the playhead, after `countIn` of metering.
   *
   * "Records while the timeline plays": the take is sung against the mix the person hears, so
   * the transport runs with it. The playhead goes back by the count-in first, so that when the
   * count-in ends the timeline is at the position the clip will start at — which is what the
   * engine assumes when it skips the count-in and the latency at the front of the take.
   *
   * That rewind happens **before** the take starts: a take locks the transport (issue #296), so
   * a seek afterwards would be refused. `countIn` is in whole seconds, which is both what the
   * command takes and what the rewind needs.
   *
   * The take lands on the timeline at [`stopVoiceover`](Self::stopVoiceover); the button, the
   * countdown and the meter follow the `audio.recording` events meanwhile.
   */
  startVoiceover(countIn?: number): void {
    const sequence = this.#sequence();
    if (sequence === null) return;
    const recording = this.#deps.recording?.getState();
    if (recording?.live != null) return;
    const at = this.#deps.view.getState().playhead;
    const lead = (countIn ?? 0) * FLICKS_PER_SECOND;
    // The track the mixer's R armed, while it is still an audio track of this sequence; else the
    // engine picks (the first unlocked audio track, or a new one).
    const armed = recording?.armed ?? null;
    const track =
      armed !== null &&
      this.#deps.doc.getState().project?.sequences[sequence]?.tracks[armed]?.kind === "audio"
        ? armed
        : null;
    if (lead > 0) this.#deps.seek?.(Math.max(0, at - lead));
    recording?.setBusy(true);
    this.#oneShot(
      "audio.record_start",
      {
        sequence,
        at,
        ...(track === null ? {} : { track }),
        ...(countIn === undefined ? {} : { count_in: `${countIn}s` }),
      },
      () => {
        recording?.setBusy(false);
        this.#deps.play?.();
      },
      () => {
        recording?.setBusy(false);
        // Nothing records, so the rewind was for nothing: the playhead goes back where it was.
        if (lead > 0) this.#deps.seek?.(at);
      },
    );
  }

  /** Stops the take and puts it on its audio track (`cancel`: throws it away). */
  stopVoiceover(cancel = false): void {
    const recording = this.#deps.recording?.getState();
    recording?.setBusy(true);
    this.#oneShot(
      "audio.record_stop",
      { cancel },
      () => {
        recording?.setBusy(false);
        recording?.clear();
      },
      () => {
        recording?.setBusy(false);
        recording?.clear();
      },
    );
  }

  /** Adds a track of `kind` (the engine places it: video on top, audio below). */
  addTrack(kind: "video" | "audio"): void {
    const sequence = this.#sequence();
    if (sequence === null) return;
    // "Height of new tracks": the track and its height are one undo step.
    void this.#queue.run(async () => {
      const rpc = this.#rpc();
      if (rpc === null) return;
      const height = this.#deps.newTrackHeight?.() ?? null;
      try {
        await callWithNewTrackHeight(rpc, "track.add", { sequence, kind }, height);
      } catch (error) {
        this.#notify(COMMAND_FAILED["track.add"] ?? FAILED_TITLE.move, error);
      }
    });
  }

  // ---- zoom -----------------------------------------------------------------------------------

  /** Zoom by `factor` around the playhead when it shows, else the lane's center. */
  zoomBy(factor: number): void {
    const g = this.#geometry;
    if (g === null) return;
    const { t0, t1 } = g.visibleRange();
    const playhead = this.#deps.view.getState().playhead;
    g.zoomBy?.(factor, playhead >= t0 && playhead <= t1 ? g.timeToX(playhead) : undefined);
  }

  zoomToFit(): void {
    this.#geometry?.zoomToFit?.();
  }

  /** Shows the selected clips across the lane (nothing selected: the whole timeline). */
  zoomToSelection(): void {
    const ids = new Set(this.#itemSelection(this.#deps.view.getState().selection));
    const items = this.#model().items.filter((i) => ids.has(i.id));
    if (items.length === 0) {
      this.zoomToFit();
      return;
    }
    const t0 = Math.min(...items.map((i) => i.start));
    const t1 = Math.max(...items.map((i) => i.start + i.duration));
    this.#geometry?.zoomToRange?.(t0, t1);
  }

  // ---- track rename (issue 149) ---------------------------------------------------------------

  /** Opens the in-place name input for `trackId`. A locked track can be renamed. */
  beginRename(trackId: string): void {
    if (!this.#model().tracks.some((t) => t.id === trackId)) return;
    this.rename.setState({ trackId, reason: null });
  }

  /** F2: renames the selected track, or the track of the selected clip. */
  renameSelectedTrack(): void {
    const { selection } = this.#deps.view.getState();
    const picked = selection.find((r) => r.kind === "track");
    if (picked !== undefined) {
      this.beginRename(picked.id);
      return;
    }
    const item = selection.find((r) => r.kind === "item");
    const owner =
      item === undefined ? undefined : this.#model().items.find((i) => i.id === item.id);
    if (owner !== undefined) this.beginRename(owner.trackId);
  }

  cancelRename(): void {
    this.rename.setState({ trackId: null, reason: null });
  }

  renameTarget(): { readonly trackId: string; readonly name: string } | null {
    const { trackId } = this.rename.getState();
    if (trackId === null) return null;
    const track = this.#model().tracks.find((t) => t.id === trackId);
    return track === undefined ? null : { trackId, name: track.name };
  }

  /** Enter or blur: `track.set{track, name}` with the trimmed name; an empty name is refused. */
  async commitRename(raw: string, how: "enter" | "blur"): Promise<RenameOutcome> {
    const target = this.renameTarget();
    if (target === null) return "unchanged";
    const { t, toasts } = this.#deps;
    const name = raw.trim();
    if (name === "") {
      const reason = t("timeline.rename.empty", { name: target.name });
      if (how === "enter") {
        this.rename.setState({ reason });
      } else {
        this.cancelRename();
        toasts
          .getState()
          .push({ tone: "warning", title: t("timeline.failed.rename"), message: reason });
      }
      return "refused";
    }
    this.cancelRename();
    if (name === target.name) return "unchanged";
    const rpc = this.#rpc();
    if (rpc === null) return "failed";
    try {
      await rpc.call("track.set", { track: target.trackId as TrackId, name });
      return "renamed";
    } catch (error) {
      this.#notify(FAILED_TITLE.rename, error);
      return "failed";
    }
  }

  trackNameRect(trackId: string): Rect | null {
    return this.#geometry?.trackNameRect?.(trackId) ?? null;
  }

  itemRect(itemId: string): Rect | null {
    return this.#geometry?.itemRect?.(itemId) ?? null;
  }

  /** The time range the lanes show now, or null without a view. */
  visibleRange(): { t0: number; t1: number } | null {
    return this.#geometry?.visibleRange() ?? null;
  }

  /** The canvas x of time `t`, or null without a view. */
  timeToX(t: number): number | null {
    return this.#geometry?.timeToX(t) ?? null;
  }

  // ---- intents --------------------------------------------------------------------------------

  #carry(intent: MachineIntent): void {
    const view = this.#deps.view.getState();
    switch (intent.type) {
      case "begin_tx":
        this.#tx.begin(intent.gesture, intent.edit);
        return;
      case "update_tx":
        this.#tx.update(intent.gesture, this.#withStillLength(intent.command));
        return;
      case "commit_tx":
        this.#tx.commit(intent.gesture);
        return;
      case "cancel_tx":
        this.#endKeyDrag(null);
        this.#tx.cancel(intent.gesture, intent.reason);
        return;
      case "command":
        this.#command(intent.command);
        return;
      case "set_selection":
        view.setSelection(intent.ids.map(itemRef));
        return;
      case "clicked_item":
        view.setLastClicked(intent.id as ItemId);
        return;
      case "set_cursor":
        this.ui.setState({ cursor: intent.cursor });
        this.#applyCursor();
        return;
      case "set_tool":
        this.ui.setState({ tool: intent.tool });
        return;
      case "set_snapping":
        view.setSnapping(intent.on);
        return;
      case "seek":
        if (this.#deps.seek !== undefined) this.#deps.seek(intent.t);
        else view.setPlayhead(intent.t);
        return;
      case "scroll_to":
        view.setScroll(intent.scrollX, intent.scrollY);
        return;
      case "scroll_by":
        if (this.#geometry?.scrollBy !== undefined) this.#geometry.scrollBy(intent.dx, intent.dy);
        return;
      case "zoom_by":
        this.#geometry?.zoomBy?.(intent.factor, intent.anchorX);
        return;
      case "zoom_to_range":
        this.#geometry?.zoomToRange?.(intent.t0, intent.t1);
        return;
      case "snap_guides":
        this.ui.setState({ snapGuides: intent.guides.length === 0 ? NO_GUIDES : intent.guides });
        return;
      case "marquee":
        this.ui.setState({ marquee: intent.rect });
        return;
      case "preview":
        this.ui.setState({ preview: intent.preview });
        return;
      case "notice":
        this.#deps.toasts.getState().push({
          tone: "info",
          title: this.#deps.t("timeline.notice.partialGroup"),
          message: this.#deps.t("timeline.notice.partialGroupHelp"),
        });
        return;
    }
  }

  /**
   * A still dropped from the bin keeps the length its card's "Duration…" chose (WP-2F.05), and
   * with "Keep video and audio linked" off a video comes without its sound (WP-2A.13). A drag
   * from the Source view places its marked range, and its picture icon the picture alone
   * (WP-2A.14).
   */
  #withStillLength(command: MachineCommand): MachineCommand {
    if (command.name !== "timeline.insert") return command;
    const dragged = this.#dragged?.id === command.args.media ? this.#dragged : null;
    const unlinked =
      (this.#deps.linkAv?.() === false || dragged?.link === false) && command.args.link == null;
    const range = command.args.duration == null ? dragged?.range : undefined;
    const length =
      command.args.duration != null || range !== undefined
        ? undefined
        : insertDurationFor(this.#deps.doc.getState().project, command.args.media);
    if (length === undefined && range === undefined && !unlinked) return command;
    return {
      name: command.name,
      args: {
        ...command.args,
        ...(length !== undefined && { duration: length }),
        ...(range !== undefined && { source_in: range.sourceIn, duration: range.duration }),
        ...(unlinked && { link: false }),
      },
    };
  }

  /** A one-shot machine command (split, delete, ripple delete, nudge): its own undo step. */
  #command(command: MachineCommand): void {
    this.#oneShot(command.name, command.args, (out) => {
      if (command.name === "item.delete" || command.name === "timeline.ripple_delete") {
        const gone = new Set<string>((out as { deleted?: string[] } | null)?.deleted ?? []);
        if (command.name === "timeline.ripple_delete") {
          for (const id of (command.args.items ?? []) as string[]) gone.add(id);
        }
        const view = this.#deps.view.getState();
        view.setSelection(view.selection.filter((r) => r.kind !== "item" || !gone.has(r.id)));
      }
    });
  }

  /** Runs one command after the panel's earlier engine work; a refusal is a toast. */
  #oneShot(
    name: string,
    args: unknown,
    done?: (output: unknown) => void,
    failed?: (error: unknown) => void,
  ): void {
    void this.#queue.run(async () => {
      const rpc = this.#rpc();
      if (rpc === null) {
        failed?.(null);
        return;
      }
      try {
        const out = await (rpc.call.bind(rpc) as unknown as Call)(name, args);
        done?.(out);
      } catch (error) {
        failed?.(error);
        this.#notify(COMMAND_FAILED[name] ?? FAILED_TITLE.move, error);
      }
    });
  }

  /** What a gesture created becomes the selection (INV-343): an insert's clips, a duplicate's copies. */
  #committed(edit: GestureEdit, output: unknown): void {
    let created: readonly string[] = [];
    if (edit === "keyframe") this.#endKeyDrag(output);
    if (edit === "insert") created = (output as { clips?: string[] } | null)?.clips ?? [];
    else if (edit === "duplicate") {
      created = ((output as { copies?: { copy: string }[] } | null)?.copies ?? []).map(
        (c) => c.copy,
      );
    }
    if (created.length > 0) this.#deps.view.getState().setSelection(created.map(itemRef));
  }

  // ---- feedback -------------------------------------------------------------------------------

  /** The machine's cursor overrides the view's own (except `auto`). */
  #applyCursor(): void {
    const canvas = this.#canvas;
    const cursor = this.ui.getState().cursor;
    if (canvas === null || cursor === "auto") return;
    canvas.style.cursor = CSS_CURSOR[cursor];
  }

  /** A clip on a locked track was dragged: tell the person once per press. */
  #lockedDrag(): void {
    const mode = this.#machine.state.mode;
    if (mode.name !== "pressed" || !mode.dragged) return;
    const target = mode.target;
    if (target.kind !== "none" || this.#lockedPress === target) return;
    const model = this.#model();
    const item = model.items.find((i) => i.id === target.item);
    const track = model.tracks.find((t) => t.id === item?.trackId);
    if (track?.locked !== true) return;
    this.#lockedPress = target;
    this.#deps.toasts.getState().push({
      tone: "warning",
      title: this.#deps.t(FAILED_TITLE.move),
      message: `${this.#deps.t("timeline.reason.locked")} (locked)`,
    });
  }

  #busy(): boolean {
    const name = this.#machine.state.mode.name;
    return name !== "idle" && name !== "hover";
  }

  #rpc(): RpcClient | null {
    return this.#deps.engine.getState().rpc;
  }

  #notify(title: TKey, error: unknown): void {
    const { t, toasts } = this.#deps;
    const refusal = toRpcError(error);
    toasts.getState().push({
      // A clip an agent or a plugin holds: agent blue, like its "in use by" mark (WP-2A.12).
      tone: heldByOther(refusal) ? "agent" : "warning",
      title: t(title),
      message: withCode(describeRefusal(refusal, t), refusal.code),
    });
  }
}

/** The machine code after the reason, unless the reason already names it. */
export function withCode(message: string, code: string): string {
  return message.includes(`(${code})`) || /\([a-z_]+\)$/.test(message)
    ? message
    : `${message} (${code})`;
}

function sameArray(a: unknown, b: unknown): boolean {
  if (!Array.isArray(a) || !Array.isArray(b) || a.length !== b.length) return false;
  for (let i = 0; i < a.length; i++) if (a[i] !== b[i]) return false;
  return true;
}
