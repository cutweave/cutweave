// SPDX-License-Identifier: GPL-3.0-or-later
// What the editor needs to know about compound clips (WP-2B.05), read from the document mirror:
// which clips play which sequence, how many play each one, whether a compound clip can be broken
// apart, and how much of the way a person came into an inner sequence is still true. Nothing
// here changes the project; the commands are `compound.create`, `compound.break_apart` and
// `view.enter_compound`, and the engine stays the authority on every one of them. The checks
// here only let a menu say why an item is off before the engine is asked.
import type {
  Item,
  ItemId,
  MediaId,
  Project,
  Sequence,
  SequenceId,
  Track,
} from "@cutweave/protocol";
import { findItemPlace, trackItems } from "../state/docIndex.ts";
import type { CompoundTrail } from "../state/viewStore.ts";

/** The sequence a media asset plays, when it is a `sequence_ref` asset. */
export function compoundTarget(project: Project | null, media: MediaId): SequenceId | null {
  const asset = project?.media[media];
  return asset?.kind === "sequence_ref" ? (asset.sequence ?? null) : null;
}

/** The sequence a clip plays, when the item is a compound clip. */
function playedBy(project: Project, item: Item): SequenceId | null {
  return item.kind === "clip" ? compoundTarget(project, item.media) : null;
}

// ----- which clips play which sequence --------------------------------------------------------

/**
 * Per track: the sequence each of its compound clips plays, one entry per clip. Kept for as long
 * as the track and the media table are the objects they were, which is what `applyPatch`
 * promises (see `docIndex.ts`): the tab strip asks for reference counts on every patch, and a
 * drag on a project of thousands of clips must not walk all of them for it.
 */
const playedOnTrack = new WeakMap<
  Track,
  { readonly media: Project["media"]; readonly plays: readonly Played[] }
>();

/** A compound clip on a track: the sequence it plays and the linked group it is in, if any. */
interface Played {
  readonly inner: SequenceId;
  readonly group: string | null;
}

function playsOn(project: Project, track: Track): readonly Played[] {
  const known = playedOnTrack.get(track);
  if (known !== undefined && known.media === project.media) return known.plays;
  const plays: Played[] = [];
  for (const item of trackItems(track)) {
    const inner = playedBy(project, item);
    if (inner !== null) plays.push({ inner, group: item.linked_group ?? null });
  }
  playedOnTrack.set(track, { media: project.media, plays });
  return plays;
}

/** Whether any media asset of the project plays a sequence: when none does, nothing needs a walk. */
function hasCompoundAssets(project: Project): boolean {
  return Object.values(project.media).some((a) => a.kind === "sequence_ref");
}

/**
 * How many compound clips play each sequence; a sequence nothing plays is not listed. A picture
 * and its linked sound, which `compound.create` makes as a pair, are one compound clip to the
 * person, so a linked group counts once.
 */
export function referenceCounts(project: Project | null): ReadonlyMap<SequenceId, number> {
  const counts = new Map<SequenceId, number>();
  if (project === null || !hasCompoundAssets(project)) return counts;
  for (const sequence of Object.values(project.sequences)) {
    const seen = new Set<string>();
    for (const track of Object.values(sequence.tracks)) {
      for (const { inner, group } of playsOn(project, track)) {
        if (group !== null && seen.has(`${inner}|${group}`)) continue;
        if (group !== null) seen.add(`${inner}|${group}`);
        counts.set(inner, (counts.get(inner) ?? 0) + 1);
      }
    }
  }
  return counts;
}

/**
 * The reference counts as one string, a stable store selector: a patch that leaves them alone
 * yields the same string, so what subscribes with it does not render again.
 */
export function referenceKey(project: Project | null): string {
  return [...referenceCounts(project)].map(([id, n]) => `${id}:${n}`).join(",");
}

