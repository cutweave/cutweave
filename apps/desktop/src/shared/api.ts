// SPDX-License-Identifier: GPL-3.0-or-later
// Types of the narrow `window.cutweave` surface the preload exposes through `contextBridge`.
// Pure types: importable from main, preload and (later) the renderer. No generic `invoke`.

import type {
  PreferenceChanges,
  PreferenceMap,
  SkippedSetting,
} from "../../../../packages/preferences/src/index.ts";
import { NATIVE_MENU_COMMANDS } from "./generated/menu.ts";

/**
 * Lifecycle of the supervised engine process (arch §2, WP-1L.03):
 * `starting → ready → crashed → restarting → ready …`; `failed` after a start error that a
 * retry cannot fix, or after more than 3 crashes in 60 s (main then offers Restart / Quit);
 * `stopped` on quit; `unavailable` when there is no engine binary.
 */
export type EngineState =
  | "unavailable"
  | "starting"
  | "ready"
  | "crashed"
  | "restarting"
  | "failed"
  | "stopped";

/** Why the last engine process stopped or failed to start. Never contains a credential. */
export interface EngineErrorInfo {
  /**
   * The engine's error-line code (`project_locked`, `port_in_use`, `bad_handshake`, `usage`,
   * `gpu_init_failed`, `start_failed`, …) or the supervisor's own: `crashed` (exit after
   * ready), `ready_timeout`, `spawn_failed`, `recovery_failed`.
   */
  readonly code: string;
  readonly message: string;
  readonly exitCode?: number;
  readonly signal?: string;
  /** Who holds the project lock (`project_locked`, exit 10). */
  readonly holder?: { readonly pid: number; readonly host: string; readonly started: number };
  /** The engine panicked: what its crash marker (`crash-<pid>.json`) recorded. */
  readonly panic?: { readonly message: string; readonly location?: string };
}

/**
 * One subsystem of a **running** engine working in a reduced way, as `engine.degraded{subsystem,
 * reason}` and `rpc.hello`'s `degraded` report it (ADR-0051). Since the ready line no longer
 * waits for the GPU device, a machine that cannot open one arrives here rather than as exit 11,
 * so this is how the person is told the renderer is on the CPU instead of nothing at all.
 */
export interface EngineDegraded {
  /** `gpu`, `audio`, `media`, `cache`, `preview` or `playback`. */
  readonly subsystem: string;
  /** What failed, and what the engine does instead. */
  readonly reason: string;
}

/** Journal recovery main ran after a supervised restart (no prompt; arch §17). */
export interface EngineRecovery {
  /** The project document that was reopened. */
  readonly project: string;
  /** Transactions restored from the journal (0 when nothing was pending). */
  readonly applied: number;
  /**
   * Replay stopped at a record it could not read or apply, so that record and every record
   * after it were not restored. A torn tail does not set this (that record was never
   * acknowledged), nor does a restored transaction that broke a model invariant: see `invalid`.
   */
  readonly records_lost: boolean;
  /**
   * How many restored transactions left the project breaking one of the model's invariants
   * (#337): a bug in the engine, not damage to the file, and nothing was lost. Absent from an
   * engine built before the field existed.
   */
  readonly invalid?: number;
}

export interface EngineStatus {
  readonly state: EngineState;
  /** Control port while `ready`. */
  readonly port?: number;
  /** Human-readable reason for `unavailable` / `failed` / `crashed` / `restarting`. */
  readonly message?: string;
  /**
   * Engine launch counter since the app started (1 = the first engine). A higher value means
   * the engine restarted: fetch `getConnection()` again (the UI token is per engine launch and
   * the port may have changed), then resync.
   */
  readonly generation?: number;
  /** Why the previous engine stopped (`crashed`, `restarting`, `failed`, and `ready` after a restart). */
  readonly lastError?: EngineErrorInfo;
  /** While `ready` after a supervised restart: what the automatic journal recovery restored. */
  readonly recovery?: EngineRecovery;
  /** While `crashed`: the backoff before the next start, in ms. */
  readonly restartInMs?: number;
  /**
   * Subsystems of the running engine that work in a reduced way (ADR-0051), the GPU above all.
   * The engine is `ready`: this is a warning to show, not a failure. Absent when there is none.
   */
  readonly degraded?: readonly EngineDegraded[];
}

