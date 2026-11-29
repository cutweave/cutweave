// SPDX-License-Identifier: GPL-3.0-or-later
// Issue #264 item 3: one drag update must cost the editor the same on a small project and on a
// large one. The document changes 60 times a second while a clip is dragged, and everything the
// editor derives from the document is derived again; before these fixes several of those walks
// read every clip of every track, which is what made a drag on a 5,000-clip project spend 8 to
// 9 ms of script per update.
//
// The test counts work, never time: the items the timeline model derives (`selectorWork`), the
// items the renderer's layout indexes (`layoutWork`), and the items the document helpers walk
// (`docWork`). The clip dragged is on a small track of its own, so none of those counts may grow
// when the rest of the project grows.
import {
  applyPatch,
  type Json,
  type PatchOp,
  type Project,
  type SelectionRef,
} from "@cutweave/protocol";
import { mathModuleBytes } from "@cutweave/protocol/test-support/math-wasm";
import { initMath } from "@cutweave/protocol/wasm";
import { layoutWork, TimelineLayout, type TrackMetrics } from "@cutweave/timeline";
import { beforeAll, describe, expect, it } from "vitest";
import { exportSource } from "../export/exportController.ts";
import { selectSelectedClips } from "../inspector/clips.ts";
import { selectMediaUsage } from "../media/cards.ts";
import { buildScene } from "../preview/overlays/scene.ts";
import { documentHasContent } from "../session/sessionStore.ts";
import { FLICKS, sec } from "../testing/fixtures.ts";
import { docWork } from "./docIndex.ts";
import { selectorWork, selectTimelineModel } from "./selectors.ts";

// The placement these checks use is the renderer's own geometry, reached through wasm
// (issue #180), so the module must be loaded first.
beforeAll(async () => {
  await initMath(mathModuleBytes());
}, 900_000);

const METRICS: TrackMetrics = { sizes: { sm: 32, md: 48, lg: 72 }, pad: 4, laneRow: 24 };

/** Clips of the dragged clip's own track: fixed, whatever the rest of the project holds. */
const OWN = 4;
const UPDATES = 8;

const clip = (id: string, start: number) => ({
  kind: "clip",
  id,
  name: null,
  start,
  duration: sec(1),
  enabled: true,
  linked_group: null,
  attached_to: null,
  markers: {},
  media: "med_a",
  source_in: 0,
  audio: { gain: 0, pan: 0 },
  visual: {
    transform: {
      position: { x: 0, y: 0 },
      scale: { x: 1, y: 1 },
      rotation: 0,
      anchor: { x: 0, y: 0 },
    },
    opacity: 1,
  },
  custom: {},
});

const track = (id: string, items: object[], magnetic = false) => ({
  id,
  kind: "video",
  name: id.toUpperCase(),
  items: Object.fromEntries(items.map((i) => [(i as { id: string }).id, i])),
  muted: false,
  hidden: false,
  locked: false,
  solo: false,
  magnetic,
  height: null,
  gain: 0,
  custom: {},
});

/** A project whose magnetic main track holds `bulk` clips, beside a plain track of `OWN`. */
function projectOf(bulk: number): Project {
  const main = track(
    "trk_main",
    Array.from({ length: bulk }, (_, i) => clip(`itm_m${i}`, sec(i))),
    true,
  );
  const own = track(
    "trk_own",
    Array.from({ length: OWN }, (_, i) => clip(`itm_o${i}`, sec(10 * i))),
  );
  return {
    meta: { name: "Work", schema_version: 3, created: null, app_version: null },
    settings: { default_format: {} },
    media: {
      med_a: {
        id: "med_a",
        kind: "video",
        path_abs: "C:\\media\\a.mp4",
        path_rel: null,
        content_hash: null,
        sequence: null,
        probe: {
          streams: [{ index: 0, kind: "video", codec: "stub", width: 1920, height: 1080 }],
          duration: sec(10),
          fps: { num: 30, den: 1 },
          vfr: false,
          rotation: 0,
          color: {},
          audio: { rate: 48000, channels: 2 },
          stub: true,
        },
        custom: {},
      },
    },
    sequences: {
      seq_1: {
        id: "seq_1",
        name: "Main",
        format: {
          width: 1920,
          height: 1080,
          frame_rate: { num: 30, den: 1 },
          sample_rate: 48000,
          color_space: "rec709",
          background: { r: 0, g: 0, b: 0, a: 1 },
        },
        track_order: ["trk_own", "trk_main"],
        markers: {},
        in_out: null,
        tracks: { trk_own: own, trk_main: main },
        custom: {},
      },
    },
    transcripts: {},
    compositions: {},
    custom: {},
  } as unknown as Project;
}

interface Work {
  derived: number;
  indexed: number;
  walked: number;
  tracks: number;
}

/** What `UPDATES` drag updates of one clip cost on a project whose main track holds `bulk`. */
function workPerUpdate(bulk: number): Work {
  let project = projectOf(bulk);
  const id = "itm_o1";
  const selection = [{ kind: "item", id }] as unknown as readonly SelectionRef[];
  let layout = new TimelineLayout(selectTimelineModel(project, "seq_1" as never), METRICS);
  let at = sec(10);
  const update = (): void => {
    const to = at + FLICKS / 60;
    const ops = [
      {
        op: "replace",
        path: `/sequences/seq_1/tracks/trk_own/items/${id}/start`,
        old: at,
        value: to,
      },
    ] as unknown as PatchOp[];
    at = to;
    project = applyPatch(project as unknown as Json, ops) as unknown as Project;
    // Everything the editor derives from the document while a drag update arrives.
    const model = selectTimelineModel(project, "seq_1" as never);
    layout = new TimelineLayout(model, METRICS, [], layout);
    selectMediaUsage(project);
    selectSelectedClips(project, selection);
    buildScene(project, selection, at + 1);
    exportSource(project);
    documentHasContent(project);
  };
  // The first update after the project is opened derives everything; the drag is what follows.
  update();
  const before = {
    derived: selectorWork.items,
    indexed: layoutWork.items,
    walked: docWork.items,
    tracks: layoutWork.tracks,
  };
  for (let i = 0; i < UPDATES; i++) update();
  expect(layout.items.length).toBe(bulk + OWN);
  expect(layout.itemIndexById.get(id)).toBe(1);
  return {
    derived: (selectorWork.items - before.derived) / UPDATES,
    indexed: (layoutWork.items - before.indexed) / UPDATES,
    walked: (docWork.items - before.walked) / UPDATES,
    tracks: (layoutWork.tracks - before.tracks) / UPDATES,
  };
}

describe("what one drag update costs the editor", () => {
  it("does not grow when the project grows", () => {
    const small = workPerUpdate(100);
    const large = workPerUpdate(5000);
    expect(large).toEqual(small);
    // And it is the dragged clip's own track, not the project: one item derived again, that
    // track's items indexed again, and nothing else walked.
    expect(small.derived).toBe(1);
    expect(small.indexed).toBe(OWN);
    expect(small.walked).toBe(OWN);
    expect(small.tracks).toBe(2);
  });
});
