// SPDX-License-Identifier: GPL-3.0-or-later
// The geometry and the edits of a clip's volume line and fade handles (WP-2E.05). The line is the
// clip's volume over its own time, drawn at the height the mixer's fader law gives a level; a
// clip with no keys is one flat line, a keyed one a polyline through its keys (the "rubber
// band"). All numbers are flicks (item time) and dB; nothing here knows about pixels except the
// two conversions the caller hands in. Pure, so the drags are tested without a canvas.
import type { Clip, FadeCurve, Interp, InterpInput, KeyInput, PropId } from "@cutweave/protocol";
import { FADER_MAX_DB, faderDb, faderPosition } from "../mixer/taper.ts";

/** The property id of a clip's volume: what `keyframe.set` and `keyframe.delete` name. */
export const VOLUME_PROP = "audio_gain" as PropId;

/** One key of the volume: item time, level and how it moves to the next key. */
export interface VolumeKey {
  readonly t: number;
  readonly db: number;
  readonly interp?: Interp | undefined;
}

/** What a drag of the line works on. */
export interface VolumeLine {
  /** The clip's length, flicks. */
  readonly duration: number;
  /** One frame, flicks: keys sit on frames, and the last one is a frame before the end. */
  readonly frame: number;
  /** The keys in time order, or `null` while the volume is one flat level. */
  readonly keys: readonly VolumeKey[] | null;
  /** The flat level (or the first key's, when keyed). */
  readonly flat: number;
}

export function volumeLine(clip: Clip, frame: number): VolumeLine {
  const gain = clip.audio.gain as unknown;
  if (typeof gain === "number") {
    return { duration: clip.duration, frame, keys: null, flat: gain };
  }
  const keys = (
    (gain as { keyframes?: readonly { t: number; value: number; interp: Interp }[] }).keyframes ??
    []
  ).map((k) => ({ t: k.t, db: k.value, interp: k.interp }));
  return { duration: clip.duration, frame, keys, flat: keys[0]?.db ?? 0 };
}

/** The last time a key can sit at: keys live in `[0, duration)`. */
export const lastKeyTime = (line: VolumeLine): number => Math.max(0, line.duration - line.frame);

const clamp = (v: number, lo: number, hi: number): number => Math.min(hi, Math.max(lo, v));

/** `t` on the frame grid. */
export const onFrame = (t: number, frame: number): number => Math.round(t / frame) * frame;

/** The level the line has at item time `t` (linear between keys, held at the ends). */
export function dbAt(line: VolumeLine, t: number): number {
  const keys = line.keys;
  if (keys === null || keys.length === 0) return line.flat;
  const first = keys[0] as VolumeKey;
  if (t <= first.t) return first.db;
  for (let i = 1; i < keys.length; i++) {
    const a = keys[i - 1] as VolumeKey;
    const b = keys[i] as VolumeKey;
    if (t <= b.t) return a.db + ((t - a.t) / (b.t - a.t)) * (b.db - a.db);
  }
  return (keys[keys.length - 1] as VolumeKey).db;
}

/** The points of the line to draw: every key, or the two ends of a flat line. */
export function linePoints(line: VolumeLine): readonly { t: number; db: number }[] {
  if (line.keys !== null && line.keys.length > 0) return line.keys;
  return [
    { t: 0, db: line.flat },
    { t: line.duration, db: line.flat },
  ];
}

/** What a press on the line took hold of. */
export type Grab =
  /** A key (its index): moves in time and level. */
  | { readonly kind: "point"; readonly index: number }
  /**
   * The stretch between key `index` and the next, or the whole of a flat line (`index` -1):
   * both ends move together in level. On a flat line this is what makes the two keys.
   */
  | { readonly kind: "segment"; readonly index: number };

