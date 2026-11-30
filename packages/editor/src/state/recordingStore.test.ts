// SPDX-License-Identifier: GPL-3.0-or-later
// WP-2E.04: what the toolbar reads from the `audio.recording` events.

import type { AudioRecording } from "@cutweave/protocol";
import { FLICKS_PER_SECOND } from "@cutweave/timeline";
import { describe, expect, it } from "vitest";
import {
  countdown,
  levelPercent,
  METER_FLOOR_DB,
  takeClock,
} from "../timeline/recordingDisplay.ts";
import { createRecordingStore } from "./recordingStore.ts";

function event(over: Partial<AudioRecording> = {}): AudioRecording {
  return {
    state: "recording",
    level: [null, null],
    at: 0,
    duration: 0,
    device: "Built-in Microphone",
    ...over,
  } as AudioRecording;
}

describe("recordingStore", () => {
  it("keeps the take that is running and forgets the one that stopped", () => {
    const store = createRecordingStore();
    expect(store.getState().live).toBe(null);
    store.getState().apply(event({ state: "count_in" }));
    expect(store.getState().live?.state).toBe("count_in");
    store.getState().apply(event({ duration: FLICKS_PER_SECOND }));
    expect(store.getState().live?.duration).toBe(FLICKS_PER_SECOND);
    // A device that went away is still a take: its file is kept and a stop places it.
    store.getState().apply(event({ state: "interrupted" }));
    expect(store.getState().live?.state).toBe("interrupted");
    store.getState().apply(event({ state: "stopped" }));
    expect(store.getState().live).toBe(null);
  });

  it("clears the take and follows the button's busy flag", () => {
    const store = createRecordingStore();
    store.getState().apply(event());
    store.getState().setBusy(true);
    expect(store.getState().busy).toBe(true);
    store.getState().clear();
    expect(store.getState().live).toBe(null);
    store.getState().setBusy(false);
    expect(store.getState().busy).toBe(false);
  });

  it("counts the count-in down to 1 and then shows nothing", () => {
    expect(countdown(null)).toBe(null);
    expect(countdown(event())).toBe(null);
    const counting = (left: number) => countdown(event({ state: "count_in", count_in_left: left }));
    expect(counting(3 * FLICKS_PER_SECOND)).toBe(3);
    expect(counting(2.4 * FLICKS_PER_SECOND)).toBe(3);
    expect(counting(2 * FLICKS_PER_SECOND)).toBe(2);
    expect(counting(FLICKS_PER_SECOND / 2)).toBe(1);
    expect(counting(0)).toBe(null);
    // A count-in with nothing left to wait is over.
    expect(countdown(event({ state: "count_in" }))).toBe(null);
  });

  it("reads the louder channel on a decibel scale, and silence as empty", () => {
    expect(levelPercent(null)).toBe(0);
    expect(levelPercent(event({ level: [null, null] }))).toBe(0);
    expect(levelPercent(event({ level: [0, null] }))).toBe(100);
    expect(levelPercent(event({ level: [-100, -3] }))).toBe(95);
    expect(levelPercent(event({ level: [METER_FLOOR_DB / 2, null] }))).toBe(50);
    expect(levelPercent(event({ level: [METER_FLOOR_DB, null] }))).toBe(0);
    // Below the floor and above full scale stay inside the bar.
    expect(levelPercent(event({ level: [-120, -90] }))).toBe(0);
    expect(levelPercent(event({ level: [6, null] }))).toBe(100);
  });

  it("shows how long the take is as minutes and seconds", () => {
    expect(takeClock(null)).toBe("0:00");
    expect(takeClock(event({ duration: 0 }))).toBe("0:00");
    expect(takeClock(event({ duration: 9.9 * FLICKS_PER_SECOND }))).toBe("0:09");
    expect(takeClock(event({ duration: 61 * FLICKS_PER_SECOND }))).toBe("1:01");
    expect(takeClock(event({ duration: 605 * FLICKS_PER_SECOND }))).toBe("10:05");
  });
});
