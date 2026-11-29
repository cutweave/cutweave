// SPDX-License-Identifier: GPL-3.0-or-later
// Reading the engine document without walking it (issues #230, #231, #264). The mirror shares
// every part of the document a patch did not touch (`applyPatch`), so anything derived from a
// track can be kept per version of that track: a drag update on a project of 5,000 clips then
// costs the one track that changed, not all of them.
//
// Three things cost whole-project work when they are done per update, and all three are here:
//
// - `Object.values(track.items)`: a fresh array of a track's items, 2,000 entries long on the
//   magnetic main track of P-5K. `trackItems` keeps it per version of the track.
// - "does the sequence hold anything": `Object.keys(track.items).length > 0` builds that array
//   only to read its length, on every track. `hasAnyItem` reads the kept list instead (a
//   `for ... in` is no cheaper: V8 builds the whole key enumeration cache before the first step).
// - finding an item by ID: scanning every track of every sequence. `findItemPlace` remembers
//   where an ID was and looks there first.

import type { Item, Project, Sequence, SequenceId, Track } from "@cutweave/protocol";

/**
 * How many items the helpers here walked, and how many tracks they asked about: the drag tests
 * count them instead of timing (`dragWork.test.ts`), so work that scales with the project shows.
 */
export const docWork = { items: 0, tracks: 0 };

/**
 * Keyed on the `Track` object, which is sound only because `applyPatch` never changes a track in
 * place: a track that an engine patch touches comes back as a new object, so a cache entry can
 * never belong to an older version of the same track. That invariant is written down at
 * `applyPatch` in `@cutweave/protocol`; anything that applies patches by changing the mirror in
 * place would make every cache here stale, silently.
 */
const itemsOfTrack = new WeakMap<Track, readonly Item[]>();

/**
 * A track's items, read once per version of the track. The array is shared: never sort or
 * otherwise change it (sort a copy).
 */
export function trackItems(track: Track): readonly Item[] {
  let items = itemsOfTrack.get(track);
  if (items === undefined) {
    items = Object.values(track.items);
    docWork.items += items.length;
    itemsOfTrack.set(track, items);
  }
  return items;
}

/** Whether a track holds any item. */
export function trackHasItem(track: Track): boolean {
  docWork.tracks += 1;
  return trackItems(track).length > 0;
}

/** Whether any track of the sequence holds an item (what Export and the transport ask). */
export function hasAnyItem(sequence: Sequence | undefined): boolean {
  if (sequence === undefined) return false;
  for (const track of Object.values(sequence.tracks)) {
    if (trackHasItem(track)) return true;
  }
  return false;
}

/** Where an item is: its sequence and its track. */
export interface ItemPlace {
  readonly sequence: Sequence;
  readonly track: Track;
  readonly item: Item;
}

/** Remembered places, so an ID asked for again is found without a scan. */
const places = new Map<string, { sequence: SequenceId; track: Track["id"] }>();
/** Forget the oldest places rather than grow without bound. */
const MAX_PLACES = 2048;

function lookup(project: Project, id: string): ItemPlace | null {
  const was = places.get(id);
  if (was === undefined) return null;
  const sequence = project.sequences[was.sequence];
  const track = sequence?.tracks[was.track];
  const item = track === undefined ? undefined : (track.items as Record<string, Item>)[id];
  return item === undefined || sequence === undefined || track === undefined
    ? null
    : { sequence, track, item };
}

/**
 * Where the item `id` is, or `null` when the document does not hold it. The place it was found
 * at last is tried first (an ID, a track and a sequence lookup), so following one item while the
 * document changes costs nothing per update; only a miss walks the tracks.
 */
export function findItemPlace(project: Project | null, id: string): ItemPlace | null {
  if (project === null) return null;
  const known = lookup(project, id);
  if (known !== null) return known;
  for (const sequence of Object.values(project.sequences)) {
    for (const track of Object.values(sequence.tracks)) {
      const item = (track.items as Record<string, Item | undefined>)[id];
      docWork.tracks += 1;
      if (item !== undefined) {
        if (places.size >= MAX_PLACES) places.clear();
        places.set(id, { sequence: sequence.id, track: track.id });
        return { sequence, track, item };
      }
    }
  }
  return null;
}
