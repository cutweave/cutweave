// SPDX-License-Identifier: GPL-3.0-or-later
// What the editor tells the person without being asked: the notice stack (WP-1M.06, #301), the
// engine's notices (WP-1L.03: the restart notice, the edit blocker, the title bar's status icon)
// and the read-only banner (WP-1M.07). The notices sit at the top right, where the editor puts
// them over the preview.
import type { ItemId, SequenceId, TrackId } from "@cutweave/protocol";
import { ToastProvider } from "@cutweave/ui";
import type { ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { engineStore } from "../engine/engineStore.ts";
import { i18n } from "../i18n/index.ts";
import { sessionStore } from "../session/sessionStore.ts";
import { type Notice, toastStore } from "../state/toastStore.ts";
import { connectEngine, EditorStory } from "../stories/EditorStory.tsx";
import { EngineNotices, EngineStatusChip } from "./EngineNotices.tsx";
import { ReadOnlyBanner } from "./ProjectDialogs.tsx";
import { TOAST_VIEWPORT_CLASS, Toasts } from "./Toasts.tsx";

export default {
  title: "Editor/Notices",
};

const noop = (): void => {};

/**
 * A notice that goes by itself would leave the story half-way through its exit: every notice
 * here stays until it is dismissed, as warnings and errors do anyway.
 */
const STAYS = Number.POSITIVE_INFINITY;

/** The editor's notice viewport, as the shell mounts it. */
function Notices({ children }: { readonly children: ReactNode }) {
  const { t } = useTranslation();
  return (
    <ToastProvider label={t("app.notifications")} viewportClassName={TOAST_VIEWPORT_CLASS}>
      {children}
    </ToastProvider>
  );
}

/** The notices of `toastStore`, as `Toasts` shows them. */
const showNotices = (notices: () => readonly Notice[]) => ({
  render: () => (
    <EditorStory seed={() => toastStore.setState({ notices: notices() })}>
      <Notices>
        <Toasts />
      </Notices>
    </EditorStory>
  ),
});

/**
 * The stack at its fullest (three): an import under way, a refused edit and a file that could
 * not be imported. Right-click one for Copy message and Dismiss.
 */
export const Stack = showNotices(() => [
  {
    id: 1,
    tone: "info",
    title: i18n.t("mediaBin.import.progress", { done: "8", total: "12" }),
    duration: STAYS,
  },
  {
    id: 2,
    tone: "warning",
    title: i18n.t("timeline.failed.move"),
    message: i18n.t("timeline.reason.overlap"),
  },
  {
    id: 3,
    tone: "danger",
    title: i18n.t("mediaBin.import.failedTitle", { name: "drone_04.braw" }),
    message: i18n.t("mediaBin.import.reason.unsupported"),
  },
]);

/** Export jobs: one added to the queue (Show queue) and one finished (Reveal in folder). */
export const ExportJobs = showNotices(() => [
  {
    id: 4,
    tone: "info",
    title: i18n.t("export.queued.title"),
    message: i18n.t("export.queued.sized", { name: "launch_teaser_9x16.mp4", size: "84 MB" }),
    actions: [{ label: i18n.t("export.queued.show"), onClick: noop }],
    duration: STAYS,
  },
  {
    id: 5,
    tone: "success",
    title: i18n.t("export.done.title"),
    message: "launch_teaser_16x9.mp4",
    actions: [{ label: i18n.t("export.done.reveal"), onClick: noop }],
    duration: STAYS,
  },
]);

/**
 * Crash recovery brought the unsaved edits back, and some of them left the project breaking a
 * model invariant (#337): the engine should not have committed them. The notice leads with the
 * work being back, then says the project is worth a look. It is a warning, not a success, so it
 * waits to be read instead of going by itself, and it never says anything was lost, because
 * nothing was: that is what `records_lost` is for.
 */
export const ChangesRestoredWithInvariantBreak = showNotices(() => [
  {
    id: 6,
    tone: "warning",
    title: i18n.t("projectUi.recovered.title"),
    message: `${i18n.t("projectUi.recovered.body", { count: "12" })} ${i18n.t(
      "projectUi.recovered.invalid",
      { count: "2" },
    )}`,
  },
]);

function restartedUntitled(): void {
  engineStore.setState({ notice: { id: 1, recovery: null } });
}

/**
 * The engine restarted with no project open, so nothing was journaled: the notice says so and
 * stays until it is read. (When a project's changes are restored, the notice goes by itself after
 * a few seconds, so that one has no still story.)
 */
export const EngineRestarted = {
  render: () => (
    <EditorStory seed={restartedUntitled}>
      <Notices>
        <EngineNotices />
      </Notices>
    </EditorStory>
  ),
};

function schemaMismatch(): void {
  engineStore.setState({ blocked: { kind: "schema-mismatch", engineVersion: "0.9.2" } });
}

/** Edits are refused while the engine speaks another command schema: nothing to dismiss. */
export const EditBlocked = {
  render: () => (
    <EditorStory seed={schemaMismatch}>
      <Notices>
        <EngineNotices />
      </Notices>
    </EditorStory>
  ),
};

function withoutGpu(): void {
  connectEngine();
  engineStore.setState({
    supervisor: { state: "ready", degraded: [{ subsystem: "gpu", reason: "no adapter" }] },
  });
}

const titleBar = {
  display: "flex",
  alignItems: "center",
  justifyContent: "flex-end",
  height: "var(--toolbar)",
  padding: "0 var(--space-2)",
  background: "var(--surface-0)",
} as const;

/**
 * The title bar's engine status: connected, but without a graphics card, so the icon warns and
 * its words (the tooltip) say preview and export render on the processor.
 */
export const EngineStatus = {
  render: () => (
    <EditorStory seed={withoutGpu} size={{ width: "var(--layer-width-sm)" }}>
      <div style={titleBar}>
        <EngineStatusChip />
      </div>
    </EditorStory>
  ),
};

function readOnly(): void {
  sessionStore.setState({ known: true, readOnly: "schema_newer" });
}

/** A project saved by a newer version opens read-only; Save as keeps an editable copy. */
export const ReadOnly = {
  render: () => (
    <EditorStory seed={readOnly} size={{ width: "var(--layer-width-lg)" }}>
      <ReadOnlyBanner />
    </EditorStory>
  ),
};

function readOnlyBroken(): void {
  sessionStore.setState({
    known: true,
    readOnly: "the document breaks Cutweave's rules in 1 place (see violations): overlap",
    violations: [
      {
        invariant: "overlap",
        sequence: "seq_1" as SequenceId,
        track: "trk_1" as TrackId,
        first: "itm_1" as ItemId,
        second: "itm_2" as ItemId,
      },
    ],
  });
}

/**
 * A project whose file breaks Cutweave's rules opens read-only too (ADR-0058): the banner says
 * the file is left as it was, rather than that a newer version saved it.
 */
export const ReadOnlyBroken = {
  render: () => (
    <EditorStory seed={readOnlyBroken} size={{ width: "var(--layer-width-lg)" }}>
      <ReadOnlyBanner />
    </EditorStory>
  ),
};
