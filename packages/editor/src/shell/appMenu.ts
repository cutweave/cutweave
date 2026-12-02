// SPDX-License-Identifier: GPL-3.0-or-later
// The application menu model (WP-1M.09, WP-2H.04b): what File, Edit, Timeline, Clip, View and
// Help hold, which commands are enabled, the shortcut of each, and which key press runs which
// command. Pure and unit-tested; `AppMenuBar` draws it with `@cutweave/ui`'s `MenuBar` and
// `useAppShortcuts` listens for the keys.
//
// Membership comes from the command catalog: a command that says `#[command(menu = "Clip/Split")]`
// is in the Clip menu with the label `menu.split`, and nothing in this file names it. The layout
// (`menuLayout.ts`) only orders the menus and holds the few items that are the editor's own (Quit,
// Panels, About). The palette reads the same catalog, so the two cannot disagree about a command.
//
// It holds what the native menu has (apps/desktop `menu.ts`, kept for macOS, where Settings… sits
// in the app menu), plus Open recent. The shortcuts match Electron's native roles on Windows and Linux:
//
//   File  New project… Ctrl+N · Open project… Ctrl+O · Open recent ▸ · Save Ctrl+S ·
//         Save as… Ctrl+Shift+S · Export… Ctrl+M · Settings… Ctrl+, ·
//         Exit (Windows: the OS's Alt+F4) / Quit Ctrl+Q (Linux)
//   Edit  Undo Ctrl+Z · Redo Ctrl+Y (also Ctrl+Shift+Z) · Cut Ctrl+X · Copy Ctrl+C · Paste Ctrl+V ·
//         Select all Ctrl+A
//   View  Toggle full screen F11 · dev builds: Reload Ctrl+R · Toggle developer tools Ctrl+Shift+I
//   Help  About Cutweave
//
// Keys while typing in a text field: Undo, Redo, Cut, Copy, Paste and Select all belong to the
// field (Chromium handles them; the page never takes Ctrl+C/X/V/A at all). Every other shortcut
// runs from a field too, as the native menu's accelerators did.

import type { TKey } from "../i18n/index.ts";
import { isComposing, keymapModelFor } from "../keymap/store.ts";
import { type KeyCombo, spell, strokeOfEvent } from "../keymap/stroke.ts";
import { type CatalogCommand, commandCatalog } from "../palette/catalog.ts";
import { MENU_LAYOUT, MENU_ORDER, type MenuId, type MenuLine } from "./menuLayout.ts";

export type AppCommand =
  | "new"
  | "open"
  | "save"
  | "saveAs"
  | "export"
  | "collect"
  | "archive"
  | "projectSettings"
  | "newSequence"
  | "sequenceSettings"
  | "nextSequence"
  | "previousSequence"
  | "quit"
  | "undo"
  | "redo"
  | "cut"
  | "copy"
  | "paste"
  | "selectAll"
  | "toggleFullScreen"
  | "reload"
  | "toggleDevTools"
  | "settings"
  | "about";

/** Where the menu bar is drawn: Windows and Linux differ only in Exit/Quit. */
export type MenuPlatform = "windows" | "linux" | "mac";

export function menuPlatform(platform: string): MenuPlatform {
  if (/^mac|darwin/i.test(platform)) return "mac";
  if (/^win/i.test(platform)) return "windows";
  return "linux";
}

/** A key with modifiers. `mod` is Ctrl (Cmd on macOS). */
export type Chord = KeyCombo;

/** The keymap's id of each menu command (WP-2H.05): its keys come from the keymap, not from here. */
export const COMMAND_IDS: Readonly<Record<AppCommand, string>> = {
  new: "project.new",
  open: "project.open",
  save: "project.save",
  saveAs: "project.save_as",
  export: "export.start",
  collect: "project.collect",
  archive: "project.archive",
  projectSettings: "project.set_settings",
  newSequence: "sequences.new",
  sequenceSettings: "sequences.settings",
  nextSequence: "sequences.next",
  previousSequence: "sequences.previous",
  quit: "app.quit",
  undo: "edit.undo",
  redo: "edit.redo",
  cut: "edit.text.cut",
  copy: "edit.text.copy",
  paste: "edit.text.paste",
  selectAll: "edit.text.select_all",
  toggleFullScreen: "window.toggle_full_screen",
  reload: "window.reload",
  toggleDevTools: "window.toggle_dev_tools",
  settings: "app.open_settings",
  about: "app.about",
};

