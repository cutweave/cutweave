// SPDX-License-Identifier: GPL-3.0-or-later
// The dialogs of the project flows (WP-1M.07): crash recovery (Restore / Discard), "Save
// changes?" before something that would lose them, "The engine stopped" when a close cannot save
// or discard anything (issue #367), the name and place of a new or copied project, "Opening
// <name>…" while a project opens (ADR-0029), and the banner for a project from a newer version
// (read-only).

import { Button, Dialog, DialogNote, InspectorRow, TextField } from "@cutweave/ui";
import type { TFunction } from "i18next";
import { useEffect, useId, useState } from "react";
import { useTranslation } from "react-i18next";
import { agentName } from "../agents/agentNames.ts";
import type { TKey } from "../i18n/index.ts";
import { preferences } from "../prefs/prefsStore.ts";
import { clockTime } from "../session/errors.ts";
import {
  type OpeningProject,
  projectNameOfPath,
  type SessionStore,
  useSessionStore,
} from "../session/sessionStore.ts";
import { APP_ACTOR } from "../session/sessionSync.ts";
import {
  type NameProblem,
  type NamingPrompt,
  projectNameProblem,
  useSessionUiStore,
} from "../session/sessionUiStore.ts";
import { projectController } from "../session/useProject.ts";

const NAME_PROBLEM: Record<NameProblem, TKey> = {
  empty: "projectUi.new.errors.nameEmpty",
  invalid: "projectUi.new.errors.nameInvalid",
  long: "projectUi.new.errors.nameLong",
};

/** The first line of the recovery dialog: how many edits a restore brings back. */
function recoveryBody(t: TFunction, name: string, count: number, time: string): string {
  if (count === 0) return t("projectUi.recovery.bodyNone", { name });
  if (count === 1) return t("projectUi.recovery.bodyOne", { name, time });
  return t("projectUi.recovery.body", { name, count, time });
}

/**
 * Restore or discard the unsaved work a crashed session left behind. Not dismissable.
 *
 * Everything it promises is what a restore will bring back: the engine replays the journal onto
 * the saved document before offering it (#396), so `records` stops where the replay will, and
 * `records_lost` says that newer edits will not come back. That flag alone decides the warning.
 * `chain_incomplete` is not read: it is also true after an ordinary crash, whose torn last record
 * was never acknowledged, so it would warn when nothing is lost. With nothing to restore, only
 * Discard is offered. That is also how a journal the engine cannot read at all arrives (#398):
 * one sentence says the edits could not be read and names the backups folder, and the note
 * under it leaves the folder out rather than naming it twice.
 */
function RecoveryDialog() {
  const { t } = useTranslation();
  const recovery = useSessionStore((s: SessionStore) => s.recovery);
  const busy = useSessionUiStore((s) => s.busy);
  const controller = projectController();
  if (recovery === null) return null;
  const time = clockTime(recovery.last_ts);
  const count = recovery.records;
  return (
    <Dialog
      open
      onOpenChange={() => {}}
      dirty
      title={t("projectUi.recovery.title")}
      footer={
        <>
          <Button
            variant={count === 0 ? "primary" : "ghost"}
            size="lg"
            disabled={busy}
            onClick={() => void controller.discardRecovery()}
          >
            {t("projectUi.recovery.discard")}
          </Button>
          {count === 0 ? null : (
            <Button
              variant="primary"
              size="lg"
              disabled={busy}
              onClick={() => void controller.recover()}
            >
              {t("projectUi.recovery.restoreCount", { count, time })}
            </Button>
          )}
        </>
      }
    >
      <p className="body">{recoveryBody(t, controller.projectName(), count, time)}</p>
      {recovery.records_lost ? (
        <DialogNote icon="triangle-alert">
          {t(count === 0 ? "projectUi.recovery.recordsLostAll" : "projectUi.recovery.recordsLost")}
        </DialogNote>
      ) : null}
      <DialogNote>
        {t(count === 0 ? "projectUi.recovery.noteNone" : "projectUi.recovery.note")}
      </DialogNote>
    </Dialog>
  );
}