/** The counts a `referenceKey` names. */
export function countsOfKey(key: string): ReadonlyMap<SequenceId, number> {
  const out = new Map<SequenceId, number>();
  for (const part of key === "" ? [] : key.split(",")) {
    const at = part.lastIndexOf(":");
    out.set(part.slice(0, at) as SequenceId, Number(part.slice(at + 1)));
  }
  return out;
}

/** Whether `outer` holds a clip that plays `inner`. */
export function playsSequence(
  project: Project | null,
  outer: SequenceId,
  inner: SequenceId,
): boolean {
  const sequence = project?.sequences[outer];
  if (project === null || sequence === undefined) return false;
  return Object.values(sequence.tracks).some((track) =>
    playsOn(project, track).some((p) => p.inner === inner),
  );
}

// ----- the way in -----------------------------------------------------------------------------

/**
 * The part of `trail` that is still the way into `active`: from the end, each sequence must
 * exist and still hold a compound clip playing the one after it. An undo that removed the clip,
 * a sequence deleted from another tab or another client choosing a sequence leaves the rest of
 * the record stale, and a stale breadcrumb would send Esc somewhere the person never was.
 */
export function validTrail(
  project: Project | null,
  trail: CompoundTrail,
  active: SequenceId | null,
): CompoundTrail {
  if (project === null || active === null) return [];
  const kept: SequenceId[] = [];
  let inside = active;
  for (let i = trail.length - 1; i >= 0; i--) {
    const outer = trail[i] as SequenceId;
    if (outer === inside || !playsSequence(project, outer, inside)) break;
    kept.unshift(outer);
    inside = outer;
  }
  return kept;
}

// ----- one compound clip ----------------------------------------------------------------------

/** A compound clip found in the document. */
export interface CompoundClip {
  readonly item: ItemId;
  /** The sequence holding the clip. */
  readonly outer: Sequence;
  /** The sequence the clip plays. */
  readonly inner: SequenceId;
  readonly clip: Extract<Item, { kind: "clip" }>;
  readonly track: Track;
}

/** The compound clip `item`, or `null` when it is not one (or the document has no such item). */
export function compoundClip(project: Project | null, item: string): CompoundClip | null {
  const place = findItemPlace(project, item);
  if (project === null || place === null || place.item.kind !== "clip") return null;
  const inner = compoundTarget(project, place.item.media);
  return inner === null
    ? null
    : { item: place.item.id, outer: place.sequence, inner, clip: place.item, track: place.track };
}

/** The end of the last item of `sequence`, flicks: how long a clip playing it is. */
export function sequenceLength(sequence: Sequence | undefined): number {
  let end = 0;
  for (const track of Object.values(sequence?.tracks ?? {})) {
    for (const item of trackItems(track)) end = Math.max(end, item.start + item.duration);
  }
  return end;
}

/** The length a clip playing the compound asset `media` has, flicks; `null` for other media. */
export function compoundLength(project: Project | null, media: MediaId): number | null {
  const inner = compoundTarget(project, media);
  const length = inner === null ? 0 : sequenceLength(project?.sequences[inner]);
  return length > 0 ? length : null;
}

// ----- why a compound clip cannot be broken apart ---------------------------------------------

/** What stops `compound.break_apart`, in the order the engine checks it. */
export type BreakApartReason =
  | "trimmedStart"
  | "trimmedEnd"
  | "outgrown"
  | "speed"
  | "reversed"
  | "frozen"
  | "locked";

/**
 * Why a compound clip cannot be put back as the items it holds, or `null` when it can. The
 * engine refuses a clip that does not play its whole sequence at normal speed, because
 * flattening what such a clip shows would trim and resample every inner item; this is the same
 * test, so the menu can say so before asking.
 */
export function breakApartReason(project: Project | null, item: string): BreakApartReason | null {
  const found = compoundClip(project, item);
  if (project === null || found === null) return null;
  const { clip, inner, track } = found;
  if (clip.source_in !== 0) return "trimmedStart";
  // The clip keeps the length it was made with: an edit inside that shortens the sequence leaves
  // it longer than what it plays, and one that lengthens it leaves it shorter.
  const whole = sequenceLength(project.sequences[inner]);
  if (clip.duration < whole) return "trimmedEnd";
  if (clip.duration > whole) return "outgrown";
  if (clip.speed !== undefined && clip.speed.num !== clip.speed.den) return "speed";
  if (clip.reverse === true) return "reversed";
  if ((clip.freeze ?? null) !== null) return "frozen";
  return track.locked ? "locked" : null;
}

