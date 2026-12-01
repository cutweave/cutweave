// SPDX-License-Identifier: GPL-3.0-or-later
// What the Audio page reads from the engine while it is open (WP-2E.08): the outputs and inputs
// this computer has (`audio.list_devices`) and the output the sound is on now. Read-only and
// polled gently, so a device plugged in while the page is open turns up; the choices themselves
// are preferences, which the runtime sends to the engine (`audio.set_devices`).

import type { AudioListDevicesOutput } from "@cutweave/protocol";
import { useEffect } from "react";
import { useStore } from "zustand";
import { createStore } from "zustand/vanilla";
import { engineStore } from "../engine/engineStore.ts";

export const audioDevicesStore = createStore<{ readonly list: AudioListDevicesOutput | null }>()(
  () => ({ list: null }),
);

/** How often an open page asks again. */
const POLL_MS = 2000;

/** Reads the devices now. A failed read leaves what was shown. */
export async function refreshAudioDevices(): Promise<void> {
  const rpc = engineStore.getState().rpc;
  if (rpc === null) return;
  try {
    audioDevicesStore.setState({ list: await rpc.call("audio.list_devices", {}) });
  } catch {
    // An engine without audio, or one that is going away: the next poll finds it again.
  }
}

/** The devices the engine lists, kept fresh while the calling component is mounted. */
export function useAudioDevices(): AudioListDevicesOutput | null {
  const connection = useStore(engineStore, (s) => s.connection);
  useEffect(() => {
    if (connection !== "ready") return;
    void refreshAudioDevices();
    const id = window.setInterval(() => void refreshAudioDevices(), POLL_MS);
    return () => window.clearInterval(id);
  }, [connection]);
  return useStore(audioDevicesStore, (s) => s.list);
}

/** One choice of a device list: its id, what to show, and whether the system default is it. */
export interface DeviceChoice {
  readonly id: string;
  readonly name: string;
  readonly isDefault: boolean;
}

/**
 * The choices of a device row: the devices, and the one saved when it is not among them (an
 * unplugged headset stays chosen, and says so, rather than being replaced behind the person's
 * back). The system default is not in the list: it is the empty id.
 */
export function deviceChoices(
  devices: readonly { id: string; name: string; default: boolean }[],
  saved: string,
): { choices: readonly DeviceChoice[]; missing: string | null } {
  const choices = devices.map((d) => ({ id: d.id, name: d.name, isDefault: d.default }));
  const missing =
    saved === "" || choices.some((c) => c.id === saved || c.name === saved) ? null : saved;
  return { choices, missing };
}
