// SPDX-License-Identifier: GPL-3.0-or-later
// Immutable spatial layout built from a `TimelineModel`: structure-of-arrays item data, per-track
// interval indexes and track geometry. The renderer and hit-testing both read this one structure,
// so what is drawn is what is hit.
import { type IndexList, IntervalIndex } from "./interval-index.ts";
import { type ItemLanes, type KeyframeLane, NO_LANES } from "./keyframes/lanes.ts";
import type { Rect, TimelineItem, TimelineMarker, TimelineModel, TrackSize } from "./model.ts";
import { FLICKS_PER_SECOND } from "./time.ts";
import type { Viewport } from "./viewport.ts";

export const FLAG_DISABLED = 1;
export const FLAG_PROPOSED = 2;
export const FLAG_SELECTED = 4;

/** Per-track style bits (`TimelineLayout.trackFlags`). */
export const TRACK_LOCKED = 1;
/** Muted (audio) or hidden (video): its clips dim. */
export const TRACK_DIMMED = 2;

/** Clip heights per track size (the `track-*` tokens) and the lane padding above/below a clip. */
export interface TrackMetrics {
  readonly sizes: Readonly<Record<TrackSize, number>>;
  readonly pad: number;
  /** Height of one keyframe lane row (the `control-sm` token); absent: lanes take no room. */
  readonly laneRow?: number;
}

const NO_INDICES: readonly number[] = [];
const NO_ITEMS: readonly TimelineItem[] = [];

/** How to find one item's place in a layout (`layout.itemIndexById`). */
export interface ItemIndexLookup {
  /** The index of the item `id` in model order, or `undefined` when the model has no such item. */
  get(id: string): number | undefined;
}

/**
 * How many items a layout indexed, and how many tracks it read: the drag tests count them
 * instead of timing, so work that scales with the project shows (issues #231, #264).
 */
export const layoutWork = { items: 0, tracks: 0 };

/**
 * One track's item index, kept per version of its item array. The items are addressed locally
 * (0 for the track's first); [`TimelineLayout.query`] adds the track's offset, so a track whose
 * items did not change keeps its index whatever the tracks before it did.
 */
interface TrackIndex {
  readonly start: Float64Array;
  readonly end: Float64Array;
  readonly flags: Uint8Array;
  readonly contentEnd: number;
  readonly byId: ReadonlyMap<string, number>;
  readonly index: IntervalIndex;
}

const trackIndexes = new WeakMap<readonly TimelineItem[], TrackIndex>();

function indexOfTrack(items: readonly TimelineItem[]): TrackIndex {
  const known = trackIndexes.get(items);
  if (known !== undefined) return known;
  const n = items.length;
  const start = new Float64Array(n);
  const end = new Float64Array(n);
  const flags = new Uint8Array(n);
  const byId = new Map<string, number>();
  const local = new Int32Array(n);
  let contentEnd = 0;
  for (let i = 0; i < n; i++) {
    const it = items[i] as TimelineItem;
    const over = it.start + it.duration;
    start[i] = it.start;
    end[i] = over;
    if (over > contentEnd) contentEnd = over;
    let f = 0;
    if (it.state?.disabled) f |= FLAG_DISABLED;
    if (it.state?.proposed) f |= FLAG_PROPOSED;
    if (it.state?.selected) f |= FLAG_SELECTED;
    flags[i] = f;
    byId.set(it.id, i);
    local[i] = i;
  }
  layoutWork.items += n;
  const built: TrackIndex = {
    start,
    end,
    flags,
    contentEnd,
    byId,
    index: new IntervalIndex(local, start, end),
  };
  trackIndexes.set(items, built);
  return built;
}

/** Sorted markers per version of a sequence's marker list. */
const sortedMarkers = new WeakMap<object, readonly TimelineMarker[]>();

