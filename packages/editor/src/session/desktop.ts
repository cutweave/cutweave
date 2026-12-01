// SPDX-License-Identifier: GPL-3.0-or-later
// The part of `window.cutweave` (apps/desktop `shared/api.ts`) the project flows and the title
// bar use: native folder picking, the recent-projects list that main keeps, the native menu
// commands (macOS), the window-close handshake (main asks, the editor answers once unsaved work
// is settled), and the actions of the in-app menu bar only main can take (WP-1M.09: quit, full
// screen, the edit commands, About, the theme of the OS window controls, and the dev-only reload
// and developer tools). `null` where there is no desktop shell (plain `vite` dev, Vitest): the
// flows then have no native dialogs and the page handles every shortcut itself.

import type { PreferenceChanges, PreferenceMap, SkippedSetting } from "@cutweave/preferences";

/**
 * Why the editor did not confirm a held window close (issue #367; the same closed list as
 * `apps/desktop` `shared/api.ts`, which this file mirrors as it does {@link AGENT_CLIENTS}):
 * `cancelled` (the person chose Cancel, or dismissed the engine-stopped notice), `not_saved`
 * (Save was chosen and the project was not saved), `not_discarded` (Discard was chosen and a
 * running engine refused to drop the changes), `engine_restart` (the engine-stopped notice was
 * answered with Restart engine, which only main can do) or `internal_error` (the settle flow
 * itself failed). Codes, not prose, so main decides on the answer without matching English (the
 * argument of ADR-0052).
 */
export const CLOSE_CANCEL_REASONS = [
  "cancelled",
  "not_saved",
  "not_discarded",
  "engine_restart",
  "internal_error",
] as const;
export type CloseCancelReason = (typeof CLOSE_CANCEL_REASONS)[number];

/** "Export settings…": where main wrote the file, or that the person cancelled the picker. */
export type PrefsExportResult =
  | { readonly status: "saved"; readonly path: string; readonly count: number }
  | { readonly status: "cancelled" };

/** "Import settings…": what was applied and what was skipped, or why nothing was. */
export type PrefsImportResult =
  | {
      readonly status: "imported";
      readonly applied: readonly string[];
      readonly skipped: readonly SkippedSetting[];
    }
  | { readonly status: "invalid"; readonly reason: "unreadable" | "not-settings" | "newer" }
  | { readonly status: "cancelled" };

/** The preferences store main keeps (`window.cutweave.prefs`, WP-1M.11). */
export interface PrefsBridge {
  get(): Promise<{ readonly values: PreferenceMap; readonly defaults: PreferenceMap }>;
  set(key: string, value: unknown): Promise<void>;
  reset(keys: readonly string[]): Promise<void>;
  exportToFile(only?: "shortcuts"): Promise<PrefsExportResult>;
  importFromFile(only?: "shortcuts"): Promise<PrefsImportResult>;
  onChanged(listener: (changes: PreferenceChanges) => void): () => void;
}

/** The agent hosts Settings > Agents and MCP has a setup for (WP-1J.05). */
export const AGENT_CLIENTS = ["claude-code", "claude-desktop", "cursor", "codex", "stdio"] as const;
export type AgentClient = (typeof AGENT_CLIENTS)[number];

/** How agents connect to this window: the bundled CLI (null when this build has none). */
export interface AgentConnectInfo {
  readonly cliPath: string | null;
  readonly setups: readonly { readonly client: AgentClient; readonly text: string }[];
}

/** "Add folder…": what happened to the folder the person picked in main's folder picker. */
export type AgentFolderResult =
  | { readonly status: "added" | "exists"; readonly folder: string }
  | { readonly status: "full" | "invalid" | "cancelled" };

/**
 * Settings > Agents and MCP (`window.cutweave.agents`, WP-1J.05). Main owns the folder list:
 * the page never names a folder agents may use, it only asks main to pick one or to remove a
 * stored one. Main builds the client setups and writes the clipboard.
 */
export interface AgentsBridge {
  addFolder(): Promise<AgentFolderResult>;
  removeFolder(folder: string): Promise<void>;
  connectInfo(): Promise<AgentConnectInfo>;
  copySetup(client: AgentClient): Promise<string>;
}

/** Menu commands main sends (a subset of the desktop `MenuCommand`). */
export type SessionMenuCommand = "new" | "open" | "save" | "saveAs" | "undo" | "redo";

/** Help > About: the app and runtime versions main reports. */
export interface AboutInfo {
  readonly name: string;
  readonly version: string;
  readonly electron: string;
  readonly chrome: string;
  readonly node: string;
  readonly v8: string;
  readonly platform: string;
}

/** Edit commands main runs on the focused element (the native menu's edit roles). */
export type EditAction = "cut" | "copy" | "paste" | "selectAll";

