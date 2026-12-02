// SPDX-License-Identifier: GPL-3.0-or-later
// Issue #380, ADR-0060: which voiceover takes a crash left behind the editor offers, when, and
// what Import sends. The notice itself is `shell/TakesNotice.test.ts`.
import type { OrphanedTake, Project } from "@cutweave/protocol";
import {
  FakeEngine,
  flushPromises,
  ManualTimers,
} from "@cutweave/protocol/test-support/fake-socket";
import { FLICKS_PER_SECOND } from "@cutweave/timeline";
import { describe, expect, it, vi } from "vitest";
import { createEngineStore } from "../engine/engineStore.ts";
import { startEngineRuntime } from "../engine/runtime.ts";
import { createDocStore } from "../state/docStore.ts";
import { createJobStore } from "../state/jobStore.ts";
import { createPlaybackStore } from "../state/playbackStore.ts";
import { createToastStore } from "../state/toastStore.ts";
import { createViewStore } from "../state/viewStore.ts";
import { createTakesStore, importTakes, takesSeconds } from "./takes.ts";

const FILM = "/work/Film/Film.cutweave";

/** Take `n` as the engine lists it: `seconds` long, or unreadable (`null`). */
function take(n: number, seconds: number | null = 2): OrphanedTake {
  const name = `med_${String(n).padStart(32, "0")}.wav`;
  return {
    path: `/work/Film/generated/recordings/${name}`,
    path_rel: `generated/recordings/${name}`,
    duration: seconds === null ? null : seconds * FLICKS_PER_SECOND,
    size: 44 + 4 * 48_000 * (seconds ?? 1),
  } as OrphanedTake;
}

const status = (path: string | null, takes?: OrphanedTake[]) => ({
  path,
  ...(takes === undefined ? {} : { orphaned_takes: takes }),
});

describe("takes store", () => {
  it("offers the takes a status lists, and nothing when it lists none", () => {
    const store = createTakesStore();
    expect(store.getState().offered).toEqual([]);
    store.getState().applyStatus(status(FILM));
    expect(store.getState()).toMatchObject({ project: FILM, offered: [] });
    store.getState().applyStatus(status(FILM, [take(1), take(2)]));
    expect(store.getState().offered).toEqual([take(1), take(2)]);
    // The engine lists them until they are imported: once imported, none.
    store.getState().applyStatus(status(FILM, []));
    expect(store.getState().offered).toEqual([]);
  });

  it("does not ask again about an answered take while the project stays open", () => {
    const store = createTakesStore();
    store.getState().applyStatus(status(FILM, [take(1)]));
    store.getState().answer();
    expect(store.getState().offered).toEqual([]);
    // A reconnect, or an engine that restarted and reopened the project: the same take.
    store.getState().applyStatus(status(FILM, [take(1)]));
    expect(store.getState().offered).toEqual([]);
    // A take found since (another crash) is offered, the answered one still is not.
    store.getState().applyStatus(status(FILM, [take(1), take(2)]));
    expect(store.getState().offered).toEqual([take(2)]);
  });

  it("asks again once the project is opened again, or another one is", () => {
    const store = createTakesStore();
    store.getState().applyStatus(status(FILM, [take(1)]));
    store.getState().answer();
    // Another project: its own takes.
    store.getState().applyStatus(status("/work/Other/Other.cutweave", [take(3)]));
    expect(store.getState().offered).toEqual([take(3)]);
    // Closed and opened again: "Not now" asks again the next time the project opens.
    store.getState().clear();
    expect(store.getState()).toMatchObject({ project: null, offered: [] });
    store.getState().applyStatus(status(FILM, [take(1)]));
    expect(store.getState().offered).toEqual([take(1)]);
  });

  it("adds up how long the takes are, leaving out the ones that cannot be read", () => {
    expect(takesSeconds([take(1, 72)])).toBe(72);
    expect(takesSeconds([take(1, 72), take(2, 1.4), take(3, null)])).toBe(73);
    expect(takesSeconds([take(3, null)])).toBe(null);
    expect(takesSeconds([])).toBe(null);
  });
});

describe("importTakes", () => {
  it("sends every take to the media import in one call, answering them first", async () => {
    const store = createTakesStore();
    store.getState().applyStatus(status(FILM, [take(1), take(2)]));
    const call = vi.fn(async () => ({
      media: [
        { path: take(1).path, media_id: "med_1", kind: "audio", duplicate: false },
        { path: take(2).path, media_id: "med_2", kind: "audio", duplicate: false },
      ],
      media_ids: ["med_1", "med_2"],
      failed: [],
      job_ids: [],
      skipped: { unsupported: 0, unreadable: 0, too_deep: 0 },
      folders: 0,
    }));
    const engine = createEngineStore();
    engine.setState({ rpc: { call, on: () => () => {} } as never });
    const toasts = createToastStore();
    const done = importTakes(
      { engine, toasts, t: (key) => key },
      store.getState().offered,
      store,
    );
    expect(store.getState().offered).toEqual([]);
    const summary = await done;
    expect(call).toHaveBeenCalledTimes(1);
    expect(call).toHaveBeenCalledWith("media.import", { paths: [take(1).path, take(2).path] });
    expect(summary).toMatchObject({ added: 2, duplicates: 0, failed: [] });
    // The import's own notice says what happened, as for any import.
    expect(toasts.getState().notices.map((n) => n.title)).toEqual(["mediaBin.import.doneTitle"]);
  });
});

describe("takes from the engine", () => {
  it("follow the status of every handshake, project.opened and project.closed", async () => {
    const engine = new FakeEngine();
    const timers = new ManualTimers();
    engine.hello = {
      ...engine.hello,
      project: { state: "open", path: FILM, name: "Film", rev: 0, orphaned_takes: [take(1)] },
    };
    engine.handler = (_socket, m) => {
      switch (m.method) {
        case "project.snapshot":
          return {
            rev: 0,
            committed_rev: 0,
            project: {
              meta: { name: "Film" },
              settings: {},
              media: {},
              sequences: {},
              custom: {},
            } as unknown as Project,
          };
        case "view.get":
          return {
            playhead: 0,
            zoom: 90,
            scroll: { x: 0, y: 0 },
            selection: [],
            panel_layout: null,
            preview_quality: "full",
            master_gain: null,
            active_sequence: null,
          };
        case "job.list":
          return { jobs: [], active: 0 };
        default:
          return {};
      }
    };
    const takes = createTakesStore();
    const runtime = startEngineRuntime(
      {
        getConnection: () =>
          Promise.resolve({ port: 5000, wsUrl: "ws://127.0.0.1:5000/rpc", token: "tok" }),
      },
      {
        doc: createDocStore(),
        view: createViewStore(),
        playback: createPlaybackStore(),
        jobs: createJobStore(),
        engine: createEngineStore(),
        takes,
      },
      { connection: { createSocket: engine.factory, timers }, view: { timers }, onError: () => {} },
    );
    await runtime.connection.whenReady();
    await flushPromises(50);
    // The engine's status at the handshake: an engine that opened the project at start.
    expect(takes.getState().offered).toEqual([take(1)]);
    engine.last.emit("project.closed", { path: FILM });
    expect(takes.getState().offered).toEqual([]);
    const other = "/work/Other/Other.cutweave";
    engine.last.emit("project.opened", {
      state: "open",
      path: other,
      name: "Other",
      rev: 0,
      saved_rev: 0,
      dirty: false,
      read_only: null,
      recovery: null,
      orphaned_takes: [take(2)],
    });
    expect(takes.getState()).toMatchObject({ project: other, offered: [take(2)] });
    await runtime.stop();
  });
});
