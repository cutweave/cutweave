// SPDX-License-Identifier: GPL-3.0-or-later
// What the framework itself registers (WP-2H.12): how the registry commands the first menus use
// read in a menu, the text-field menu, and the development-only "Inspect element". Surfaces for
// the rest of the editor are WP-2H.13's, each in its own table under `menus/surfaces/`.
import type { CommandInfo } from "./commands.ts";
import type { MenuServices } from "./services.ts";
import { FIELD_COMMANDS, FIELD_SURFACE, INSPECT_COMMAND, INSPECT_SURFACE } from "./textField.ts";

/**
 * Registry commands with their menu text. `destructive` and `undoable` copy the catalog
 * (`schema/commands.json`); the walk test fails when they drift. Add a row here when a surface
 * table first names a command.
 */
export const COMMAND_INFO: readonly CommandInfo[] = [
  { name: "clip.split", label: "contextMenu.command.clipSplit", icon: "scissors", undoable: true },
  { name: "clip.trim", label: "contextMenu.command.clipTrim", undoable: true },
  { name: "clip.ripple_trim", label: "contextMenu.command.clipRippleTrim", undoable: true },
  { name: "clip.roll", label: "contextMenu.command.clipRoll", undoable: true },
  { name: "item.link", label: "contextMenu.command.itemLink", icon: "link", undoable: true },
  { name: "item.unlink", label: "contextMenu.command.itemUnlink", icon: "unlink", undoable: true },
  { name: "item.attach", label: "contextMenu.command.itemAttach", undoable: true },
  { name: "item.detach", label: "contextMenu.command.itemDetach", undoable: true },
  { name: "clip.set_speed", label: "contextMenu.command.clipSetSpeed", undoable: true },
  { name: "clip.reverse", label: "contextMenu.command.clipReverse", undoable: true },
  { name: "clip.freeze_frame", label: "contextMenu.command.clipFreezeFrame", undoable: true },
  { name: "audio.extract", label: "contextMenu.command.audioExtract", undoable: true },
  { name: "audio.normalize", label: "contextMenu.command.audioNormalize", undoable: true },
  { name: "clip.replace", label: "contextMenu.command.clipReplace", undoable: true },
  {
    name: "item.delete",
    label: "contextMenu.command.itemDelete",
    labelMany: "contextMenu.command.itemDeleteMany",
    icon: "trash-2",
    destructive: true,
    danger: true,
    undoable: true,
    // The palette lists it with clips selected; a menu row's own clause wins over it.
    when: "selection.count > 0",
  },
  { name: "item.reset_props", label: "contextMenu.command.itemResetProps", undoable: true },
  { name: "item.apply_layout", label: "contextMenu.command.itemApplyLayout", undoable: true },
  { name: "keyframe.set", label: "contextMenu.command.keyframeSet", undoable: true },
  {
    name: "keyframe.delete",
    label: "contextMenu.command.keyframeDelete",
    destructive: true,
    danger: true,
    undoable: true,
  },
  { name: "timeline.insert", label: "contextMenu.command.timelineInsert", undoable: true },
  { name: "track.add", label: "contextMenu.command.trackAdd", icon: "plus", undoable: true },
  {
    name: "track.remove",
    label: "contextMenu.command.trackRemove",
    icon: "trash-2",
    destructive: true,
    danger: true,
    undoable: true,
  },
  { name: "track.set", label: "contextMenu.command.trackSet", undoable: true },
  {
    name: "media.remove",
    label: "contextMenu.command.mediaRemove",
    icon: "trash-2",
    destructive: true,
    danger: true,
    undoable: true,
  },
  { name: "edit.undo", label: "contextMenu.command.editUndo", icon: "undo-2" },
  { name: "edit.redo", label: "contextMenu.command.editRedo", icon: "redo-2" },
  { name: "view.select", label: "contextMenu.command.viewSelect" },
  { name: "view.set_playhead", label: "contextMenu.command.viewSetPlayhead" },
];

/** Puts the framework's own commands and surfaces into `services`. */
export function registerBuiltinMenus(services: MenuServices): void {
  for (const info of COMMAND_INFO) services.commands.register(info);
  for (const command of [...FIELD_COMMANDS, INSPECT_COMMAND]) services.ui.register(command);
  services.surfaces.register(FIELD_SURFACE);
  services.surfaces.register(INSPECT_SURFACE);
}
