// SPDX-License-Identifier: GPL-3.0-or-later
// The words the design system's components say, in the editor's language. `packages/ui` carries
// no catalog (its strings arrive as props), so the editor hands them over from here.
import type { JobProgressLabels } from "@cutweave/ui";
import type { TFunction } from "i18next";

/** A job row's words (`JobProgress`): the state chips and the names of its two buttons. */
export function jobLabels(t: TFunction): JobProgressLabels {
  return {
    queued: t("ui.job.queued"),
    done: t("ui.job.done"),
    retry: t("ui.job.retry"),
    retryNamed: (name) => t("ui.job.retryNamed", { name }),
    cancelNamed: (name) => t("ui.job.cancelNamed", { name }),
  };
}
