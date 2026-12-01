// SPDX-License-Identifier: GPL-3.0-or-later
// The title bar's menu of the person's own workspaces (WP-2H.01b): switch to one, save the layout
// on screen as a new one, rename or delete the one showing. Short-form and Long-form stay in the
// switcher next to it; they cannot be renamed or deleted (those rows are off, with the reason).
// When a custom workspace is showing, its name is on the button, so the bar says where the
// person is.
import { Button, IconButton, Menu, type MenuEntry, Tooltip } from "@cutweave/ui";
import { useTranslation } from "react-i18next";
import { isBuiltinWorkspace, useViewStore, viewStore } from "../state/viewStore.ts";
import { runWorkspaceCommand } from "../workspace/commands.ts";

export function WorkspaceMenu() {
  const { t } = useTranslation();
  const workspaceId = useViewStore((s) => s.workspaceId);
  const customs = useViewStore((s) => s.customWorkspaces);
  const active = customs.find((c) => c.id === workspaceId);
  const label = t("workspace.menu.label");
  const items: MenuEntry[] = [];
  if (customs.length > 0) {
    items.push({ kind: "label", id: "yours", label: t("workspace.menu.yours") });
    for (const custom of customs) {
      items.push({
        id: custom.id,
        label: custom.name,
        checked: custom.id === workspaceId,
        choice: "radio",
        onSelect: () => viewStore.getState().switchWorkspace(custom.id),
      });
    }
    items.push({ kind: "separator", id: "after-yours" });
  }
  items.push({
    id: "save-as",
    label: t("workspace.saveAs"),
    icon: "plus",
    onSelect: () => void runWorkspaceCommand("workspace.save_layout_as"),
  });
  // Rename and Delete are always listed: off, with the reason, while Short-form or Long-form
  // shows (the brand book: disable with a reason, never hide), and the danger row goes last,
  // after a separator.
  const custom = active !== undefined && !isBuiltinWorkspace(active.id);
  const reason = custom ? undefined : t("contextMenu.reason.builtinWorkspace");
  items.push(
    {
      id: "rename",
      label: custom
        ? t("workspace.menu.renameNamed", { name: active.name })
        : t("workspace.rename"),
      disabled: custom ? undefined : true,
      disabledReason: reason,
      onSelect: () => void runWorkspaceCommand("workspace.rename_workspace"),
    },
    { kind: "separator", id: "before-delete" },
    {
      id: "delete",
      label: custom
        ? t("workspace.menu.deleteNamed", { name: active.name })
        : t("workspace.delete"),
      icon: "trash-2",
      variant: "danger",
      disabled: custom ? undefined : true,
      disabledReason: reason,
      onSelect: () => void runWorkspaceCommand("workspace.delete_workspace"),
    },
  );
  // The named trigger has no `aria-label`: it would replace the visible workspace name (WCAG
  // 2.5.3, label in name). The menu itself is still named "Workspaces".
  return (
    <Menu mode="dropdown" aria-label={label} items={items}>
      {active === undefined ? (
        <Tooltip label={label}>
          <IconButton icon="layout-grid" size="sm" label={label} />
        </Tooltip>
      ) : (
        <Button variant="ghost" size="sm" icon="layout-grid">
          {active.name}
        </Button>
      )}
    </Menu>
  );
}