/** Save, Discard or Cancel before leaving a project with unsaved changes. */
function UnsavedDialog() {
  const { t } = useTranslation();
  const prompt = useSessionUiStore((s) => s.unsaved);
  if (prompt === null) return null;
  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) prompt.resolve("cancel");
      }}
      title={t("projectUi.unsaved.title", { name: prompt.project })}
      description={t("projectUi.unsaved.body")}
      footer={
        <>
          <Button variant="ghost" size="lg" onClick={() => prompt.resolve("cancel")}>
            {t("projectUi.unsaved.cancel")}
          </Button>
          <Button variant="danger" size="lg" onClick={() => prompt.resolve("discard")}>
            {t("projectUi.unsaved.discard")}
          </Button>
          <Button variant="primary" size="lg" onClick={() => prompt.resolve("save")}>
            {t("projectUi.unsaved.save")}
          </Button>
        </>
      }
    >
      {null}
    </Dialog>
  );
}

/**
 * The window is closing, the project has unsaved edits and no engine can save or close it
 * (issue #367): say so, say where the edits are, and let the person close or bring the engine
 * back. "Tell me, then close" is the product owner's answer; Save and Discard are not offered
 * because neither could be honoured — both are engine commands. Dismissing it (Escape, a click
 * outside) keeps the window open and the engine as it is, as cancelling any close does.
 */
function EngineStoppedDialog() {
  const { t } = useTranslation();
  const prompt = useSessionUiStore((s) => s.engineStopped);
  if (prompt === null) return null;
  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) prompt.resolve("cancel");
      }}
      title={t("projectUi.engineStopped.title")}
      footer={
        <>
          <Button variant="secondary" size="lg" onClick={() => prompt.resolve("restart")}>
            {t("projectUi.engineStopped.restart")}
          </Button>
          <Button variant="primary" size="lg" onClick={() => prompt.resolve("close")}>
            {t("projectUi.engineStopped.close")}
          </Button>
        </>
      }
    >
      <p className="body">{t("projectUi.engineStopped.body", { name: prompt.project })}</p>
      <DialogNote icon="info">{t("projectUi.engineStopped.kept")}</DialogNote>
    </Dialog>
  );
}

function NamingForm({ prompt }: { prompt: NamingPrompt }) {
  const { t } = useTranslation();
  const controller = projectController();
  const nameId = useId();
  const parentId = useId();
  const [name, setName] = useState(prompt.initialName);
  // New projects start in the folder chosen in Settings > General; Save as starts empty.
  const [parent, setParent] = useState(() =>
    prompt.mode === "new" ? preferences.get("general.new_project_folder") : "",
  );
  const [submitted, setSubmitted] = useState(false);
  const problem = projectNameProblem(name);
  const missingParent = parent.trim() === "";
  const error: TKey | null =
    problem !== null
      ? NAME_PROBLEM[problem]
      : missingParent
        ? "projectUi.new.errors.locationMissing"
        : null;
  const isNew = prompt.mode === "new";

  const submit = (): void => {
    setSubmitted(true);
    if (error !== null) return;
    prompt.resolve(controller.target(name, parent.trim()));
  };

  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) prompt.resolve(null);
      }}
      onSubmit={submit}
      title={t(isNew ? "projectUi.new.title" : "projectUi.new.saveAsTitle")}
      footer={
        <>
          <Button variant="ghost" size="lg" onClick={() => prompt.resolve(null)}>
            {t("projectUi.new.cancel")}
          </Button>
          <Button variant="primary" size="lg" onClick={submit}>
            {t(isNew ? "projectUi.new.create" : "projectUi.new.save")}
          </Button>
        </>
      }
    >
      <InspectorRow label={t("projectUi.new.name")} htmlFor={nameId}>
        <TextField
          id={nameId}
          value={name}
          onChange={setName}
          placeholder={t("projectUi.new.namePlaceholder")}
          invalid={submitted && problem !== null}
          // The first field takes the focus when the dialog opens.
          autoFocus
        />
      </InspectorRow>
      <InspectorRow label={t("projectUi.new.location")} htmlFor={parentId}>
        <TextField
          id={parentId}
          value={parent}
          onChange={setParent}
          placeholder={t("projectUi.new.locationNone")}
          invalid={submitted && missingParent}
        />
        <Button
          variant="secondary"
          onClick={() => {
            void controller.chooseFolder().then((picked) => {
              if (picked !== null) setParent(picked);
            });
          }}
        >
          {t("projectUi.new.choose")}
        </Button>
      </InspectorRow>
      {submitted && error !== null ? (
        <p className="cw-note" role="alert">
          {t(error)}
        </p>
      ) : (
        <DialogNote>{t("projectUi.new.hint", { name: name.trim() || "…" })}</DialogNote>
      )}
    </Dialog>
  );
}

