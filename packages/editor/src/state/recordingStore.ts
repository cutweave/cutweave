// SPDX-License-Identifier: GPL-3.0-or-later
// The voiceover being recorded (WP-2E.04): the newest `audio.recording` event, which the engine
// sends about thirty times a second while a take runs. The timeline toolbar's record button, its
// 3-2-1 countdown and its level meter read nothing else.
//
// A take belongs to the engine, not to this store: `audio.record_start` opens the device and
// `audio.record_stop` places the take. The store only remembers what the last event said, and
// forgets it when the take ends (`state: "stopped"`), so a reconnect or a take someone else
// stopped leaves the button idle.
import type { AudioRecording } from "@cutweave/protocol";
import { FLICKS_PER_SECOND } from "@cutweave/timeline";
import { useStore } from "zustand";
import { createStore } from "zustand/vanilla";

/** Input level at or below this reads as empty on the meter. */
export const METER_FLOOR_DB = -60;

export interface RecordingState {
  /** The take that is running, as the engine last described it; `null` when none is.  */
  live: AudioRecording | null;
  /** An `audio.record_start` or `audio.record_stop` is in flight (the button waits for it). */
  busy: boolean;
}

export interface RecordingActions {
  /** An `audio.recording` event. The take that says it stopped is forgotten. */
  apply(event: AudioRecording): void;
  /** Forgets the take (a stop that answered, a disconnect). */
  clear(): void;
  /** A start or stop is in flight. */
  setBusy(busy: boolean): void;
}

export type RecordingStore = RecordingState & RecordingActions;

export function createRecordingStore() {
  return createStore<RecordingStore>()((set) => ({
    live: null,
    busy: false,
    apply: (event) => set({ live: event.state === "stopped" ? null : event }),
    clear: () => set({ live: null }),
    setBusy: (busy) => set({ busy }),
  }));
}

export const recordingStore = createRecordingStore();

export function useRecordingStore<T>(selector: (state: RecordingStore) => T): T {
  return useStore(recordingStore, selector);
}

/**
 * The number the countdown shows (3, 2, 1), or `null` once the count-in is over: the whole
 * seconds still to wait, so a count-in of 3 s shows 3 until a second has passed.
 */
export function countdown(live: AudioRecording | null): number | null {
  if (live === null || live.state !== "count_in") return null;
  const left = live.count_in_left ?? 0;
  if (left <= 0) return null;
  return Math.max(1, Math.ceil(left / FLICKS_PER_SECOND));
}

/**
 * Where the meter stands, 0 to 100: the louder channel on a decibel scale from
 * [`METER_FLOOR_DB`] to full scale. Silence (`null`) is 0, and anything above full scale is 100.
 */
export function levelPercent(live: AudioRecording | null): number {
  if (live === null) return 0;
  const peak = live.level.reduce<number | null>(
    (loudest, db) => (db === null ? loudest : Math.max(loudest ?? db, db)),
    null,
  );
  if (peak === null) return 0;
  const fraction = (peak - METER_FLOOR_DB) / -METER_FLOOR_DB;
  return Math.round(Math.min(1, Math.max(0, fraction)) * 100);
}

/** How much audio is in the take, in whole seconds. */
export function takeSeconds(live: AudioRecording | null): number {
  if (live === null) return 0;
  return Math.floor(live.duration / FLICKS_PER_SECOND);
}

/**
 * How long the take is, as the toolbar shows it: `m:ss`, counting up. Not a timecode — the take
 * has no frame grid of its own, and what the person watches here is how long they have been
 * speaking.
 */
export function takeClock(live: AudioRecording | null): string {
  const total = takeSeconds(live);
  const seconds = total % 60;
  return `${Math.floor(total / 60)}:${String(seconds).padStart(2, "0")}`;
}
