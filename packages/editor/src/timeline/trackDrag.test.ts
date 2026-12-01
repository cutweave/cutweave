// SPDX-License-Identifier: GPL-3.0-or-later
import type { RpcClient } from "@cutweave/protocol";
import type { TimelinePointerEvent, TrackKind } from "@cutweave/timeline";
import { afterEach, describe, expect, it, vi } from "vitest";
import { slotFor, TrackDrag, trackDropStore } from "./trackDrag.ts";

// V2 V1 A1 A2, each lane 40 px tall from y = 28 (the ruler).
const TRACKS: { id: string; kind: TrackKind }[] = [
  { id: "v2", kind: "media" },
  { id: "v1", kind: "media" },
  { id: "a1", kind: "audio" },
  { id: "a2", kind: "audio" },
];
const KINDS = TRACKS.map((t) => t.kind);
const MIDS = TRACKS.map((_, i) => 28 + i * 40 + 20);
const laneOf = (id: string) => {
  const i = TRACKS.findIndex((t) => t.id === id);
  return i < 0 ? null : { x: 0, y: 28 + i * 40, w: 100, h: 40 };
};

describe("slotFor", () => {
  it("picks the lane boundary nearest the pointer", () => {
    // A2 (3) pulled up to the middle of A1 (2): above A1 is the nearest boundary.
    expect(slotFor(3, MIDS[2] ?? 0, MIDS, KINDS)).toEqual({ index: 2, gap: 2 });
  });
  it("pins the video track's drop at the edge of the video group", () => {
    // V2 (0) dragged far down into the audio tracks: below V1, the last video track.
    expect(slotFor(0, 500, MIDS, KINDS)).toEqual({ index: 1, gap: 2 });
    // V1 (1) dragged far up: above V2.
    expect(slotFor(1, -50, MIDS, KINDS)).toEqual({ index: 0, gap: 0 });
  });
  it("pins the audio track's drop at the edge of the audio group", () => {
    expect(slotFor(2, 0, MIDS, KINDS)).toEqual({ index: 2, gap: 2 });
    expect(slotFor(2, 500, MIDS, KINDS)).toEqual({ index: 3, gap: 4 });
  });
});

function down(y: number, trackId: string, zone = "header"): TimelinePointerEvent {
  return ev("down", y, trackId, zone);
}
function ev(type: string, y: number, trackId: string | null, zone = "header") {
  return {
    type,
    x: 20,
    y,
    button: 0,
    shiftKey: false,
    altKey: false,
    ctrlKey: false,
    metaKey: false,
    hit: { zone, trackId },
  } as unknown as TimelinePointerEvent;
}

function drag(busy = false) {
  const call = vi.fn(async () => ({}));
  const d = new TrackDrag({
    rpc: () => ({ call }) as unknown as RpcClient,
    tracks: () => TRACKS,
    lane: laneOf,
    refused: vi.fn(),
    busy: () => busy,
  });
  return { d, call };
}

describe("TrackDrag", () => {
  afterEach(() => trackDropStore.setState(null, true));

  it("a click on a header is not a drag", () => {
    const { d, call } = drag();
    expect(d.handle(down(60, "v1"))).toBe(false);
    expect(d.handle(ev("move", 62, "v1"))).toBe(false);
    expect(d.handle(ev("up", 62, "v1"))).toBe(false);
    expect(call).not.toHaveBeenCalled();
    expect(trackDropStore.getState()).toBeNull();
  });

  it("a press that does not start on a header is not this drag's", () => {
    const { d } = drag();
    expect(d.handle(down(60, "v1", "header-toggle"))).toBe(false);
    expect(d.handle(ev("move", 200, "v1"))).toBe(false);
    expect(d.dragging).toBe(false);
  });

  it("drops with one track.reorder and shows the line while dragging", async () => {
    const { d, call } = drag();
    d.handle(down(140, "a1")); // A1 is index 2: y 108..148 is its lane
    // The middle of A2 and below: after A2.
    expect(d.handle(ev("move", 175, "a1"))).toBe(true);
    expect(trackDropStore.getState()).toEqual({ trackId: "a1", y: 188 });
    expect(d.handle(ev("up", 175, "a1"))).toBe(true);
    await d.settled();
    expect(call).toHaveBeenCalledTimes(1);
    expect(call).toHaveBeenCalledWith("track.reorder", { track: "a1", index: 3 });
    expect(trackDropStore.getState()).toBeNull();
  });

  it("clamps at the group edge and still drops there", async () => {
    const { d, call } = drag();
    d.handle(down(48, "v2"));
    d.handle(ev("move", 400, "v2"));
    expect(trackDropStore.getState()).toEqual({ trackId: "v2", y: 108 });
    d.handle(ev("up", 400, "v2"));
    await d.settled();
    expect(call).toHaveBeenCalledWith("track.reorder", { track: "v2", index: 1 });
  });

  it("Esc drops nothing", async () => {
    const { d, call } = drag();
    d.handle(down(48, "v2"));
    d.handle(ev("move", 100, "v2"));
    expect(d.cancel()).toBe(true);
    expect(trackDropStore.getState()).toBeNull();
    d.handle(ev("up", 100, "v2"));
    await d.settled();
    expect(call).not.toHaveBeenCalled();
  });

  it("dropped where it started sends nothing", async () => {
    const { d, call } = drag();
    d.handle(down(48, "v2"));
    d.handle(ev("move", 80, "v2"));
    d.handle(ev("up", 50, "v2"));
    await d.settled();
    expect(call).not.toHaveBeenCalled();
  });

  it("does not start while another gesture is under way", () => {
    const { d } = drag(true);
    expect(d.handle(down(48, "v2"))).toBe(false);
    expect(d.handle(ev("move", 300, "v2"))).toBe(false);
  });
});
