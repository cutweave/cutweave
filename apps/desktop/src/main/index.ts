// SPDX-License-Identifier: GPL-3.0-or-later
// Electron main process entry. Wires: the hardened app:// protocol (CSP per response), session
// and webContents hardening, the window factory, validated IPC, the application menu (native on
// macOS only; the editor draws its own on Windows and Linux, WP-1M.09) and the engine supervisor.
// Security controls: WP-1L.02, see SECURITY-MODEL.md.
// Supervision, restart and the failed dialog: WP-1L.03 (src/main/engine/supervisor.ts).

import { mkdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import path from "node:path";
import {
  app,
  BrowserWindow,
  clipboard,
  type DidCreateWindowDetails,
  dialog,
  ipcMain,
  Menu,
  Notification,
  nativeTheme,
  net,
  protocol,
  screen,
  session,
  shell,
  type WebContents,
  type WebPreferences,
} from "electron";
import {
  type InterfaceScale,
  type PreferenceKey,
  resolveTheme,
  zoomFactorFor,
} from "../../../../packages/preferences/src/index.ts";
import type { EditAction, EngineStatus, ThemeId } from "../shared/api.ts";
import {
  addFolder,
  clientSetups,
  engineAllowRoots,
  resolveChosenFolder,
  resolveCliPath,
} from "./agents.ts";
import {
  APP_ORIGIN,
  APP_SCHEME,
  registerAppProtocol,
  registerPluginProtocolStub,
} from "./app-protocol.ts";
import { CloseGuard } from "./close-guard.ts";
import { appResponseHeaders, buildCsp } from "./csp.ts";
import { type EngineFailedChoice, showEngineFailedDialog } from "./engine/failed-dialog.ts";
import { devAllowRoots, preferenceEngineArgs, resolveEngineLaunch } from "./engine/launch.ts";
import { pickFreePort } from "./engine/ports.ts";
import { EngineSupervisor } from "./engine/supervisor.ts";
import { notifyExportFinished } from "./export-notice.ts";
import { FocusGroup } from "./focus-group.ts";
import { createHandlers, exportFileFilters, MEDIA_FILE_FILTERS } from "./handlers.ts";
import { type HardeningContext, hardenSession, hardenWebContents } from "./hardening.ts";
import { applyInterfaceScale, cssToScreen, titleBarHeightFor } from "./interface-scale.ts";
import { createSenderCheck, registerIpc } from "./ipc.ts";
import { applicationMenuTemplate } from "./menu.ts";
import {
  editTargetId,
  fitPopout,
  isFilledPopoutTitle,
  livePopoutProblem,
  POPOUT_FILL_TIMEOUT_MS,
  popoutRefusal,
  popoutWindowOptions,
} from "./popout.ts";
import { PreferencesStore } from "./preferences-store.ts";
import { forcedPreviewPath } from "./preview-path.ts";
import { RecentProjects } from "./recent-projects.ts";
import { installTestHooks, shouldInstallTestHooks } from "./test-hooks.ts";
import { hasThemedOverlay, titleBarOverlay, trafficLightPosition } from "./title-bar.ts";
import { createMainWindow } from "./window.ts";
import { assertWindowPreferences, WindowPolicyError } from "./window-policy.ts";
import {
  createWindow,
  popoutNamed,
  popoutsOf,
  registerPopout,
  type WindowFactoryContext,
  windowKindOf,
  windowsOfKind,
} from "./windows.ts";

// Must run before `ready`. Deliberately no `bypassCSP` and no `allowServiceWorkers`.
protocol.registerSchemesAsPrivileged([
  { scheme: APP_SCHEME, privileges: { standard: true, secure: true, supportFetchAPI: true } },
]);

// Tests and dev runs isolate profile data with CUTWEAVE_USER_DATA.
if (process.env.CUTWEAVE_USER_DATA) app.setPath("userData", process.env.CUTWEAVE_USER_DATA);

const isDev = !app.isPackaged;
const bundleDir = path.join(__dirname, "..");
const devServerUrl = isDev ? process.env.CUTWEAVE_DEV_URL : undefined;
const devServerOrigin = devServerUrl === undefined ? undefined : new URL(devServerUrl).origin;

/** Engine port chosen by main at launch; the CSP is built from it on every app:// response. */
let enginePort: number | null = null;
let supervisor: EngineSupervisor | null = null;
let engineStatus: EngineStatus = { state: "unavailable", message: "no engine binary found" };
let mainWindow: BrowserWindow | null = null;
/** Unsaved-changes guard of the editor window (WP-1M.07). */
const closeGuard = new CloseGuard();
/** Recent projects; created once the profile folder is final (`app.whenReady`). */
let recentProjects: RecentProjects | null = null;
/** The preferences (WP-1M.11); created with the recent list, before the first window. */
let preferences: PreferencesStore | null = null;
let openExternal = (url: string): Promise<void> => shell.openExternal(url);
/** Asks Restart / Quit when the engine is `failed`; the e2e hooks answer it instead. */
let askEngineFailed = (status: EngineStatus): Promise<EngineFailedChoice> =>
  showEngineFailedDialog(dialog, mainWindow, status, supervisor?.project ?? null);

const factory: WindowFactoryContext = {
  isDev,
  devServerOrigin,
  preloadPath: path.join(bundleDir, "preload", "index.cjs"),
};
const hardening: HardeningContext = {
  isDev,
  devServerOrigin,
  enginePort: () => enginePort,
  // Detached panels (ADR-0031): an editor window's `window.open` of `popout.html` is the one
  // window a page may open; it gets the popout policy (no preload) in the theme's frame color.
  popouts: {
    isEditor: (contents) => windowKindOf(contents) === "editor",
    isPopout: (contents) => windowKindOf(contents) === "popout",
    options: () => popoutWindowOptions(factory, titleBarOverlay(currentTheme()).color),
    created: (child, details, opener) => adoptPopout(child, details, opener),
  },
};

/**
 * The engine's focus record counts the editor window and its detached panels' windows as one
 * (ADR-0021, ADR-0031): the focus moving between them is not reported.
 */
/** Whether the editor window or one of its detached panels' windows has the focus now. */
function editorFocused(): boolean {
  const focused = BrowserWindow.getFocusedWindow();
  const editor = liveWindow();
  if (focused === null || editor === null) return false;
  return focused.id === editor.id || popoutsOf(editor.webContents).some((w) => w.id === focused.id);
}

const focusGroup = new FocusGroup({
  report: (focused) => supervisor?.setWindowFocused(focused),
  anyFocused: editorFocused,
});

/**
 * A detached panel's window that Electron just created for an editor window (ADR-0031). It is
 * checked again (the request, the options and the live webPreferences: no preload, the editor's
 * process) and destroyed if anything differs; then it is registered as a `popout`, kept on a
 * connected display, and its focus counts as the editor's.
 */
function adoptPopout(
  child: BrowserWindow,
  details: DidCreateWindowDetails,
  opener: WebContents,
): void {
  try {
    const refusal = popoutRefusal(
      {
        url: details.url,
        frameName: details.frameName,
        openerIsEditor: windowKindOf(opener) === "editor",
      },
      hardening,
    );
    if (refusal !== null) throw new WindowPolicyError(`popout window: ${refusal}`);
    assertWindowPreferences("popout", details.options.webPreferences ?? {}, factory);
    // What the window really got: Electron's record of the applied webPreferences (an
    // undocumented getter it keeps for its own popups). It holds the sandbox, Node and isolation
    // but not the preload, which the options check above covers; where it is missing, the
    // options are the check.
    const lastPrefs = (
      child.webContents as { getLastWebPreferences?: () => WebPreferences | null }
    ).getLastWebPreferences?.();
    const live = lastPrefs === undefined ? null : livePopoutProblem(lastPrefs);
    if (live !== null) throw new WindowPolicyError(`popout window: ${live}`);
  } catch (error) {
    console.warn(
      `[security] popout window refused: ${error instanceof Error ? error.message : error}`,
    );
    child.destroy();
    return;
  }
  registerPopout(child, opener, details.frameName);
  child.setMenuBarVisibility(false);
  // The same interface scale as the editor (WP-2H.09), now and whenever its page loads.
  const scale = currentScale();
  applyInterfaceScale(child.webContents, scale);
  child.webContents.on("did-finish-load", () =>
    applyInterfaceScale(child.webContents, currentScale()),
  );
  // Its saved bounds may be on a monitor that is gone, or larger than any left. The editor
  // asked for the size in its own CSS pixels (the panel's box, or the `innerWidth` and
  // `innerHeight` dockview saved) and Chromium took them as screen points: at another interface
  // scale the same page needs that many times the points.
  const outer = child.getBounds();
  const content = child.getContentBounds();
  const fitted = fitPopout(
    {
      x: outer.x,
      y: outer.y,
      width: cssToScreen(content.width, scale),
      height: cssToScreen(content.height, scale),
    },
    screen.getAllDisplays().map((d) => d.workArea),
  );
  if (fitted.width !== content.width || fitted.height !== content.height) {
    child.setContentSize(fitted.width, fitted.height);
  }
  if (fitted.x === undefined) child.center();
  child.on("focus", () => focusGroup.focus());
  child.on("blur", () => focusGroup.blur());
  showWhenFilled(child);
}

/**
 * A popout opens hidden and is shown once the editor has moved its panels in, which it says by
 * titling the window after them (WP-2H.15): an empty window is never on screen. One the editor
 * never fills (a failed open) is closed unseen.
 */
function showWhenFilled(child: BrowserWindow): void {
  let shown = false;
  const timer = setTimeout(() => {
    if (shown || child.isDestroyed()) return;
    console.warn("[popout] the editor never filled a detached window; it was closed unseen");
    child.close();
  }, POPOUT_FILL_TIMEOUT_MS);
  const show = (): void => {
    if (shown || child.isDestroyed()) return;
    shown = true;
    clearTimeout(timer);
    child.show();
  };
  child.webContents.on("page-title-updated", (_event, title) => {
    if (isFilledPopoutTitle(title)) show();
  });
  if (isFilledPopoutTitle(child.webContents.getTitle())) show();
  child.once("closed", () => clearTimeout(timer));
}

// Every webContents (windows, devtools, anything created later) gets the guards, and every
// session the permission/request policy, before any content loads.
app.on("web-contents-created", (_event, contents) => hardenWebContents(contents, hardening));
app.on("session-created", (ses) => hardenSession(ses, hardening));

/** The editor window, while it is open and not being torn down. */
function liveWindow(): BrowserWindow | null {
  return mainWindow !== null && !mainWindow.isDestroyed() ? mainWindow : null;
}

/** Edit > Cut, Copy, Paste, Select all: what the native menu's edit roles call. */
function runEditCommand(action: EditAction): void {
  const editor = liveWindow();
  if (editor === null) return;
  // The editor window, or the detached panel's window of this editor that has the focus.
  const popouts = popoutsOf(editor.webContents);
  const targetId = editTargetId(
    editor.id,
    popouts.map((w) => w.id),
    BrowserWindow.getFocusedWindow()?.id ?? null,
  );
  const contents = (targetId === editor.id ? editor : popouts.find((w) => w.id === targetId))
    ?.webContents;
  if (contents === undefined) return;
  switch (action) {
    case "cut":
      contents.cut();
      return;
    case "copy":
      contents.copy();
      return;
    case "paste":
      contents.paste();
      return;
    case "selectAll":
      contents.selectAll();
      return;
  }
}

/** The person's Documents folder; `<home>/Documents` where the OS has none to give. */
function documentsFolder(): string {
  try {
    return app.getPath("documents");
  } catch {
    return path.join(app.getPath("home"), "Documents");
  }
}

/** The theme the editor shows for the preferences: `system` follows the OS. */
function currentTheme(): ThemeId {
  return resolveTheme(
    preferences?.get("appearance.theme") ?? "dark",
    nativeTheme.shouldUseDarkColors,
  );
}

/** Settings > Appearance > Interface scale, in percent (WP-2H.09). */
function currentScale(): InterfaceScale {
  return preferences?.get("appearance.scale") ?? 100;
}

/** The top bar's height on screen: the `toolbar` token of the density, at the interface scale. */
function currentTitleBarHeight(): number {
  return titleBarHeightFor(currentScale(), preferences?.get("appearance.density") ?? "standard");
}

/**
 * Applies the interface scale to the editor window and its detached panels' windows, and keeps
 * the OS window controls as tall as the top bar (WP-2H.09). Called when the scale or the density
 * changes and when the editor's page has loaded.
 */
function applyAppearance(): void {
  const editor = liveWindow();
  if (editor === null) return;
  const scale = currentScale();
  applyInterfaceScale(editor.webContents, scale);
  for (const popout of popoutsOf(editor.webContents)) {
    applyInterfaceScale(popout.webContents, scale);
  }
  const height = currentTitleBarHeight();
  if (hasThemedOverlay(process.platform)) {
    editor.setTitleBarOverlay(titleBarOverlay(currentTheme(), height));
  } else {
    editor.setWindowButtonPosition(trafficLightPosition(height));
  }
}

/** Status to every editor window (never the token: that is `engine:getConnection` only). */
function setEngineStatus(status: EngineStatus): void {
  engineStatus = status;
  for (const win of windowsOfKind("editor")) win.webContents.send("engine:status", status);
}

/** Initial port: the OS's choice; unpackaged runs may pin it (tests force a taken port). */
async function chooseInitialPort(): Promise<number> {
  const pinned = Number(process.env.CUTWEAVE_DEV_ENGINE_PORT);
  if (isDev && Number.isInteger(pinned) && pinned > 0 && pinned < 65_536) return pinned;
  return pickFreePort();
}

/**
 * Supervise the engine (WP-1L.03). The port was chosen before the first window loaded, so the
 * CSP already names it; when the supervisor has to move to another port, the CSP follows at
 * once and the editor windows reload as soon as the engine on the new port is ready.
 */
function superviseEngine(
  launch: NonNullable<ReturnType<typeof resolveEngineLaunch>>,
  port: number,
  allowRoots: () => readonly string[],
): EngineSupervisor {
  let reloadOnReady = false;
  const sup = new EngineSupervisor({
    launch,
    port,
    // The editor's origin (and the Vite dev server's in dev) may open the engine's socket.
    extraArgs: [
      "--allow-origin",
      APP_ORIGIN,
      ...(devServerOrigin === undefined ? [] : ["--allow-origin", devServerOrigin]),
      // This computer's preferences that are launch flags (the cache folder, WP-1D.08). The
      // development folders of CUTWEAVE_ENGINE_ALLOW_ROOTS go with the person's folders through
      // `allowRoots` below (WP-1J.05), so they are not repeated here.
      ...preferenceEngineArgs({ cacheFolder: preferences?.get("cache.folder") ?? "" }),
      // The person's export presets (WP-2G.04b) live beside the preferences, so a saved preset
      // is still there the next time Cutweave starts; the engine makes the folder when it saves.
      "--presets-dir",
      path.join(app.getPath("userData"), "export-presets"),
    ],
    // Folders agents may use (WP-1J.05): `--allow-root` at every start and restart.
    allowRoots,
    clientVersion: app.getVersion(),
    onPortChange: (next) => {
      enginePort = next;
      reloadOnReady = true;
    },
    log: (message) => console.warn(`[engine] ${message}`),
  });
  sup.onStatus((status) => {
    setEngineStatus(status);
    if (status.state === "ready" && reloadOnReady) {
      reloadOnReady = false;
      for (const win of windowsOfKind("editor")) win.webContents.reload();
    }
    if (status.state === "failed") {
      void askEngineFailed(status).then((choice) => {
        if (choice === "restart") void sup.restart();
        else app.quit();
      });
    }
  });
  return sup;
}

/**
 * One timestamped line for the steps of quitting. A quit that does not finish is otherwise
 * invisible (issue #305: a report of one could not say whether the window, the engine or
 * Chromium's own teardown was the slow part), so the steps are logged where they stay in the
 * field, not only in a debug build.
 */
function logQuit(step: string): void {
  console.warn(`[quit] ${new Date().toISOString()} ${step}`);
}

function openWindow(): void {
  mainWindow = createMainWindow({
    stateFile: path.join(app.getPath("userData"), "window-state.json"),
    url: devServerUrl ?? `${APP_ORIGIN}/`,
    factory,
    // Read before the window exists, so its frame and controls open in the right colors.
    theme: currentTheme(),
    // The interface scale and the density's top bar height (WP-2H.09): the first frame has them.
    zoomFactor: zoomFactorFor(currentScale()),
    titleBarHeight: currentTitleBarHeight(),
  });
  // Chromium keeps a zoom per origin; after every load the window has the chosen one.
  mainWindow.webContents.on("did-finish-load", applyAppearance);
  closeGuard.reset();
  // With unsaved changes the editor settles them first (Save / Discard / Cancel); it answers
  // with `window:confirmClose`, which closes the window again and lets this through.
  mainWindow.on("close", (event) => {
    const win = mainWindow;
    if (win === null || win.isDestroyed()) return;
    const alive = !win.webContents.isDestroyed() && !win.webContents.isCrashed();
    if (closeGuard.holds(alive)) {
      event.preventDefault();
      logQuit("held for unsaved changes; the editor is asked");
      win.webContents.send("window:closeRequested", true);
      return;
    }
    // The editor reported unsaved changes only after the quit passed its point of no return
    // (`CloseGuard.releaseForQuit`): it is not asked, since no engine is left to settle them
    // against. The step is logged because the run that found #343 could only be read from these
    // lines.
    if (closeGuard.dirty) {
      logQuit("closing with unsaved changes that were reported after the quit began");
    }
  });
  // The engine records when its window last had the focus, so an agent that does not name an
  // engine gets the one the person is looking at (WP-1J.04). Its detached panels' windows count
  // as the editor (ADR-0031): see `focusGroup`.
  mainWindow.on("focus", () => focusGroup.focus());
  mainWindow.on("blur", () => focusGroup.blur());
  mainWindow.on("closed", () => {
    logQuit("window closed");
    mainWindow = null;
  });
}

if (!app.requestSingleInstanceLock()) {
  app.quit();
} else {
  app.on("second-instance", () => {
    if (mainWindow?.isMinimized()) mainWindow.restore();
    mainWindow?.focus();
  });

  void app.whenReady().then(async () => {
    hardenSession(session.defaultSession, hardening);
    registerAppProtocol(protocol, net, path.join(bundleDir, "renderer"), () =>
      appResponseHeaders(buildCsp(enginePort)),
    );
    registerPluginProtocolStub(protocol);
    const testHooks = shouldInstallTestHooks(app.isPackaged, process.env);
    const prefs = new PreferencesStore(path.join(app.getPath("userData"), "preferences.json"), {
      // The one default that depends on this machine (arch §16, docs/reference/settings.md).
      contextDefaults: {
        "general.new_project_folder": path.join(documentsFolder(), "Cutweave"),
      },
      log: (message) => console.warn(`[prefs] ${message}`),
    });
    preferences = prefs;
    // `Match system` follows the OS live (the page's `prefers-color-scheme` follows this).
    nativeTheme.themeSource = prefs.get("appearance.theme");
    recentProjects = new RecentProjects(
      path.join(app.getPath("userData"), "recent-projects.json"),
      undefined,
      () => prefs.get("general.recent_count"),
    );
    // The folders agents may use (WP-1J.05): the development ones, then the person's that still
    // exist. Read at every engine start and restart, and sent to the engine when they change.
    const devRoots = devAllowRoots(process.env, app.isPackaged);
    const agentRoots = (): string[] =>
      engineAllowRoots(devRoots, prefs.get("agents.allowed_folders"), {
        platform: process.platform,
        log: (message) => console.warn(`[agents] ${message}`),
      });
    /** The engine's answer to the latest change of the folders. */
    let rootsApplied: Promise<void> = Promise.resolve();
    // The bundled CLI agents run (Settings > Agents and MCP shows its setups).
    const cliPath = resolveCliPath({
      env: process.env,
      isPackaged: app.isPackaged,
      resourcesPath: process.resourcesPath,
      repoRoot: path.resolve(__dirname, "..", "..", "..", ".."),
      platform: process.platform,
    });
    prefs.onChange((changes) => {
      if (changes["appearance.theme"] !== undefined) {
        nativeTheme.themeSource = changes["appearance.theme"];
      }
      // The interface scale applies at once, in every window; the OS window controls follow the
      // top bar's height, which the scale and the density change (WP-2H.09).
      if (
        changes["appearance.scale"] !== undefined ||
        changes["appearance.density"] !== undefined
      ) {
        applyAppearance();
      }
      if (changes["agents.allowed_folders"] !== undefined) {
        rootsApplied = supervisor?.applyAllowedRoots() ?? Promise.resolve();
      }
      for (const win of windowsOfKind("editor")) win.webContents.send("prefs:changed", changes);
    });
    const checkSender = createSenderCheck({
      devServerOrigin,
      isEditorContents: (sender) => windowKindOf(sender) === "editor",
    });
    // The one synchronous call, from the preload before the page loads: the theme to paint, so
    // the first frame is in the right colors. It answers `dark` or `light` and nothing else.
    ipcMain.on("prefs:initialTheme", (event) => {
      event.returnValue = checkSender(event) === null ? currentTheme() : "dark";
    });
    registerIpc(
      ipcMain,
      createHandlers({
        appInfo: {
          name: app.getName(),
          version: app.getVersion(),
          platform: process.platform,
          ...(isDev ? { dev: true as const } : {}),
          ...(testHooks ? { testHooks: true as const } : {}),
          ...(forcedPreviewPath(process.env) === "jpeg" ? { preview: "jpeg" as const } : {}),
        },
        engineStatus: () => engineStatus,
        engineCredentials: () => supervisor?.credentials ?? null,
        chooseFolder: async () => {
          const result = await dialog.showOpenDialog({
            properties: ["openDirectory", "createDirectory"],
          });
          return result.canceled ? null : (result.filePaths[0] ?? null);
        },
        recentProjects: {
          list: () => recentProjects?.list() ?? [],
          add: (p) => recentProjects?.add(p),
          remove: (p) => recentProjects?.remove(p),
          clear: () => recentProjects?.clear(),
        },
        setWindowDirty: (dirty) => closeGuard.setDirty(dirty),
        confirmWindowClose: () => {
          closeGuard.confirm();
          mainWindow?.close();
        },
        // The editor refused the held close and said why (issue #367). The window stays open — a
        // refusal means "stay" — but the handshake is over and the reason is in the quit log,
        // where a stuck close used to leave nothing at all. What the person is told is the
        // editor's own notice or toast; main renders none of this.
        //
        // `engine_restart` is the one reason main acts on: the editor's "The engine stopped"
        // notice was answered with Restart engine, and only main holds the supervisor. The window
        // stays open while the engine comes back, and the dirty flag is untouched, so a later
        // close asks again — by then with an engine that can save.
        cancelWindowClose: ({ reason, detail }) => {
          const why = detail === undefined ? reason : `${reason} (${detail})`;
          logQuit(`close refused by the editor: ${why}`);
          if (reason === "engine_restart") void supervisor?.restart();
        },
        chooseMediaFiles: async () => {
          const result = await dialog.showOpenDialog({
            properties: ["openFile", "multiSelections"],
            filters: MEDIA_FILE_FILTERS,
          });
          return result.canceled ? null : result.filePaths;
        },
        chooseMediaFolders: async () => {
          const result = await dialog.showOpenDialog({
            properties: ["openDirectory", "multiSelections"],
          });
          return result.canceled ? null : result.filePaths;
        },
        chooseExportFile: async (defaultPath, container) => {
          const result = await dialog.showSaveDialog({
            defaultPath,
            filters: exportFileFilters(container),
            properties: ["createDirectory"],
          });
          return result.canceled ? null : (result.filePath ?? null);
        },
        showItemInFolder: (p) => shell.showItemInFolder(p),
        openFile: (p) => shell.openPath(p),
        notifyExportFinished: (notice) =>
          notifyExportFinished(
            {
              enabled: () => prefs.get("notify.export_done"),
              supported: () => Notification.isSupported(),
              hidden: () => {
                const win = liveWindow();
                return win === null || win.isMinimized() || !win.isVisible();
              },
              focused: editorFocused,
              show: (text, onClick) => {
                // Silent: the sound of a finished export is the editor's own setting.
                const shown = new Notification({
                  title: text.title,
                  body: text.body,
                  silent: true,
                });
                shown.on("click", onClick);
                shown.show();
              },
              bringBack: () => {
                const win = liveWindow();
                if (win === null) return;
                if (win.isMinimized()) win.restore();
                win.show();
                win.focus();
              },
            },
            notice,
          ),
        openExternal: (url) => openExternal(url),
        about: () => ({
          name: app.getName(),
          version: app.getVersion(),
          electron: process.versions.electron,
          chrome: process.versions.chrome,
          node: process.versions.node,
          v8: process.versions.v8,
          platform: `${process.platform} ${process.arch}`,
        }),
        quit: () => app.quit(),
        toggleFullScreen: () => {
          const win = liveWindow();
          win?.setFullScreen(!win.isFullScreen());
        },
        setTheme: (theme) => {
          if (hasThemedOverlay(process.platform)) {
            liveWindow()?.setTitleBarOverlay(titleBarOverlay(theme, currentTitleBarHeight()));
          }
          // Detached panels' windows: their frame color, under the page, follows too.
          const editor = liveWindow();
          if (editor !== null) {
            for (const popout of popoutsOf(editor.webContents)) {
              popout.setBackgroundColor(titleBarOverlay(theme).color);
            }
          }
        },
        setPopoutOnTop: (frame, on) => {
          const editor = liveWindow();
          const popout = editor === null ? undefined : popoutNamed(editor.webContents, frame);
          if (popout === undefined) return false;
          popout.setAlwaysOnTop(on);
          return true;
        },
        editCommand: runEditCommand,
        writeClipboard: (text) => clipboard.writeText(text),
        prefs: {
          snapshot: () => ({ values: prefs.snapshot(), defaults: prefs.defaults() }),
          set: (key, value) => prefs.set(key, value),
          reset: (keys: readonly PreferenceKey[]) => prefs.reset(keys),
          exportText: (only) => prefs.exportText(only),
          importText: (text, only) => prefs.importText(text, only),
        },
        chooseSettingsExportFile: async (defaultName) => {
          const result = await dialog.showSaveDialog({
            defaultPath: path.join(documentsFolder(), defaultName),
            filters: [{ name: "Cutweave settings", extensions: ["json"] }],
            properties: ["createDirectory"],
          });
          return result.canceled ? null : (result.filePath ?? null);
        },
        chooseSettingsImportFile: async () => {
          const result = await dialog.showOpenDialog({
            properties: ["openFile"],
            filters: [{ name: "Cutweave settings", extensions: ["json"] }],
          });
          return result.canceled ? null : (result.filePaths[0] ?? null);
        },
        writeTextFile: (file, text) => writeFileSync(file, text, "utf8"),
        readTextFile: (file, maxBytes) => {
          try {
            if (statSync(file).size > maxBytes) return null;
            return readFileSync(file, "utf8");
          } catch {
            return null;
          }
        },
        openAppFolder: async (which) => {
          const folder = app.getPath(which === "logs" ? "logs" : "userData");
          mkdirSync(folder, { recursive: true });
          await shell.openPath(folder);
        },
        agents: {
          chooseFolder: async () => {
            const result = await dialog.showOpenDialog({
              title: "Choose a folder agents can use",
              properties: ["openDirectory"],
            });
            return result.canceled ? null : (result.filePaths[0] ?? null);
          },
          resolveFolder: (chosen) => resolveChosenFolder(chosen),
          folders: () => prefs.get("agents.allowed_folders"),
          add: (folders, folder) => addFolder(folders, folder, process.platform),
          store: async (folders) => {
            prefs.set("agents.allowed_folders", folders);
            await rootsApplied;
          },
          connectInfo: () => ({
            cliPath,
            setups:
              cliPath === null
                ? []
                : clientSetups(cliPath, prefs.get("agents.client_profile"), process.platform),
          }),
        },
        dev: isDev
          ? {
              reload: () => liveWindow()?.webContents.reload(),
              toggleDevTools: () => liveWindow()?.webContents.toggleDevTools(),
              inspectElement: (x, y) => liveWindow()?.webContents.inspectElement(x, y),
            }
          : undefined,
      }),
      checkSender,
    );
    // macOS keeps its native app menu; on Windows and Linux `null` removes the menu bar (the
    // editor's title bar has its own, WP-1M.09).
    const menuTemplate = applicationMenuTemplate({
      platform: process.platform,
      appName: app.getName(),
      isDev,
      send: (command) => mainWindow?.webContents.send("menu:command", command),
    });
    Menu.setApplicationMenu(menuTemplate === null ? null : Menu.buildFromTemplate(menuTemplate));
    if (testHooks) {
      installTestHooks({
        createWindow: (kind, options) => createWindow(kind, options, factory),
        appUrl: `${APP_ORIGIN}/`,
        enginePort: () => enginePort,
        captureOpenExternal: (sink) => {
          openExternal = async (url) => {
            sink.push(url);
          };
        },
        engine: () => supervisor,
        captureEngineDialog: (ask) => {
          askEngineFailed = ask;
        },
        windowDirty: () => closeGuard.dirty,
      });
    }

    // The port is chosen before the first load so the renderer's CSP already names it.
    const launch = resolveEngineLaunch({
      env: process.env,
      isPackaged: app.isPackaged,
      resourcesPath: process.resourcesPath,
      repoRoot: path.resolve(__dirname, "..", "..", "..", ".."),
      platform: process.platform,
    });
    if (launch !== null) enginePort = await chooseInitialPort();

    openWindow();
    if (launch !== null && enginePort !== null) {
      supervisor = superviseEngine(launch, enginePort, agentRoots);
      supervisor.setWindowFocused(mainWindow?.isFocused() ?? false);
      await supervisor.start();
    }

    app.on("activate", () => {
      if (BrowserWindow.getAllWindows().length === 0) openWindow();
    });
  });

  app.on("window-all-closed", () => {
    if (process.platform !== "darwin") app.quit();
  });

  app.on("will-quit", () => logQuit("will-quit"));

  let quitting = false;
  app.on("before-quit", (event) => {
    // Quitting with unsaved changes goes through the window's close guard first.
    const win = mainWindow;
    if (win !== null && !win.isDestroyed() && !quitting) {
      const alive = !win.webContents.isDestroyed() && !win.webContents.isCrashed();
      if (closeGuard.holds(alive)) {
        event.preventDefault();
        win.close();
        return;
      }
    }
    // The quit goes ahead from here: the engine stops and every window closes. That is the
    // point of no return, so the close guard asks nothing more (issue #343) — an editor asked
    // once the engine has gone cannot settle anything, and the quit would stall for good.
    closeGuard.releaseForQuit();
    if (quitting || supervisor === null) return;
    event.preventDefault();
    quitting = true;
    logQuit("engine stop begins");
    void supervisor.stop().finally(() => {
      logQuit("engine stop ends");
      app.quit();
    });
  });
}
