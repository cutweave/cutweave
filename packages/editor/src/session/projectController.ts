// SPDX-License-Identifier: GPL-3.0-or-later
// Project actions of the editor (WP-1M.07): new, open, save, save as, close with unsaved
// changes, crash recovery, undo and redo. Framework-free: the flows run against a real engine in
// Vitest and `ProjectDialogs` / `TopBar` bind them to React. Everything goes through engine
// commands (arch §5.1); this class holds no document state. Whether the project is dirty is
// the engine's `project.dirty` event in `sessionStore`.
//
// Leaving a project with unsaved changes asks first (Save / Discard / Cancel). "Discard" closes
// with `save: false` so the engine's autosave-on-close cannot write them either; the work stays
// in the journal and is offered again by the recovery dialog the next time the project opens.
// Open passes `discard_unsaved: true` instead, and only after the person chose Discard
// (ADR-0029); when the engine refuses an open for changes the editor did not count, it asks then.
//
// The window-close handshake is fail-safe (issue #367): `requestClose` always answers main, with
// `confirmClose` or with an explicit cancel carrying a reason code, so a close main holds can
// never end in silence and leave a window that cannot be closed at all. When no engine can save
// or discard anything, the person is shown "The engine stopped" instead of Save / Discard /
// Cancel and the window closes on their word, the unsaved edits left to the recovery journal.

import { type ProjectStatus, RpcError } from "@cutweave/protocol";
import type { StoreApi } from "zustand/vanilla";
import type { EngineStoreState } from "../engine/engineStore.ts";
import { preferences } from "../prefs/prefsStore.ts";
import { parseFormatPreference } from "../project/newSequenceFormat.ts";
import { activeDocument } from "../shell/windows.ts";
import type { DocStore } from "../state/docStore.ts";
import type { ToastStore } from "../state/toastStore.ts";
import type { Translate } from "../timeline/errors.ts";
import { applyNewProjectWorkspace } from "../workspace/newProject.ts";
import {
  type CloseCancelReason,
  type DesktopBridge,
  isSessionCommand,
  type SessionMenuCommand,
} from "./desktop.ts";
import { asRpcError, describeProjectError, isUnsavedChanges } from "./errors.ts";
import { stepName } from "./historyLabels.ts";
import { hasUnsavedWork, type SessionStore } from "./sessionStore.ts";
import {
  type EngineStoppedChoice,
  joinProjectPath,
  type ProjectTarget,
  type SessionUiStore,
  type UnsavedChoice,
} from "./sessionUiStore.ts";

export interface ProjectControllerDeps {
  readonly engine: StoreApi<EngineStoreState>;
  readonly session: StoreApi<SessionStore>;
  readonly doc: StoreApi<DocStore>;
  readonly ui: StoreApi<SessionUiStore>;
  readonly toasts: StoreApi<ToastStore>;
  readonly t: Translate;
  readonly desktop: DesktopBridge | null;
}

/** The document the person works in (a detached panel's window has its own), outside tests. */
function focusedDocument(): Document | null {
  return typeof globalThis.document === "undefined" ? null : activeDocument();
}

/** Whether a text input, text area or editable element has the focus. */
function textFieldFocused(): boolean {
  const el = focusedDocument()?.activeElement as HTMLElement | null | undefined;
  if (el === null || el === undefined) return false;
  return el.isContentEditable || el.tagName === "INPUT" || el.tagName === "TEXTAREA";
}

/**
 * What settling unsaved changes came to. A "stay" names its reason with a code from the close
 * handshake's closed list (issue #367), and `detail` is a short diagnostic for main's quit log —
 * an error code, never text for a person.
 */
type SettleResult =
  | { readonly ok: true }
  | { readonly ok: false; readonly reason: CloseCancelReason; readonly detail?: string };

/** The longest `detail` that crosses to main (`MAX_CLOSE_CANCEL_DETAIL` in apps/desktop). */
const MAX_DETAIL = 200;

/** A bounded, log-only description of an unexpected failure. */
function shortDetail(error: unknown): string {
  return String(error instanceof Error ? error.message : error).slice(0, MAX_DETAIL);
}

/**
 * The commands the view mirror is flushed before: the ones that replace the open project with
 * another (or none), and the ones that write it out. A save must put what is on screen in the
 * file, so a view change still on its way cannot be left out of it (issue #274).
 */
