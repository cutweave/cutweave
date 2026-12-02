// SPDX-License-Identifier: GPL-3.0-or-later
// Engine refusals of project actions, said the way the design system asks (design/README.md
// "Errors": what happened and the next step, no apology). The engine's message is the fallback.
// A refusal to open or create a project at a path carries a reason code, `project.<code>`
// (ADR-0052, #400, #401), and that is what is read here: the message is free to change. A
// refusal with no reason, or one this build does not know, falls back to the message.
import { type RpcError, RpcError as RpcErrorClass } from "@cutweave/protocol";
import type { TKey } from "../i18n/index.ts";
import type { Translate } from "../timeline/errors.ts";

export function asRpcError(error: unknown): RpcError {
  return error instanceof RpcErrorClass ? error : new RpcErrorClass("internal", String(error));
}

/** The engine refused to drop unsaved changes (`conflict`, `unsaved_changes`; ADR-0029). */
export function isUnsavedChanges(error: unknown): boolean {
  const failure = asRpcError(error);
  return failure.code === "conflict" && failure.data?.reason === "unsaved_changes";
}

/** The text of each project reason code (`crates/cutweave-commands/src/error.rs`). */
const REASON_KEYS: Readonly<Record<string, TKey>> = {
  "project.locked": "projectUi.reason.locked",
  "project.locked_elsewhere": "projectUi.reason.lockedElsewhere",
  "project.not_found": "projectUi.reason.missing",
  "project.ambiguous": "projectUi.reason.ambiguous",
  "project.exists": "projectUi.reason.exists",
};

/** Why a project command was refused, for a toast body. */
export function describeProjectError(error: RpcError, t: Translate): string {
  const reason = error.data?.reason;
  if (
    error.code === "invalid" &&
    typeof reason === "string" &&
    Object.hasOwn(REASON_KEYS, reason)
  ) {
    const key = REASON_KEYS[reason];
    if (key !== undefined) return t(key);
  }
  // A read-only refusal is `unsupported`, and only an `invalid` carries a reason code
  // (ADR-0052), so this one is still told apart by its wording; `errors.test.ts` pins it (#401).
  if (error.code === "unsupported" && /read-only/i.test(error.message)) {
    return t("projectUi.reason.readOnly");
  }
  return t("projectUi.reason.other", { message: error.message });
}

/** HH:MM (24 hour) of a wall-clock time in milliseconds, for "last at 14:05". */
export function clockTime(wallMs: number): string {
  const d = new Date(wallMs);
  const pad = (n: number) => (n < 10 ? `0${n}` : String(n));
  return `${pad(d.getHours())}:${pad(d.getMinutes())}`;
}
