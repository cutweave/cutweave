// SPDX-License-Identifier: GPL-3.0-or-later
// What the timeline toolbar shows of the take being recorded (WP-2E.04): the 3-2-1 countdown,
// where the input meter stands and how long the take is. The numbers come from the
// `audio.recording` events in `state/recordingStore.ts`, which stays free of the timeline
// package so that panels needing only "is a take running" do not pull it in.
import type { AudioRecording } from "@cutweave/protocol";
import { FLICKS_PER_SECOND } from "@cutweave/timeline";

/** Input level at or below this reads as empty on the meter. */
export const METER_FLOOR_DB = -60;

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