/** How the renderer reaches the engine. The token never leaves the preload closure's callers. */
export interface EngineConnection {
  readonly port: number;
  /**
   * UI credential of the current engine launch (arch §6): a new one after every restart.
   * Never put it in a URL, the DOM, storage or logs.
   */
  readonly token: string;
  readonly httpUrl: string;
  readonly wsUrl: string;
  /**
   * The engine launch this connection belongs to (`EngineStatus.generation`): a connection made
   * with a lower one was to an engine that has since restarted.
   */
  readonly generation: number;
}

/**
 * The short names the renderer has always listened for, for the registry commands the first
 * native menu had. The rest of the registry commands a menu lists go by their registry name.
 */
export const LEGACY_MENU_NAMES = {
  "edit.undo": "undo",
  "edit.redo": "redo",
  "project.save": "save",
  "project.save_as": "saveAs",
  "project.new": "new",
  "project.open": "open",
  "export.start": "export",
} as const;

type ListedCommand = (typeof NATIVE_MENU_COMMANDS)[number];

/** The name a registry command goes by on the `menu:command` channel. */
export type MenuCommand =
  | "settings"
  | "selectAll"
  | "workspace.save_layout_as"
  | {
      [K in ListedCommand]: K extends keyof typeof LEGACY_MENU_NAMES
        ? (typeof LEGACY_MENU_NAMES)[K]
        : K;
    }[ListedCommand];

/** The name of a registry command a native menu item sends. */
export function menuCommandName(command: ListedCommand): MenuCommand {
  return (
    command in LEGACY_MENU_NAMES
      ? LEGACY_MENU_NAMES[command as keyof typeof LEGACY_MENU_NAMES]
      : command
  ) as MenuCommand;
}

/**
 * Commands the native menu sends to the renderer (validated, allowlisted): the registry commands
 * the menus list (generated, `shared/generated/menu.ts`), Settings… and Select all. Only macOS has
 * a native menu; on Windows and Linux the editor draws its own menu bar (WP-1M.09).
 */
export const MENU_COMMANDS: readonly MenuCommand[] = [
  "settings",
  "selectAll",
  "workspace.save_layout_as",
  ...NATIVE_MENU_COMMANDS.map(menuCommandName),
];

/** The editor's themes: the OS window-controls overlay follows the one it shows (WP-1M.09). */
export const THEMES = ["dark", "light"] as const;
export type ThemeId = (typeof THEMES)[number];

/**
 * Keep on top for a detached panel's window (ADR-0031): `frame` is the window's name, which
 * dockview gives it as `<dock>-<group>`; `on` turns it on or off.
 */
export interface PopoutOnTopRequest {
  readonly frame: string;
  readonly on: boolean;
}

/** The preferences as the editor first sees them (WP-1M.11): every key's value and default. */
export interface PrefsSnapshot {
  readonly values: PreferenceMap;
  /** The defaults on this machine (a few depend on it, such as the Documents folder). */
  readonly defaults: PreferenceMap;
}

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

/** The folders "Open settings folder" and "Open logs folder" show in the OS file manager. */
export const APP_FOLDERS = ["settings", "logs"] as const;
export type AppFolder = (typeof APP_FOLDERS)[number];

/**
 * The file types an export writes (the engine's containers, WP-2G.04b): the save dialog offers
 * the preset's, and "Open file" opens only files of these types.
 */
export const EXPORT_CONTAINERS = ["mp4", "mov", "gif", "wav", "mp3", "m4a", "flac", "ogg"] as const;
export type ExportContainer = (typeof EXPORT_CONTAINERS)[number];

