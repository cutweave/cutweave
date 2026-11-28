// SPDX-License-Identifier: GPL-3.0-or-later
// Issue #264 item 3: what one drag update costs the editor on the P-5K benchmark project
// (5,000 items on 10 tracks). Counts the work of each step of the per-update path — the patch,
// the timeline model and the renderer's spatial layout — and logs how long it took, so the cost
// that scales with the project is visible without the app. Skips when the project has not been
// generated (`cargo xtask gen-bench-project`; `testdata/bench-projects/` is not committed).
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import {
  applyPatch,
  type Item,
  type Json,
  type PatchOp,
  type Project,
  type SequenceId,
} from "@cutweave/protocol";
import { layoutWork, TimelineLayout, type TrackMetrics } from "@cutweave/timeline";
import { describe, expect, it } from "vitest";
import { docWork } from "./docIndex.ts";
import { selectorWork, selectTimelineModel } from "./selectors.ts";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..", "..", "..", "..");
const FOLDER = join(ROOT, "testdata", "bench-projects", "P-5K");
const DOCUMENT = existsSync(FOLDER)
  ? readdirSync(FOLDER).find((name) => name.endsWith(".cutweave") && name !== ".cutweave")
  : undefined;

const METRICS: TrackMetrics = { sizes: { sm: 32, md: 48, lg: 72 }, pad: 4, laneRow: 24 };

const UPDATES = 40;

describe("one drag update on the P-5K benchmark project", () => {
  it.skipIf(DOCUMENT === undefined)(
    "costs work that does not scale with the project",
    () => {
      const base = JSON.parse(readFileSync(join(FOLDER, DOCUMENT as string), "utf8")) as Project;
      const sequence = Object.keys(base.sequences)[0] as SequenceId;
      const seq = base.sequences[sequence];
      if (seq === undefined) throw new Error("no sequence");
      // A clip on a video track that is not the magnetic main track: a drag along it moves one
      // item and nothing else (the `ui_drag` probe of the UI suite).
      const trackId = seq.track_order.find((id) => {
        const t = seq.tracks[id];
        return t !== undefined && t.kind === "video" && !t.magnetic;
      });
      if (trackId === undefined) throw new Error("no plain video track");
      const track = seq.tracks[trackId];
      if (track === undefined) throw new Error("no track");
      const item = Object.values(track.items)[0] as Item;

      let project = base;
      let model = selectTimelineModel(project, sequence);
      expect(model.items.length).toBe(5000);
      let layout = new TimelineLayout(model, METRICS);

      // The engine's patch for a drag update: the moved clip's `start`.
      let at = item.start;
      const update = (start: number): void => {
        const ops = [
          {
            op: "replace",
            path: `/sequences/${sequence}/tracks/${trackId}/items/${item.id}/start`,
            old: at,
            value: start,
          },
        ] as unknown as PatchOp[];
        at = start;
        project = applyPatch(project as unknown as Json, ops) as unknown as Project;
        model = selectTimelineModel(project, sequence);
        layout = new TimelineLayout(model, METRICS, [], layout);
      };
      // Warm: the first update after a resync derives everything.
      update(item.start + 1000);

      const items0 = selectorWork.items;
      const indexed0 = layoutWork.items;
      const walked0 = docWork.items;
      const t0 = performance.now();
      for (let i = 0; i < UPDATES; i++) update(item.start + 1000 * (i + 2));
      const ms = (performance.now() - t0) / UPDATES;
      const derived = (selectorWork.items - items0) / UPDATES;
      const indexed = (layoutWork.items - indexed0) / UPDATES;
      const walked = (docWork.items - walked0) / UPDATES;
      console.info(
        `P-5K drag update: ${ms.toFixed(2)} ms, ${derived} items derived, ` +
          `${indexed} items indexed, ${walked} items walked`,
      );

      // One item is derived again, and the renderer's index is rebuilt for the one track that
      // changed, not for all 5,000 items.
      expect(derived).toBe(1);
      expect(indexed).toBeLessThan(model.items.length / 2);
      expect(layout.itemIndexById.get(item.id)).toBeGreaterThanOrEqual(0);
    },
    120_000,
  );
});