/**
 * The chords of each command, from the keymap (the preset and the person's changes); the first is
 * the one the menu shows. A key sequence of two strokes is not a menu accelerator and is left out.
 */
export function chordsFor(command: AppCommand, platform: MenuPlatform): readonly Chord[] {
  return chordsOfId(COMMAND_IDS[command], platform);
}

/** The same for any command id: a catalog command a menu lists has its keys from the keymap too. */
export function chordsOfId(id: string, platform: MenuPlatform): readonly Chord[] {
  return keymapModelFor(platform)
    .keysOf(id)
    .filter((combo) => combo.next === undefined);
}

/** The menu command of a keymap id (`project.save` is `save`), when the page runs it itself. */
export function appCommandOfId(id: string): AppCommand | undefined {
  return (Object.keys(COMMAND_IDS) as AppCommand[]).find((c) => COMMAND_IDS[c] === id);
}

/** How a menu shows a chord: `Ctrl+Shift+S`, `F11` (`⌘` for Ctrl on macOS). */
export function chordLabel(chord: Chord, platform: MenuPlatform): string {
  const parts: string[] = [];
  if (chord.ctrl) parts.push("Ctrl");
  if (chord.mod) parts.push(platform === "mac" ? "⌘" : "Ctrl");
  if (chord.alt) parts.push("Alt");
  if (chord.shift) parts.push("Shift");
  parts.push(chord.key);
  return parts.join("+");
}

/** The shortcut text a menu shows for `command`, if it has one. */
export function shortcutLabel(command: AppCommand, platform: MenuPlatform): string | undefined {
  const first = chordsFor(command, platform)[0];
  return first === undefined ? undefined : chordLabel(first, platform);
}

/**
 * Commands whose keys the page never takes: Chromium already cuts, copies, pastes and selects
 * all on Windows and Linux, in text fields and on the page, exactly as the menu item does.
 */
export const BROWSER_KEYS: ReadonlySet<AppCommand> = new Set(["cut", "copy", "paste", "selectAll"]);

/** Commands a focused text field keeps for itself (its own undo history). */
const FIELD_KEYS: ReadonlySet<AppCommand> = new Set(["undo", "redo"]);

/** Commands whose key repeats while held, as a native accelerator does; the rest act once. */
const REPEATING: ReadonlySet<AppCommand> = new Set(["undo", "redo"]);

/** The slice of a `KeyboardEvent` the shortcuts read. */
export interface ShortcutEvent {
  readonly key: string;
  /** The physical key: a letter still matches when the layout prints another script. */
  readonly code?: string;
  readonly isComposing?: boolean;
  readonly keyCode?: number;
  readonly ctrlKey: boolean;
  readonly metaKey: boolean;
  readonly altKey: boolean;
  readonly shiftKey: boolean;
  readonly repeat?: boolean;
}

/** Commands the page may run from a key (not the browser's own clipboard keys). */
export const KEYED: readonly AppCommand[] = [
  "new",
  "open",
  "save",
  "saveAs",
  "export",
  "newSequence",
  "sequenceSettings",
  "nextSequence",
  "previousSequence",
  "settings",
  "quit",
  "undo",
  "redo",
  "toggleFullScreen",
  "reload",
  "toggleDevTools",
];

function matches(chord: Chord, e: ShortcutEvent, platform: MenuPlatform): boolean {
  if (isComposing(e)) return false;
  const stroke = strokeOfEvent(e, platform);
  return stroke !== null && spell(stroke) === spell(chord);
}

/**
 * The command a key press runs, or `null`. `typing`: a text field has the focus (it keeps its
 * own undo and redo). `options.dev` adds Reload and the developer tools.
 */
export function commandForKey(
  e: ShortcutEvent,
  platform: MenuPlatform,
  options: { readonly typing: boolean; readonly dev: boolean },
): AppCommand | null {
  for (const command of KEYED) {
    if ((command === "reload" || command === "toggleDevTools") && !options.dev) continue;
    if (!chordsFor(command, platform).some((chord) => matches(chord, e, platform))) continue;
    if (options.typing && FIELD_KEYS.has(command)) return null;
    if (e.repeat === true && !REPEATING.has(command)) return null;
    return command;
  }
  return null;
}