/** The keys a drag starts from: the line's own, or the two ends a flat line grows. */
function startKeys(line: VolumeLine): VolumeKey[] {
  if (line.keys !== null && line.keys.length > 0) return line.keys.map((k) => ({ ...k }));
  return [
    { t: 0, db: line.flat, interp: { kind: "linear" } as Interp },
    { t: lastKeyTime(line), db: line.flat, interp: { kind: "linear" } as Interp },
  ];
}

/** A level moved by `by` fader positions (a fraction of the line's height), kept in range. */
export function nudgedDb(db: number, by: number): number {
  return faderDb(clamp(faderPosition(db) + by, 0, 1));
}

/**
 * The keys after the grab moved by `dt` flicks and `dp` fader positions (up is positive). Points
 * keep their order and a frame between neighbours; a segment keeps its shape, both ends moving by
 * the same number of dB.
 */
export function dragged(
  line: VolumeLine,
  grab: Grab,
  dt: number,
  dp: number,
): readonly VolumeKey[] {
  const keys = startKeys(line);
  if (grab.kind === "point") {
    const key = keys[grab.index];
    if (key === undefined) return keys;
    const lo = grab.index === 0 ? 0 : (keys[grab.index - 1] as VolumeKey).t + line.frame;
    const hi =
      grab.index === keys.length - 1
        ? lastKeyTime(line)
        : (keys[grab.index + 1] as VolumeKey).t - line.frame;
    keys[grab.index] = {
      ...key,
      t: clamp(onFrame(key.t + dt, line.frame), lo, Math.max(lo, hi)),
      db: nudgedDb(key.db, dp),
    };
    return keys;
  }
  const from = Math.max(0, grab.index);
  const a = keys[from];
  const b = keys[from + 1];
  if (a === undefined || b === undefined) return keys;
  const shift = nudgedDb(a.db, dp) - a.db;
  const level = (db: number): number => clamp(db + shift, faderDb(0), FADER_MAX_DB);
  keys[from] = { ...a, db: level(a.db) };
  keys[from + 1] = { ...b, db: level(b.db) };
  return keys;
}

/** The keys as `keyframe.set` takes them (the whole list: the command replaces what is there). */
export function keyInputs(keys: readonly VolumeKey[]): KeyInput[] {
  return keys.map((k) => ({
    t: Math.round(k.t),
    at: null,
    value: Math.round(k.db * 10) / 10,
    interp: (k.interp as InterpInput | undefined) ?? { kind: "linear" },
    easing: null,
    preset: null,
  }));
}

/** A string that is the same for the same keys: where a drag compares itself with its start. */
export const keysSignature = (keys: readonly VolumeKey[]): string =>
  keys.map((k) => `${Math.round(k.t)}:${Math.round(k.db * 10)}`).join(",");

/** A key added at `t` on the line, at the level the line has there. */
export function addedKey(line: VolumeLine, t: number): VolumeKey {
  const at = clamp(onFrame(t, line.frame), 0, lastKeyTime(line));
  return { t: at, db: Math.round(dbAt(line, at) * 10) / 10, interp: { kind: "linear" } as Interp };
}

// ---- fades -----------------------------------------------------------------------------------

/** A fade's gain, 0..1, a fraction `u` of the way through its length (a fade out runs it backwards). */
export function fadeGain(curve: FadeCurve, u: number): number {
  const x = clamp(u, 0, 1);
  switch (curve) {
    case "log":
      return Math.log10(1 + 9 * x);
    case "equal_power":
      return Math.sin((x * Math.PI) / 2);
    case "s_curve":
      return x * x * (3 - 2 * x);
    default:
      return x;
  }
}

/** The length a fade handle dragged to `t` (flicks from its end of the clip) means, on frames. */
export function fadeLength(t: number, frame: number, room: number): number {
  return clamp(onFrame(t, frame), 0, Math.max(0, onFrame(room, frame)));
}

/** A flat volume nudged by `by` fader positions: a position is a fraction of 60 dB of travel. */
export function nudgedFlat(db: number, by: number): number {
  return Math.round(Math.min(FADER_MAX_DB, Math.max(-60, db + by * 60)) * 10) / 10;
}
