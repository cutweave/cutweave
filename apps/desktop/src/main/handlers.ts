// SPDX-License-Identifier: GPL-3.0-or-later
// Implementations of the allowlisted IPC channels (src/main/ipc.ts), with Electron injected.
// Arguments arrive already sender-checked and zod-validated.

import nodePath from "node:path";
import type { PreferenceKey } from "../../../../packages/preferences/src/index.ts";
import {
  type AboutInfo,
  type AgentConnectInfo,
  type AppFolder,
  type AppInfo,
  type CloseCancelRequest,
  type EditAction,
  type EngineConnection,
  type EngineStatus,
  EXPORT_CONTAINERS,
  type ExportContainer,
  type ExportNotice,
  type PrefsSnapshot,
  type ThemeId,
} from "../shared/api.ts";
import type { InvokeHandlers } from "./ipc.ts";
import { parseExternalUrl } from "./origins.ts";
import type { ImportOutcome } from "./preferences-store.ts";

export interface HandlerDeps {
  appInfo: AppInfo;
  /** Current engine status. */
  engineStatus(): EngineStatus;
  /** Port and UI token of the supervised engine; null when none is ready. */
  engineCredentials(): { port: number; token: string; generation: number } | null;
  chooseFolder(): Promise<string | null>;
  /** Recent projects kept by main (WP-1M.07). */
  recentProjects: {
    list(): string[];
    add(path: string): void;
    remove(path: string): void;
    clear(): void;
  };
  /** The preferences store (WP-1M.11); every write is validated against the shared schema. */
  prefs: {
    snapshot(): PrefsSnapshot;
    set(key: string, value: unknown): void;
    reset(keys: readonly PreferenceKey[]): void;
    exportText(only?: string): { text: string; count: number };
    importText(text: string, only?: string): ImportOutcome;
  };
  /** The native "save as" for exported settings; the chosen path or null. */
  chooseSettingsExportFile(defaultName: string): Promise<string | null>;
  /** The native open dialog for imported settings; the chosen path or null. */
  chooseSettingsImportFile(): Promise<string | null>;
  writeTextFile(file: string, text: string): void;
  /** The file's text, or null when it is unreadable or larger than `maxBytes`. */
  readTextFile(file: string, maxBytes: number): string | null;
  /** Shows the app's settings folder or logs folder in the OS file manager. */
  openAppFolder(which: AppFolder): Promise<void>;
  /** Settings > Agents and MCP (WP-1J.05). */
  agents: {
    /** The OS folder picker for a folder agents may use; the chosen path or null. */
    chooseFolder(): Promise<string | null>;
    /** The chosen folder resolved and checked (an existing folder), or not. */
    resolveFolder(chosen: string): { ok: true; folder: string } | { ok: false };
    /** The stored folders (`agents.allowed_folders`). */
    folders(): readonly string[];
    /** `folder` added to the stored folders (or why not), without storing it yet. */
    add(
      folders: readonly string[],
      folder: string,
    ):
      | { status: "added"; folder: string; folders: string[] }
      | { status: "exists"; folder: string }
      | { status: "full" }
      | { status: "invalid" };
    /** Stores the folders; resolves once the engine applied them (or was not running). */
    store(folders: readonly string[]): Promise<void>;
    connectInfo(): AgentConnectInfo;
  };
  /** The editor's unsaved-changes flag, for the window-close guard. */
  setWindowDirty(dirty: boolean): void;
  /** The editor settled unsaved changes: close the window without asking again. */
  confirmWindowClose(): void;
  /**
   * The editor did not settle them and says why (issue #367). The window stays open; this exists
   * so a held close always ends in an answer main can see, log and act on, rather than in silence.
   */
  cancelWindowClose(request: CloseCancelRequest): void;
  /** Shows the native multi-file picker; resolves to the chosen paths or null when cancelled. */
  chooseMediaFiles(): Promise<readonly string[] | null>;
  /** Shows the native multi-folder picker; resolves to the chosen paths or null when cancelled. */
  chooseMediaFolders(): Promise<readonly string[] | null>;
  /**
   * Shows the native "save as" for the export at `defaultPath`, offering the file type of
   * `container`; the chosen path or null.
   */
  chooseExportFile(defaultPath: string, container: ExportContainer): Promise<string | null>;
  showItemInFolder(path: string): void;
  /** `shell.openPath` on an exported file; resolves to the OS's error text, `""` when it opened. */
  openFile(path: string): Promise<string>;
  /**
   * An export finished: shows the OS notification when the person wants one and the app is in
   * the background; whether it was shown.
   */
  notifyExportFinished(notice: ExportNotice): boolean;
  /** `shell.openExternal`; only ever called with a validated `https:` URL. */
  openExternal(url: string): Promise<void>;
  // The title bar and in-app menu bar (WP-1M.09).
  /** Versions for Help > About. */
  about(): AboutInfo;
  /** File > Exit: `app.quit()` (the close guard settles unsaved changes first). */
  quit(): void;
  toggleFullScreen(): void;
  /** Recolors the OS window-controls overlay (Windows, Linux; nothing on macOS). */
  setTheme(theme: ThemeId): void;
  /**
   * Keep on top for the editor's detached-panel window named `frame` (ADR-0031); false when the
   * editor has no such window open.
   */
  setPopoutOnTop(frame: string, on: boolean): boolean;
  /** `webContents.cut()` and friends on the editor window's focused element. */
  editCommand(action: EditAction): void;
  /**
   * `clipboard.writeText`: the only way text from a copy row reaches the OS clipboard (#248).
   * The text arrives already bounded by the channel's schema.
   */
  writeClipboard(text: string): void;
  /** View > Reload and Toggle developer tools: present in unpackaged runs only. */
  dev?:
    | { reload(): void; toggleDevTools(): void; inspectElement(x: number, y: number): void }
    | undefined;
}