/** What the OS notification of a finished export says: plain text, written by the editor. */
export interface ExportNotice {
  readonly title: string;
  readonly body: string;
}
/** The longest title and body of an {@link ExportNotice}. */
export const MAX_NOTICE_TITLE = 120;
export const MAX_NOTICE_BODY = 400;

/** The agent hosts Settings > Agents and MCP has a copyable setup for (WP-1J.05). */
export const AGENT_CLIENTS = ["claude-code", "claude-desktop", "cursor", "codex", "stdio"] as const;
export type AgentClient = (typeof AGENT_CLIENTS)[number];

/** One client's setup: the text the person pastes (a command, JSON or TOML). */
export interface ClientSetup {
  readonly client: AgentClient;
  readonly text: string;
}

/**
 * How agents connect to this window (WP-1J.05): the bundled CLI they run (absolute; null when
 * this build has none, and then there are no setups) and each client's setup with the tool set
 * of `agents.client_profile`. No pid, port or token is ever part of it.
 */
export interface AgentConnectInfo {
  readonly cliPath: string | null;
  readonly setups: readonly ClientSetup[];
}

/** "Add folder…" in "Folders agents can use": what happened to the folder the person picked. */
export type AgentFolderResult =
  | { readonly status: "added"; readonly folder: string }
  | { readonly status: "exists"; readonly folder: string }
  | { readonly status: "full" }
  | { readonly status: "invalid" }
  | { readonly status: "cancelled" };

/**
 * Why the editor did **not** confirm a window close (issue #367). The close handshake has exactly
 * two answers — `window:confirmClose` or this — so a close main held can never end in silence.
 *
 * A closed list of codes rather than prose, for the reason ADR-0052 gives for `Invalid`'s reason
 * code: main has to decide what to do with the answer and must not do it by matching English. One
 * flat list with no family segment, because this is one channel of one handshake, not the whole
 * model. A client that meets a code it does not know treats it as "the close was refused" — the
 * same rule ADR-0052 states for an unfamiliar reason.
 *
 * - `cancelled`: the person chose Cancel in "Save changes to …?". The window stays open because
 *   that is what they asked for; nothing is wrong.
 * - `not_saved`: they chose Save and the project was not saved — the engine refused it, the
 *   project is read-only, or they backed out of the "Save project as" dialog.
 * - `not_discarded`: they chose Discard and a **running** engine refused to drop the changes.
 * - `engine_restart`: no engine could save or close the project, so the editor showed its "The
 *   engine stopped" notice and the person chose Restart engine. Main owns the supervisor, so this
 *   code is the request as well as the reason: `cancelWindowClose` restarts the engine.
 * - `internal_error`: the editor's own settle flow failed. The window stays open, and the person
 *   is told, because closing it would lose work for a reason nobody understands yet.
 *
 * The state issue #367 reported — no engine, unsaved edits — no longer ends in a refusal at all:
 * the editor tells the person and closes on their word (`window:confirmClose`), and the edits are
 * offered again from the recovery journal the next time the project opens.
 */
export const CLOSE_CANCEL_REASONS = [
  "cancelled",
  "not_saved",
  "not_discarded",
  "engine_restart",
  "internal_error",
] as const;
export type CloseCancelReason = (typeof CLOSE_CANCEL_REASONS)[number];

/**
 * The longest `detail` of a {@link CloseCancelRequest}. Short on purpose: the detail is one error
 * code or a truncated exception text for the quit log, never a message for a person, so main
 * never holds an unbounded string the renderer chose.
 */
export const MAX_CLOSE_CANCEL_DETAIL = 200;

/**
 * The editor's refusal of a held close (issue #367). `detail` is for the `[quit]` log only — the
 * refused command's error code, or a truncated exception text for `internal_error`. What the
 * person reads is the editor's own toast, in their language; main never renders this.
 */
export interface CloseCancelRequest {
  readonly reason: CloseCancelReason;
  // `| undefined` because the IPC schema's `.optional()` infers it, and the repo runs
  // `exactOptionalPropertyTypes`; the preload still omits the key rather than sending undefined.
  readonly detail?: string | undefined;
}