function markersOf(model: TimelineModel): readonly TimelineMarker[] {
  const own = model.markers;
  if (own === undefined || own.length === 0) return [];
  let sorted = sortedMarkers.get(own);
  if (sorted === undefined) {
    sorted = own.slice().sort((a, b) => a.t - b.t);
    sortedMarkers.set(own, sorted);
  }
  return sorted;
}

/** Model order is not the tracks' (or an item names a track the model has not): no per-track form. */
const NOT_GROUPED: readonly (readonly TimelineItem[])[] = [];

const groupedByTrack = new WeakMap<
  TimelineModel,
  readonly (readonly TimelineItem[])[] | typeof NOT_GROUPED
>();

/**
 * The items of each track, aligned with `model.tracks`, **in model order**: an item's place in
 * the concatenation of these lists is its place in `model.items`, which is what every index into
 * a layout means. A model built by the editor carries them (`model.itemsByTrack`), and keeps a
 * track's list while that track does not change, so the track's index survives a drag update.
 *
 * A model without them is read once, per model object: its items are sliced per track where they
 * already lie in runs in track order. `NOT_GROUPED` when they do not (or an item names a track
 * the model has not), and the whole model is then indexed at once, as before.
 */
function itemsByTrack(model: TimelineModel): readonly (readonly TimelineItem[])[] {
  const given = model.itemsByTrack;
  if (given !== undefined && given.length === model.tracks.length) return given;
  let grouped = groupedByTrack.get(model);
  if (grouped === undefined) {
    const byId = new Map<string, number>();
    model.tracks.forEach((t, i) => {
      byId.set(t.id, i);
    });
    const bounds = new Int32Array(model.tracks.length + 1);
    let ti = 0;
    let ok = true;
    for (let i = 0; i < model.items.length && ok; i++) {
      const at = byId.get((model.items[i] as TimelineItem).trackId);
      if (at === undefined || at < ti) {
        ok = false;
        break;
      }
      while (ti < at) bounds[++ti] = i;
      bounds[ti + 1] = i + 1;
    }
    while (ok && ti < model.tracks.length) bounds[++ti] = model.items.length;
    grouped = ok
      ? model.tracks.map((_, at) =>
          model.items.slice(bounds[at] as number, bounds[at + 1] as number),
        )
      : NOT_GROUPED;
    groupedByTrack.set(model, grouped);
  }
  return grouped;
}

/** Finds an item among the per-track id maps, which are kept per version of each track. */
class TrackLookup implements ItemIndexLookup {
  constructor(
    private readonly maps: readonly ReadonlyMap<string, number>[],
    private readonly offsets: Int32Array,
  ) {}

  get(id: string): number | undefined {
    for (let ti = 0; ti < this.maps.length; ti++) {
      const local = this.maps[ti]?.get(id);
      if (local !== undefined) return (this.offsets[ti] ?? 0) + local;
    }
    return undefined;
  }
}

/** The part of a layout that depends on the items only (a lane change reuses it). */
interface ItemIndex {
  markers: readonly TimelineMarker[];
  markerMaxDuration: number;
  start: Float64Array;
  end: Float64Array;
  trackOf: Int32Array;
  flags: Uint8Array;
  contentEnd: number;
  itemIndexById: ItemIndexLookup;
  indexes: readonly IntervalIndex[];
  trackOffset: Int32Array;
}

/**
 * The whole model indexed at once: for a model whose items do not lie in runs per track, where
 * a track's items cannot be addressed as a range. Every index is a place in `model.items`, as
 * everywhere else, and an item on a track the model has not is in no track's index.
 */
