// SPDX-License-Identifier: GPL-3.0-or-later
// The offer of the voiceover takes a crash left behind (issue #380, ADR-0060): a warning notice
// that waits for an answer. Import puts the takes in the media panel through the media import;
// Not now, or dismissing it, leaves the files where they are, and the engine lists them again
// the next time the project opens. What is offered is `media/takes.ts`'s.
import { Toast } from "@cutweave/ui";
import { useTranslation } from "react-i18next";
import { type StoreApi, useStore } from "zustand";
import { engineStore } from "../engine/engineStore.ts";
import { clockText } from "../export/exportModel.ts";
import { importTakes, type TakesState, takesSeconds, takesStore } from "../media/takes.ts";
import { toastStore } from "../state/toastStore.ts";
import { translator } from "../timeline/errors.ts";

export interface TakesNoticeProps {
  /** The takes it offers; the app's store unless a test or a story passes its own. */
  readonly store?: StoreApi<TakesState>;
}

/** The notice, while takes wait for an answer; mount once inside a `ToastProvider`. */
export function TakesNotice({ store = takesStore }: TakesNoticeProps) {
  const { t } = useTranslation();
  const offered = useStore(store, (s) => s.offered);
  if (offered.length === 0) return null;
  const count = offered.length;
  const seconds = takesSeconds(offered);
  const answer = () => store.getState().answer();
  const onImport = () => {
    void importTakes({ engine: engineStore, toasts: toastStore, t: translator(t) }, offered, store);
  };
  return (
    <Toast
      // Takes found later (another project, another crash) open a notice of their own.
      key={offered.map((take) => take.path).join("\n")}
      open
      onOpenChange={(open) => {
        if (!open) answer();
      }}
      tone="warning"
      dismissLabel={t("ui.dismiss")}
      // It waits to be answered: the takes are the person's own work.
      duration={Number.POSITIVE_INFINITY}
      title={t("takes.title", { count })}
      message={
        seconds === null
          ? t("takes.bodyUnread", { count })
          : t("takes.body", { count, duration: clockText(seconds) })
      }
      actions={[
        { label: t("takes.import"), onClick: onImport },
        { label: t("takes.later"), onClick: answer, variant: "ghost" },
      ]}
    />
  );
}
