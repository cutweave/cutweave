// SPDX-License-Identifier: GPL-3.0-or-later
// WP-2E.04: what the record button asks the engine for. Starting a take sends
// `audio.record_start` for the shown sequence at the playhead with the count-in, then takes the
// playhead back by that count-in and plays, so the timeline is at the clip's position when the
// count-in ends — which is what the engine assumes when it skips the count-in and the latency at
// the front of the take. That rewind goes first, because a take locks the transport (issue #296).
// Stopping sends `audio.record_stop`.
import {
  MockTransport,
  type Project,
  RpcClient,
  RpcError,
  type TrackId,
} from "@cutweave/protocol";
import { FLICKS_PER_SECOND } from "@cutweave/timeline";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { createEngineStore } from "../engine/engineStore.ts";
import { i18n } from "../i18n/index.ts";
import { createDocStore } from "../state/docStore.ts";
import { createRecordingStore } from "../state/recordingStore.ts";
import { createToastStore } from "../state/toastStore.ts";
import { createViewStore } from "../state/viewStore.ts";
import { translator } from "./errors.ts";
import { TimelineHost } from "./host.ts";

const PROJECT = {
  meta: { name: "P" },
  settings: {},
  media: {},
  sequences: {
    seq_1: {
      id: "seq_1",
      name: "Main",
      format: { width: 1920, height: 1080, frame_rate: { num: 30, den: 1 } },
      track_order: ["trk_a"],
      markers: {},
      in_out: null,
      tracks: {
        trk_a: {
          id: "trk_a",
          kind: "audio",
          name: "A1",
          items: {},
          muted: false,
          hidden: false,
          locked: false,
          solo: false,
          magnetic: false,
          height: null,
          gain: 0,
          custom: {},
        },
      },
      custom: {},
    },
  },
  custom: {},
} as unknown as Project;

const AT = 5 * FLICKS_PER_SECOND;
const COUNT_IN = 3 * FLICKS_PER_SECOND;

function setup(started: Record<string, unknown> = { at: AT, count_in: COUNT_IN }) {
  const transport = new MockTransport()
    .handle("audio.record_start", () => started)
    .handle("audio.record_stop", () => ({ recorded: true }));
  const doc = createDocStore();
  doc.getState().resync({ rev: 1, committed_rev: 1, project: PROJECT });
  const engine = createEngineStore();
  engine.setState({ rpc: new RpcClient(transport), connection: "ready" });
  const view = createViewStore();
  view.getState().setPlayhead(AT);
  const recording = createRecordingStore();
  const seek = vi.fn();
  const play = vi.fn();
  const host = new TimelineHost({
    doc,
    view,
    engine,
    toasts: createToastStore(),
    t: translator(i18n.t.bind(i18n)),
    recording,
    seek,
    play,
  });
  return { host, transport, recording, seek, play, doc, view };
}

const sent = (t: MockTransport, method: string) =>
  t.requests.filter((r) => r.method === method).map((r) => r.params);

let current: ReturnType<typeof setup>;
beforeEach(() => {
  current = setup();
});