function buildWholeModel(model: TimelineModel): ItemIndex {
  const nTracks = model.tracks.length;
  const n = model.items.length;
  const markers = markersOf(model);
  const byTrackId = new Map<string, number>();
  model.tracks.forEach((t, i) => {
    byTrackId.set(t.id, i);
  });
  const start = new Float64Array(n);
  const end = new Float64Array(n);
  const trackOf = new Int32Array(n);
  const flags = new Uint8Array(n);
  const byId = new Map<string, number>();
  const perTrack: number[][] = Array.from({ length: nTracks }, () => []);
  let contentEnd = 0;
  for (let i = 0; i < n; i++) {
    const it = model.items[i] as TimelineItem;
    const over = it.start + it.duration;
    start[i] = it.start;
    end[i] = over;
    if (over > contentEnd) contentEnd = over;
    const ti = byTrackId.get(it.trackId) ?? -1;
    trackOf[i] = ti;
    let f = 0;
    if (it.state?.disabled) f |= FLAG_DISABLED;
    if (it.state?.proposed) f |= FLAG_PROPOSED;
    if (it.state?.selected) f |= FLAG_SELECTED;
    flags[i] = f;
    byId.set(it.id, i);
    perTrack[ti]?.push(i);
  }
  layoutWork.items += n;
  layoutWork.tracks += nTracks;
  return {
    markers,
    markerMaxDuration: markers.reduce((m, k) => Math.max(m, k.duration ?? 0), 0),
    start,
    end,
    trackOf,
    flags,
    contentEnd,
    itemIndexById: byId,
    indexes: perTrack.map((ids) => new IntervalIndex(ids, start, end)),
    // The indexes already hold places in `model.items`: no track offset to add.
    trackOffset: new Int32Array(nTracks),
  };
}

/**
 * The spatial index of a model: per-track indexes (reused for every track whose items did not
 * change) joined into the structure-of-arrays the renderer and hit-testing read. A drag update
 * on a project of 5,000 clips re-indexes the one track it moved a clip on, not all of them
 * (issue #264): the rest is copied into place, which costs no per-item work.
 */
function buildItems(model: TimelineModel): ItemIndex {
  const lists = itemsByTrack(model);
  // The lists must be the model's items, one range per track, or an index into the layout would
  // not mean a place in `model.items`.
  let total = 0;
  for (const list of lists) total += list.length;
  if (lists.length !== model.tracks.length || total !== model.items.length) {
    return buildWholeModel(model);
  }
  const nTracks = lists.length;
  const markers = markersOf(model);
  const built: TrackIndex[] = [];
  const offsets = new Int32Array(nTracks);
  let n = 0;
  for (let ti = 0; ti < nTracks; ti++) {
    offsets[ti] = n;
    const index = indexOfTrack(lists[ti] ?? NO_ITEMS);
    built.push(index);
    n += index.start.length;
    layoutWork.tracks += 1;
  }
  const start = new Float64Array(n);
  const end = new Float64Array(n);
  const trackOf = new Int32Array(n);
  const flags = new Uint8Array(n);
  let contentEnd = 0;
  for (let ti = 0; ti < nTracks; ti++) {
    const index = built[ti] as TrackIndex;
    const at = offsets[ti] as number;
    start.set(index.start, at);
    end.set(index.end, at);
    flags.set(index.flags, at);
    trackOf.fill(ti, at, at + index.start.length);
    if (index.contentEnd > contentEnd) contentEnd = index.contentEnd;
  }
  return {
    markers,
    markerMaxDuration: markers.reduce((m, k) => Math.max(m, k.duration ?? 0), 0),
    start,
    end,
    trackOf,
    flags,
    contentEnd,
    itemIndexById: new TrackLookup(
      built.map((b) => b.byId),
      offsets,
    ),
    indexes: built.map((b) => b.index),
    trackOffset: offsets,
  };
}