/** Whether the page leaves `command`'s key to the browser (see `BROWSER_KEYS`). */
export function isBrowserKey(command: AppCommand): boolean {
  return BROWSER_KEYS.has(command);
}

// ---- the menus ---------------------------------------------------------------------------------

/** What the menus depend on. */
export interface AppMenuState {
  readonly platform: MenuPlatform;
  /** Inside the desktop app: quit, full screen and the edit commands are main's to run. */
  readonly desktop: boolean;
  /** An unpackaged (development) desktop build: Reload and developer tools appear. */
  readonly dev: boolean;
  /** The engine is connected, the project known, and no project action is running. */
  readonly live: boolean;
  readonly readOnly: boolean;
  readonly recovering: boolean;
  readonly canUndo: boolean;
  readonly canRedo: boolean;
  /** "Undo Split clip" when the history names the step, else "Undo". */
  readonly undoLabel: string;
  readonly redoLabel: string;
  /** Recent projects, newest first: the label to show and the path to open. */
  readonly recent: readonly { readonly path: string; readonly label: string }[];
  /** File > Export… opens the export dialog (WP-1M.08); off while the timeline is empty. */
  readonly exportAvailable: boolean;
  /**
   * Ids of catalog commands whose `when` clause does not hold now (Delete with nothing selected):
   * their items stay listed, off. Absent means every clause holds.
   */
  readonly unavailable?: readonly string[];
  /** Every registered panel, with whether it is open in the current workspace (View > Panels). */
  readonly panels: readonly {
    readonly id: string;
    readonly label: string;
    readonly checked: boolean;
  }[];
}

export type AppMenuId = MenuId;

/**
 * The catalog commands the menu bar draws in the danger style. The context menus flag the same
 * commands with `CommandInfo.danger`; `appMenu.test.ts` holds the two to each other.
 */
export const DANGER_COMMANDS: ReadonlySet<string> = new Set(["item.delete"]);

export type AppMenuEntry =
  | {
      readonly kind: "command";
      readonly command: AppCommand;
      readonly label: string;
      readonly shortcut?: string | undefined;
      readonly enabled: boolean;
      /** Why the item is off, in one line; set exactly when `enabled` is false. */
      readonly reason?: string | undefined;
    }
  | {
      /** A catalog command the page runs as the palette does (`clip.split`); only its metadata names it. */
      readonly kind: "registry";
      readonly id: string;
      readonly label: string;
      readonly shortcut?: string | undefined;
      readonly enabled: boolean;
      /** Why the item is off, in one line; set exactly when `enabled` is false. */
      readonly reason?: string | undefined;
      /** A row that removes the person's work: drawn in the danger style (see `DANGER_COMMANDS`). */
      readonly danger?: boolean | undefined;
    }
  | { readonly kind: "separator"; readonly id: string }
  | {
      /** View > Panels: one checkable row per registered panel (`workspace.toggle_panel.<id>`). */
      readonly kind: "panels";
      readonly label: string;
      readonly enabled: boolean;
      readonly items: AppMenuState["panels"];
    }
  | {
      /** A `workspace.*` command (View > Reset layout, Edit > History). */
      readonly kind: "workspace";
      readonly command: string;
      /** The panel a `workspace.open_panel` entry opens. */
      readonly panel?: string;
      readonly label: string;
      readonly enabled: boolean;
    }
  | {
      readonly kind: "recent";
      readonly label: string;
      readonly enabled: boolean;
      readonly reason?: string | undefined;
      readonly emptyLabel: string;
      readonly items: readonly { readonly path: string; readonly label: string }[];
    };

export interface AppMenu {
  readonly id: AppMenuId;
  readonly label: string;
  readonly items: readonly AppMenuEntry[];
}

/** Translation of a catalog key (`translator(t)`). */
export type MenuTranslate = (key: TKey, vars?: Readonly<Record<string, string>>) => string;

