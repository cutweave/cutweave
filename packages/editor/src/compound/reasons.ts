// SPDX-License-Identifier: GPL-3.0-or-later
// Why compound clips are refused, in the person's words (WP-2B.05). The engine's refusals of
// `compound.create`, `compound.break_apart` and a placement that would put a sequence inside
// itself are `Invalid` with a message meant for an agent; the design system asks for what
// happened and the next step (design/README.md "Errors"). The messages carry no code of their
// own yet (WBS 2B.04 "As built": `Invalid` has no `code`), so they are told apart by their
// wording; a change to a message there breaks a test here, not a person's toast.
import type { TKey } from "../i18n/index.ts";
import type { BreakApartReason, FitReason } from "./model.ts";

/** The text of each reason a compound clip cannot be broken apart. */
export const BREAK_APART_REASON: Readonly<Record<BreakApartReason, TKey>> = {
  trimmedStart: "compoundClip.reason.trimmedStart",
  trimmedEnd: "compoundClip.reason.trimmedEnd",
  outgrown: "compoundClip.reason.outgrown",
  speed: "compoundClip.reason.speed",
  reversed: "compoundClip.reason.reversed",
  frozen: "compoundClip.reason.frozen",
  locked: "compoundClip.reason.locked",
};

/** The text of each reason Fit to contents cannot be done. */
export const FIT_REASON: Readonly<Record<FitReason, TKey>> = {
  fits: "compoundClip.fit.fits",
  empty: "compoundClip.fit.empty",
  retimed: "compoundClip.fit.retimed",
  locked: "compoundClip.reason.locked",
  neighbour: "compoundClip.fit.neighbour",
  ripple: "compoundClip.fit.ripple",
};

interface Pattern {
  readonly test: RegExp;
  readonly key: TKey;
  /** The first number the engine's message names, for the limits. */
  readonly number?: "limit";
}

/** What the engine says (`crates/cutweave-ops/src/compound`, `cutweave-model/src/compound.rs`). */
const PATTERNS: readonly Pattern[] = [
  { test: /cannot play itself/i, key: "compoundClip.reason.cycle" },
  { test: /compound clips use this sequence/i, key: "compoundClip.reason.inUse" },
  { test: /may nest (\d+) sequences deep/i, key: "compoundClip.reason.tooDeep", number: "limit" },
  { test: /at most (\d+) nested sequences/i, key: "compoundClip.reason.tooWide" },
  { test: /sits inside the selection's span/i, key: "compoundClip.reason.gap" },
  { test: /no length to play/i, key: "compoundClip.reason.noLength" },
  { test: /cannot hold a compound clip/i, key: "compoundClip.reason.noTrack" },
  { test: /is empty, so there is nothing to play/i, key: "compoundClip.reason.empty" },
  { test: /because it starts part-way/i, key: BREAK_APART_REASON.trimmedStart },
  { test: /because it is not as long as/i, key: BREAK_APART_REASON.trimmedEnd },
  { test: /because its speed is not normal/i, key: BREAK_APART_REASON.speed },
  { test: /because it plays backwards/i, key: BREAK_APART_REASON.reversed },
  { test: /because it is a freeze frame/i, key: BREAK_APART_REASON.frozen },
  { test: /no \w+ track to put the inner items back on/i, key: "compoundClip.reason.noRoom" },
];

export type CompoundTranslate = (key: TKey, vars?: Readonly<Record<string, string>>) => string;

/**
 * The person's words for an engine message about compound clips, or `null` when the message is
 * about something else (the caller then says what it always said).
 */
export function describeCompoundRefusal(message: string, t: CompoundTranslate): string | null {
  for (const { test, key, number } of PATTERNS) {
    const found = test.exec(message);
    if (found !== null) return number === undefined ? t(key) : t(key, { limit: found[1] ?? "" });
  }
  return null;
}