export interface DesktopBridge {
  readonly app?: {
    getInfo(): Promise<{ readonly platform?: string; readonly dev?: true }>;
    about(): Promise<AboutInfo>;
    /** Quits; the window-close handshake settles unsaved work first. */
    quit(): Promise<void>;
  };
  readonly dialog: {
    /** Native folder picker; `null` when cancelled. */
    openProjectFolder(): Promise<string | null>;
    /**
     * Native "save as" picker for the exported file (WP-1M.08): starts at `defaultPath` (a full
     * path or just a file name) and offers the file type of `container` (MP4 when left out,
     * WP-2G.04b); resolves to the chosen path with that extension, `null` when cancelled.
     */
    chooseExportFile?(defaultPath: string, container?: string): Promise<string | null>;
  };
  /** OS notifications main shows (WP-2G.04b). */
  readonly notify?: {
    /**
     * An export finished: main shows the notification when Settings > Notifications asks for
     * it and Cutweave is in the background; resolves to whether it did.
     */
    exportFinished(notice: { readonly title: string; readonly body: string }): Promise<boolean>;
  };
  /** Reveals a file in the OS file manager (WP-1M.08: "Reveal in folder" after an export). */
  readonly shell?: {
    showItemInFolder(path: string): Promise<void>;
    /** Opens an exported file with the OS's app for it (WP-2G.04b); rejects when it cannot. */
    openFile?(path: string): Promise<void>;
    /** "Open settings folder" and "Open logs folder" (WP-1M.11). */
    openAppFolder?(which: "settings" | "logs"): Promise<void>;
  };
  /** App preferences, kept by main in `preferences.json` (WP-1M.11). */
  readonly prefs?: PrefsBridge;
  /** Settings > Agents and MCP (WP-1J.05). */
  readonly agents?: AgentsBridge;
  readonly edit?: {
    run(action: EditAction): Promise<void>;
  };
  /**
   * Main puts text on the OS clipboard (#248). The copy rows ask main instead of writing the
   * clipboard from the page, because the desktop shell grants the renderer no permission at all
   * and a page clipboard write is refused there. Absent in a plain `vite` run and in Vitest,
   * where the page's own `navigator.clipboard` is what there is.
   */
  readonly clipboard?: {
    writeText(text: string): Promise<void>;
  };
  readonly menu?: {
    onCommand(listener: (command: string) => void): () => void;
  };
  readonly recent?: {
    list(): Promise<readonly string[]>;
    add(path: string): Promise<void>;
    remove(path: string): Promise<void>;
    /** Forgets every recent project (Settings > General). */
    clear?(): Promise<void>;
  };
  readonly window?: {
    /** Tells main whether closing needs the editor's say (unsaved changes). */
    setDirty(dirty: boolean): Promise<void>;
    /**
     * Main wants to close the window and the project is dirty: settle it, then answer —
     * `confirmClose` when it is settled, `cancelClose` when it is not (issue #367). One of the two
     * always goes back, so main is never left holding a close nothing will answer.
     */
    onCloseRequested(listener: () => void): () => void;
    /** Closes the window without asking again. */
    confirmClose(): Promise<void>;
    /** The window stays open, and why (issue #367). Absent on a build older than this handshake. */
    cancelClose?(reason: CloseCancelReason, detail?: string): Promise<void>;
    toggleFullScreen?(): Promise<void>;
    /** The theme the page shows; the OS window controls (Windows, Linux) take its colors. */
    setTheme?(theme: "dark" | "light"): Promise<void>;
    /** Development builds only (main refuses otherwise). */
    reload?(): Promise<void>;
    /** Development builds only (main refuses otherwise). */
    toggleDevTools?(): Promise<void>;
    /** Development builds only: "Inspect element" at a point (main refuses otherwise). */
    inspectElement?(x: number, y: number): Promise<void>;
    /**
     * Keep on top for a detached panel's window, by its window name (ADR-0031); resolves to
     * whether main found that window.
     */
    setPopoutOnTop?(frame: string, on: boolean): Promise<boolean>;
  };
}

/**
 * Whether the page runs on macOS. There the desktop app keeps the native app menu (which sends
 * its commands as `menu.onCommand`) and the traffic lights; elsewhere the editor draws its own
 * menu bar and handles the shortcuts.
 */
export function isMacPlatform(
  nav: { readonly platform?: string } | undefined = typeof navigator === "undefined"
    ? undefined
    : navigator,
): boolean {
  return /mac/i.test(nav?.platform ?? "");
}

/** The desktop app shows a native menu (macOS): its accelerators, not the page, run commands. */
export function hasNativeMenu(desktop: DesktopBridge | null = desktopFromWindow()): boolean {
  return desktop?.menu !== undefined && isMacPlatform();
}

/** `window.cutweave` when the editor runs inside the desktop app, else `null`. */
export function desktopFromWindow(
  target: { cutweave?: DesktopBridge } = globalThis as never,
): DesktopBridge | null {
  return target.cutweave ?? null;
}

const SESSION_COMMANDS: readonly string[] = ["new", "open", "save", "saveAs", "undo", "redo"];

export function isSessionCommand(command: string): command is SessionMenuCommand {
  return SESSION_COMMANDS.includes(command);
}
