// SPDX-License-Identifier: GPL-3.0-or-later
// A value and its unit, the way the brand book sets them (design/README.md, Numbers): `-12.5 dB`,
// `23.976 fps`, `5 s`, with a narrow no-break space (U+202F) between. Message templates carry the same character
// (`"{fps} fps"` in en.json); this is for text built in code. Display only: never parse it, never
// put it in an identifier, a file name or a value that is saved or sent.

/** U+202F NARROW NO-BREAK SPACE: as thin as the book's thin space, but a value never wraps from its unit. */
export const UNIT_SPACE = "\u202f";

/** `value` and `unit` with a narrow no-break space (U+202F) between: `withUnit(30, "fps")` is `30 fps`. */
export function withUnit(value: number | string, unit: string): string {
  return `${value}${UNIT_SPACE}${unit}`;
}