/** The string-catalog key of a menu item: `Clip/Split` is `menu.split`. */
export function menuLabelKey(menu: string): TKey {
  const item = menu.slice(menu.indexOf("/") + 1);
  return `menu.${item.charAt(0).toLowerCase()}${item.slice(1)}` as TKey;
}

/** The menu a catalog command is listed in, if it names one. */
export function menuOf(command: CatalogCommand): AppMenuId | undefined {
  const top = command.menu?.split("/")[0]?.toLowerCase();
  return MENU_ORDER.find((id) => id === top);
}

/** Whether an item of the app's own is enabled, as the menu has always had it. */
function appEnabled(command: AppCommand, state: AppMenuState): boolean {
  const { live, readOnly, recovering, desktop } = state;
  switch (command) {
    case "new":
    case "open":
    case "nextSequence":
    case "previousSequence":
      return live;
    case "save":
    case "newSequence":
      return live && !readOnly && !recovering;
    case "saveAs":
    case "collect":
    case "archive":
    case "sequenceSettings":
    case "projectSettings":
      return live && !recovering;
    case "export":
      return state.exportAvailable && live;
    case "undo":
      return live && !readOnly && state.canUndo;
    case "redo":
      return live && !readOnly && state.canRedo;
    case "quit":
    case "toggleFullScreen":
      return desktop;
    case "cut":
    case "copy":
    case "paste":
    case "selectAll":
    case "reload":
    case "toggleDevTools":
    case "settings":
    case "about":
      return true;
  }
}

/**
 * Why an item of the app's own is off, in one line, or `undefined` while it is on. It follows
 * `appEnabled` clause by clause, naming the most specific cause first (the brand book: an item
 * that cannot run says why).
 */
function appReason(command: AppCommand, state: AppMenuState, t: MenuTranslate): string | undefined {
  if (appEnabled(command, state)) return undefined;
  const { live, readOnly } = state;
  switch (command) {
    case "new":
    case "open":
    case "nextSequence":
    case "previousSequence":
      return t("menu.reason.notReady");
    case "save":
    case "newSequence":
      if (!live) return t("menu.reason.notReady");
      return readOnly ? t("contextMenu.reason.readOnly") : t("menu.reason.recovering");
    case "saveAs":
    case "collect":
    case "archive":
    case "sequenceSettings":
    case "projectSettings":
      return live ? t("menu.reason.recovering") : t("menu.reason.notReady");
    case "export":
      return live ? t("menu.reason.emptyTimeline") : t("menu.reason.notReady");
    case "undo":
    case "redo": {
      if (!live) return t("menu.reason.notReady");
      if (readOnly) return t("contextMenu.reason.readOnly");
      return t(
        command === "undo"
          ? "contextMenu.reason.nothingToUndo"
          : "contextMenu.reason.nothingToRedo",
      );
    }
    case "quit":
    case "toggleFullScreen":
      return t("menu.reason.desktopOnly");
    default:
      return undefined;
  }
}

/** The text of an app command whose item is not simply `menu.<name>`. */
function appLabel(command: AppCommand, state: AppMenuState, t: MenuTranslate): string {
  switch (command) {
    case "undo":
      return state.undoLabel;
    case "redo":
      return state.redoLabel;
    case "quit":
      return t(state.platform === "linux" ? "menu.quit" : "menu.exit");
    case "about":
      return t("menu.about", { name: t("app.name") });
    default:
      return t(`menu.${command}` as TKey);
  }
}

/**
 * The menus for `state`, File to Help. Every item is a command: a catalog command that declares
 * its place with `menu`, or one of the editor's own (`menuLayout.ts`). `catalog` is the command
 * catalog the palette lists (a test gives its own). A menu with no items is left out.
 */
