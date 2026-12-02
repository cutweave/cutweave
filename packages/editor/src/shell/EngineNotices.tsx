// SPDX-License-Identifier: GPL-3.0-or-later
// What the editor says about its engine (WP-1L.03): the title bar's status icon, the "Engine
// restarted — recovered" notice after a supervised restart, and the blocking message while
// edits are refused (the engine failed for good, or it speaks another command schema).

import {
  Dialog,
  DialogNote,
  type IconName,
  StatusChip,
  type StatusTone,
  Toast,
} from "@cutweave/ui";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import {
  type EngineIndicator,
  type EngineNotice,
  engineDegraded,
  engineIndicator,
  useEngineStore,
} from "../engine/engineStore.ts";
import type { TKey } from "../i18n/index.ts";
import { ContextSurface } from "../menus/host.tsx";
import {
  nothingRecovered,
  recoveryMessage,
  recoveryNeedsReading,
} from "../session/recoveryReport.ts";
import { translator } from "../timeline/errors.ts";

/** How long the restart notice stays when everything came back sound; otherwise it waits. */
export const RESTART_NOTICE_MS = 3000;

/** Each state has its own icon, so the icon-only chip reads without colour (design README). */
const INDICATOR: Record<EngineIndicator, { tone: StatusTone; label: TKey; icon: IconName }> = {
  none: { tone: "neutral", label: "engine.status.none", icon: "plug" },
  connecting: { tone: "neutral", label: "engine.status.connecting", icon: "loader-circle" },
  ready: { tone: "success", label: "engine.status.ready", icon: "check" },
  degraded: { tone: "warning", label: "engine.status.degraded", icon: "triangle-alert" },
  reconnecting: { tone: "warning", label: "engine.status.reconnecting", icon: "refresh-cw" },
  stopped: { tone: "danger", label: "engine.status.stopped", icon: "circle-alert" },
  mismatch: { tone: "danger", label: "engine.status.mismatch", icon: "unlink" },
};

/**
 * The engine's state in the title bar (connected, reconnecting, stopped...) as an icon; the
 * words are its tooltip and its text for screen readers.
 *
 * A connected engine missing a subsystem (ADR-0051: a GPU that could not be opened, which no
 * longer stops the engine from starting) reads as a warning here instead of a notice that
 * interrupts: the person can edit on, and the words say why preview and export are slow for as
 * long as it lasts, which an interruption they dismissed would not.
 */
export function EngineStatusChip() {
  const { t } = useTranslation();
  const indicator = useEngineStore(engineIndicator);
  const degraded = useEngineStore(engineDegraded);
  const { tone, label, icon } = INDICATOR[indicator];
  const words =
    indicator !== "degraded"
      ? t(label)
      : degraded.some((d) => d.subsystem === "gpu")
        ? t("engine.status.degradedGpu")
        : t("engine.status.degradedOther", {
            subsystems: degraded.map((d) => d.subsystem).join(", "),
          });
  return (
    <ContextSurface surface="chrome.engine" className="cw-context-surface">
      <StatusChip tone={tone} icon={icon} iconOnly className="cw-engine-status">
        {words}
      </StatusChip>
    </ContextSurface>
  );
}

/** The file name of a project path, for messages ("film.cutweave"). */
function projectName(path: string): string {
  return path.split(/[\\/]/).filter(Boolean).at(-1) ?? path;
}

function RestartNotice({ notice }: { notice: EngineNotice }) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(true);
  const recovery = notice.recovery;
  if (recovery === null) {
    // Nothing was journaled: say so, and keep it until it is read.
    return (
      <Toast
        open={open}
        onOpenChange={setOpen}
        tone="warning"
        dismissLabel={t("ui.dismiss")}
        title={t("engine.restarted.untitledTitle")}
        message={t("engine.restarted.untitled")}
      />
    );
  }
  const project = projectName(recovery.project);
  const cameBack =
    recovery.applied > 0
      ? t("engine.restarted.applied", { count: recovery.applied, project })
      : recovery.records_lost
        ? t("engine.restarted.asSaved", { project })
        : t("engine.restarted.nothingToRestore", { project });
  // The rule and the words the toast after Restore uses (#394, #397): records that did not come
  // back, or restored edits that broke an invariant (ADR-0057), make it a warning that waits for
  // the person; only a recovery that brought everything back sound goes by itself.
  const reading = recoveryNeedsReading(recovery);
  return (
    <Toast
      open={open}
      onOpenChange={setOpen}
      tone={reading ? "warning" : "success"}
      dismissLabel={t("ui.dismiss")}
      duration={reading ? undefined : RESTART_NOTICE_MS}
      title={t(
        nothingRecovered(recovery)
          ? "engine.restarted.notRecoveredTitle"
          : "engine.restarted.recoveredTitle",
      )}
      message={recoveryMessage(translator(t), cameBack, recovery)}
    />
  );
}

/** Blocks the editor while edits are refused; there is nothing to dismiss until it is resolved. */
function EditBlocker() {
  const { t } = useTranslation();
  const blocked = useEngineStore((s) => s.blocked);
  const mismatch = blocked?.kind === "schema-mismatch";
  return (
    <Dialog
      open={blocked !== null}
      onOpenChange={() => {}}
      dirty
      title={t(mismatch ? "engine.blocked.mismatchTitle" : "engine.blocked.failedTitle")}
    >
      <DialogNote icon="circle-alert">
        {mismatch
          ? t("engine.blocked.mismatchBody", { version: blocked.engineVersion })
          : t("engine.blocked.failedBody")}
      </DialogNote>
    </Dialog>
  );
}

/** The restart notice and the edit blocker; mount once inside a `ToastProvider`. */
export function EngineNotices() {
  const notice = useEngineStore((s) => s.notice);
  return (
    <>
      {/* A new notice replaces the previous one (keyed by id, so it opens again). */}
      {notice === null ? null : <RestartNotice key={notice.id} notice={notice} />}
      <EditBlocker />
    </>
  );
}
