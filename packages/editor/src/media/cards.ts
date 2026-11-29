// SPDX-License-Identifier: GPL-3.0-or-later
// What a media card shows, read from the engine document (the project mirror holds the probe
// results, so no `media.list` round trip is needed; `selectMedia` already reads the same data).
import type { FolderId, MediaAsset, MediaId, Project, Track } from "@cutweave/protocol";
import { FLICKS_PER_SECOND, type FrameRate } from "@cutweave/timeline";
import { compoundLength, compoundTarget } from "../compound/model.ts";
import { trackItems } from "../state/docIndex.ts";
import { mediaName } from "../state/selectors.ts";

export interface MediaCard {
  readonly id: MediaId;
  readonly kind: MediaAsset["kind"];
  /** What the bin shows: the display name (ADR-0020), else the file name. */
  readonly name: string;
  /** The bin folder it is in; `null`: the top level. */
  readonly folder: FolderId | null;
  /** Flicks; `null` for stills. */
  readonly duration: number | null;
  /** Pixels of the main video stream, when there is one. */
  readonly width: number | null;
  readonly height: number | null;
  /** Frames per second, e.g. `29.97`; `null` when unknown. */
  readonly fps: number | null;
  /** The same rate as a ratio (for frame math); `null` when unknown. */
  readonly rate: FrameRate | null;
  /** Codec of the main stream (video, else audio), upper-cased: `H264`. */
  readonly codec: string | null;
  /** A file kind whose probe found no streams: nothing can be read from it. */
  readonly broken: boolean;
  /** Tags, sorted ignoring case and accents (ADR-0036); empty: none. */
  readonly tags: readonly string[];
  /** Stars, 1 to 5; `null`: unrated. */
  readonly rating: number | null;
  /** The note; `null`: none. */
  readonly note: string | null;
}

// Keyed on the media table, not the project: a patch elsewhere (a clip dragged on the timeline,
// issue #244) leaves `project.media` itself, so the cards keep their identity and the bin's
// tiles do not draw again.
const cache = new WeakMap<Project["media"], readonly MediaCard[]>();
const NO_TAGS: readonly string[] = [];

function toCard(asset: MediaAsset): MediaCard {
  const video = asset.probe.streams.find((s) => s.kind === "video");
  const audio = asset.probe.streams.find((s) => s.kind === "audio");
  const fps = asset.probe.fps;
  const codec = (video ?? audio)?.codec ?? null;
  return {
    id: asset.id,
    kind: asset.kind,
    name: asset.name ?? mediaName(asset, asset.id),
    folder: asset.folder ?? null,
    duration: asset.probe.duration ?? null,
    width: video?.width ?? null,
    height: video?.height ?? null,
    fps: fps === null || fps.den === 0 ? null : Math.round((fps.num / fps.den) * 100) / 100,
    rate: fps === null || fps.den === 0 || fps.num === 0 ? null : { num: fps.num, den: fps.den },
    codec: codec === null ? null : codec.toUpperCase(),
    broken: asset.kind !== "sequence_ref" && asset.probe.streams.length === 0,
    tags: asset.tags ?? NO_TAGS,
    rating: asset.rating ?? null,
    note: asset.note ?? null,
  };
}

/** The last cards given a compound clip's name and length, and what they were made from. */
let lastCompound: { base: readonly MediaCard[]; out: readonly MediaCard[] } | null = null;

/**
 * A compound clip's card is named after the sequence it plays and as long as that sequence
 * (WP-2B.05): the asset itself has no file, so its name would be its ID and it would have no
 * length. Both change with edits the media table knows nothing of, so they are read from the
 * document each time; the cards stay the same objects while neither changes, which keeps the
 * bin's tiles from drawing again on every drag update (issue #244).
 */