export function buildAppMenu(
  state: AppMenuState,
  t: MenuTranslate,
  catalog: readonly CatalogCommand[] = commandCatalog.getState().commands,
  layout: Readonly<Record<MenuId, readonly MenuLine[]>> = MENU_LAYOUT,
): AppMenu[] {
  const { platform } = state;
  const unavailable = new Set(state.unavailable ?? []);
  const byName = new Map(catalog.map((c) => [c.name, c]));

  const itemFor = (id: string, menu: AppMenuId): AppMenuEntry | undefined => {
    const declared = byName.get(id);
    const app = appCommandOfId(id);
    if (declared?.menu !== undefined) {
      // The metadata decides the menu: a layout line for a command filed elsewhere is ignored.
      if (menuOf(declared) !== menu) return undefined;
      if (app !== undefined) {
        const own = app === "undo" || app === "redo";
        return {
          kind: "command",
          command: app,
          label: own ? appLabel(app, state, t) : t(menuLabelKey(declared.menu)),
          shortcut: shortcutLabel(app, platform),
          enabled: appEnabled(app, state),
          reason: appReason(app, state, t),
        };
      }
      const chord = chordsOfId(id, platform)[0];
      const changes = declared.undoable && !declared.readOnly;
      const enabled =
        state.live && !state.recovering && !(changes && state.readOnly) && !unavailable.has(id);
      return {
        kind: "registry",
        id,
        label: t(menuLabelKey(declared.menu)),
        shortcut: chord === undefined ? undefined : chordLabel(chord, platform),
        enabled,
        reason: enabled
          ? undefined
          : !state.live
            ? t("menu.reason.notReady")
            : state.recovering
              ? t("menu.reason.recovering")
              : changes && state.readOnly
                ? t("contextMenu.reason.readOnly")
                : t("menu.reason.unavailable"),
        // The menus' own call, as in the context menus (#395); the catalog's MCP `destructive`
        // hint says "not purely additive for an agent" and does not colour a row.
        danger: DANGER_COMMANDS.has(id) || undefined,
      };
    }
    // One of the editor's own: only an id the menu model knows can be listed, and a catalog
    // command that declares no menu is not put in one from here.
    if (app === undefined || declared !== undefined) return undefined;
    return {
      kind: "command",
      command: app,
      label: appLabel(app, state, t),
      shortcut: shortcutLabel(app, platform),
      enabled: appEnabled(app, state),
      reason: appReason(app, state, t),
    };
  };

  return MENU_ORDER.flatMap((menu): AppMenu[] => {
    const items: AppMenuEntry[] = [];
    const listed = new Set<string>();
    for (const line of layout[menu]) {
      if (line.dev === true && !(state.desktop && state.dev)) continue;
      if ("separator" in line) {
        items.push({ kind: "separator", id: line.separator });
      } else if ("recent" in line) {
        items.push({
          kind: "recent",
          label: t("menu.openRecent"),
          enabled: state.live,
          reason: state.live ? undefined : t("menu.reason.notReady"),
          emptyLabel: t("topbar.recentEmpty"),
          items: state.recent,
        });
      } else if ("panels" in line) {
        items.push({ kind: "panels", label: t("menu.panels"), enabled: true, items: state.panels });
      } else if ("workspace" in line) {
        items.push({
          kind: "workspace",
          command: line.workspace,
          ...(line.panel !== undefined && { panel: line.panel }),
          label: t(line.label),
          enabled: true,
        });
      } else {
        const entry = itemFor(line.command, menu);
        if (entry !== undefined) {
          items.push(entry);
          listed.add(line.command);
        }
      }
    }
    // A command that names this menu and has no line in the layout goes last: declaring the
    // attribute is all it takes to be listed.
    for (const command of catalog) {
      if (listed.has(command.name) || menuOf(command) !== menu) continue;
      const entry = itemFor(command.name, menu);
      if (entry !== undefined) items.push(entry);
    }
    // A separator with nothing on one side (its neighbours were left out) is not drawn.
    const tidy: AppMenuEntry[] = [];
    for (const entry of items) {
      if (entry.kind === "separator" && (tidy.length === 0 || tidy.at(-1)?.kind === "separator")) {
        continue;
      }
      tidy.push(entry);
    }
    if (tidy.at(-1)?.kind === "separator") tidy.pop();
    return tidy.length === 0 ? [] : [{ id: menu, label: t(`menu.${menu}` as TKey), items: tidy }];
  });
}

/** Whether `command` is offered and enabled in `menus` (shortcuts follow the menu). */
export function isEnabled(menus: readonly AppMenu[], command: AppCommand): boolean {
  for (const menu of menus) {
    for (const entry of menu.items) {
      if (entry.kind === "command" && entry.command === command) return entry.enabled;
    }
  }
  return false;
}