/**
 * Edit > Cut, Copy, Paste and Select all of the in-app menu bar: main runs them on the focused
 * element of the editor window, as the native menu's edit roles did (WP-1M.09).
 */
export const EDIT_ACTIONS = ["cut", "copy", "paste", "selectAll"] as const;
export type EditAction = (typeof EDIT_ACTIONS)[number];

/**
 * The longest text a copy row may put on the clipboard (#248). Generous for what the rows copy
 * — a path, a timecode, a setting key, the engine's diagnostics — and small enough that a
 * compromised renderer cannot make main hold a large string for it.
 */
export const MAX_CLIPBOARD_TEXT = 64 * 1024;

/** What Help > About shows (WP-1M.09). Versions only; nothing about the user or the machine. */
export interface AboutInfo {
  readonly name: string;
  readonly version: string;
  readonly electron: string;
  readonly chrome: string;
  readonly node: string;
  readonly v8: string;
  /** `win32 x64`, `darwin arm64`, … */
  readonly platform: string;
}

export interface AppInfo {
  readonly name: string;
  readonly version: string;
  readonly platform: NodeJS.Platform;
  /**
   * True only in unpackaged runs with `CUTWEAVE_TEST_HOOKS=1` (the e2e suites): the editor then
   * exposes its test handle (`window.__cutweaveEditor`). Absent otherwise.
   */
  readonly testHooks?: true;
  /**
   * True in unpackaged (development) runs: the View menu then offers Reload and Toggle developer
   * tools, whose channels refuse to run in packaged builds. Absent otherwise.
   */
  readonly dev?: true;
  /**
   * `jpeg` when `CUTWEAVE_PREVIEW=jpeg` forces the reduced preview path (still frames from the
   * engine's `/media/frame`, used on CI machines without a GPU; WP-1M.04). Absent otherwise.
   */
  readonly preview?: "jpeg";
}

export type PreviewPixelFormat = "rgba8" | "nv12";

/**
 * One preview frame from the SHM ring (WP-1H.03). `bytes` is the slot payload exactly as the
 * engine published it: rows may be padded (use `stride`; NV12's UV plane starts at `plane1Offset`).
 * Through `contextBridge` it is a structured clone, i.e. a second full copy: present from the
 * preload's present loop (`startPresenting`) and use this only for tests and thumbnails.
 */
export interface PreviewFrame {
  /** Presentation timestamp in flicks. */
  readonly pts: number;
  readonly duration: number;
  /** Strictly increasing, also across successor rings. */
  readonly seq: number;
  readonly width: number;
  readonly height: number;
  readonly format: PreviewPixelFormat;
  readonly bytes: ArrayBuffer;
  readonly stride: number;
  readonly plane1Offset: number;
  readonly plane1Stride: number;
  /** Reduced-size scrub preview; a full-size frame of the same `pts` follows. */
  readonly lowres: boolean;
  readonly rev: number;
  readonly configGen: number;
  readonly renderAgeMs: number;
  readonly publishAgeMs: number;
}

export interface PreviewClock {
  /** Audio clock in flicks (extrapolated to now), or null when the engine runs on the null clock. */
  readonly ptsFlicks: number | null;
  readonly state?: "stopped" | "playing" | "scrubbing";
  /** Rate in thousandths: 1000 = 1x, negative = reverse. */
  readonly rateMilli?: number;
}

/** Static facts about the ring the preload has open. */
export interface PreviewRingInfo {
  readonly name: string;
  readonly epoch: string;
  readonly writerPid: number;
  readonly slotCount: number;
  readonly slotCapacity: number;
}

/**
 * Liveness and progress of the ring. `ended` means the mapping is released: the writer closed
 * the ring, sent no heartbeat for 500 ms, or the ring moved twice before it could be followed
 * (`successor-gone`); ask the engine for its current ring and `open` it again.
 */
