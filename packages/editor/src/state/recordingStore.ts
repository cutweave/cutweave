// SPDX-License-Identifier: GPL-3.0-or-later
// The voiceover being recorded (WP-2E.04): the newest `audio.recording` event, which the engine
// sends about thirty times a second while a take runs. The timeline toolbar's record button, its
// 3-2-1 countdown and its level meter read nothing else.
//
// How the toolbar turns these events into a countdown, a meter and a clock is next to the
// button itself (`timeline/recordingDisplay.ts`): this module stays free of the timeline
// package, because every panel that only needs to know whether a take runs -- the transport
// bar, which a take locks (issue #296) -- imports it.
//
// A take belongs to the engine, not to this store: `audio.record_start` opens the device and
// `audio.record_stop` places the take. The store only remembers what the last event said, and
// forgets it when the take ends (`state: "stopped"`), so a take someone else stopped leaves the
// button idle. A take also ends with its engine: the runtime forgets it when the project closes
// and when a restarted engine answers the handshake, since the one that died never says
// "stopped" (issue #419; `runtime.test.ts`).
import type { AudioRecording, TrackId } from "@cutweave/protocol";
import { useStore } from "zustand";
import { createStore } from "zustand/vanilla";

export interface RecordingState {
  /** The take that is running, as the engine last described it; `null` when none is.  */
  live: AudioRecording | null;
  /** An `audio.record_start` or `audio.record_stop` is in flight (the button waits for it). */
  busy: boolean;
  /**
   * The audio track the next take records onto, armed with the mixer strip's R button; `null`:
   * the engine's choice (the first unlocked audio track). Session only, like the rest.
   */
  armed: TrackId | null;
}

export interface RecordingActions {
  /** An `audio.recording` event. The take that says it stopped is forgotten. */
  apply(event: AudioRecording): void;
  /** Forgets the take (a stop that answered, the project closed, the engine restarted). */
  clear(): void;
  /** A start or stop is in flight. */
  setBusy(busy: boolean): void;
  /** Arms `track` for the next take, or disarms with `null`. One track at a time. */
  arm(track: TrackId | null): void;
}

export type RecordingStore = RecordingState & RecordingActions;

export function createRecordingStore() {
  return createStore<RecordingStore>()((set) => ({
    live: null,
    busy: false,
    armed: null,
    apply: (event) => set({ live: event.state === "stopped" ? null : event }),
    clear: () => set({ live: null }),
    setBusy: (busy) => set({ busy }),
    arm: (armed) => set({ armed }),
  }));
}

export const recordingStore = createRecordingStore();

export function useRecordingStore<T>(selector: (state: RecordingStore) => T): T {
  return useStore(recordingStore, selector);
}