describe("recording a voiceover from the toolbar", () => {
  it("records the shown sequence at the playhead, with the count-in", async () => {
    const { host, transport } = current;
    host.startVoiceover(3);
    await host.settled();
    expect(sent(transport, "audio.record_start")).toEqual([
      { sequence: "seq_1", at: AT, count_in: "3s" },
    ]);
  });

  it("records onto the track the mixer armed, and leaves the choice to the engine otherwise", async () => {
    const { host, transport, recording } = current;
    recording.getState().arm("trk_a" as TrackId);
    host.startVoiceover();
    await host.settled();
    expect(sent(transport, "audio.record_start")).toEqual([
      { sequence: "seq_1", at: AT, track: "trk_a" },
    ]);
    // A track that is gone (or not audio) is not sent: the engine picks.
    const other = setup();
    other.recording.getState().arm("trk_gone" as TrackId);
    other.host.startVoiceover();
    await other.host.settled();
    expect(sent(other.transport, "audio.record_start")).toEqual([{ sequence: "seq_1", at: AT }]);
  });

  it("takes the playhead back by the count-in and plays, so the take lines up", async () => {
    const { host, seek, play } = current;
    host.startVoiceover(3);
    // The rewind is sent before the take starts: a take locks the transport (issue #296), so a
    // seek afterwards would be refused.
    expect(seek).toHaveBeenCalledWith(AT - COUNT_IN);
    await host.settled();
    expect(play).toHaveBeenCalledTimes(1);
    // The lead-in never goes before the start of the sequence.
    const near = setup();
    near.view.getState().setPlayhead(FLICKS_PER_SECOND);
    near.host.startVoiceover(3);
    await near.host.settled();
    expect(near.seek).toHaveBeenCalledWith(0);
  });

  it("puts the playhead back when the take never starts", async () => {
    const { host, transport, seek, play } = setup();
    transport.handle("audio.record_start", () => {
      throw new RpcError("permission_denied", "the microphone is not allowed");
    });
    host.startVoiceover(3);
    await host.settled();
    expect(seek.mock.calls).toEqual([[AT - COUNT_IN], [AT]]);
    expect(play).not.toHaveBeenCalled();
  });

  it("plays without seeking when there is no count-in", async () => {
    const { host, seek, play } = setup();
    host.startVoiceover();
    await host.settled();
    expect(seek).not.toHaveBeenCalled();
    expect(play).toHaveBeenCalledTimes(1);
  });

  it("holds the button while the start is in flight and refuses a second take", async () => {
    const { host, recording, transport } = current;
    host.startVoiceover(3);
    expect(recording.getState().busy).toBe(true);
    await host.settled();
    expect(recording.getState().busy).toBe(false);
    // The engine's events are what says a take runs; with one running the button sends nothing.
    recording.setState({
      live: {
        state: "recording",
        level: [null, null],
        at: AT,
        duration: 0,
        device: "mic",
      } as never,
    });
    host.startVoiceover(3);
    await host.settled();
    expect(sent(transport, "audio.record_start")).toHaveLength(1);
  });

  it("stops the take, and a cancel says so", async () => {
    const { host, transport, recording } = current;
    host.stopVoiceover();
    await host.settled();
    host.stopVoiceover(true);
    await host.settled();
    expect(sent(transport, "audio.record_stop")).toEqual([{ cancel: false }, { cancel: true }]);
    expect(recording.getState().live).toBe(null);
    expect(recording.getState().busy).toBe(false);
  });

  it("a refused start lets go of the button and says what happened", async () => {
    const transport = new MockTransport().handle("audio.record_start", () => {
      throw { code: "permission_denied", message: "the microphone is not allowed" };
    });
    const doc = createDocStore();
    doc.getState().resync({ rev: 1, committed_rev: 1, project: PROJECT });
    const engine = createEngineStore();
    engine.setState({ rpc: new RpcClient(transport), connection: "ready" });
    const toasts = createToastStore();
    const recording = createRecordingStore();
    const play = vi.fn();
    const host = new TimelineHost({
      doc,
      view: createViewStore(),
      engine,
      toasts,
      t: translator(i18n.t.bind(i18n)),
      recording,
      play,
    });
    host.startVoiceover(3);
    await host.settled();
    expect(recording.getState().busy).toBe(false);
    expect(play).not.toHaveBeenCalled();
    expect(toasts.getState().notices[0]?.title).toBe("Voiceover not recorded");
  });

  it("sends nothing while no sequence is shown", async () => {
    const transport = new MockTransport().handle("audio.record_start", () => ({}));
    const doc = createDocStore();
    doc.getState().resync({
      rev: 1,
      committed_rev: 1,
      project: { ...PROJECT, sequences: {} } as unknown as Project,
    });
    const engine = createEngineStore();
    engine.setState({ rpc: new RpcClient(transport), connection: "ready" });
    const recording = createRecordingStore();
    const host = new TimelineHost({
      doc,
      view: createViewStore(),
      engine,
      toasts: createToastStore(),
      t: translator(i18n.t.bind(i18n)),
      recording,
    });
    host.startVoiceover(3);
    await host.settled();
    expect(sent(transport, "audio.record_start")).toHaveLength(0);
    expect(recording.getState().busy).toBe(false);
  });
});
