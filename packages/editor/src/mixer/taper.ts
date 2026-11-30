// SPDX-License-Identifier: GPL-3.0-or-later
// How a level in decibels sits on a fader, on a meter and on a clip's volume line (WP-2E.05). One
// law serves all three, so a clip's line and a track's fader put 0 dB at the same height. Pure
// numbers: nothing here draws.

/** A level that means silence: the engine reads at or below this as off (`-144..=12`). */
export const SILENT_DB = -144;
/** The loudest a fader or a clip's volume line goes. */
export const FADER_MAX_DB = 12;
/** The lowest level before the fader's bottom stop, which is silence. */
export const FADER_FLOOR_DB = -60;
/** The pan's two ends. */
export const PAN_LEFT = -1;
export const PAN_RIGHT = 1;

/** The fader's law, `[position 0..1, dB]`: fine near unity, where the ear and the hand work. */
const KNOTS: readonly (readonly [number, number])[] = [
  [0, FADER_FLOOR_DB],
  [0.2, -40],
  [0.45, -20],
  [0.6, -10],
  [0.75, 0],
  [1, FADER_MAX_DB],
];

const clamp = (v: number, lo: number, hi: number): number => Math.min(hi, Math.max(lo, v));

/** Where `db` sits, 0 at the bottom stop to 1 at the top; silence and below the floor are 0. */
export function faderPosition(db: number): number {
  if (!(db > FADER_FLOOR_DB)) return 0;
  if (db >= FADER_MAX_DB) return 1;
  for (let i = 1; i < KNOTS.length; i++) {
    const [p0, d0] = KNOTS[i - 1] as readonly [number, number];
    const [p1, d1] = KNOTS[i] as readonly [number, number];
    if (db <= d1) return p0 + ((db - d0) / (d1 - d0)) * (p1 - p0);
  }
  return 1;
}

/**
 * The level at fader position `p`. The bottom stop is silence (`SILENT_DB`), not the floor, so a
 * fader pulled all the way down is off, as on any desk. Rounded to a tenth of a dB.
 */
export function faderDb(p: number): number {
  const pos = clamp(p, 0, 1);
  if (pos <= 0) return SILENT_DB;
  for (let i = 1; i < KNOTS.length; i++) {
    const [p0, d0] = KNOTS[i - 1] as readonly [number, number];
    const [p1, d1] = KNOTS[i] as readonly [number, number];
    if (pos <= p1) return Math.round((d0 + ((pos - p0) / (p1 - p0)) * (d1 - d0)) * 10) / 10;
  }
  return FADER_MAX_DB;
}

/** `-6.0 dB`, or `-∞` for silence (words for it are the caller's: this is the number). */
export function formatDb(db: number): string {
  if (db <= FADER_FLOOR_DB) return "-\u221e";
  const rounded = Math.round(db * 10) / 10;
  return `${rounded > 0 ? "+" : rounded < 0 ? "-" : ""}${Math.abs(rounded).toFixed(1)}`;
}

/** The meter's scale: dBFS from here to 0 fills the bar. */
export const METER_FLOOR_DB = -60;

/** The fill of a meter for a peak in dBFS (`null`: silent), 0..1. */
export function meterFill(db: number | null | undefined): number {
  if (db === null || db === undefined || !(db > METER_FLOOR_DB)) return 0;
  return Math.min(1, (db - METER_FLOOR_DB) / -METER_FLOOR_DB);
}

/** A loudness reading: one decimal, a dash while nothing is measurable. */
export function formatLufs(lufs: number | null | undefined): string {
  return lufs === null || lufs === undefined ? "\u2013" : lufs.toFixed(1);
}

/** Pan as a fader position: left 0, centre 0.5, right 1. */
export const panPosition = (pan: number): number => (Math.min(1, Math.max(-1, pan)) + 1) / 2;

/** The pan at a fader position, a hundredth of a step, with a detent at the centre. */
export function panAt(position: number): number {
  const pan = Math.round((Math.min(1, Math.max(0, position)) * 2 - 1) * 100) / 100;
  return Math.abs(pan) < 0.04 ? 0 : pan;
}
