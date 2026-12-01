// SPDX-License-Identifier: GPL-3.0-or-later
// Connects the meter bus to an engine connection: `playback.meters` frames go to the bus, and the
// bus falls silent when playback stops (the engine sends nothing while paused, so the last frame
// would otherwise hang there). Called once per connection by the runtime, with its undo.
import type { RpcClient } from "@cutweave/protocol";
import type { playbackStore } from "../state/playbackStore.ts";
import { type MeterBus, meterBus } from "./meters.ts";

export function connectMeters(
  rpc: RpcClient,
  playback: typeof playbackStore,
  bus: MeterBus = meterBus,
): () => void {
  // `on`, not `onUntyped`: the event is in the generated `EventMap` (#363), so the name is
  // checked and the payload arrives typed.
  const offEvent = rpc.on("playback.meters", (payload) => bus.publish(payload));
  let playing = playback.getState().playing;
  const offPlayback = playback.subscribe((state) => {
    if (playing && !state.playing) bus.reset();
    playing = state.playing;
  });
  return () => {
    offEvent();
    offPlayback();
    bus.reset();
  };
}