export class TimelineLayout {
  readonly model: TimelineModel;
  readonly items: readonly TimelineItem[];
  /** Per item (model order): start, end (flicks) and owning track index (-1 if unknown track). */
  readonly start: Float64Array;
  readonly end: Float64Array;
  readonly trackOf: Int32Array;
  /** `FLAG_*` bits per item from `item.state` (selection from ViewState is applied at draw time). */
  readonly flags: Uint8Array;
  /** Lane top and lane height per track, content space (before scrollY). */
  readonly trackTop: Float64Array;
  readonly trackHeight: Float64Array;
  /** `TRACK_*` bits per track. */
  readonly trackFlags: Uint8Array;
  /** Sequence markers sorted by time, and the longest range marker (flicks) for culling. */
  readonly markers: readonly TimelineMarker[];
  readonly markerMaxDuration: number;
  readonly totalHeight: number;
  /** Largest item end, flicks. */
  readonly contentEnd: number;
  readonly pad: number;
  /** One interval index per track, holding that track's own item indices (0 for its first). */
  readonly indexes: readonly IntervalIndex[];
  /** Index of each track's first item in model order. */
  readonly trackOffset: Int32Array;
  readonly itemIndexById: ItemIndexLookup;
  readonly trackIndexById: ReadonlyMap<string, number>;

  /** Height of one keyframe lane row, CSS px. */
  readonly laneRow: number;
  /** Per track: the room its open keyframe lanes take under the clips (0: none open). */
  readonly laneExtra: Float64Array;
  /** Per track: the items (indices) whose lanes are open, by start. */
  readonly laneItems: readonly (readonly number[])[];
  /** The open lanes by item index. */
  readonly lanesByItem: ReadonlyMap<number, readonly KeyframeLane[]>;

  /**
   * `lanes`: the open keyframe lanes (WP-2C.05). `from`: a layout of the same model whose item
   * index is reused, so opening a lane or selecting a key rebuilds only the track geometry.
   */
  constructor(
    model: TimelineModel,
    metrics: TrackMetrics,
    lanes: readonly ItemLanes[] = NO_LANES,
    from?: TimelineLayout,
  ) {
    this.model = model;
    this.items = model.items;
    this.pad = metrics.pad;
    this.laneRow = metrics.laneRow ?? 0;
    const nTracks = model.tracks.length;

    let trackIndexById: ReadonlyMap<string, number>;
    let built: ItemIndex;
    if (from !== undefined && from.model === model) {
      trackIndexById = from.trackIndexById;
      built = from;
    } else {
      const byId = new Map<string, number>();
      model.tracks.forEach((t, i) => {
        byId.set(t.id, i);
      });
      trackIndexById = byId;
      built = buildItems(model);
    }
    this.trackIndexById = trackIndexById;
    this.trackOffset = built.trackOffset;
    this.markers = built.markers;
    this.markerMaxDuration = built.markerMaxDuration;
    this.start = built.start;
    this.end = built.end;
    this.trackOf = built.trackOf;
    this.flags = built.flags;
    this.contentEnd = built.contentEnd;
    this.itemIndexById = built.itemIndexById;
    this.indexes = built.indexes;

    // Open lanes: the tallest stack among a track's items is the room the track adds.
    this.laneExtra = new Float64Array(nTracks);
    const lanesByItem = new Map<number, readonly KeyframeLane[]>();
    const laneItems: number[][] = [];
    if (this.laneRow > 0) {
      for (const group of lanes) {
        const i = this.itemIndexById.get(group.itemId);
        const ti = i === undefined ? -1 : (this.trackOf[i] ?? -1);
        if (i === undefined || ti < 0 || group.lanes.length === 0) continue;
        lanesByItem.set(i, group.lanes);
        let list = laneItems[ti];
        if (list === undefined) {
          list = [];
          laneItems[ti] = list;
        }
        list.push(i);
        this.laneExtra[ti] = Math.max(this.laneExtra[ti] ?? 0, group.lanes.length * this.laneRow);
      }
      for (const list of laneItems) {
        list?.sort((p, q) => (this.start[p] ?? 0) - (this.start[q] ?? 0));
      }
    }
    this.lanesByItem = lanesByItem;
    this.laneItems = Array.from({ length: nTracks }, (_, ti) => laneItems[ti] ?? NO_INDICES);

    this.trackTop = new Float64Array(nTracks);
    this.trackHeight = new Float64Array(nTracks);
    this.trackFlags = new Uint8Array(nTracks);
    let y = 0;
    model.tracks.forEach((t, i) => {
      const clip =
        t.height != null && Number.isFinite(t.height)
          ? Math.max(metrics.sizes.sm, Math.round(t.height))
          : (metrics.sizes[t.size ?? "md"] ?? 0);
      const h = clip + 2 * metrics.pad + (this.laneExtra[i] ?? 0);
      this.trackTop[i] = y;
      this.trackHeight[i] = h;
      this.trackFlags[i] = (t.locked ? TRACK_LOCKED : 0) | (t.muted || t.hidden ? TRACK_DIMMED : 0);
      y += h;
    });
    this.totalHeight = y;
  }