function withSequences(base: readonly MediaCard[], project: Project): readonly MediaCard[] {
  if (!base.some((card) => card.kind === "sequence_ref")) return base;
  const out = base.map((card) => {
    if (card.kind !== "sequence_ref") return card;
    const inner = compoundTarget(project, card.id);
    const name = inner === null ? undefined : project.sequences[inner]?.name;
    return { ...card, name: name ?? card.name, duration: compoundLength(project, card.id) };
  });
  const last = lastCompound;
  if (
    last?.base === base &&
    last.out.every((card, i) => card.name === out[i]?.name && card.duration === out[i]?.duration)
  ) {
    return last.out;
  }
  lastCompound = { base, out };
  return out;
}

/** The project's media as cards, ordered by ID; the same `Project` yields the same array. */
export function selectMediaCards(project: Project | null): readonly MediaCard[] {
  if (project === null) return [];
  let cards = cache.get(project.media);
  if (cards === undefined) {
    cards = Object.keys(project.media)
      .sort()
      .flatMap((key) => {
        const asset = project.media[key as MediaId];
        return asset === undefined ? [] : [toCard(asset)];
      });
    cache.set(project.media, cards);
  }
  return withSequences(cards, project);
}

const usageCache = new WeakMap<Project, ReadonlyMap<string, number>>();
const NO_USAGE: ReadonlyMap<string, number> = new Map();
/** The last counts handed out: the same counts come back as the same map (see below). */
let lastUsage: ReadonlyMap<string, number> = new Map();

function sameCounts(a: ReadonlyMap<string, number>, b: ReadonlyMap<string, number>): boolean {
  if (a.size !== b.size) return false;
  for (const [id, n] of a) if (b.get(id) !== n) return false;
  return true;
}

/** How many clips of one track use each asset, counted once per version of the track. */
const trackUsage = new WeakMap<Track, ReadonlyMap<string, number>>();

function usageOfTrack(track: Track): ReadonlyMap<string, number> {
  let counts = trackUsage.get(track);
  if (counts === undefined) {
    const own = new Map<string, number>();
    for (const item of trackItems(track)) {
      if (item.kind === "text") continue;
      own.set(item.media, (own.get(item.media) ?? 0) + 1);
    }
    counts = own;
    trackUsage.set(track, counts);
  }
  return counts;
}

/**
 * How many timeline clips use each asset (assets with none are absent). A sequence's background
 * image counts as one, as in the engine (`used_media`, WP-2B.02).
 *
 * Counted per track and added up, so a drag update counts the one track that changed and reads
 * an asset count per track for the rest (issue #264): the project has a handful of assets, not
 * one per clip.
 */
export function selectMediaUsage(project: Project | null): ReadonlyMap<string, number> {
  if (project === null) return NO_USAGE;
  let usage = usageCache.get(project);
  if (usage === undefined) {
    const counts = new Map<string, number>();
    for (const sequence of Object.values(project.sequences)) {
      for (const track of Object.values(sequence.tracks)) {
        for (const [media, n] of usageOfTrack(track)) {
          counts.set(media, (counts.get(media) ?? 0) + n);
        }
      }
      // A partial document (a sequence without its format) has no fill.
      const format: typeof sequence.format | undefined = sequence.format;
      const fill = format?.background_fill;
      if (fill?.kind === "image") counts.set(fill.media, (counts.get(fill.media) ?? 0) + 1);
    }
    // A clip moved on the timeline changes the project but not how many clips use each asset:
    // the same counts are the same map, so what is drawn from them is not drawn again (#244).
    usage = sameCounts(lastUsage, counts) ? lastUsage : counts;
    lastUsage = usage;
    usageCache.set(project, usage);
  }
  return usage;
}

/** `m:ss`, or `h:mm:ss` from an hour up; sub-second lengths show as `0:01`. */
export function formatDuration(flicks: number): string {
  const total = Math.max(0, Math.round(flicks / FLICKS_PER_SECOND));
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = total % 60;
  const ss = String(s).padStart(2, "0");
  return h > 0 ? `${h}:${String(m).padStart(2, "0")}:${ss}` : `${m}:${ss}`;
}