const FLUSH_VIEW: ReadonlySet<string> = new Set([
  "project.open",
  "project.close",
  "project.new",
  "project.save",
  "project.save_as",
]);

export class ProjectController {
  readonly #deps: ProjectControllerDeps;
  #offs: (() => void)[] = [];
  #flushView: (() => Promise<void>) | null = null;

  constructor(deps: ProjectControllerDeps) {
    this.#deps = deps;
  }

  // ---- wiring -------------------------------------------------------------------------------

  /**
   * Connects the desktop shell: native menu commands, the recent list, the window-close
   * handshake and the dirty flag main needs for it. Returns the disconnect function.
   */
  attach(): () => void {
    const { desktop, session } = this.#deps;
    if (desktop !== null) {
      void this.refreshRecent();
      if (desktop.menu !== undefined) {
        this.#offs.push(
          desktop.menu.onCommand((command) => {
            if (isSessionCommand(command)) void this.runMenuCommand(command);
          }),
        );
      }
      const win = desktop.window;
      if (win !== undefined) {
        // Main holds a close request while this is true (unsaved work, saved or not yet titled).
        let reported: boolean | null = null;
        const report = (): void => {
          const unsaved = this.hasUnsavedWork();
          if (unsaved === reported) return;
          reported = unsaved;
          void win.setDirty(unsaved).catch(() => undefined);
        };
        report();
        this.#offs.push(
          session.subscribe(report),
          this.#deps.doc.subscribe(report),
          win.onCloseRequested(() => void this.requestClose()),
        );
      }
    }
    return () => this.detach();
  }

  detach(): void {
    for (const off of this.#offs) off();
    this.#offs = [];
  }

  /**
   * Runs a command chosen from a menu (the native menu on macOS, the title bar's menu bar
   * elsewhere) or its shortcut. A text field that has the focus keeps Undo and Redo for its own
   * text, as it would with a native menu.
   */
  runMenuCommand(command: SessionMenuCommand): Promise<unknown> {
    if ((command === "undo" || command === "redo") && textFieldFocused()) {
      focusedDocument()?.execCommand(command);
      return Promise.resolve(false);
    }
    return this.run(command);
  }

  /** Runs a command a menu item, shortcut or button names. */
  run(command: "new" | "open" | "save" | "saveAs" | "undo" | "redo"): Promise<unknown> {
    switch (command) {
      case "new":
        return this.newProject();
      case "open":
        return this.open();
      case "save":
        return this.save();
      case "saveAs":
        return this.saveAs();
      case "undo":
        return this.undo();
      case "redo":
        return this.redo();
    }
  }

  // ---- helpers ------------------------------------------------------------------------------

  /** The document's own name, then the engine's, then "Untitled project". */
  projectName(): string {
    const { doc, session, t } = this.#deps;
    const named = doc.getState().project?.meta.name;
    if (named !== undefined && named !== "") return named;
    const engine = session.getState().name;
    return engine === "" ? t("projectUi.untitled") : engine;
  }

  /**
   * What runs before this app saves the open project or leaves it (issue #233, issue #274): the
   * app passes the view sync's `leave`, so the view changes still waiting go to the engine first
   * and the file keeps them.
   */
  setFlushView(hook: (() => Promise<void>) | null): void {
    this.#flushView = hook;
  }

  /** A command over the editor's connection (results are cast by each flow). */
  async #call(name: string, input: object): Promise<unknown> {
    // A failed flush never stops the command: the project is still saved, or still left.
    if (FLUSH_VIEW.has(name)) await this.#flushView?.().catch(() => undefined);
    return this.#send(name, input);
  }

  /**
   * Why a command cannot be sent, or `null` when it can. The close handshake asks this too, so
   * what it believes about the engine cannot drift from what `#send` does.
   */
  #engineUnavailable(): RpcError | null {
    const { rpc, blocked } = this.#deps.engine.getState();
    if (rpc === null) return new RpcError("unsupported", "no engine is connected");
    if (blocked !== null) return new RpcError("unsupported", "the engine is not available");
    return null;
  }

  /**
   * Whether no engine can answer at all: none is connected, or the supervisor reported `failed`
   * (`engine-failed`). Narrower than `#engineUnavailable` on purpose — an engine blocked by a
   * `schema-mismatch` is running and may be fixed by an update, so it is not "stopped" and keeps
   * the ordinary Save / Discard / Cancel prompt.
   */
  #engineGone(): boolean {
    const { rpc, blocked } = this.#deps.engine.getState();
    return rpc === null || blocked?.kind === "engine-failed";
  }

  #send(name: string, input: object): Promise<unknown> {
    const unavailable = this.#engineUnavailable();
    if (unavailable !== null) return Promise.reject(unavailable);
    const { rpc } = this.#deps.engine.getState();
    return (rpc as unknown as { call(name: string, input: unknown): Promise<unknown> }).call(
      name,
      input,
    );
  }

  async #busy<T>(work: () => Promise<T>): Promise<T> {
    this.#deps.ui.getState().setBusy(true);
    try {
      return await work();
    } finally {
      this.#deps.ui.getState().setBusy(false);
    }
  }

  #fail(title: Parameters<Translate>[0], error: unknown): void {
    const failure = asRpcError(error);
    this.#deps.toasts.getState().push({
      tone: "danger",
      title: this.#deps.t(title),
      message: describeProjectError(failure, this.#deps.t),
    });
  }

  /** A refused Undo or Redo: a conflict says in words what could not be done and why. */
  #failHistory(kind: "undo" | "redo", error: unknown): void {
    const failure = asRpcError(error);
    if (failure.code !== "conflict" || failure.data?.reason !== "history_target_modified") {
      this.#fail(kind === "undo" ? "projectUi.failed.undo" : "projectUi.failed.redo", error);
      return;
    }
    const stacks = this.#deps.session.getState().stacks;
    const step =
      kind === "undo"
        ? stepName(stacks.nextUndo ?? "", stacks.nextUndoActor, this.#deps.t)
        : stepName(stacks.nextRedo ?? "", stacks.nextRedoActor, this.#deps.t);
    this.#deps.toasts.getState().push({
      tone: "danger",
      title: this.#deps.t(kind === "undo" ? "projectUi.failed.undo" : "projectUi.failed.redo"),
      message: this.#deps.t(
        kind === "undo" ? "projectUi.historyConflict.undo" : "projectUi.historyConflict.redo",
        { step },
      ),
    });
  }

  async refreshRecent(): Promise<void> {
    const recent = this.#deps.desktop?.recent;
    if (recent === undefined) return;
    try {
      this.#deps.ui.getState().setRecent(await recent.list());
    } catch {
      // The list is a convenience; the menu just stays as it was.
    }
  }

  async #remember(path: string): Promise<void> {
    const recent = this.#deps.desktop?.recent;
    if (recent === undefined) return;
    try {
      await recent.add(path);
    } catch {
      // Not remembering a path never blocks the project.
    }
    await this.refreshRecent();
  }

  #applyStatus(status: ProjectStatus): void {
    this.#deps.session.getState().applyStatus(status);
  }

  // ---- unsaved changes ----------------------------------------------------------------------

  /**
   * Asks the "The engine stopped" notice (issue #367): Close window or Restart engine, or
   * dismissed. Shown in place of Save / Discard / Cancel when neither of those can be honoured.
   */
  #askEngineStopped(): Promise<EngineStoppedChoice> {
    const { ui } = this.#deps;
    return new Promise<EngineStoppedChoice>((resolve) => {
      ui.getState().setEngineStopped({
        project: this.projectName(),
        resolve: (answer) => {
          ui.getState().setEngineStopped(null);
          resolve(answer);
        },
      });
    });
  }

  /** Asks Save / Discard / Cancel ("Save changes to <name>?"). */
  #askUnsaved(): Promise<UnsavedChoice> {
    const { ui } = this.#deps;
    return new Promise<UnsavedChoice>((resolve) => {
      ui.getState().setUnsaved({
        project: this.projectName(),
        resolve: (answer) => {
          ui.getState().setUnsaved(null);
          resolve(answer);
        },
      });
    });
  }

  /**
   * Settles unsaved changes before an open, which drops them itself when told to (ADR-0029):
   * `go` (nothing unsaved, or saved), `discard` (the person chose to drop them: open with
   * `discard_unsaved`) or `stay`. `ask` asks even when the editor counts nothing unsaved (the
   * engine refused the open for changes it knows of).
   */
  async #settleForOpen(ask = false): Promise<"go" | "discard" | "stay"> {
    if (!ask && !this.hasUnsavedWork()) return "go";
    const choice = await this.#askUnsaved();
    if (choice === "cancel") return "stay";
    if (choice === "save") return (await this.save()) ? "go" : "stay";
    return "discard";
  }

  /**
   * Settles unsaved changes before something that would lose them. `true`: go on (saved, or
   * the person chose to discard: the project is then closed without saving); `false`: stay.
   */
  async settleUnsaved(): Promise<boolean> {
    return (await this.#settle()).ok;
  }

  /**
   * Settling unsaved changes for a window close. When an engine can answer this is `#settle`,
   * the ordinary Save / Discard / Cancel prompt. When none can — the supervisor reported
   * `failed`, or there is no connection — neither Save nor Discard could be honoured (both are
   * engine commands), so the person gets the notice instead: **tell them, then close**, the
   * product owner's answer for issue #367. Close ends in `confirmClose` without sending
   * `project.close`, which there is nothing to send: the edits stay in the journal and the
   * recovery dialog offers them the next time the project opens.
   */
  async #settleForClose(): Promise<SettleResult> {
    if (!this.hasUnsavedWork()) return { ok: true };
    if (!this.#engineGone()) return this.#settle();
    const choice = await this.#askEngineStopped();
    if (choice === "restart") return { ok: false, reason: "engine_restart" };
    if (choice === "cancel") return { ok: false, reason: "cancelled" };
    return { ok: true };
  }

  /**
   * The Save / Discard / Cancel prompt, with the reason it did not settle for the close handshake
   * (issue #367): every "stay" names which of the three choices was taken and what came of it,
   * so main gets a code instead of silence. The flows that only need "go on or not" go through
   * `settleUnsaved`; a window close goes through `#settleForClose`.
   */
  async #settle(): Promise<SettleResult> {
    if (!this.hasUnsavedWork()) return { ok: true };
    const choice = await this.#askUnsaved();
    if (choice === "cancel") return { ok: false, reason: "cancelled" };
    if (choice === "save") {
      // `save` has already said why, when there was anything to say: a refusal raises the toast,
      // and backing out of "Save project as" is the person's own answer.
      return (await this.save()) ? { ok: true } : { ok: false, reason: "not_saved" };
    }
    try {
      const out = (await this.#call("project.close", { save: false })) as {
        project: ProjectStatus;
      };
      this.#applyStatus(out.project);
      return { ok: true };
    } catch (error) {
      // Discard was what was asked for, so the refusal is about discarding, not about saving.
      // A close with no engine at all never reaches here (`#settleForClose` asks the notice
      // instead); this is a running engine saying no.
      this.#fail("projectUi.failed.discard", error);
      return { ok: false, reason: "not_discarded", detail: asRpcError(error).code };
    }
  }

  /** Whether leaving now would lose work (see `hasUnsavedWork` in `sessionStore`). */
  hasUnsavedWork(): boolean {
    return hasUnsavedWork(this.#deps.session.getState(), this.#deps.doc.getState().project);
  }

  /**
   * The desktop shell asks to close the window; a dirty project is settled first. **Every path
   * out of here answers main** (issue #367): `confirmClose` when the changes are settled, or
   * `cancelClose` with the reason the window stays open. It used to return without answering when
   * settling failed — for instance when a dead or blocked engine refused `project.close` — and
   * main's close guard then held the window open for good, with nothing to retry and nothing said.
   */
  async requestClose(): Promise<void> {
    let result: SettleResult;
    try {
      result = await this.#settleForClose();
    } catch (error) {
      // A defect in the settle flow must not become an unclosable window: it is an answer too.
      this.#reportCloseDefect(error);
      result = { ok: false, reason: "internal_error", detail: shortDetail(error) };
    }
    const win = this.#deps.desktop?.window;
    if (win === undefined) return;
    try {
      if (result.ok) await win.confirmClose();
      else await win.cancelClose?.(result.reason, result.detail);
    } catch {
      // The bridge itself is gone or refused the answer. Nothing here can close the window, and
      // main's guard already lets a dead renderer's window go (`CloseGuard.holds`).
    }
  }

  /**
   * An unexpected failure while settling: the window stays open and the person is told, through
   * the same toast store every other project failure uses.
   */
  #reportCloseDefect(error: unknown): void {
    const { t, toasts } = this.#deps;
    toasts.getState().push({
      tone: "danger",
      title: t("projectUi.failed.close"),
      message: t("projectUi.reason.closeInternal", { detail: shortDetail(error) }),
    });
  }

  // ---- new, open, save ----------------------------------------------------------------------

  /** Asks for a name and a place; `null` when cancelled. */
  #askTarget(mode: "new" | "saveAs", initialName: string): Promise<ProjectTarget | null> {
    const { ui } = this.#deps;
    return new Promise((resolve) => {
      ui.getState().setNaming({
        mode,
        initialName,
        resolve: (target) => {
          ui.getState().setNaming(null);
          resolve(target);
        },
      });
    });
  }

  /** The folder picker; the dialog calls it for its "Choose folder" button. */
  async chooseFolder(): Promise<string | null> {
    return (await this.#deps.desktop?.dialog.openProjectFolder()) ?? null;
  }

  /** New project: name and place, then an empty project saved to its folder. */
  async newProject(): Promise<boolean> {
    if (!(await this.settleUnsaved())) return false;
    const target = await this.#askTarget("new", "");
    if (target === null) return false;
    return this.#busy(async () => {
      try {
        const closed = (await this.#call("project.close", { save: false })) as {
          project: ProjectStatus;
        };
        this.#applyStatus(closed.project);
        // Settings > Editing > Still image duration becomes the project's own (ADR-0035), and
        // Settings > Media and import > Proxies for new projects its proxy policy (ADR-0027).
        // The format saved with "Use as defaults for new projects" (#221) becomes the format of
        // the first sequence and of new ones; not set, the engine's own applies.
        // Settings > Timeline > Main track is magnetic in new sequences decides whether V1
        // starts as the magnetic main track (ADR-0037).
        const format = parseFormatPreference(preferences.get("editing.sequence_format"));
        await this.#call("project.new", {
          name: target.name,
          still_duration: `${preferences.get("editing.still_duration")}s`,
          proxy_policy: preferences.get("media.proxy_policy"),
          main_magnetic: preferences.get("timeline.magnetic_main"),
          ...(format === null ? {} : { settings: { default_format: format } }),
        });
        const saved = (await this.#call("project.save_as", { path: target.path })) as {
          path: string;
        };
        this.#deps.session.getState().applySaved(saved.path);
        await this.#remember(saved.path);
        applyNewProjectWorkspace(); // Settings > General > Workspace for new projects (WP-2H.01)
        return true;
      } catch (error) {
        this.#fail("projectUi.failed.create", error);
        return false;
      }
    });
  }

  /**
   * "On startup: open the last project" (Settings > General): opens the newest recent project.
   * Resolves `false` when there is none or it cannot be opened (the person is told, as for any
   * open).
   */
  async openLastOnStartup(): Promise<boolean> {
    const recent = this.#deps.desktop?.recent;
    if (recent === undefined) return false;
    let list: readonly string[];
    try {
      list = await recent.list();
    } catch {
      return false;
    }
    const last = list[0];
    return last === undefined ? false : this.open(last);
  }

  /**
   * Opens a project: `path` when given (the recent list), else the native folder picker. Unsaved
   * changes are settled first; the engine drops them only when the person chose Discard.
   */
  async open(path?: string): Promise<boolean> {
    const chosen = path ?? (await this.chooseFolder());
    if (chosen === null) return false;
    let settled = await this.#settleForOpen();
    for (;;) {
      if (settled === "stay") return false;
      const discard = settled === "discard";
      const outcome = await this.#busy(async () => {
        try {
          const out = (await this.#call(
            "project.open",
            discard ? { path: chosen, discard_unsaved: true } : { path: chosen },
          )) as {
            project: ProjectStatus;
            missing_media: string[];
            migrated_from: number | null;
          };
          this.#applyStatus(out.project);
          await this.#remember(out.project.path ?? chosen);
          this.#reportOpened(out);
          return "opened" as const;
        } catch (error) {
          // Changes the editor did not count (or that came in since): ask now, then again.
          if (!discard && isUnsavedChanges(error)) return "unsaved" as const;
          this.#fail("projectUi.failed.open", error);
          if (path !== undefined) void this.#forget(path);
          return "failed" as const;
        }
      });
      if (outcome !== "unsaved") return outcome === "opened";
      settled = await this.#settleForOpen(true);
    }
  }

  async #forget(path: string): Promise<void> {
    try {
      await this.#deps.desktop?.recent?.remove(path);
    } catch {
      // See `#remember`.
    }
    await this.refreshRecent();
  }

  #reportOpened(out: {
    project: ProjectStatus;
    missing_media: readonly string[];
    migrated_from: number | null;
  }): void {
    const { t, toasts } = this.#deps;
    // Missing media: the relink dialog says so (`media/health.ts`, WP-2F.03).
    if (out.migrated_from !== null) {
      toasts.getState().push({
        tone: "info",
        title: t("projectUi.migratedTitle"),
        message: t("projectUi.migrated", {
          name: out.project.name,
          from: String(out.migrated_from),
        }),
      });
    }
  }

  /** Saves; an untitled document asks where first (`saveAs`). `true` when it is saved. */
  async save(): Promise<boolean> {
    const { session } = this.#deps;
    const state = session.getState();
    if (state.readOnly !== null) {
      this.#fail("projectUi.failed.save", new RpcError("unsupported", "the project is read-only"));
      return false;
    }
    if (state.path === null) return this.saveAs();
    return this.#busy(async () => {
      this.#deps.ui.getState().setSaving(true);
      try {
        await this.#call("project.save", {});
        return true;
      } catch (error) {
        this.#fail("projectUi.failed.save", error);
        return false;
      } finally {
        this.#deps.ui.getState().setSaving(false);
      }
    });
  }

  /** Save as: name and place, then the document continues in the new project folder. */
  async saveAs(): Promise<boolean> {
    const target = await this.#askTarget("saveAs", this.projectName());
    if (target === null) return false;
    return this.#busy(async () => {
      try {
        const out = (await this.#call("project.save_as", { path: target.path })) as {
          path: string;
        };
        this.#deps.session.getState().applySaved(out.path);
        await this.#remember(out.path);
        return true;
      } catch (error) {
        this.#fail("projectUi.failed.save", error);
        return false;
      }
    });
  }

  /** The target the naming dialog resolves with. */
  target(name: string, parent: string): ProjectTarget {
    const trimmed = name.trim();
    return { name: trimmed, parent, path: joinProjectPath(parent, trimmed) };
  }

  // ---- recovery -----------------------------------------------------------------------------

  /** Restore: replays the journal onto the saved document (`project.recover`). */
  async recover(): Promise<boolean> {
    const { t, toasts } = this.#deps;
    return this.#busy(async () => {
      try {
        const out = (await this.#call("project.recover", {})) as {
          project: ProjectStatus;
          applied: number;
          records_lost: boolean;
          invalid?: number;
        };
        this.#applyStatus(out.project);
        // Some of the restored edits left the document breaking a model invariant (#337): the
        // engine should not have committed them. Nothing was lost, so this leads with the work
        // being back and adds the caveat after it -- but it is a warning, which waits for the
        // person, because a note telling them to look the project over must not time out.
        const invalid = out.invalid ?? 0;
        // A number, not a string: the message picks its plural form from it (ICU `plural`
        // selects on the value, as `export.range.makes` is given one) -- issue #343.
        const message = t("projectUi.recovered.body", { count: out.applied });
        toasts.getState().push({
          tone: invalid > 0 ? "warning" : "success",
          title: t("projectUi.recovered.title"),
          message:
            invalid > 0
              ? `${message} ${
                  invalid === 1
                    ? t("projectUi.recovered.invalidOne")
                    : t("projectUi.recovered.invalid", { count: String(invalid) })
                }`
              : message,
        });
        return true;
      } catch (error) {
        this.#fail("projectUi.failed.recover", error);
        return false;
      }
    });
  }

  /** Discard: keeps the project as it was last saved (`project.discard_recovery`). */
  async discardRecovery(): Promise<boolean> {
    return this.#busy(async () => {
      try {
        const out = (await this.#call("project.discard_recovery", {})) as {
          project: ProjectStatus;
        };
        this.#applyStatus(out.project);
        return true;
      } catch (error) {
        this.#fail("projectUi.failed.discard", error);
        return false;
      }
    });
  }

  // ---- undo and redo ------------------------------------------------------------------------

  async undo(): Promise<boolean> {
    if (this.#deps.session.getState().stacks.undoDepth === 0) return false;
    try {
      await this.#call("edit.undo", { actor: "*" });
      return true;
    } catch (error) {
      this.#failHistory("undo", error);
      return false;
    }
  }

  async redo(): Promise<boolean> {
    if (this.#deps.session.getState().stacks.redoDepth === 0) return false;
    try {
      await this.#call("edit.redo", { actor: "*" });
      return true;
    } catch (error) {
      this.#failHistory("redo", error);
      return false;
    }
  }
}
