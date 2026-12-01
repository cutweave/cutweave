// SPDX-License-Identifier: GPL-3.0-or-later
// Why compound clips are refused, in the person's words (WP-2B.05). The engine's refusals of
// `compound.create`, `compound.break_apart`, `sequence.delete` and a placement that would put a
// sequence inside itself are `Invalid` with a message meant for an agent; the design system asks
// for what happened and the next step (design/README.md "Errors"). Each carries a reason code,
// `compound.<code>` (ADR-0052), and that is what is read here: the message is free to change. A
// refusal with no reason, or one this build does not know, is not recognized, and the caller
// says what it always said.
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

/** What the engine says about a refusal: `RpcError.data` of an `invalid`, or nothing. */
export interface CompoundRefusal {
  readonly data?: Readonly<Record<string, unknown>> | undefined;
}

/** The text of each compound reason code (`crates/cutweave-commands/src/error.rs`). */
const REASON_KEYS: Readonly<Record<string, TKey>> = {
  "compound.cycle": "compoundClip.reason.cycle",
  "compound.sequence_in_use": "compoundClip.reason.inUse",
  "compound.too_deep": "compoundClip.reason.tooDeep",
  "compound.too_wide": "compoundClip.reason.tooWide",
  "compound.selection_gap": "compoundClip.reason.gap",
  "compound.no_length": "compoundClip.reason.noLength",
  "compound.no_track": "compoundClip.reason.noTrack",
  "compound.empty_sequence": "compoundClip.reason.empty",
  "compound.trimmed_start": BREAK_APART_REASON.trimmedStart,
  "compound.trimmed_end": BREAK_APART_REASON.trimmedEnd,
  "compound.speed": BREAK_APART_REASON.speed,
  "compound.reversed": BREAK_APART_REASON.reversed,
  "compound.frozen": BREAK_APART_REASON.frozen,
  "compound.no_room": "compoundClip.reason.noRoom",
};

export type CompoundTranslate = (key: TKey, vars?: Readonly<Record<string, string>>) => string;

/**
 * The person's words for an engine refusal about compound clips, or `null` when it carries no
 * compound reason, or one this build does not know (the caller then says what it always said).
 * The nesting limit of `too_deep` is the engine's own number (`data.limit`), not read out of its
 * message; without it the refusal is not worded, because a limit left blank would read wrongly.
 */
export function describeCompoundRefusal(
  error: CompoundRefusal,
  t: CompoundTranslate,
): string | null {
  const reason = error.data?.reason;
  if (typeof reason !== "string" || !Object.hasOwn(REASON_KEYS, reason)) return null;
  const key = REASON_KEYS[reason];
  if (key === undefined) return null;
  if (key !== "compoundClip.reason.tooDeep") return t(key);
  const limit = error.data?.limit;
  return typeof limit === "number" ? t(key, { limit: String(limit) }) : null;
}