/** A development-only action asked for in a packaged build. */
export class DevOnlyError extends Error {
  constructor(channel: string) {
    super(`${channel} is only available in development builds`);
    this.name = "DevOnlyError";
  }
}

/** File-type filters of the media picker; "All files" stays last so nothing is out of reach. */
export const MEDIA_FILE_FILTERS: { name: string; extensions: string[] }[] = [
  {
    name: "Media",
    extensions: [
      ...["mp4", "mov", "m4v", "mkv", "webm", "avi"],
      ...["wav", "mp3", "m4a", "aac", "flac", "ogg", "opus"],
      ...["png", "jpg", "jpeg", "webp", "gif", "bmp", "tif", "tiff"],
    ],
  },
  { name: "All files", extensions: ["*"] },
];

/** The most paths one `media.import` takes (engine limit). */
export const MAX_MEDIA_PATHS = 256;
const MAX_PATH_LENGTH = 4096;

/** Keeps absolute, bounded, NUL-free, distinct paths, at most `MAX_MEDIA_PATHS`. */
export function validMediaPaths(paths: readonly unknown[]): string[] {
  const out = new Set<string>();
  for (const p of paths) {
    if (
      typeof p === "string" &&
      p.length > 0 &&
      p.length <= MAX_PATH_LENGTH &&
      !p.includes("\u0000") &&
      nodePath.isAbsolute(p)
    ) {
      out.add(p);
    }
    if (out.size === MAX_MEDIA_PATHS) break;
  }
  return [...out];
}

/** What the OS save dialog calls each export file type (its filter). */
const EXPORT_FILTER_NAMES: Readonly<Record<ExportContainer, string>> = {
  mp4: "MP4 video",
  mov: "QuickTime movie",
  gif: "GIF animation",
  wav: "WAV audio",
  mp3: "MP3 audio",
  m4a: "M4A audio",
  flac: "FLAC audio",
  ogg: "Ogg audio",
};

/** The save dialog's filter for an export: the file type the preset writes, and nothing else. */
export function exportFileFilters(
  container: ExportContainer,
): { name: string; extensions: string[] }[] {
  return [{ name: EXPORT_FILTER_NAMES[container], extensions: [container] }];
}

const EXTENSION_LENGTH = 5;

/**
 * The file the export dialog may send to the engine: absolute, bounded, ending in the
 * container's extension (`.mp4` unless another is asked for), which is added when missing.
 */
