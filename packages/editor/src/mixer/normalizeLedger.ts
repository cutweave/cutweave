// SPDX-License-Identifier: GPL-3.0-or-later
// What `audio.normalize` did to a clip, for the badge on it (WP-2E.05). The engine keeps the gain
// it wrote and nothing of why, so the badge cannot be read from the document: this remembers the
// answer of a normalize made in this editor session. An entry holds only while the clip's volume
// is still the gain the normalize wrote, so a later change of the volume (or an undo) takes the
// badge away, and a redo brings it back. A normalize made by an agent or the command line, or in
// an earlier session, shows no badge; recording it in the project is a decision for the product
// owner (it needs a field in the document).
import type { AudioNormalizeOutput, Clip, ItemId } from "@cutweave/protocol";
import { createStore } from "zustand/vanilla";

export interface NormalizeNote {
  /** The gain the normalize wrote, dB. */
  readonly gainDb: number;
  /** The loudness it aimed for, LUFS. */
  readonly target: number;
  /** The loudness the clip has now, LUFS; below `target` when `limited`. */
  readonly resulting: number | null;
  /** The gain was held back by the true-peak ceiling. */
  readonly limited: boolean;
}

export const normalizeLedger = createStore<{ readonly notes: ReadonlyMap<ItemId, NormalizeNote> }>(
  () => ({ notes: new Map() }),
);

/** Writes down what a normalize answered. Clips it skipped (silent) get no note. */
export function recordNormalize(output: AudioNormalizeOutput): void {
  const notes = new Map(normalizeLedger.getState().notes);
  for (const clip of output.items) {
    if (clip.gain_db === null || clip.skipped !== null) {
      notes.delete(clip.item);
      continue;
    }
    notes.set(clip.item, {
      gainDb: clip.gain_db,
      target: output.target_lufs,
      resulting: clip.resulting_lufs,
      limited: clip.limited,
    });
  }
  normalizeLedger.setState({ notes });
}

/** The note for `clip` if its volume is still what the normalize set. */
export function noteFor(
  notes: ReadonlyMap<ItemId, NormalizeNote>,
  clip: Clip,
): NormalizeNote | null {
  const note = notes.get(clip.id as ItemId);
  const gain = clip.audio.gain as unknown;
  if (note === undefined || typeof gain !== "number") return null;
  return Math.abs(gain - note.gainDb) < 0.05 ? note : null;
}
