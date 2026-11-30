// SPDX-License-Identifier: GPL-3.0-or-later
// The native application menu: macOS only (WP-1M.09). There it stays at the top of the screen and
// its accelerators reach the renderer as validated `menu:command` events. On Windows and Linux
// the window has no native menu bar: the editor draws File, Edit, Timeline, Clip, View and Help
// in its title bar and handles the shortcuts itself, and main-process actions go through
// allowlisted IPC.
//
// The structure is a mirror (WP-2H.04b): `shared/generated/menu.ts`, written by `cargo xtask gen`
// from the same command metadata and layout file the editor's menu bar is built from, says which
// menus there are, what each holds in what order, and the text of every registry command's item.
// What stays here is what only main can give: the roles (Quit, Cut, full screen), the app menu,
// and the accelerators the first native menu had.

import type { MenuItemConstructorOptions } from "electron";
import { type MenuCommand, menuCommandName } from "../shared/api.ts";
import { NATIVE_MENUS, type NativeMenuLine } from "../shared/generated/menu.ts";

export interface MenuDeps {
  platform: NodeJS.Platform;
  appName: string;
  isDev: boolean;
  /** Send a command to the focused editor window. */
  send(command: MenuCommand): void;
}

/**
 * The application menu for `deps.platform`: the macOS template, or `null` on Windows and Linux,
 * where `Menu.setApplicationMenu(null)` removes the native menu bar from the window.
 */
export function applicationMenuTemplate(deps: MenuDeps): MenuItemConstructorOptions[] | null {
  return deps.platform === "darwin" ? buildMenuTemplate(deps) : null;
}

/**
 * The accelerators of the registry commands the native menu has always bound. Every other
 * command's key is the keymap's, which the page handles itself; the native menu shows none for
 * it rather than a second spelling that a rebinding would leave wrong.
 */
function accelerator(command: string, mac: boolean): string | undefined {
  switch (command) {
    case "project.new":
      return "CmdOrCtrl+N";
    case "project.open":
      return "CmdOrCtrl+O";
    case "project.save":
      return "CmdOrCtrl+S";
    case "project.save_as":
      return "CmdOrCtrl+Shift+S";
    case "export.start":
      return "CmdOrCtrl+M";
    case "edit.undo":
      return "CmdOrCtrl+Z";
    case "edit.redo":
      return mac ? "Cmd+Shift+Z" : "Ctrl+Y";
    default:
      return undefined;
  }
}

/** The editor's own commands the native menu lists, as the roles and items main can give them. */
function appItem(
  command: string,
  deps: MenuDeps,
  mac: boolean,
): MenuItemConstructorOptions | undefined {
  switch (command) {
    case "app.quit":
      return mac ? { role: "close" } : { role: "quit" };
    case "edit.text.cut":
      return { role: "cut" };
    case "edit.text.copy":
      return { role: "copy" };
    case "edit.text.paste":
      return { role: "paste" };
    case "edit.text.select_all":
      // Not Electron's `selectAll` role, which highlights the page's text wherever the focus is
      // (issue #270). It goes to the editor, which selects the text of a field and leaves the
      // timeline's and the bin's own Select all to their key; `registerAccelerator: false` shows
      // the key but leaves it to reach the page, as it does on Windows.
      return {
        label: "Select All",
        accelerator: "CmdOrCtrl+A",
        registerAccelerator: false,
        click: () => deps.send("selectAll"),
      };
    case "workspace.save_layout_as":
      // View > Save layout as… (WP-2H.01b): the editor asks for the name.
      return { label: "Save Layout As…", click: () => deps.send("workspace.save_layout_as") };
    case "window.toggle_full_screen":
      return { role: "togglefullscreen" };
    case "window.reload":
      return { role: "reload" };
    case "window.toggle_dev_tools":
      return { role: "toggleDevTools" };
    case "app.about":
      return { label: `About ${deps.appName}`, role: "about" };
    default:
      // Sequence tabs and Settings… are the editor's: Settings… is in the app menu on macOS.
      return undefined;
  }
}

function lineItem(
  line: NativeMenuLine,
  deps: MenuDeps,
  mac: boolean,
): MenuItemConstructorOptions | undefined {
  if (line.dev === true && !deps.isDev) return undefined;
  if ("separator" in line) return { type: "separator" };
  if ("app" in line) return appItem(line.app, deps, mac);
  const accel = accelerator(line.command, mac);
  const name = menuCommandName(line.command as Parameters<typeof menuCommandName>[0]);
  return {
    label: line.label,
    ...(accel !== undefined && { accelerator: accel }),
    click: () => deps.send(name),
  };
}

/** The native menu template (macOS uses it; kept platform-aware for its unit test). */
export function buildMenuTemplate(deps: MenuDeps): MenuItemConstructorOptions[] {
  const { send, platform } = deps;
  const mac = platform === "darwin";

  const template: MenuItemConstructorOptions[] = [];
  if (mac) {
    // The app menu as Electron's `appMenu` role builds it, plus Settings… (⌘,) after About.
    template.push({
      label: deps.appName,
      submenu: [
        { role: "about" },
        { type: "separator" },
        { label: "Settings…", accelerator: "Cmd+,", click: () => send("settings") },
        { type: "separator" },
        { role: "services" },
        { type: "separator" },
        { role: "hide" },
        { role: "hideOthers" },
        { role: "unhide" },
        { type: "separator" },
        { role: "quit" },
      ],
    });
  }
  for (const menu of NATIVE_MENUS) {
    const submenu = menu.lines
      .map((line) => lineItem(line, deps, mac))
      .filter((item): item is MenuItemConstructorOptions => item !== undefined)
      // A separator whose neighbours were left out (Reload in a packaged build) is not drawn.
      .filter(
        (item, i, all) =>
          item.type !== "separator" ||
          (i > 0 && all[i - 1]?.type !== "separator" && i < all.length - 1),
      );
    if (submenu.length > 0) template.push({ label: `&${menu.label}`, submenu });
  }
  return template;
}