export function validExportPath(
  chosen: unknown,
  container: ExportContainer = "mp4",
): string | null {
  if (
    typeof chosen !== "string" ||
    chosen.length === 0 ||
    chosen.length > MAX_PATH_LENGTH - EXTENSION_LENGTH ||
    chosen.includes("\u0000") ||
    !nodePath.isAbsolute(chosen)
  ) {
    return null;
  }
  return chosen.toLowerCase().endsWith(`.${container}`) ? chosen : `${chosen}.${container}`;
}

/**
 * A path "Open file" may hand to the OS: absolute, bounded and of an export file type, so the
 * renderer can never make main start a program or a script. `null` otherwise.
 */
export function validOpenFilePath(path: unknown): string | null {
  if (
    typeof path !== "string" ||
    path.length === 0 ||
    path.length > MAX_PATH_LENGTH ||
    path.includes("\u0000") ||
    !nodePath.isAbsolute(path)
  ) {
    return null;
  }
  const extension = nodePath.extname(path).slice(1).toLowerCase();
  return (EXPORT_CONTAINERS as readonly string[]).includes(extension) ? path : null;
}

/** The most a settings file may hold: a few hundred bytes in practice. */
export const MAX_SETTINGS_FILE_BYTES = 256 * 1024;
export const SETTINGS_FILE_NAME = "cutweave-settings.json";
/** The file "Export shortcuts…" proposes (Settings > Keyboard shortcuts, WP-2H.05). */
export const SHORTCUTS_FILE_NAME = "cutweave-shortcuts.json";
const SHORTCUT_KEYS = "shortcuts.";

/** The `.json` file settings are exported to: absolute, bounded, ending in .json. */
export function validSettingsExportPath(chosen: unknown): string | null {
  if (
    typeof chosen !== "string" ||
    chosen.length === 0 ||
    chosen.length > MAX_PATH_LENGTH - 5 ||
    chosen.includes("\u0000") ||
    !nodePath.isAbsolute(chosen)
  ) {
    return null;
  }
  return /\.json$/i.test(chosen) ? chosen : `${chosen}.json`;
}

/** The file settings are imported from: absolute, bounded, NUL-free. */
export function validSettingsImportPath(chosen: unknown): string | null {
  return validMediaPaths([chosen])[0] ?? null;
}