function NamingDialog() {
  const prompt = useSessionUiStore((s) => s.naming);
  return prompt === null ? null : <NamingForm key={prompt.mode} prompt={prompt} />;
}

/**
 * An open an agent or a plugin started stays on screen at least this long, so the person can
 * read who is switching their project even when it opens at once.
 */
export const AGENT_OPEN_MIN_MS = 800;

/** The open to show: the session's, or an agent's that ended less than the minimum ago. */
function useShownOpening(): OpeningProject | null {
  const opening = useSessionStore((s) => s.opening);
  const [held, setHeld] = useState<{ opening: OpeningProject; since: number } | null>(null);
  useEffect(() => {
    if (opening !== null) {
      setHeld((h) => (h?.opening === opening ? h : { opening, since: Date.now() }));
      return undefined;
    }
    if (held === null) return undefined;
    const left = held.opening.actor === APP_ACTOR ? 0 : held.since + AGENT_OPEN_MIN_MS - Date.now();
    if (left <= 0) {
      setHeld(null);
      return undefined;
    }
    const timer = setTimeout(() => setHeld(null), left);
    return () => clearTimeout(timer);
  }, [opening, held]);
  return opening ?? held?.opening ?? null;
}

/**
 * "Opening <name>…" while a project opens, whoever opened it (ADR-0029): the document is about
 * to be replaced, so it takes no edits until the new one is in. Says who, when an agent did.
 */
function OpeningDialog() {
  const { t } = useTranslation();
  const opening = useShownOpening();
  if (opening === null) return null;
  const name = projectNameOfPath(opening.path);
  const byAgent = opening.actor !== APP_ACTOR;
  const agent = byAgent
    ? agentName(opening.actor, (key, vars) => t(key as never, vars as never) as unknown as string)
    : "";
  return (
    <Dialog
      open
      onOpenChange={() => {}}
      dirty
      title={t("projectUi.opening.title", { name })}
      className="cw-dialog--opening"
    >
      {byAgent ? (
        <div className="cw-opening-agent">
          <DialogNote icon="sparkles">{t("projectUi.opening.byAgent", { agent })}</DialogNote>
        </div>
      ) : (
        <DialogNote icon="loader-circle">{t("projectUi.opening.body")}</DialogNote>
      )}
    </Dialog>
  );
}

/** All project dialogs; mount once in the shell. */
export function ProjectDialogs() {
  return (
    <>
      <RecoveryDialog />
      <UnsavedDialog />
      <EngineStoppedDialog />
      <NamingDialog />
      <OpeningDialog />
    </>
  );
}

/**
 * A project from a newer version, or one whose file breaks Cutweave's rules (ADR-0058), opens
 * read-only: say so and why, and offer the way out.
 */
export function ReadOnlyBanner() {
  const { t } = useTranslation();
  const readOnly = useSessionStore((s) => s.readOnly);
  const broken = useSessionStore((s) => s.violations.length > 0);
  const controller = projectController();
  if (readOnly === null) return null;
  return (
    <div className="cw-banner" role="status">
      <span className="cw-banner__text">
        <span className="body-strong">{t("projectUi.readOnlyTitle")}</span>
        <span className="body">
          {t(broken ? "projectUi.readOnlyBrokenBody" : "projectUi.readOnlyBody")}
        </span>
      </span>
      <Button variant="secondary" onClick={() => void controller.saveAs()}>
        {t("topbar.saveAs")}
      </Button>
    </div>
  );
}
