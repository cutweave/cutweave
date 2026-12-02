// SPDX-License-Identifier: GPL-3.0-or-later
// What the person is told after a crash recovery (#394, #397): what came back, what did not, and
// whether the project needs a look. Recovery reaches them two ways, the toast after Restore in
// the recovery dialog (`ProjectController.recover`) and the notice after the engine restarted
// (`EngineNotices`). Each says what came back in its own words; what did not, whether to look the
// project over, and how loudly to say it all come from here, so the two cannot disagree.

import type { Translate } from "../timeline/errors.ts";

/** What a journal replay restored: `project.recover`'s result, or main's after a restart. */
export interface RecoveryResult {
  /** Transactions restored. */
  readonly applied: number;
  /** Replay stopped at a record it could not read or apply: it and every later one are missing. */
  readonly records_lost: boolean;
  /**
   * Restored transactions that left the project breaking a model invariant (ADR-0057): a bug in
   * the engine, not a loss, but the project is worth looking over. Absent from an older engine.
   */
  readonly invalid?: number | undefined;
}

/**
 * Whether the person has to read this one: something did not come back, or the project needs a
 * look. It is then a warning, which waits to be dismissed; only a recovery that brought
 * everything back sound is a success that goes by itself.
 */
export function recoveryNeedsReading(result: RecoveryResult): boolean {
  return result.records_lost || (result.invalid ?? 0) > 0;
}

/** Nothing came back and records were lost, so a title must not say "restored" or "recovered". */
export function nothingRecovered(result: RecoveryResult): boolean {
  return result.applied === 0 && result.records_lost;
}

/**
 * `cameBack`, the sentence saying what came back, followed by what did not and then whether the
 * project needs a look. An invariant break loses nothing (ADR-0057), so its caveat says so, except
 * after records were lost, where "nothing is lost" would contradict the sentence before it.
 */
export function recoveryMessage(t: Translate, cameBack: string, result: RecoveryResult): string {
  const sentences = [cameBack];
  if (result.records_lost) {
    sentences.push(
      t(result.applied === 0 ? "projectUi.recovered.noneRead" : "projectUi.recovered.recordsLost"),
    );
  }
  const invalid = result.invalid ?? 0;
  if (invalid > 0) {
    const lost = result.records_lost;
    sentences.push(
      invalid === 1
        ? t(lost ? "projectUi.recovered.invalidOneAfterLoss" : "projectUi.recovered.invalidOne")
        : t(lost ? "projectUi.recovered.invalidAfterLoss" : "projectUi.recovered.invalid", {
            count: String(invalid),
          }),
    );
  }
  return sentences.join(" ");
}

/**
 * The toast after Restore in the recovery dialog, as `ProjectController.recover` pushes it. It
 * carries no duration: a success goes by itself and a warning waits, as their tones have it.
 */
export function restoredNotice(
  t: Translate,
  result: RecoveryResult,
): { readonly tone: "success" | "warning"; readonly title: string; readonly message: string } {
  return {
    tone: recoveryNeedsReading(result) ? "warning" : "success",
    title: t(
      nothingRecovered(result) ? "projectUi.recovered.noneTitle" : "projectUi.recovered.title",
    ),
    message: recoveryMessage(t, t("projectUi.recovered.body", { count: result.applied }), result),
  };
}
