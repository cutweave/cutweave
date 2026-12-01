// SPDX-License-Identifier: GPL-3.0-or-later
// A track header dragged up or down to reorder the tracks (issue #332). A press on a header's
// icon or name (not on its lock, mute and hide buttons: those are their own elements over the
// canvas and never reach it) starts a candidate; once the pointer has moved past the drag
// threshold it is a reorder. A drop line (marigold, the "here" colour) shows the slot the track
// will take. The drop is one `track.reorder`, so one undo step. Video tracks stay among video
// tracks and audio among audio: a pointer beyond the group's edge pins the line at the edge of
// the track's own group and the drop lands there (it is clamped, never refused). Esc, a lost
// pointer or a lost window drops nothing.
import type { RpcClient, RpcError, TrackId } from "@cutweave/protocol";
import {
  DRAG_THRESHOLD_PX,
  type Rect,
  type TimelinePointerEvent,
  type TrackKind,
} from "@cutweave/timeline";
import { createStore } from "zustand/vanilla";
import { toRpcError } from "./gestureTx.ts";

/** The drop line while a header is dragged: its canvas y and the track it belongs to. */
export interface TrackDropLine {
  readonly trackId: string;
  /** Canvas y of the line (a lane boundary). */
  readonly y: number;
}

/** What the overlay draws: `null` while no header is being dragged. */
export const trackDropStore = createStore<TrackDropLine | null>(() => null);

export interface TrackDragDeps {
  rpc(): RpcClient | null;
  /** The tracks top to bottom. */
  tracks(): readonly { readonly id: string; readonly kind: TrackKind }[];
  /** The lane of a track in canvas px (`y` its top, `h` its height). */
  lane(trackId: string): Rect | null;
  /** The reorder did not happen: tell the person. */
  refused(error: RpcError): void;
  /** Another gesture is under way: a press starts nothing. */
  busy(): boolean;
}

/** Where a drag over canvas height `y` lands. */
export interface TrackSlot {
  /** The track's display position after the drop (0 is the top). */
  readonly index: number;
  /** The lane boundary the line is drawn at: the top of track `gap`, or the bottom edge. */
  readonly gap: number;
}

/**
 * The slot for a header pressed at display position `from` and now at canvas height `y`.
 * `mids` are the lanes' vertical middles top to bottom and `kinds` their kinds. The boundary
 * nearest the pointer is the pick, clamped to the span of tracks of the dragged track's own kind.
 */
export function slotFor(
  from: number,
  y: number,
  mids: readonly number[],
  kinds: readonly TrackKind[],
): TrackSlot {
  const kind = kinds[from];
  let lo = from;
  let hi = from;
  for (let i = 0; i < kinds.length; i++) {
    if (kinds[i] !== kind) continue;
    lo = Math.min(lo, i);
    hi = Math.max(hi, i);
  }
  let gap = 0;
  while (gap < mids.length && (mids[gap] ?? 0) < y) gap++;
  gap = Math.min(Math.max(gap, lo), hi + 1);
  return { index: gap > from ? gap - 1 : gap, gap };
}

interface Press {
  readonly trackId: string;
  readonly from: number;
  readonly y0: number;
  dragging: boolean;
  /** The slot the line is at. */
  slot: TrackSlot;
}

export class TrackDrag {
  readonly #deps: TrackDragDeps;
  #press: Press | null = null;
  /** The last drop's round trip (tests wait on it). */
  #tail: Promise<unknown> = Promise.resolve();

  constructor(deps: TrackDragDeps) {
    this.#deps = deps;
  }

  /** Whether a header is being dragged (the press moved far enough). */
  get dragging(): boolean {
    return this.#press?.dragging === true;
  }

  /** Resolves when every drop so far has reached the engine (tests). */
  settled(): Promise<void> {
    return this.#tail.then(() => undefined);
  }

  /**
   * A pointer event of the canvas. Returns whether it was the drag's: only once the press has
   * become a drag; before that the press is an ordinary click on the header (it selects the track).
   */
  handle(e: TimelinePointerEvent): boolean {
    const press = this.#press;
    if (press === null) {
      if (e.type !== "down" || e.button !== 0) return false;
      if (e.hit.zone !== "header" && e.hit.zone !== "header-name") return false;
      if (e.hit.trackId === null || e.shiftKey || e.altKey || this.#deps.busy()) return false;
      const from = this.#deps.tracks().findIndex((t) => t.id === e.hit.trackId);
      if (from < 0) return false;
      this.#press = {
        trackId: e.hit.trackId,
        from,
        y0: e.y,
        dragging: false,
        slot: { index: from, gap: from },
      };
      return false;
    }
    switch (e.type) {
      case "move":
        return this.#move(press, e);
      case "up":
        this.#press = null;
        trackDropStore.setState(null, true);
        if (!press.dragging) return false;
        this.#drop(press);
        return true;
      case "cancel":
        this.cancel();
        return press.dragging;
      default:
        return press.dragging;
    }
  }

  /** Esc, a lost pointer or a lost window: nothing moves. Returns whether a drag was under way. */
  cancel(): boolean {
    const press = this.#press;
    this.#press = null;
    trackDropStore.setState(null, true);
    return press?.dragging === true;
  }

  #move(press: Press, e: TimelinePointerEvent): boolean {
    if (!press.dragging) {
      if (Math.abs(e.y - press.y0) < DRAG_THRESHOLD_PX) return false;
      press.dragging = true;
    }
    const tracks = this.#deps.tracks();
    const lanes = tracks.map((t) => this.#deps.lane(t.id));
    if (lanes.some((l) => l === null)) return true;
    const rects = lanes as Rect[];
    const mids = rects.map((r) => r.y + r.h / 2);
    press.slot = slotFor(
      press.from,
      e.y,
      mids,
      tracks.map((t) => t.kind),
    );
    const { gap } = press.slot;
    const last = rects[rects.length - 1] as Rect;
    const y = gap < rects.length ? (rects[gap] as Rect).y : last.y + last.h;
    const now = trackDropStore.getState();
    if (now?.y !== y || now.trackId !== press.trackId) {
      trackDropStore.setState({ trackId: press.trackId, y }, true);
    }
    return true;
  }

  #drop(press: Press): void {
    // Dropped where it was: nothing to send, no undo step.
    if (press.slot.index === press.from) return;
    const rpc = this.#deps.rpc();
    if (rpc === null) return;
    const call = (rpc.call as (n: string, a: unknown) => Promise<unknown>)("track.reorder", {
      track: press.trackId as TrackId,
      index: press.slot.index,
    });
    this.#tail = call.then(
      () => undefined,
      (error: unknown) => this.#deps.refused(toRpcError(error)),
    );
  }
}
