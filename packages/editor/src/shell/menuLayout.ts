// SPDX-License-Identifier: GPL-3.0-or-later
// The static layout of the application menus (WP-2H.04b), read from `menuLayout.json`, which
// `cargo xtask gen` also reads to build the macOS menu: one file orders both. See the file's own
// comment for what a line may say; this module only gives it types.
import type { TKey } from "../i18n/index.ts";
import raw from "./menuLayout.json";

/** The menus. */
export type MenuId = "file" | "edit" | "timeline" | "clip" | "view" | "help";

/** One line of a menu. */
export type MenuLine = { readonly dev?: true } & (
  | { readonly separator: string }
  /** A command by id: a catalog command (`clip.split`) or one of the editor's own (`app.quit`). */
  | { readonly command: string }
  /** Open recent, a submenu of the recent projects. */
  | { readonly recent: true }
  /** View > Panels, one checkable item per registered panel. */
  | { readonly panels: true }
  /** A `workspace.*` command, with the string-catalog key of its text. */
  | { readonly workspace: string; readonly panel?: string; readonly label: TKey }
);

/** The menus, left to right. */
export const MENU_ORDER: readonly MenuId[] = ["file", "edit", "timeline", "clip", "view", "help"];

export const MENU_LAYOUT = raw.menus as unknown as Readonly<Record<MenuId, readonly MenuLine[]>>;
