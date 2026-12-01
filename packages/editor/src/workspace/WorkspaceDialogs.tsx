// SPDX-License-Identifier: GPL-3.0-or-later
// The three questions of custom workspaces (WP-2H.01b): a name to save the layout under, a new
// name, and a yes before deleting. Opened by `workspace.save_layout_as`, `workspace.rename_workspace`
// and `workspace.delete_workspace` (`commands.ts`); each does its one thing when the person agrees.
import { Button, Dialog, Icon, TextField } from "@cutweave/ui";
import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { menuDialogStore } from "../menus/dialogs.ts";
import { MAX_CUSTOM_WORKSPACES, MAX_WORKSPACE_NAME, useViewStore } from "../state/viewStore.ts";
import {
  deleteWorkspace,
  problemKey,
  renameWorkspace,
  saveLayoutAs,
  type WorkspaceProblem,
  workspaceNameProblem,
} from "./customWorkspaces.ts";

const close = () => menuDialogStore.getState().close();

/** A name field with the problem under it, shared by Save as and Rename. */
function NameField({
  value,
  onChange,
  problem,
}: {
  readonly value: string;
  readonly onChange: (value: string) => void;
  readonly problem: WorkspaceProblem | null;
}) {
  const { t } = useTranslation();
  return (
    <div className="cw-row">
      <TextField
        aria-label={t("workspace.dialog.nameLabel")}
        placeholder={t("workspace.dialog.namePlaceholder")}
        value={value}
        onChange={onChange}
        maxLength={MAX_WORKSPACE_NAME}
        invalid={problem !== null}
        autoFocus
        onFocus={(event) => event.currentTarget.select()}
      />
      {problem !== null ? (
        <p className="caption cw-problem" role="alert">
          <Icon name="circle-alert" size="sm" />
          <span>{t(problemKey(problem), { count: MAX_CUSTOM_WORKSPACES })}</span>
        </p>
      ) : null}
    </div>
  );
}

/** View > Save layout as…: names the layout on screen and shows it as a workspace. */
export function SaveLayoutDialog() {
  const { t } = useTranslation();
  const customs = useViewStore((s) => s.customWorkspaces);
  const [value, setValue] = useState("");
  const [refused, setRefused] = useState<WorkspaceProblem | null>(null);
  // What is wrong with the text is told after the first try, not while the field is still empty.
  const typed = value.trim() === "" ? null : workspaceNameProblem(value, customs);
  const problem = refused ?? typed;
  useEffect(() => setRefused(null), [value]);
  const submit = () => {
    const result = saveLayoutAs(value);
    if (result.ok) close();
    else setRefused(result.problem);
  };
  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) close();
      }}
      title={t("workspace.dialog.saveTitle")}
      description={t("workspace.dialog.saveBody")}
      onSubmit={submit}
      footer={
        <>
          <Button variant="ghost" size="lg" onClick={close}>
            {t("workspace.dialog.cancel")}
          </Button>
          <Button
            variant="primary"
            size="lg"
            disabled={value.trim() === "" || typed !== null}
            onClick={submit}
          >
            {t("workspace.dialog.save")}
          </Button>
        </>
      }
    >
      <NameField value={value} onChange={setValue} problem={problem} />
    </Dialog>
  );
}

/** Rename workspace…: a custom workspace's new name. */
export function RenameWorkspaceDialog({ workspace }: { readonly workspace: string }) {
  const { t } = useTranslation();
  const customs = useViewStore((s) => s.customWorkspaces);
  const current = customs.find((c) => c.id === workspace);
  const [value, setValue] = useState(current?.name ?? "");
  const [refused, setRefused] = useState<WorkspaceProblem | null>(null);
  const typed = value.trim() === "" ? null : workspaceNameProblem(value, customs, workspace);
  const problem = refused ?? typed;
  useEffect(() => setRefused(null), [value]);
  // Deleted meanwhile (another window, a reset): nothing to rename.
  useEffect(() => {
    if (current === undefined) close();
  }, [current]);
  if (current === undefined) return null;
  const submit = () => {
    const result = renameWorkspace(workspace, value);
    if (result.ok) close();
    else setRefused(result.problem);
  };
  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) close();
      }}
      title={t("workspace.dialog.renameTitle")}
      onSubmit={submit}
      footer={
        <>
          <Button variant="ghost" size="lg" onClick={close}>
            {t("workspace.dialog.cancel")}
          </Button>
          <Button
            variant="primary"
            size="lg"
            disabled={value.trim() === "" || typed !== null}
            onClick={submit}
          >
            {t("workspace.dialog.renameConfirm")}
          </Button>
        </>
      }
    >
      <NameField value={value} onChange={setValue} problem={problem} />
    </Dialog>
  );
}

/** Delete workspace…: asks once; the layout cannot be brought back. */
export function DeleteWorkspaceDialog({ workspace }: { readonly workspace: string }) {
  const { t } = useTranslation();
  const current = useViewStore((s) => s.customWorkspaces.find((c) => c.id === workspace));
  useEffect(() => {
    if (current === undefined) close();
  }, [current]);
  if (current === undefined) return null;
  const confirm = () => {
    close();
    deleteWorkspace(workspace);
  };
  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) close();
      }}
      title={t("workspace.dialog.deleteTitle", { name: current.name })}
      footer={
        <>
          <Button variant="ghost" size="lg" onClick={close}>
            {t("workspace.dialog.cancel")}
          </Button>
          <Button variant="danger" size="lg" onClick={confirm}>
            {t("workspace.dialog.deleteConfirm")}
          </Button>
        </>
      }
    >
      <p className="body">{t("workspace.dialog.deleteBody")}</p>
    </Dialog>
  );
}