export function createHandlers(deps: HandlerDeps): InvokeHandlers {
  return {
    "app:getInfo": () => deps.appInfo,
    "engine:getStatus": () => deps.engineStatus(),
    "engine:getConnection": (): EngineConnection | null => {
      const creds = deps.engineCredentials();
      if (creds === null) return null;
      return {
        port: creds.port,
        token: creds.token,
        generation: creds.generation,
        httpUrl: `http://127.0.0.1:${creds.port}`,
        wsUrl: `ws://127.0.0.1:${creds.port}/rpc`,
      };
    },
    "dialog:openProjectFolder": () => deps.chooseFolder(),
    "recent:list": () => deps.recentProjects.list(),
    "recent:add": (path) => {
      deps.recentProjects.add(path);
    },
    "recent:remove": (path) => {
      deps.recentProjects.remove(path);
    },
    "recent:clear": () => {
      deps.recentProjects.clear();
    },
    "window:setDirty": (dirty) => {
      deps.setWindowDirty(dirty);
    },
    "window:confirmClose": () => {
      deps.confirmWindowClose();
    },
    "window:cancelClose": (request) => {
      deps.cancelWindowClose(request);
    },
    "dialog:pickMediaFiles": async () => {
      const chosen = await deps.chooseMediaFiles();
      if (chosen === null) return null;
      // Re-check what comes back from the dialog layer: only plain, bounded, absolute paths leave.
      return validMediaPaths(chosen);
    },
    "dialog:pickMediaFolders": async () => {
      const chosen = await deps.chooseMediaFolders();
      if (chosen === null) return null;
      // The same re-check as for files: only plain, bounded, absolute paths leave.
      return validMediaPaths(chosen);
    },
    "dialog:chooseExportFile": async (defaultPath, container = "mp4") => {
      const chosen = await deps.chooseExportFile(defaultPath, container);
      // Re-check what comes back from the dialog layer: one bounded, absolute path, with the
      // container's extension.
      return validExportPath(chosen, container);
    },
    "shell:showItemInFolder": (path) => {
      deps.showItemInFolder(path);
    },
    "shell:openFile": async (path) => {
      const safe = validOpenFilePath(path);
      if (safe === null) throw new Error("refusing to open a file that is not an export");
      const problem = await deps.openFile(safe);
      if (problem !== "") throw new Error(problem);
    },
    "notify:exportFinished": (notice) => deps.notifyExportFinished(notice),
    "shell:openExternal": async (url) => {
      // Re-check at the point of use (defense in depth; the schema already did).
      const safe = parseExternalUrl(url);
      if (safe === null) throw new Error("refusing to open a non-https URL");
      await deps.openExternal(safe);
    },
    "app:about": () => deps.about(),
    "app:quit": () => {
      deps.quit();
    },
    "window:toggleFullScreen": () => {
      deps.toggleFullScreen();
    },
    "window:setTheme": (theme) => {
      deps.setTheme(theme);
    },
    "window:reload": () => {
      if (deps.dev === undefined) throw new DevOnlyError("window:reload");
      deps.dev.reload();
    },
    "window:toggleDevTools": () => {
      if (deps.dev === undefined) throw new DevOnlyError("window:toggleDevTools");
      deps.dev.toggleDevTools();
    },
    "window:inspectElement": (x, y) => {
      if (deps.dev === undefined) throw new DevOnlyError("window:inspectElement");
      deps.dev.inspectElement(x, y);
    },
    "window:setPopoutOnTop": ({ frame, on }) => deps.setPopoutOnTop(frame, on),
    "edit:run": (action) => {
      deps.editCommand(action);
    },
    "clipboard:writeText": (text) => {
      deps.writeClipboard(text);
    },
    "prefs:get": () => deps.prefs.snapshot(),
    "prefs:set": (key, value) => {
      deps.prefs.set(key, value);
    },
    "prefs:reset": (keys) => {
      deps.prefs.reset(keys as PreferenceKey[]);
    },
    "prefs:export": async (only) => {
      const chosen = validSettingsExportPath(
        await deps.chooseSettingsExportFile(
          only === "shortcuts" ? SHORTCUTS_FILE_NAME : SETTINGS_FILE_NAME,
        ),
      );
      if (chosen === null) return { status: "cancelled" };
      const { text, count } = deps.prefs.exportText(
        only === "shortcuts" ? SHORTCUT_KEYS : undefined,
      );
      deps.writeTextFile(chosen, text);
      return { status: "saved", path: chosen, count };
    },
    "prefs:import": async (only) => {
      const chosen = validSettingsImportPath(await deps.chooseSettingsImportFile());
      if (chosen === null) return { status: "cancelled" };
      const text = deps.readTextFile(chosen, MAX_SETTINGS_FILE_BYTES);
      if (text === null) return { status: "invalid", reason: "unreadable" };
      return deps.prefs.importText(text, only === "shortcuts" ? SHORTCUT_KEYS : undefined);
    },
    "shell:openAppFolder": async (which) => {
      await deps.openAppFolder(which);
    },
    "agents:addFolder": async () => {
      const chosen = await deps.agents.chooseFolder();
      if (chosen === null) return { status: "cancelled" };
      // Re-check what comes back from the dialog layer: one existing folder, resolved.
      const resolved = deps.agents.resolveFolder(chosen);
      if (!resolved.ok) return { status: "invalid" };
      const outcome = deps.agents.add(deps.agents.folders(), resolved.folder);
      if (outcome.status !== "added") return outcome;
      await deps.agents.store(outcome.folders);
      return { status: "added", folder: outcome.folder };
    },
    "agents:removeFolder": async (folder) => {
      const folders = deps.agents.folders();
      // Only a stored folder can be named; nothing is ever added this way.
      if (!folders.includes(folder)) return;
      await deps.agents.store(folders.filter((f) => f !== folder));
    },
    "agents:connectInfo": () => deps.agents.connectInfo(),
    "agents:copySetup": (client) => {
      const setup = deps.agents.connectInfo().setups.find((s) => s.client === client);
      if (setup === undefined) throw new Error("there is no command-line tool to set up");
      deps.writeClipboard(setup.text);
      return setup.text;
    },
  };
}
