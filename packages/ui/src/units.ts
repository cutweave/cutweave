// SPDX-License-Identifier: GPL-3.0-or-later
// A value and its unit, the way the brand book sets them (design/README.md, Numbers). One rule:
//   - a unit word or symbol (dB, fps, s, ms, min, hr, Hz, ch, LUFS, px, MB ...) follows the value after a narrow
//     no-break space (U+202F), so a value never wraps from its unit: `-12.5`, U+202F, `dB`; `23.976`, U+202F, `fps`;
//   - `%` and `°` attach directly: `100%`, `90°`;
//   - `×` between dimensions has U+202F on both sides of the `×`.
// Message templates in en.json carry the same characters; this is for text built in code. Display only: never
// parse it, never put it in an identifier, a file name or a value that is saved or sent.

/** U+202F NARROW NO-BREAK SPACE: as thin as the book's thin space, but a value never wraps from its unit. */
export const UNIT_SPACE = "\u202f";

/** Units that attach to the value with no separator. */
const ATTACHED_UNITS: ReadonlySet<string> = new Set(["%", "°"]);

/**
 * `value` and `unit` the way the brand book sets them: a unit word or symbol after U+202F, `%` and `°` attached.
 * `withUnit(30, "fps")` is `30` U+202F `fps`; `withUnit(90, "°")` is `90°`.
 */
export function withUnit(value: number | string, unit: string): string {
  return ATTACHED_UNITS.has(unit) ? `${value}${unit}` : `${value}${UNIT_SPACE}${unit}`;
}

/** A size as `width` U+202F `×` U+202F `height`, so it never wraps: `withSize(1920, 1080)` is `1920 × 1080`. */
export function withSize(width: number | string, height: number | string): string {
  return `${width}${UNIT_SPACE}×${UNIT_SPACE}${height}`;
}
