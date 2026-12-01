// SPDX-License-Identifier: GPL-3.0-or-later
// A value and its unit, the way the brand book sets them (design/README.md, Numbers): `-12.5 dB`,
// `23.976 fps`, `5 s`, with a thin space between. Message templates carry the same character
// (`"{fps} fps"` in en.json); this is for text built in code. Display only: never parse it, never
// put it in an identifier, a file name or a value that is saved or sent.

/** U+2009 THIN SPACE, the character the book names and en.json already uses before `%`. */
export const THIN_SPACE = "\u2009";

/** `value` and `unit` with a thin space between: `withUnit(30, "fps")` is `30 fps`. */
export function withUnit(value: number | string, unit: string): string {
  return `${value}${THIN_SPACE}${unit}`;
}
