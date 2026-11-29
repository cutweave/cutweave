// SPDX-License-Identifier: GPL-3.0-or-later
// A project with compound clips for the tests of WP-2B.05: the fixture's `seq_1` plays `seq_2`
// (3 s long) in a compound clip `itm_c`, and `seq_2` plays `seq_3` in `itm_d`. Hand-written, only
// the fields the editor reads, like `fixtures.ts`.
import type { Project, SequenceId, Track } from "@cutweave/protocol";
import { sampleProject, sec } from "./fixtures.ts";

export const OUTER = "seq_1" as SequenceId;
export const INNER = "seq_2" as SequenceId;
export const DEEP = "seq_3" as SequenceId;

const clipOf = (id: string, media: string, start: number, duration: number, extra = {}) => ({
  kind: "clip",
  id,
  name: null,
  start: sec(start),
  duration: sec(duration),
  enabled: true,
  linked_group: null,
  attached_to: null,
  markers: {},
  media,
  source_in: 0,
  custom: {},
  ...extra,
});

const trackOf = (id: string, items: object[], extra = {}) => ({
  id,
  kind: "video",
  name: id,
  items: Object.fromEntries(items.map((i) => [(i as { id: string }).id, i])),
  muted: false,
  hidden: false,
  locked: false,
  solo: false,
  magnetic: false,
  height: null,
  gain: 0,
  custom: {},
  ...extra,
});

/**
 * The fixture's `seq_1` with a compound clip `itm_c` playing `seq_2` (3 s long), which in turn
 * has a compound clip `itm_d` playing `seq_3`. `edit` changes the outer compound clip.
 */
export function nested(edit: object = {}, locked = false): Project {
  const project = sampleProject();
  const first = project.sequences[OUTER];
  if (first === undefined) throw new Error("the fixture has no seq_1");
  const asset = (id: string, sequence: string) => ({
    id,
    kind: "sequence_ref",
    path_abs: null,
    path_rel: null,
    content_hash: null,
    sequence,
    probe: { streams: [], duration: null, fps: null },
    custom: {},
  });
  const seq = (id: string, items: object[]) => ({
    ...first,
    id,
    name: `Name of ${id}`,
    track_order: ["trk_x"],
    tracks: { trk_x: trackOf("trk_x", items) },
  });
  const outerTrack = (first.tracks as Record<string, Track>).trk_v;
  if (outerTrack === undefined) throw new Error("the fixture has no trk_v");
  const withClip = {
    ...first,
    tracks: {
      ...first.tracks,
      trk_v: {
        ...outerTrack,
        locked,
        items: { ...outerTrack.items, itm_c: clipOf("itm_c", "med_c", 6, 3, edit) },
      },
    },
  };
  return {
    ...project,
    media: { ...project.media, med_c: asset("med_c", INNER), med_d: asset("med_d", DEEP) },
    sequences: {
      [OUTER]: withClip,
      [INNER]: seq(INNER, [clipOf("itm_i", "med_a", 0, 2), clipOf("itm_d", "med_d", 2, 1)]),
      [DEEP]: seq(DEEP, [clipOf("itm_e", "med_a", 0, 1)]),
    },
  } as unknown as Project;
}

/** `project` with the sequence inside `itm_c` ending at `seconds` (its last clip is lengthened). */
export function withInnerEnd(project: Project, seconds: number): Project {
  const inner = project.sequences[INNER];
  const track = (inner?.tracks as Record<string, Track> | undefined)?.trk_x;
  const last = (track?.items as Record<string, { start: number }> | undefined)?.itm_d;
  if (inner === undefined || track === undefined || last === undefined) throw new Error("fixture");
  const items = {
    ...track.items,
    itm_d: { ...last, duration: sec(seconds) - last.start },
  };
  return {
    ...project,
    sequences: {
      ...project.sequences,
      [INNER]: { ...inner, tracks: { trk_x: { ...track, items } } },
    },
  } as unknown as Project;
}