export interface PreviewStatus {
  readonly state: "live" | "starting" | "ended";
  readonly alive: boolean;
  readonly reason?:
    | "writer-closed"
    | "heartbeat-stale"
    | "successor-gone"
    | "successor-rejected"
    | "closed";
  readonly name?: string;
  readonly heartbeatAgeMs?: number;
  readonly writeIndex: number;
  readonly lastSeq: number;
  /** Times the ring moved to a larger successor. */
  readonly switches: number;
  readonly tornRetries: number;
  readonly framesDropped: number;
  readonly configGen: number;
  readonly previewWidth: number;
  readonly previewHeight: number;
}

export type PreviewWaitResult = "frame" | "changed" | "ended" | "timeout";

/** Counters of the preload present loop (small plain values; pixels never cross the bridge). */
export interface PresentStats {
  readonly running: boolean;
  readonly framesPresented: number;
  /** Frames the engine published that were never presented (gaps in `seq`). */
  readonly seqGaps: number;
  readonly lastSeq: number;
  readonly lastPts: number;
  readonly lastWidth: number;
  readonly lastHeight: number;
  readonly lastFormat: PreviewPixelFormat | null;
  /** Frames presented in the last second. */
  readonly presentFps: number;
  /** Ticks that threw (ring closed or corrupt). */
  readonly errors: number;
  readonly lastError: string | null;
  /** Display ticks (`requestAnimationFrame` callbacks) since the loop started. */
  readonly ticks: number;
  /** Ticks in the last second: the rate the canvas is refreshed at. */
  readonly tickFps: number;
  /** Ticks that came more than 1.5 display frames (25 ms) after the previous one. */
  readonly longTicks: number;
  /** The attached presenter (`webgpu`) or `none` (frames are counted but not drawn). */
  readonly presenter: "webgpu" | "none";
  /** Frames the presenter failed to upload or draw. */
  readonly presenterErrors: number;
  /** The presenter's GPU device was lost: nothing is drawn any more. */
  readonly presenterLost: boolean;
  readonly presenterError: string | null;
}

/** Result of `preview.attachCanvas`. */
export type AttachCanvasResult =
  | {
      readonly ok: true;
      /** The WebGPU adapter, e.g. `nvidia / ampere / NVIDIA GeForce RTX 3060`. */
      readonly adapter: string;
      /** The upload path (Spike S1's choice). */
      readonly upload: "writeTexture";
    }
  | {
      readonly ok: false;
      readonly reason:
        | "no-addon"
        | "bad-canvas"
        | "no-webgpu"
        | "no-adapter"
        | "no-context"
        | "device-failed";
      readonly message: string;
    };

export interface PresentOptions {
  /**
   * Clock margin: present the newest frame with `pts <= audioClock - latencyMs` (default 20,
   * the value Spike S1 measured as skip-free at 60 fps).
   */
  readonly latencyMs?: number;
}

/** Unsubscribe function returned by every `on*` subscription. */
export type Unsubscribe = () => void;

