// @generated — do not edit; run cargo xtask gen
/**
 * A line of a native menu: a separator, a registry command with its text, or one of the editor's
 * own commands (by keymap id) that main gives a native role.
 */
export type NativeMenuLine =
  | { readonly separator: string; readonly dev?: true }
  | { readonly command: string; readonly label: string; readonly dev?: true }
  | { readonly app: string; readonly dev?: true };

export interface NativeMenu {
  readonly id: string;
  readonly label: string;
  readonly lines: readonly NativeMenuLine[];
}

/** Every registry command a menu lists: main's allowlist of what the native menu may send. */
export const NATIVE_MENU_COMMANDS = [
  "clip.split",
  "compound.break_apart",
  "compound.create",
  "edit.redo",
  "edit.undo",
  "export.start",
  "item.delete",
  "project.archive",
  "project.collect",
  "project.new",
  "project.open",
  "project.save",
  "project.save_as",
  "project.set_settings",
  "timeline.add_marker",
  "track.add",
] as const;

/** The menus the macOS menu bar mirrors, File to Help. */
export const NATIVE_MENUS: readonly NativeMenu[] = [
  {
    id: "file",
    label: "File",
    lines: [
      { command: "project.new", label: "New project…" },
      { command: "project.open", label: "Open project…" },
      { separator: "file-1" },
      { command: "project.save", label: "Save" },
      { command: "project.save_as", label: "Save as…" },
      { separator: "file-2" },
      { command: "export.start", label: "Export…" },
      { command: "project.collect", label: "Collect files…" },
      { command: "project.archive", label: "Archive project…" },
      { separator: "file-3" },
      { app: "sequences.new" },
      { app: "sequences.settings" },
      { command: "project.set_settings", label: "Project settings…" },
      { app: "app.open_settings" },
      { separator: "file-4" },
      { app: "app.quit" },
    ],
  },
  {
    id: "edit",
    label: "Edit",
    lines: [
      { command: "edit.undo", label: "Undo" },
      { command: "edit.redo", label: "Redo" },
      { separator: "edit-1" },
      { app: "edit.text.cut" },
      { app: "edit.text.copy" },
      { app: "edit.text.paste" },
      { app: "edit.text.select_all" },
    ],
  },
  {
    id: "timeline",
    label: "Timeline",
    lines: [
      { command: "track.add", label: "Add track…" },
      { command: "timeline.add_marker", label: "Add marker" },
    ],
  },
  {
    id: "clip",
    label: "Clip",
    lines: [
      { command: "clip.split", label: "Split at playhead" },
      { separator: "clip-compound" },
      { command: "compound.create", label: "Compound clip" },
      { command: "compound.break_apart", label: "Break apart" },
      { separator: "clip-delete" },
      { command: "item.delete", label: "Delete" },
    ],
  },
  {
    id: "view",
    label: "View",
    lines: [
      { app: "workspace.save_layout_as" },
      { separator: "view-seq" },
      { app: "sequences.next" },
      { app: "sequences.previous" },
      { separator: "view-0" },
      { app: "window.toggle_full_screen" },
      { separator: "view-1", dev: true },
      { app: "window.reload", dev: true },
      { app: "window.toggle_dev_tools", dev: true },
    ],
  },
  {
    id: "help",
    label: "Help",
    lines: [
      { app: "app.about" },
    ],
  },
];