// ----- a compound clip and the length of what it plays ----------------------------------------

/** The inner sequence compared with the clip: it ends before the clip does, or after it. */
export type LengthMismatch = "shorter" | "longer";

const FLICKS_PER_SECOND = 705_600_000;

/** How long the clip would be if it played the rest of its sequence at its own speed. */
function fittedLength(project: Project, clip: CompoundClip["clip"], inner: SequenceId): number {
  const whole = sequenceLength(project.sequences[inner]);
  const speed = clip.speed ?? { num: 1, den: 1 };
  return Math.round(((whole - clip.source_in) * speed.den) / Math.max(1, speed.num));
}

/**
 * Whether the sequence a compound clip plays ends where the clip does. A clip keeps the length
 * it was made with (owner's decision, issue #303), so editing inside leaves it longer or shorter
 * than what it plays; the timeline says so with a mark of its own. A difference under half a
 * frame is no difference: lengths are frame-aligned and the clip's is rounded to its grid.
 */
export function lengthMismatch(project: Project | null, item: string): LengthMismatch | null {
  const found = compoundClip(project, item);
  if (project === null || found === null || (found.clip.freeze ?? null) !== null) return null;
  const rate = project.sequences[found.inner]?.format.frame_rate;
  const frame = rate === undefined ? 0 : (FLICKS_PER_SECOND * rate.den) / Math.max(1, rate.num);
  const diff = found.clip.duration - fittedLength(project, found.clip, found.inner);
  if (Math.abs(diff) <= frame / 2) return null;
  return diff > 0 ? "shorter" : "longer";
}

/** Why Fit to contents cannot be done: it is the same word for the menu row and the toast. */
export type FitReason = "fits" | "empty" | "retimed" | "locked" | "neighbour" | "ripple";

/** The end the clip would have if fitted, flicks on the timeline. */
export function fittedEnd(project: Project | null, item: string): number | null {
  const found = compoundClip(project, item);
  return project === null || found === null
    ? null
    : found.clip.start + fittedLength(project, found.clip, found.inner);
}

/**
 * Why a compound clip cannot be fitted to its sequence, or `null` when it can. Fitting moves the
 * clip's end edge (`clip.trim`) and nothing else: a clip that would have to push a neighbour, or
 * sits on a track that closes gaps and so would move what follows it, is refused rather than
 * edited behind the person's back. Linked partners follow the edge, so they are checked too.
 */
export function fitReason(project: Project | null, item: string): FitReason | null {
  const found = compoundClip(project, item);
  if (project === null || found === null) return null;
  const { clip, inner, outer } = found;
  if (sequenceLength(project.sequences[inner]) === 0) return "empty";
  if (
    (clip.freeze ?? null) !== null ||
    (clip.speed !== undefined && clip.speed.num !== clip.speed.den)
  ) {
    return "retimed";
  }
  if (lengthMismatch(project, item) === null) return "fits";
  const end = fittedEnd(project, item) ?? clip.start;
  const group = clip.linked_group ?? null;
  const members = Object.values(outer.tracks).flatMap((track) =>
    trackItems(track)
      .filter((i) => i.id === clip.id || (group !== null && i.linked_group === group))
      .map((i) => ({ track, i })),
  );
  if (members.some(({ track }) => track.locked)) return "locked";
  for (const { track, i } of members) {
    const after = trackItems(track).filter((o) => o.id !== i.id && o.start >= i.start + i.duration);
    if (track.magnetic && after.length > 0) return "ripple";
    if (end > i.start + i.duration && after.some((o) => o.start < end)) return "neighbour";
  }
  return null;
}