export interface CutweaveApi {
  readonly app: {
    getInfo(): Promise<AppInfo>;
    /** Versions for Help > About (the editor draws the dialog). */
    about(): Promise<AboutInfo>;
    /** File > Exit: quit the app; unsaved changes are settled first (the close guard asks). */
    quit(): Promise<void>;
  };
  readonly engine: {
    /** Null until the engine is ready (or when no engine is available). */
    getConnection(): Promise<EngineConnection | null>;
    getStatus(): Promise<EngineStatus>;
    onStatus(listener: (status: EngineStatus) => void): Unsubscribe;
  };
  /**
   * Frame bridge to the engine's SHM preview ring (WP-1H.03; transport (a): the addon lives in the
   * main window's non-sandboxed preload). Throws `ERR_BRIDGE_UNAVAILABLE` when the addon could not
   * be loaded; ring errors carry an `ERR_RING_*` code at the start of their message.
   */
  readonly preview: {
    isAvailable(): boolean;
    /** Open the ring the engine announced (name and epoch); replaces any open ring. */
    open(ringName: string, epoch: string): PreviewRingInfo;
    /** The newest frame not returned yet (optionally with `pts <= maxPtsFlicks`), or null. */
    getLatestFrame(maxPtsFlicks?: number): PreviewFrame | null;
    /** Resolves after at most `timeoutMs` when a new frame arrives or the ring changes state. */
    waitForFrame(timeoutMs: number): Promise<PreviewWaitResult>;
    getClock(): PreviewClock;
    getStatus(): PreviewStatus;
    /** Start the present loop in the preload (clock-scheduled frame choice). */
    startPresenting(options?: PresentOptions): void;
    /**
     * Draw presented frames into `canvas` with WebGPU (WP-1M.04): the preload creates the device
     * and the canvas's `webgpu` context and uploads each frame itself, so pixels never cross the
     * bridge. Replaces a canvas attached before. Resolves `{ok: false, reason}` when WebGPU cannot
     * present here (the page then falls back to JPEG frames).
     */
    attachCanvas(canvas: HTMLCanvasElement): Promise<AttachCanvasResult>;
    /** Release the canvas and its GPU device; frames are counted but not drawn. */
    detachCanvas(): void;
    /** Draw the last frame again (the page resized the canvas, which cleared it). */
    redraw(): boolean;
    stopPresenting(): void;
    getPresentStats(): PresentStats | null;
    close(): void;
  };
  readonly menu: {
    onCommand(listener: (command: MenuCommand) => void): Unsubscribe;
  };
  readonly dialog: {
    /** Native folder picker; resolves to the chosen path or null when cancelled. */
    openProjectFolder(): Promise<string | null>;
    /**
     * Native multi-file picker for media import (WP-1M.03). Resolves to the absolute paths the
     * user chose (at most 256) or null when cancelled; the paths are then sent to `media.import`.
     */
    pickMediaFiles(): Promise<string[] | null>;
    /**
     * Native multi-folder picker for importing folders (WP-2F.09). Resolves to the absolute
     * paths the user chose (at most 256) or null when cancelled; they are sent to `media.import`,
     * which walks them.
     */
    pickMediaFolders(): Promise<string[] | null>;
    /**
     * Native "save as" for the exported file (WP-1M.08), starting at `defaultPath` (a full path
     * or a file name) and offering the file type of `container` (MP4 when left out, WP-2G.04b).
     * Resolves to the chosen absolute path with that type's extension, or null when cancelled.
     */
    chooseExportFile(defaultPath: string, container?: ExportContainer): Promise<string | null>;
  };
  readonly files: {
    /**
     * The filesystem path of a `File` dropped from the OS (`webUtils.getPathForFile`, run in the
     * preload), or `""` when it has none (not a file on disk). The renderer validates the paths
     * it sends on to `media.import`; the engine decides what it may read.
     */
    pathForFile(file: File): string;
  };
  /** Recent projects, newest first, kept by main (WP-1M.07). Paths are absolute. */
  readonly recent: {
    list(): Promise<readonly string[]>;
    add(path: string): Promise<void>;
    remove(path: string): Promise<void>;
    /** Forgets every recent project, including the ones the list is too short to show. */
    clear(): Promise<void>;
  };
  /**
   * Closing the window with unsaved changes (WP-1M.07): the editor reports whether the project is
   * dirty; main then holds a close request, asks the editor (`onCloseRequested`) and closes only
   * after `confirmClose`. Every asked close is answered: `confirmClose`, or `cancelClose` with the
   * reason the window stays open (issue #367) — never silence.
   */
  readonly window: {
    setDirty(dirty: boolean): Promise<void>;
    onCloseRequested(listener: () => void): Unsubscribe;
    confirmClose(): Promise<void>;
    /** The other answer to `onCloseRequested`: the window stays open, and why (issue #367). */
    cancelClose(reason: CloseCancelReason, detail?: string): Promise<void>;
    /** View > Toggle full screen (F11). */
    toggleFullScreen(): Promise<void>;
    /** The theme the editor shows: the OS window-controls overlay takes its colors (Windows, Linux). */
    setTheme(theme: ThemeId): Promise<void>;
    /** View > Reload; development builds only (refused when packaged). */
    reload(): Promise<void>;
    /** View > Toggle developer tools; development builds only (refused when packaged). */
    toggleDevTools(): Promise<void>;
    /** "Inspect element" of the context-menu host at a point of the page; development builds only. */
    inspectElement(x: number, y: number): Promise<void>;
    /**
     * Keep on top for a detached panel's window this editor opened (ADR-0031), named by its
     * window name. Resolves to whether such a window was open.
     */
    setPopoutOnTop(frame: string, on: boolean): Promise<boolean>;
  };
  /** Edit > Cut, Copy, Paste, Select all on the focused element (WP-1M.09). */
  readonly edit: {
    run(action: EditAction): Promise<void>;
  };
  /**
   * The OS clipboard, written by main (#248). The copy rows go through here rather than the
   * page's own `navigator.clipboard`, because the renderer is granted no permission at all
   * (`ALLOWED_PERMISSIONS` is empty, see SECURITY-MODEL.md) and a clipboard write from the page
   * is therefore refused. Main takes plain text and nothing else; rejects when it is too long.
   */
  readonly clipboard: {
    writeText(text: string): Promise<void>;
  };
  /**
   * The preferences store (WP-1M.11): `preferences.json` in the user-data folder, owned by main.
   * The editor reads a snapshot, writes one key at a time (main validates each against the one
   * shared schema) and hears every change, from this window or an import.
   */
  readonly prefs: {
    get(): Promise<PrefsSnapshot>;
    set(key: string, value: unknown): Promise<void>;
    /** Puts these keys back to their defaults. */
    reset(keys: readonly string[]): Promise<void>;
    /** Asks for a file with the native save dialog and writes the app preferences to it. */
    exportToFile(only?: "shortcuts"): Promise<PrefsExportResult>;
    /** Asks for a file with the native open dialog and applies its valid keys. */
    importFromFile(only?: "shortcuts"): Promise<PrefsImportResult>;
    onChanged(listener: (changes: PreferenceChanges) => void): Unsubscribe;
  };
  /**
   * Settings > Agents and MCP (WP-1J.05). Folders are added only with main's own folder picker,
   * so the page never names a path agents may use; removing one names a stored folder (anything
   * else changes nothing). Each change reaches the engine before the call resolves.
   */
  readonly agents: {
    /** Shows the OS folder picker and adds the chosen folder (resolved) to the list. */
    addFolder(): Promise<AgentFolderResult>;
    /** Removes this stored folder from the list. */
    removeFolder(folder: string): Promise<void>;
    /** The bundled CLI and the client setups with the current tool set. */
    connectInfo(): Promise<AgentConnectInfo>;
    /** Puts this client's setup on the clipboard (main builds it); resolves to the text. */
    copySetup(client: AgentClient): Promise<string>;
  };
  readonly notify: {
    /**
     * An export finished: main shows an OS notification when the person asked for one
     * (Settings > Notifications, `notify.export_done`) and Cutweave is in the background.
     * Resolves to whether it was shown. Clicking it brings the window back.
     */
    exportFinished(notice: ExportNotice): Promise<boolean>;
  };
  readonly shell: {
    /** "Open settings folder" and "Open logs folder": shows one of the app's own folders. */
    openAppFolder(which: AppFolder): Promise<void>;
    showItemInFolder(path: string): Promise<void>;
    /**
     * Opens an exported file with the OS's app for it ("Open file" on a finished export,
     * WP-2G.04b). Main opens only absolute paths of an export file type (`EXPORT_CONTAINERS`);
     * rejects when the path is not one or the OS could not open it.
     */
    openFile(path: string): Promise<void>;
    /**
     * Open an `https:` link in the OS browser. Main re-validates the URL (https only, no
     * credentials); the app itself never navigates away from `app://cutweave`.
     */
    openExternal(url: string): Promise<void>;
  };
}
