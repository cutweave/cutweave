// SPDX-License-Identifier: GPL-3.0-or-later
import {
  type MediaId,
  MockTransport,
  RpcClient,
  RpcError,
  type SequenceId,
  type UiState,
} from "@cutweave/protocol";
import { describe, expect, it } from "vitest";
import { createViewStore, initialViewState, panelLayoutFrom, panelLayoutOf } from "./viewStore.ts";
import {
  ACTIVE_SEQUENCE_RETRIES,
  appliedView,
  diffView,
  isWrongProject,
  VIEW_SYNC_DEBOUNCE_MS,
  ViewSync,
} from "./viewSync.ts";

class FakeTimers {
  #tasks = new Map<number, { at: number; run: () => void }>();
  #now = 0;
  #next = 1;
  setTimeout(run: () => void, ms: number): unknown {
    const id = this.#next++;
    this.#tasks.set(id, { at: this.#now + ms, run });
    return id;
  }
  clearTimeout(handle: unknown): void {
    this.#tasks.delete(handle as number);
  }
  get pending(): number {
    return this.#tasks.size;
  }
  advance(ms: number): void {
    this.#now += ms;
    for (const [id, t] of [...this.#tasks]) {
      if (t.at <= this.#now) {
        this.#tasks.delete(id);
        t.run();
      }
    }
  }
}

const engineView = (over: Partial<UiState> = {}): UiState => ({
  playhead: 0,
  zoom: null,
  scroll: { x: 0, y: 0 },
  selection: [],
  panel_layout: null,
  preview_quality: "full",
  master_gain: null,
  active_sequence: null,
  source_marks: {},
  ...over,
});

const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

function setup(initial: UiState = engineView()) {
  const transport = new MockTransport()
    .handle("view.get", () => initial)
    .handle("view.set", () => initial);
  const store = createViewStore();
  const timers = new FakeTimers();
  const errors: unknown[] = [];
  const sync = new ViewSync({
    store,
    rpc: new RpcClient(transport),
    timers,
    onError: (e) => errors.push(e),
  });
  const sets = () => transport.requests.filter((r) => r.method === "view.set");
  return { transport, store, timers, sync, sets, errors };
}

describe("ViewSync", () => {
  it("restores the engine's view from view.get without sending it back", async () => {
    const { store, sync, timers, sets } = setup(
      engineView({
        playhead: 705_600_000,
        zoom: 240,
        scroll: { x: 5, y: 7 },
        selection: [{ kind: "item", id: "itm_1" as never }],
        preview_quality: "half",
      }),
    );
    await sync.restore(null);
    const s = store.getState();
    expect(s.playhead).toBe(705_600_000);
    expect(s.zoom).toBe(240);
    expect(s.scroll).toEqual({ x: 5, y: 7 });
    expect(s.selection).toEqual([{ kind: "item", id: "itm_1" }]);
    // The project's preview quality is not restored: it is a preference now (WP-2H.10).
    expect("previewQuality" in s).toBe(false);
    timers.advance(10_000);
    await settle();
    expect(sets()).toHaveLength(0);
  });

  // ADR-0050: the leading edge. The first change of a burst goes without waiting for anything,
  // and the rest of the burst follows when the interval ends, as the newest state rather than a
  // step on the way to it (sending only the first state is what broke F61's paste step when a
  // leading edge was tried before).
  it("sends a change at once and the newest state when the interval ends", async () => {
    const { store, sync, timers, sets } = setup();
    await sync.restore(null);
    store.getState().setPlayhead(100);
    await settle();
    expect(sets()).toHaveLength(1);
    expect(sets()[0]?.params).toEqual({ patch: { playhead: 100 }, on_missing: "drop" });

    store.getState().setPlayhead(200);
    store.getState().setPlayhead(300);
    timers.advance(VIEW_SYNC_DEBOUNCE_MS - 1);
    await settle();
    expect(sets()).toHaveLength(1); // still inside the interval the first send opened
    timers.advance(1);
    await settle();
    expect(sets()).toHaveLength(2);
    expect(sets()[1]?.params).toEqual({ patch: { playhead: 300 }, on_missing: "drop" });
    // The burst is over: nothing more goes and nothing is left waiting.
    timers.advance(5_000);
    await settle();
    expect(sets()).toHaveLength(2);
    expect(sync.waiting).toBe(false);
  });

  // What the leading edge costs on the wire. A gesture that changes the view every 16 ms for two
  // seconds (the pace of F61's hand-paced drag) sends one patch at once and then at most one per
  // interval — five, not a hundred and twenty-five — and the engine ends up with where the
  // gesture ended, not with a step on the way there.
  it("a two-second gesture at 60 Hz costs the first patch plus one per interval", async () => {
    const { store, sync, timers, sets } = setup();
    await sync.restore(null);
    for (let ms = 0; ms < 2_000; ms += 16) {
      store.getState().setPlayhead(ms * 1_000);
      await settle();
      timers.advance(16);
      await settle();
    }
    // Four: one at once and one per interval the gesture lasted, so two a second.
    expect(sets()).toHaveLength(4);
    expect(sets().length).toBeLessThanOrEqual(1 + 2_000 / VIEW_SYNC_DEBOUNCE_MS);
    // The gesture ends, and the last state goes with the interval.
    timers.advance(VIEW_SYNC_DEBOUNCE_MS);
    await settle();
    expect(sets()).toHaveLength(5);
    expect(sets().at(-1)?.params).toEqual({
      patch: { playhead: 1_984_000 },
      on_missing: "drop",
    });
  });

  it("mirrors zoom, scroll, selection and the panel layout", async () => {
    const { store, sync, timers, sets } = setup();
    await sync.restore(null);
    const s = store.getState();
    s.setZoom(120);
    s.setScroll(3, 4);
    s.setSelection([{ kind: "track", id: "trk_1" as never }]);
    s.switchWorkspace("long-form");
    await settle();
    // The zoom went at once; the rest of the same burst follows with the interval.
    timers.advance(VIEW_SYNC_DEBOUNCE_MS);
    await settle();
    const patch: Record<string, unknown> = Object.assign(
      {},
      ...sets().map((r) => (r.params as { patch: Record<string, unknown> }).patch),
    );
    expect(patch).toMatchObject({
      zoom: 120,
      scroll: { x: 3, y: 4 },
      selection: [{ kind: "track", id: "trk_1" }],
    });
    expect("preview_quality" in patch).toBe(false);
    expect(panelLayoutFrom(patch.panel_layout)).toMatchObject({
      workspaceId: "long-form",
      aspect: "16:9",
    });
    // Nothing else changed since: no further call.
    const calls = sets().length;
    timers.advance(5_000);
    await settle();
    expect(sets()).toHaveLength(calls);
  });

  it("does not send view changes made by tool changes", async () => {
    const { store, sync, timers, sets } = setup();
    await sync.restore(null);
    store.getState().setToolMode("razor");
    expect(timers.pending).toBe(0);
    await settle();
    expect(sets()).toHaveLength(0);
  });

  it("adopts view.changed from another client without echoing it", async () => {
    const { transport, store, sync, timers, sets } = setup();
    await sync.restore(null);
    // The wire shape of the event: `{view_rev, state}` (`ViewChanged`), not a bare state.
    transport.emit("view.changed", {
      view_rev: 3,
      state: engineView({ playhead: 42, selection: [{ kind: "item", id: "itm_1" as never }] }),
    });
    const s = store.getState();
    expect(s.playhead).toBe(42);
    expect(s.selection).toEqual([{ kind: "item", id: "itm_1" }]);
    timers.advance(5_000);
    await settle();
    expect(sets()).toHaveLength(0);
  });

  it("sends its own change again after another client's, so the engine learns of it", async () => {
    const { transport, store, sync, timers, sets } = setup();
    await sync.restore(null);
    transport.emit("view.changed", { view_rev: 1, state: engineView({ playhead: 42 }) });
    // The person drags the playhead back where it was: the engine holds 42 and must be told.
    store.getState().setPlayhead(0);
    timers.advance(VIEW_SYNC_DEBOUNCE_MS);
    await settle();
    expect(sets()).toHaveLength(1);
    expect(sets()[0]?.params).toEqual({ patch: { playhead: 0 }, on_missing: "drop" });
  });

  it("keeps a change of its own the engine does not have yet, and takes the rest of the event", async () => {
    let release = (): void => {};
    const transport = new MockTransport()
      .handle("view.get", () => engineView())
      // The send is held open, so the person's playhead is on its way but not yet at the engine
      // when the event arrives — which is where the leading edge leaves it (issue #276).
      .handle("view.set", async () => {
        await new Promise<void>((resolve) => {
          release = resolve;
        });
        return engineView();
      });
    const store = createViewStore();
    const sync = new ViewSync({ store, rpc: new RpcClient(transport), timers: new FakeTimers() });
    const sets = () => transport.requests.filter((r) => r.method === "view.set");
    await sync.restore(null);
    // The engine's state was made before that drag, so its playhead is older than the editor's;
    // only the selection is news.
    store.getState().setPlayhead(99);
    transport.emit("view.changed", {
      view_rev: 4,
      state: engineView({ playhead: 0, selection: [{ kind: "item", id: "itm_9" as never }] }),
    });
    expect(store.getState().playhead).toBe(99);
    expect(store.getState().selection).toEqual([{ kind: "item", id: "itm_9" }]);
    release();
    await settle();
    expect(sets()).toHaveLength(1);
    expect(sets()[0]?.params).toEqual({ patch: { playhead: 99 }, on_missing: "drop" });
    expect(store.getState().playhead).toBe(99);
  });

  it("a view.changed without a state changes nothing, and what is pending still goes", async () => {
    const { transport, store, sync, timers, sets } = setup();
    await sync.restore(null);
    store.getState().setPlayhead(99);
    // A malformed or unknown event must not be taken for the engine's state: were it adopted,
    // the pending playhead would be recorded as sent and never leave the editor (issue #276).
    transport.emit("view.changed", { view_rev: 7 });
    expect(store.getState().playhead).toBe(99);
    timers.advance(VIEW_SYNC_DEBOUNCE_MS);
    await settle();
    expect(sets()).toHaveLength(1);
    expect(sets()[0]?.params).toEqual({ patch: { playhead: 99 }, on_missing: "drop" });
  });

  it("keeps the difference when view.set fails and retries it with the next change", async () => {
    const { transport, store, sync, timers, sets, errors } = setup();
    await sync.restore(null);
    let fail = true;
    transport.handle("view.set", () => {
      if (fail) throw new Error("engine busy");
      return engineView();
    });
    store.getState().setPlayhead(10);
    timers.advance(VIEW_SYNC_DEBOUNCE_MS);
    await settle();
    expect(errors).toHaveLength(1);
    fail = false;
    store.getState().setZoom(50);
    timers.advance(VIEW_SYNC_DEBOUNCE_MS);
    await settle();
    expect(sets()).toHaveLength(2);
    expect(sets()[1]?.params).toEqual({ patch: { playhead: 10, zoom: 50 }, on_missing: "drop" });
  });

  it("stop() flushes a pending change and stops watching", async () => {
    const { store, sync, timers, sets } = setup();
    await sync.restore(null);
    store.getState().setPlayhead(7);
    await sync.stop();
    expect(sets()).toHaveLength(1);
    store.getState().setPlayhead(8);
    // Nothing is left to fire: the send interval is closed with the watch.
    expect(timers.pending).toBe(0);
  });

  it("restoring an engine panel layout rebuilds the dock", async () => {
    const layout = panelLayoutOf({ workspaceId: "long-form", aspect: "1:1", layouts: {} });
    const { store, sync } = setup(engineView({ panel_layout: layout }));
    const before = store.getState().layoutRevision;
    await sync.restore(null);
    expect(store.getState().workspaceId).toBe("long-form");
    expect(store.getState().aspect).toBe("1:1");
    expect(store.getState().layoutRevision).toBe(before + 1);
  });
});

describe("diffView and panel layout", () => {
  it("sends everything the first time and nothing when unchanged", () => {
    const s = createViewStore().getState();
    const now = {
      playhead: s.playhead,
      zoom: s.zoom,
      scroll: s.scroll,
      selection: s.selection,
      sourceMarks: s.sourceMarks,
      activeSequence: s.activeSequence,
      panel: {
        workspaceId: s.workspaceId,
        aspect: s.aspect,
        layouts: s.layouts,
        sequenceTabs: s.sequenceTabs,
        compoundTrail: s.compoundTrail,
      },
    };
    expect(Object.keys(diffView(null, now) ?? {}).sort()).toEqual([
      "panel_layout",
      "playhead",
      "scroll",
      "selection",
    ]);
    expect(diffView(now, { ...now })).toBeNull();
  });

  it("the sequence shown is restored, and a new choice goes to the engine at once (WP-2B.03)", async () => {
    const a = "seq_a" as SequenceId;
    const b = "seq_b" as SequenceId;
    const { store, sync, sets, transport } = setup(engineView({ active_sequence: a }));
    await sync.restore(null);
    expect(store.getState().activeSequence).toBe(a);
    expect(sets()).toHaveLength(0);
    // The engine takes the choice, and says so in its answer: nothing is left to send again.
    transport.handle("view.set", () => engineView({ active_sequence: b }));
    store.getState().setActiveSequence(b);
    await settle();
    // No waiting out an interval: the engine plays what the timeline shows.
    expect(sync.waiting).toBe(false);
    expect(sets().at(-1)?.params).toEqual({ patch: { active_sequence: b }, on_missing: "drop" });
    // The same choice again sends nothing.
    store.getState().setActiveSequence(b);
    await settle();
    expect(sets()).toHaveLength(1);
  });

  it("a choice of sequence the engine refuses is sent again by itself, a few times only", async () => {
    const b = "seq_b" as SequenceId;
    let refusals = 2;
    const transport = new MockTransport()
      .handle("view.get", () => engineView())
      .handle("view.set", () => {
        // The engine's view has not seen the new sequence yet.
        if (refusals-- > 0) throw new RpcError("not_found", "sequence seq_b does not exist");
        return engineView({ active_sequence: b });
      });
    const store = createViewStore();
    const timers = new FakeTimers();
    const errors: unknown[] = [];
    const sync = new ViewSync({
      store,
      rpc: new RpcClient(transport),
      timers,
      onError: (e) => errors.push(e),
    });
    const sets = () => transport.requests.filter((r) => r.method === "view.set");
    await sync.restore(null);
    store.getState().setActiveSequence(b);
    await settle();
    expect(sets()).toHaveLength(1);
    // Refused: it waits out the send interval and goes again, with nothing else changing.
    for (let i = 0; i < 2; i++) {
      expect(sync.waiting).toBe(true);
      timers.advance(VIEW_SYNC_DEBOUNCE_MS);
      await settle();
    }
    expect(sets()).toHaveLength(3);
    expect(sets().at(-1)?.params).toEqual({ patch: { active_sequence: b }, on_missing: "drop" });
    expect(errors).toHaveLength(2);
    // Accepted: nothing is left to send.
    expect(sync.waiting).toBe(false);

    // A sequence the engine never accepts is given up after ACTIVE_SEQUENCE_RETRIES.
    refusals = 100;
    store.getState().setActiveSequence("seq_gone" as SequenceId);
    await settle();
    for (let i = 0; i < ACTIVE_SEQUENCE_RETRIES + 2; i++) {
      timers.advance(VIEW_SYNC_DEBOUNCE_MS);
      await settle();
    }
    expect(sets()).toHaveLength(3 + 1 + ACTIVE_SEQUENCE_RETRIES);
    expect(sync.waiting).toBe(true); // the sequence is given up on, not forgotten
  });

  // Issue #268: the editor asks the engine to drop a reference it cannot find rather than refuse
  // the patch, and reads from the answer what was actually applied.
  it("a reference the engine dropped is sent again with the next change", async () => {
    const gone = { kind: "item", id: "itm_gone" } as const;
    const transport = new MockTransport()
      .handle("view.get", () => engineView())
      // The clip is gone, so the engine keeps the playhead and drops the selection.
      .handle("view.set", () => engineView({ playhead: 10, selection: [] }));
    const store = createViewStore();
    const timers = new FakeTimers();
    const sync = new ViewSync({ store, rpc: new RpcClient(transport), timers });
    const sets = () => transport.requests.filter((r) => r.method === "view.set");
    await sync.restore(null);
    store.getState().setSelection([gone as never]);
    store.getState().setPlayhead(10);
    await settle();
    // The selection went at once (the leading edge); the playhead waits out that send's interval.
    expect(sets()[0]?.params).toEqual({ patch: { selection: [gone] }, on_missing: "drop" });
    timers.advance(VIEW_SYNC_DEBOUNCE_MS);
    await settle();
    // The engine dropped the selection, so it rides along with the playhead instead of being
    // taken for applied.
    expect(sets()[1]?.params).toEqual({
      patch: { playhead: 10, selection: [gone] },
      on_missing: "drop",
    });
    // The playhead landed and is not sent again; the selection did not, so it goes once more.
    store.getState().setZoom(50);
    timers.advance(VIEW_SYNC_DEBOUNCE_MS);
    await settle();
    expect(sets()).toHaveLength(3);
    expect(sets()[2]?.params).toEqual({
      patch: { zoom: 50, selection: [gone] },
      on_missing: "drop",
    });
  });

  it("a sequence the engine drops is sent again by itself, a few times only (WP-2B.03)", async () => {
    const b = "seq_b" as SequenceId;
    const held = { takes: false };
    const transport = new MockTransport()
      .handle("view.get", () => engineView())
      // Under `drop` the call succeeds: the answer says the sequence was left as it was.
      .handle("view.set", () => engineView({ active_sequence: held.takes ? b : null }));
    const store = createViewStore();
    const timers = new FakeTimers();
    const errors: unknown[] = [];
    const sync = new ViewSync({
      store,
      rpc: new RpcClient(transport),
      timers,
      onError: (e) => errors.push(e),
    });
    const sets = () => transport.requests.filter((r) => r.method === "view.set");
    await sync.restore(null);
    store.getState().setActiveSequence(b);
    await settle();
    expect(sets()).toHaveLength(1);
    // Dropped, not refused: nothing failed, and it still goes again on its own.
    expect(errors).toHaveLength(0);
    for (let i = 0; i < 2; i++) {
      expect(sync.waiting).toBe(true);
      timers.advance(VIEW_SYNC_DEBOUNCE_MS);
      await settle();
    }
    expect(sets()).toHaveLength(3);
    expect(sets().at(-1)?.params).toEqual({ patch: { active_sequence: b }, on_missing: "drop" });
    // A sequence the engine never takes is given up after ACTIVE_SEQUENCE_RETRIES.
    for (let i = 0; i < 3; i++) {
      timers.advance(VIEW_SYNC_DEBOUNCE_MS);
      await settle();
    }
    expect(sets()).toHaveLength(1 + ACTIVE_SEQUENCE_RETRIES);
    // The engine's view has caught up: the next change carries the choice again, the answer
    // says it was taken, and nothing is left waiting.
    held.takes = true;
    store.getState().setPlayhead(7);
    await settle();
    expect(sets().at(-1)?.params).toEqual({
      patch: { playhead: 7, active_sequence: b },
      on_missing: "drop",
    });
    expect(sync.waiting).toBe(false);
  });

  it("appliedView takes only the fields the engine may drop from its answer", () => {
    const sent = {
      playhead: 10,
      zoom: 50,
      scroll: { x: 1, y: 2 },
      selection: [],
      sourceMarks: {},
      activeSequence: null,
      panel: {
        workspaceId: "short-form" as const,
        aspect: "16:9" as const,
        layouts: {},
        sequenceTabs: { order: [], closed: [] },
        compoundTrail: [],
      },
    };
    const answer = engineView({
      playhead: 0,
      zoom: 100,
      scroll: { x: 9, y: 9 },
      selection: [{ kind: "item", id: "itm_1" as never }],
      active_sequence: "seq_a" as SequenceId,
      panel_layout: panelLayoutOf({ workspaceId: "long-form", aspect: "1:1", layouts: {} }),
    });
    // Nothing of a field the patch did not carry, and nothing of a value field: a value is
    // applied whole or the whole patch is refused.
    expect(appliedView(sent, { playhead: 10, zoom: 50 }, answer)).toEqual(sent);
    expect(
      appliedView(sent, { selection: [], active_sequence: "seq_b" as SequenceId }, answer),
    ).toMatchObject({
      playhead: 10,
      selection: [{ kind: "item", id: "itm_1" }],
      activeSequence: "seq_a",
      panel: sent.panel,
    });
  });

  it("the sequence tabs ride the panel layout and come back with it", async () => {
    const a = "seq_a" as SequenceId;
    const b = "seq_b" as SequenceId;
    const { store, sync, sets, timers } = setup();
    await sync.restore(null);
    store.getState().setSequenceTabs({ order: [b, a], closed: [a] });
    timers.advance(VIEW_SYNC_DEBOUNCE_MS);
    await settle();
    const last = sets().at(-1)?.params as { patch: { panel_layout: unknown } } | undefined;
    const sent = last?.patch.panel_layout;
    expect((sent as { sequenceTabs: unknown }).sequenceTabs).toEqual({
      order: [b, a],
      closed: [a],
    });
    // Another launch reads the same blob.
    const next = setup(engineView({ panel_layout: sent as UiState["panel_layout"] }));
    await next.sync.restore(null);
    expect(next.store.getState().sequenceTabs).toEqual({ order: [b, a], closed: [a] });
    // A blob from before there were tabs: every sequence has one.
    expect(panelLayoutFrom({ ...(sent as object), sequenceTabs: undefined })?.sequenceTabs).toEqual(
      {
        order: [],
        closed: [],
      },
    );
  });

  it("source marks go to the engine at once, per asset, and a cleared asset as {}", async () => {
    const a = "m_a" as MediaId;
    const b = "m_b" as MediaId;
    const { store, sync, sets, timers } = setup(
      engineView({ source_marks: { [b]: { in: 10, out: null } } as UiState["source_marks"] }),
    );
    await sync.restore(null);
    expect(store.getState().sourceMarks).toEqual({ [b]: { in: 10, out: null } });
    const before = sets().length;
    store.getState().setSourceMarks(a, { in: 100, out: 400 });
    await settle();
    // At once: no interval had to pass for the mark to be on its way. (`waiting` stays true
    // here, and rightly: this engine answers every `view.set` with the view it started with,
    // so as far as the editor can tell the mark has not been taken yet.)
    expect(sets()).toHaveLength(before + 1);
    expect(sets().at(-1)?.params).toEqual({
      patch: { source_marks: { [a]: { in: 100, out: 400 } } },
      on_missing: "drop",
    });
    store.getState().setSourceMarks(b, null);
    store.getState().setSourceMarks(a, { in: null, out: 400 });
    await settle();
    // The second change came while the first was on its way: it follows with the interval.
    timers.advance(VIEW_SYNC_DEBOUNCE_MS);
    await settle();
    const sent = sets()
      .slice(1)
      .map((r) => (r.params as { patch: { source_marks: unknown } }).patch.source_marks);
    expect(Object.assign({}, ...sent)).toEqual({ [b]: {}, [a]: { out: 400 } });
    expect(store.getState().sourceMarks).toEqual({ [a]: { in: null, out: 400 } });
  });

  it("another project opened: the old marks are dropped, never sent, and its own are read", async () => {
    const a = "m_a" as MediaId;
    const b = "m_b" as MediaId;
    let held: UiState = engineView({
      source_marks: { [a]: { in: 1, out: 9 } } as UiState["source_marks"],
    });
    const transport = new MockTransport()
      .handle("view.get", () => held)
      .handle("view.set", () => held);
    const store = createViewStore();
    const timers = new FakeTimers();
    const sync = new ViewSync({ store, rpc: new RpcClient(transport), timers });
    await sync.restore(null);
    expect(store.getState().sourceMarks).toEqual({ [a]: { in: 1, out: 9 } });
    held = engineView({ source_marks: { [b]: { in: 2, out: null } } as UiState["source_marks"] });
    transport.emit("project.opened", { name: "Other" });
    // At once: nothing of the project before is left to send.
    expect(store.getState().sourceMarks).toEqual({});
    await settle();
    expect(store.getState().sourceMarks).toEqual({ [b]: { in: 2, out: null } });
    timers.advance(5_000);
    await settle();
    expect(transport.requests.filter((r) => r.method === "view.set")).toHaveLength(0);
    transport.emit("project.closed", {});
    expect(store.getState().sourceMarks).toEqual({});
  });

  // Issue #233: a project opened (or closed) in the running app shows its own view, as a
  // launch on it does, and nothing of the project before.
  const viewA = () =>
    engineView({
      playhead: 1_411_200_000,
      zoom: 240,
      scroll: { x: 50, y: 6 },
      selection: [{ kind: "item", id: "itm_a" as never }],
      master_gain: 0.5,
      panel_layout: panelLayoutOf({ workspaceId: "long-form", aspect: "16:9", layouts: {} }),
    });
  const viewB = () =>
    engineView({
      playhead: 2_822_400_000,
      zoom: 64,
      scroll: { x: 9, y: 1 },
      selection: [{ kind: "item", id: "itm_b" as never }],
      master_gain: 2,
      panel_layout: panelLayoutOf({ workspaceId: "short-form", aspect: "1:1", layouts: {} }),
    });

  function setupTwo(first: UiState) {
    const held = { view: first, gets: 0 };
    const transport = new MockTransport()
      .handle("view.get", () => {
        held.gets += 1;
        return held.view;
      })
      .handle("view.set", () => held.view);
    const store = createViewStore();
    const timers = new FakeTimers();
    const sync = new ViewSync({ store, rpc: new RpcClient(transport), timers });
    const sets = () => transport.requests.filter((r) => r.method === "view.set");
    return { held, transport, store, timers, sync, sets };
  }

  it("another project opened: its playhead, zoom, scroll, selection, gain and layout are read", async () => {
    const { held, transport, store, timers, sync, sets } = setupTwo(viewA());
    await sync.restore(null);
    expect(store.getState().zoom).toBe(240);
    held.view = viewB();
    transport.emit("project.opened", { name: "B" });
    await settle();
    const s = store.getState();
    expect(s.playhead).toBe(2_822_400_000);
    expect(s.zoom).toBe(64);
    expect(s.scroll).toEqual({ x: 9, y: 1 });
    expect(s.selection).toEqual([{ kind: "item", id: "itm_b" }]);
    expect(s.masterGain).toBe(2);
    expect(s.workspaceId).toBe("short-form");
    expect(s.aspect).toBe("1:1");
    // What was read is the engine's own: none of it goes back.
    timers.advance(5_000);
    await settle();
    expect(sets()).toHaveLength(0);
    // And back: the first project's view again.
    held.view = viewA();
    transport.emit("project.opened", { name: "A" });
    await settle();
    expect(store.getState().playhead).toBe(1_411_200_000);
    expect(store.getState().zoom).toBe(240);
    expect(store.getState().workspaceId).toBe("long-form");
    timers.advance(5_000);
    await settle();
    expect(sets()).toHaveLength(0);
  });

  it("another project opened: at once nothing of the one before is left", async () => {
    const { held, transport, store, sync } = setupTwo(viewA());
    await sync.restore(null);
    store.getState().setKeyframeLanes(["itm_a"]);
    store.getState().setMuted(true);
    held.view = viewB();
    transport.emit("project.opened", { name: "B" });
    // Before `view.get` answers: the view of a project nothing is known about yet.
    const s = store.getState();
    expect(s.playhead).toBe(0);
    expect(s.zoom).toBeNull();
    expect(s.scroll).toEqual({ x: 0, y: 0 });
    expect(s.selection).toEqual([]);
    expect(s.keyframeLanes).toEqual([]);
    expect(s.masterGain).toBe(1);
    expect(s.muted).toBe(false);
    // The panels stay where they are until the project's own layout is known.
    expect(s.workspaceId).toBe("long-form");
    await settle();
    expect(store.getState().keyframeLanes).toEqual([]);
    expect(store.getState().selection).toEqual([{ kind: "item", id: "itm_b" }]);
  });

  it("a change still waiting when another project opens is not sent to it", async () => {
    const { held, transport, store, timers, sync, sets } = setupTwo(viewA());
    await sync.restore(null);
    // The zoom goes at once (the leading edge); the selection, made in the same burst, waits.
    store.getState().setZoom(300);
    store.getState().setSelection([{ kind: "item", id: "itm_a2" as never }]);
    await settle();
    expect(sets()).toHaveLength(1);
    expect(sync.waiting).toBe(true);
    held.view = viewB();
    transport.emit("project.opened", { name: "B" });
    timers.advance(5_000);
    await settle();
    // Nothing more: what was waiting belonged to the project before and is dropped, not sent.
    expect(sets()).toHaveLength(1);
    expect(store.getState().zoom).toBe(64);
    // A change made in the opened project goes to it at once, and only that change.
    store.getState().setZoom(80);
    await settle();
    expect(sets().at(-1)?.params).toEqual({ patch: { zoom: 80 }, on_missing: "drop" });
    expect(sets()).toHaveLength(2);
  });

  // ----- ADR-0050: a patch names the project it is for (issue #253) ---------------------------

  const projectA = "/projects/A/A.cutweave";
  const projectB = "/projects/B/B.cutweave";

  /**
   * An engine that keeps a view per project and honours ADR-0050: a `view.set` naming a project
   * that is not the one open is refused whole (`conflict`, `wrong_project`) and changes nothing.
   * `hold` keeps the next sends on the wire, so a patch can be in flight across an open.
   */
  function projectEngine(openAt: string) {
    const views: Record<string, UiState> = { [projectA]: engineView(), [projectB]: engineView() };
    let open = openAt;
    let gate: Promise<void> | null = null;
    let release = (): void => {};
    const transport = new MockTransport()
      .handle("view.get", () => views[open] as UiState)
      .handle("view.set", async (params) => {
        const { patch, project } = params as { patch: Partial<UiState>; project?: string };
        if (gate !== null) await gate;
        if (project !== undefined && project !== open) {
          throw new RpcError("conflict", `this patch is for \`${project}\``, undefined, {
            reason: "wrong_project",
          });
        }
        views[open] = { ...(views[open] as UiState), ...patch };
        return views[open] as UiState;
      });
    return {
      transport,
      views,
      hold(): void {
        gate = new Promise<void>((resolve) => {
          release = () => resolve();
        });
      },
      letGo(): void {
        gate = null;
        release();
      },
      /** Another project opens, as an agent's `project.open` would have it. */
      opens(path: string): void {
        open = path;
        transport.emit("project.opened", { name: path, path });
      },
      /** The same, with the event lost: what a stale name in the editor would look like. */
      silentlyOpens(path: string): void {
        open = path;
      },
    };
  }

  function syncOn(engine: ReturnType<typeof projectEngine>, at: string) {
    const store = createViewStore();
    const timers = new FakeTimers();
    const errors: unknown[] = [];
    const sync = new ViewSync({
      store,
      rpc: new RpcClient(engine.transport),
      timers,
      onError: (e) => errors.push(e),
    });
    const sets = () => engine.transport.requests.filter((r) => r.method === "view.set");
    return { store, timers, errors, sync, sets, restore: () => sync.restore(at) };
  }

  // The bug: a view change made in the last half second before another project opened was lost,
  // because the editor dropped what was still waiting to be sent (issue #233's cure). With the
  // leading edge there is nothing waiting: the move is in the first project's view at the
  // engine — which is what its `ui-state.json` is written from — before the open can be asked
  // for at all.
  it("a playhead move 50 ms before another project opens stays in the first project's view", async () => {
    const engine = projectEngine(projectA);
    const { store, timers, errors, restore } = syncOn(engine, projectA);
    await restore();
    store.getState().setPlayhead(705_600_000);
    await settle();
    // No timer has run, and the engine already has it.
    expect(engine.views[projectA]?.playhead).toBe(705_600_000);

    timers.advance(50);
    engine.opens(projectB);
    await settle();
    timers.advance(5_000);
    await settle();
    // The first project kept the move, and none of it reached the project just opened.
    expect(engine.views[projectA]?.playhead).toBe(705_600_000);
    expect(engine.views[projectB]?.playhead).toBe(0);
    expect(errors).toEqual([]);
  });

  it("names the project in every patch, and the new one after an open", async () => {
    const media = "med_1" as MediaId;
    const engine = projectEngine(projectA);
    const { store, timers, sets, restore } = syncOn(engine, projectA);
    await restore();
    store.getState().setPlayhead(10); // at once
    await settle();
    store.getState().setZoom(120); // waits out the interval
    timers.advance(VIEW_SYNC_DEBOUNCE_MS);
    await settle();
    store.getState().setSourceMarks(media, { in: 1, out: 2 }); // the at-once path
    await settle();
    engine.opens(projectB);
    await settle();
    store.getState().setPlayhead(20);
    await settle();

    const named = sets().map((r) => (r.params as { project?: string }).project);
    expect(named).toHaveLength(4);
    // Every patch says which project it is for: the engine's guarantee is worth exactly this
    // editor's honesty about it (ADR-0050), so nothing may go out unnamed.
    expect(named.filter((p) => p === undefined)).toEqual([]);
    expect(named.slice(0, 3)).toEqual([projectA, projectA, projectA]);
    expect(named.at(-1)).toBe(projectB);
  });

  it("a patch in flight when another project opens is refused, and that is not an error", async () => {
    const engine = projectEngine(projectA);
    const { store, errors, restore } = syncOn(engine, projectA);
    await restore();
    engine.hold();
    store.getState().setPlayhead(42); // on its way, not arrived
    await settle();
    engine.opens(projectB); // the agent's open overtakes it
    await settle();
    engine.letGo();
    await settle();
    // Refused whole: nothing of the project before is in the view of the one now open, and the
    // engine refusing a patch it was asked to refuse is not something to report.
    expect(engine.views[projectB]?.playhead).toBe(0);
    expect(errors).toEqual([]);
    // And the project now open takes its own changes.
    store.getState().setPlayhead(7);
    await settle();
    expect(engine.views[projectB]?.playhead).toBe(7);
  });

  it("reports a wrong-project refusal that no project change explains", async () => {
    const engine = projectEngine(projectA);
    const { store, errors, restore } = syncOn(engine, projectA);
    await restore();
    // The engine says this patch is for a project it does not have open, and no `project.opened`
    // or `project.closed` came: the name this editor is sending is wrong, every patch after it
    // will be refused too, and nobody would ever hear about it if this were swallowed.
    engine.silentlyOpens(projectB);
    store.getState().setPlayhead(42);
    await settle();
    expect(errors).toHaveLength(1);
    expect(isWrongProject(errors[0])).toBe(true);
  });

  it("tells the three refusals of view.set apart by code and reason, never by message", () => {
    const wrong = new RpcError("conflict", "this patch is for `/p/A/A.cutweave`", undefined, {
      reason: "wrong_project",
    });
    expect(isWrongProject(wrong)).toBe(true);
    // A bad value, and a reference the project does not have under `refuse` (ADR-0046).
    expect(isWrongProject(new RpcError("invalid", "zoom must be between", "/patch/zoom"))).toBe(
      false,
    );
    expect(isWrongProject(new RpcError("not_found", "item `itm_1` not found"))).toBe(false);
    // Another conflict is not this one.
    expect(
      isWrongProject(new RpcError("conflict", "stale", undefined, { reason: "stale_rev" })),
    ).toBe(false);
    expect(isWrongProject(new Error("the socket closed"))).toBe(false);
  });

  it("a project without a saved layout keeps the panels as they are, and sends nothing", async () => {
    const { held, transport, store, timers, sync, sets } = setupTwo(viewA());
    await sync.restore(null);
    held.view = engineView({ playhead: 5, zoom: 100 });
    transport.emit("project.opened", { name: "New" });
    await settle();
    expect(store.getState().workspaceId).toBe("long-form");
    expect(store.getState().aspect).toBe("16:9");
    expect(store.getState().playhead).toBe(5);
    timers.advance(5_000);
    await settle();
    expect(sets()).toHaveLength(0);
  });

  it("the project closed: the untitled document's view is read, as a launch without a project does", async () => {
    const { held, transport, store, timers, sync, sets } = setupTwo(viewA());
    await sync.restore(null);
    store.getState().setKeyframeLanes(["itm_a"]);
    const gets = held.gets;
    held.view = engineView({ zoom: 100 });
    transport.emit("project.closed", {});
    expect(store.getState().selection).toEqual([]);
    expect(store.getState().keyframeLanes).toEqual([]);
    expect(store.getState().playhead).toBe(0);
    await settle();
    expect(held.gets).toBe(gets + 1);
    expect(store.getState().zoom).toBe(100);
    expect(store.getState().playhead).toBe(0);
    timers.advance(5_000);
    await settle();
    expect(sets()).toHaveLength(0);
  });

  it("two opens in a row: only the view of the last one is taken", async () => {
    const answers: ((ui: UiState) => void)[] = [];
    let first = true;
    const transport = new MockTransport()
      .handle("view.get", () => {
        if (first) {
          first = false;
          return viewA();
        }
        return new Promise<UiState>((resolve) => answers.push(resolve));
      })
      .handle("view.set", () => viewA());
    const store = createViewStore();
    const sync = new ViewSync({ store, rpc: new RpcClient(transport), timers: new FakeTimers() });
    await sync.restore(null);
    // The second open comes while the first one's view is on its way.
    transport.emit("project.opened", { name: "B" });
    await settle();
    transport.emit("project.opened", { name: "C" });
    await settle();
    expect(answers).toHaveLength(2);
    answers[1]?.(engineView({ playhead: 33, zoom: 33 }));
    await settle();
    answers[0]?.(viewB());
    await settle();
    expect(store.getState().playhead).toBe(33);
    expect(store.getState().zoom).toBe(33);
  });

  // The view names clips of the opened project: it is read once that project's document is in
  // the mirror, as after a handshake. Read earlier, the timeline would check the selection
  // against the document of the project before and drop it (issue #233).
  it("another project opened: its view is read only once its document is in", async () => {
    const held = { view: viewA(), gets: 0 };
    const transport = new MockTransport()
      .handle("view.get", () => {
        held.gets += 1;
        return held.view;
      })
      .handle("view.set", () => held.view);
    const store = createViewStore();
    let documentIn: () => void = () => {};
    let asked = 0;
    const sync = new ViewSync({
      store,
      rpc: new RpcClient(transport),
      timers: new FakeTimers(),
      documentReady: () => {
        asked += 1;
        return new Promise<void>((resolve) => {
          documentIn = resolve;
        });
      },
    });
    await sync.restore(null);
    expect(asked).toBe(0); // a handshake has its document already
    const gets = held.gets;
    held.view = viewB();
    transport.emit("project.opened", { name: "B" });
    await settle();
    expect(asked).toBe(1);
    // The old view is gone at once; the new one waits for the document.
    expect(held.gets).toBe(gets);
    expect(store.getState().selection).toEqual([]);
    documentIn();
    await settle();
    expect(held.gets).toBe(gets + 1);
    expect(store.getState().selection).toEqual([{ kind: "item", id: "itm_b" }]);
    expect(store.getState().zoom).toBe(64);
  });

  it("reads the opened project's view all the same when its document could not be read", async () => {
    const held = { view: viewA() };
    const transport = new MockTransport()
      .handle("view.get", () => held.view)
      .handle("view.set", () => held.view);
    const store = createViewStore();
    const errors: unknown[] = [];
    const sync = new ViewSync({
      store,
      rpc: new RpcClient(transport),
      timers: new FakeTimers(),
      onError: (e) => errors.push(e),
      documentReady: () => Promise.reject(new Error("no snapshot")),
    });
    await sync.restore(null);
    held.view = viewB();
    transport.emit("project.opened", { name: "B" });
    await settle();
    expect(store.getState().zoom).toBe(64);
    expect(errors).toHaveLength(1);
  });

  it("leave() sends what is still waiting before the project is left", async () => {
    const { store, sync, sets } = setupTwo(viewA());
    await sync.restore(null);
    // The zoom goes at once; the scroll of the same burst is what `leave` has to carry.
    store.getState().setZoom(300);
    store.getState().setScroll(4, 5);
    expect(sync.waiting).toBe(true);
    await sync.leave();
    expect(sync.waiting).toBe(false);
    const patches = sets().map((r) => (r.params as { patch: Record<string, unknown> }).patch);
    expect(Object.assign({}, ...patches)).toMatchObject({ zoom: 300, scroll: { x: 4, y: 5 } });
    // Nothing waiting: nothing sent.
    const calls = sets().length;
    await sync.leave();
    expect(sets()).toHaveLength(calls);
  });

  // Issue #274: pressing `i` then `o` sends the in mark, and the out mark while that send is
  // still on its way. `flush` hands the second to the next debounce, half a second away, which
  // the save that follows beats; `settle` keeps sending until the engine has both.
  it("settle() sends a change made while a send was already on its way", async () => {
    const media = "med_1" as MediaId;
    const engine: Record<string, unknown> = {};
    let release = (): void => {};
    let held = false;
    const transport = new MockTransport()
      .handle("view.get", () => engineView())
      .handle("view.set", async (params) => {
        const { patch } = params as { patch: { source_marks?: Record<string, unknown> } };
        // The in mark's round trip is held open until the out mark is in the store too.
        if (patch.source_marks !== undefined && !held) {
          held = true;
          await new Promise<void>((resolve) => {
            release = resolve;
          });
        }
        Object.assign(engine, patch.source_marks ?? {});
        return engineView({ source_marks: engine as never });
      });
    const store = createViewStore();
    const timers = new FakeTimers();
    const sync = new ViewSync({ store, rpc: new RpcClient(transport), timers });
    await sync.restore(null);

    store.getState().setSourceMarks(media, { in: 10, out: null }); // `i`
    await settle();
    store.getState().setSourceMarks(media, { in: 10, out: 11 }); // `o`, that send still in flight
    await settle();
    expect(engine).toEqual({});

    const settled = sync.settle();
    release();
    await settled;
    expect(engine).toEqual({ [media]: { in: 10, out: 11 } });
  });

  it("settle() sends nothing when nothing is waiting", async () => {
    const { store, sync, sets } = setupTwo(viewA());
    await sync.restore(null);
    await sync.settle();
    expect(sets()).toHaveLength(0);
    // And it stops as soon as the mirror is quiet, however many rounds it is allowed.
    store.getState().setZoom(300);
    await sync.settle();
    await sync.settle();
    expect(sets()).toHaveLength(1);
  });

  it("panelLayoutFrom narrows the opaque engine value", () => {
    expect(panelLayoutFrom(null)).toBeNull();
    expect(panelLayoutFrom({})).toBeNull();
    expect(panelLayoutFrom({ v: 99, workspaceId: "long-form", aspect: "1:1" })).toBeNull();
    expect(panelLayoutFrom({ v: 1, workspaceId: "nope", aspect: "1:1" })).toBeNull();
    expect(panelLayoutFrom({ v: 1, workspaceId: "long-form", aspect: "1:1", layouts: 3 })).toEqual({
      workspaceId: "long-form",
      aspect: "1:1",
      layouts: {},
      customWorkspaces: [],
      sequenceTabs: { order: [], closed: [] },
      compoundTrail: [],
    });
  });

  it("the new engine-mirrored fields start at their defaults", () => {
    const s = createViewStore().getState();
    expect(s.playhead).toBe(initialViewState.playhead);
    expect(s.toolMode).toBe("select");
    expect(s.selection).toEqual([]);
  });
});
