// SPDX-License-Identifier: GPL-3.0-or-later
// The clips whose voice effect is still being prepared (WP-2E.07): the engine renders an effect
// once, in the background, and sends `audio.voice_effects` with the whole set of clips waiting
// for it each time the set changes. Those clips play the original meanwhile, and the timeline
// says so on them. Nothing here is saved or sent back: it only remembers what the engine said,
// and forgets it when the project closes.
import { useStore } from "zustand";
import { createStore } from "zustand/vanilla";

export interface VoiceEffectState {
  /** The ids of the clips whose effect is being prepared. */
  pending: ReadonlySet<string>;
}

export interface VoiceEffectActions {
  /** An `audio.voice_effects` event: `{pending: [item ids]}`. Anything else is ignored. */
  apply(payload: unknown): void;
  clear(): void;
}

export type VoiceEffectStore = VoiceEffectState & VoiceEffectActions;

const NONE: ReadonlySet<string> = new Set();

export function createVoiceEffectStore() {
  return createStore<VoiceEffectStore>()((set) => ({
    pending: NONE,
    apply: (payload) => {
      const list = (payload as { pending?: unknown } | null)?.pending;
      if (!Array.isArray(list)) return;
      set({ pending: list.length === 0 ? NONE : new Set(list.map(String)) });
    },
    clear: () => set({ pending: NONE }),
  }));
}

export const voiceEffectStore = createVoiceEffectStore();

export function useVoiceEffectStore<T>(selector: (state: VoiceEffectStore) => T): T {
  return useStore(voiceEffectStore, selector);
}
