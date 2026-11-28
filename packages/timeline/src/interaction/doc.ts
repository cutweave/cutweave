// SPDX-License-Identifier: GPL-3.0-or-later
// Read-only lookups over a timeline projection, memoized per model object (a 5,000-item
// projection is indexed once per document patch, not once per pointer event) and, where the
// model says which items each track holds (`model.itemsByTrack`), per version of each track: a
// drag update changes one track, and indexing the other 4,700 clips again 60 times a second is
// part of what the editor was spending its frame on (issue #264).
import { layoutWork } from "../layout.ts";
import type { TimelineItem, TimelineModel, TimelineTrack } from "../model.ts";

/** Finding an item by ID. */
interface ItemLookup {
  get(id: string): TimelineItem | undefined;
}

interface DocIndex {
  readonly items: ItemLookup;
  readonly tracks: ReadonlyMap<string, TimelineTrack>;
  /** Linked group to its members, in model order. Read only by `groupOf`, so built on demand. */
  groups(): ReadonlyMap<string, readonly string[]>;
  /** Track id to its items, sorted by start. */
  readonly byTrack: ReadonlyMap<string, readonly TimelineItem[]>;
}

/** What one track contributes, kept per version of its item list. */
interface TrackPart {
  readonly byId: Map<string, TimelineItem>;
  readonly sorted: readonly TimelineItem[];
  readonly groups: ReadonlyMap<string, readonly string[]>;
}

const parts = new WeakMap<readonly TimelineItem[], TrackPart>();

function partOf(items: readonly TimelineItem[]): TrackPart {
  const known = parts.get(items);
  if (known !== undefined) return known;
  const byId = new Map<string, TimelineItem>();
  const groups = new Map<string, string[]>();
  let ordered = true;
  let last = Number.NEGATIVE_INFINITY;
  for (const it of items) {
    byId.set(it.id, it);
    if (it.start < last) ordered = false;
    last = it.start;
    if (it.linkedGroup !== undefined) {
      const g = groups.get(it.linkedGroup);
      if (g === undefined) groups.set(it.linkedGroup, [it.id]);
      else g.push(it.id);
    }
  }
  layoutWork.items += items.length;
  const built: TrackPart = {
    byId,
    sorted: ordered ? items : items.slice().sort((a, b) => a.start - b.start),
    groups,
  };
  parts.set(items, built);
  return built;
}

/** Looks an item up among the per-track maps. */
class PartsLookup implements ItemLookup {
  constructor(private readonly built: readonly TrackPart[]) {}

  get(id: string): TimelineItem | undefined {
    for (const part of this.built) {
      const it = part.byId.get(id);
      if (it !== undefined) return it;
    }
    return undefined;
  }
}

const cache = new WeakMap<TimelineModel, DocIndex>();

/** The per-track form, when the model says what each track holds. */
function perTrack(model: TimelineModel): DocIndex | null {
  const lists = model.itemsByTrack;
  if (lists === undefined || lists.length !== model.tracks.length) return null;
  let total = 0;
  for (const list of lists) total += list.length;
  if (total !== model.items.length) return null;
  const built = lists.map(partOf);
  const byTrack = new Map<string, readonly TimelineItem[]>();
  model.tracks.forEach((t, i) => {
    byTrack.set(t.id, (built[i] as TrackPart).sorted);
  });
  let groups: ReadonlyMap<string, readonly string[]> | null = null;
  return {
    items: new PartsLookup(built),
    tracks: new Map(model.tracks.map((t) => [t.id, t] as const)),
    byTrack,
    groups: () => {
      if (groups === null) {
        // A linked group may reach across tracks, so the per-track lists are joined; only
        // `groupOf` asks, and that happens when a gesture starts, not on every update.
        const merged = new Map<string, string[]>();
        for (const part of built) {
          for (const [group, ids] of part.groups) {
            const was = merged.get(group);
            if (was === undefined) merged.set(group, [...ids]);
            else was.push(...ids);
          }
        }
        groups = merged;
      }
      return groups;
    },
  };
}

/** The whole model indexed at once: for a model that does not say what each track holds. */
function wholeModel(model: TimelineModel): DocIndex {
  const items = new Map<string, TimelineItem>();
  const groups = new Map<string, string[]>();
  const byTrack = new Map<string, TimelineItem[]>();
  for (const it of model.items) {
    items.set(it.id, it);
    if (it.linkedGroup !== undefined) {
      const g = groups.get(it.linkedGroup);
      if (g === undefined) groups.set(it.linkedGroup, [it.id]);
      else g.push(it.id);
    }
    const list = byTrack.get(it.trackId);
    if (list === undefined) byTrack.set(it.trackId, [it]);
    else list.push(it);
  }
  for (const list of byTrack.values()) list.sort((a, b) => a.start - b.start);
  layoutWork.items += model.items.length;
  return {
    items,
    tracks: new Map(model.tracks.map((t) => [t.id, t] as const)),
    byTrack,
    groups: () => groups,
  };
}

function index(model: TimelineModel): DocIndex {
  const hit = cache.get(model);
  if (hit !== undefined) return hit;
  const built = perTrack(model) ?? wholeModel(model);
  cache.set(model, built);
  return built;
}

export function itemOf(model: TimelineModel, id: string | null): TimelineItem | undefined {
  return id === null ? undefined : index(model).items.get(id);
}

export function trackOf(model: TimelineModel, id: string | null): TimelineTrack | undefined {
  return id === null ? undefined : index(model).tracks.get(id);
}

/** The items of a track, by start. */
export function itemsOn(model: TimelineModel, trackId: string): readonly TimelineItem[] {
  return index(model).byTrack.get(trackId) ?? [];
}

/** The members of `id`'s linked group, `id` first; just `[id]` when it is not linked. */
export function groupOf(model: TimelineModel, id: string): readonly string[] {
  const group = itemOf(model, id)?.linkedGroup;
  const members = group === undefined ? undefined : index(model).groups().get(group);
  if (members === undefined || members.length < 2) return [id];
  return [id, ...members.filter((m) => m !== id)];
}

export function isLocked(model: TimelineModel, trackId: string): boolean {
  return trackOf(model, trackId)?.locked === true;
}

/** The magnetic main track (spec §1.2). */
export function isMain(model: TimelineModel, trackId: string): boolean {
  return trackOf(model, trackId)?.main === true;
}

export const endOf = (it: TimelineItem): number => it.start + it.duration;

/** A clip that reads no bounded media (a still, a generator): nothing to slip (spec §4.12). */
export function isUnbounded(it: TimelineItem): boolean {
  const src = it.source;
  return src === undefined || src.still === true || src.mediaDuration === null;
}