  get trackCount(): number {
    return this.model.tracks.length;
  }

  /** Index of the track whose lane contains content-space `y`, or -1. */
  trackAtContentY(y: number): number {
    if (y < 0 || y >= this.totalHeight) return -1;
    let lo = 0;
    let hi = this.trackTop.length - 1;
    while (lo < hi) {
      const mid = (lo + hi + 1) >>> 1;
      if ((this.trackTop[mid] ?? 0) <= y) lo = mid;
      else hi = mid - 1;
    }
    return lo;
  }

  /** Item indices of `track` overlapping `[t0, t1]` flicks, ascending start, into `out`. */
  query(track: number, t0: number, t1: number, out: number[]): number[] {
    const idx = this.indexes[track];
    if (!idx) {
      out.length = 0;
      return out;
    }
    idx.query(t0, t1, out);
    // The track's index counts from its own first item (so it survives a change on another
    // track); what is read outside counts from the model's.
    const at = this.trackOffset[track] ?? 0;
    if (at !== 0) for (let i = 0; i < out.length; i++) out[i] = (out[i] as number) + at;
    return out;
  }

  /** {@link query} into a reused {@link IndexList} (the draw loop's form). */
  queryInto(track: number, t0: number, t1: number, out: IndexList): IndexList {
    const idx = this.indexes[track];
    if (!idx) {
      out.clear();
      return out;
    }
    idx.queryInto(t0, t1, out);
    const at = this.trackOffset[track] ?? 0;
    if (at !== 0) {
      for (let i = 0; i < out.length; i++) out.data[i] = (out.data[i] as number) + at;
    }
    return out;
  }

  /** Clip height of a track (lane height minus padding and the open keyframe lanes). */
  clipHeight(track: number): number {
    return (this.trackHeight[track] ?? 0) - 2 * this.pad - (this.laneExtra[track] ?? 0);
  }

  /** Whether any keyframe lane is open. */
  get hasLanes(): boolean {
    return this.lanesByItem.size > 0;
  }

  /** Index of the first marker whose range can reach time `t` (markers sorted by time). */
  firstMarkerFrom(t: number): number {
    const from = t - this.markerMaxDuration;
    const m = this.markers;
    let lo = 0;
    let hi = m.length;
    while (lo < hi) {
      const mid = (lo + hi) >>> 1;
      if ((m[mid] as TimelineMarker).t < from) lo = mid + 1;
      else hi = mid;
    }
    return lo;
  }

  /** Bounding box of an item in canvas coordinates, or null for an unknown item index. */
  itemRect(index: number, vp: Viewport): Rect | null {
    const ti = this.trackOf[index];
    if (ti === undefined || ti < 0) return null;
    const k = vp.pxPerSec / FLICKS_PER_SECOND;
    const x = vp.headerWidth + ((this.start[index] ?? 0) - vp.scrollX) * k;
    const w = ((this.end[index] ?? 0) - (this.start[index] ?? 0)) * k;
    const y = vp.rulerHeight + (this.trackTop[ti] ?? 0) - vp.scrollY + this.pad;
    return { x, y, w, h: this.clipHeight(ti) };
  }
}
