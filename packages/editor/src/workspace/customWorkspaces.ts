// SPDX-License-Identifier: GPL-3.0-or-later
// Named custom workspaces (WP-2H.01b): "Save layout as…", rename and delete. The model is in
// `state/viewStore.ts` (a custom workspace lives with the person, the project carries a copy of
// each it uses); this is the part that touches the dock and checks what a person typed.
import { i18n, type TKey } from "../i18n/index.ts";
import {
  BUILTIN_WORKSPACES,
  CUSTOM_WORKSPACE_PREFIX,
  type CustomWorkspace,
  cleanWorkspaceName,
  isBuiltinWorkspace,
  MAX_CUSTOM_WORKSPACES,
  viewStore,
  type WorkspaceId,
} from "../state/viewStore.ts";
import { layoutSnapshot } from "./dockHost.ts";

/** Why a name or a save was refused: the catalog key under `workspace.dialog.problem` names it. */
export type WorkspaceProblem = "empty" | "taken" | "limit" | "no-dock";

export type WorkspaceResult =
  | { readonly ok: true; readonly id: WorkspaceId }
  | { readonly ok: false; readonly problem: WorkspaceProblem };

const same = (a: string, b: string): boolean =>
  a.localeCompare(b, undefined, { sensitivity: "accent" }) === 0;

/** Whether `name` can be a workspace's name: not empty, and not another workspace's (any case). */
export function workspaceNameProblem(
  name: string,
  customs: readonly CustomWorkspace[],
  self?: WorkspaceId,
): "empty" | "taken" | null {
  const clean = cleanWorkspaceName(name);
  if (clean === "") return "empty";
  const builtinNames = BUILTIN_WORKSPACES.map((id) => i18n.t(`workspace.${id}`));
  const taken =
    builtinNames.some((n) => same(n, clean)) ||
    customs.some((c) => c.id !== self && same(c.name, clean));
  return taken ? "taken" : null;
}

/** The catalog key of the message for a problem. */
export function problemKey(problem: WorkspaceProblem): TKey {
  switch (problem) {
    case "empty":
      return "workspace.dialog.problem.empty";
    case "taken":
      return "workspace.dialog.problem.taken";
    case "limit":
      return "workspace.dialog.problem.limit";
    case "no-dock":
      return "workspace.dialog.problem.noDock";
  }
}

/** A new id: `custom-` and eight hex digits. Not secret, only unlikely to repeat. */
export function newWorkspaceId(): string {
  const bytes = new Uint8Array(4);
  globalThis.crypto.getRandomValues(bytes);
  return `${CUSTOM_WORKSPACE_PREFIX}${[...bytes].map((b) => b.toString(16).padStart(2, "0")).join("")}`;
}

/** The text a workspace shows under: a built-in's translated name, or a custom one's own. */
export function workspaceName(
  id: WorkspaceId,
  customs: readonly CustomWorkspace[] = viewStore.getState().customWorkspaces,
): string {
  return isBuiltinWorkspace(id)
    ? i18n.t(`workspace.${id}`)
    : (customs.find((c) => c.id === id)?.name ?? id);
}

/**
 * Saves the layout on screen as a workspace of its own and shows it. The panels stay as they
 * are; the other workspace the person was in keeps its edits too (this is a copy, not a move).
 */
export function saveLayoutAs(name: string, id: string = newWorkspaceId()): WorkspaceResult {
  const view = viewStore.getState();
  const problem = workspaceNameProblem(name, view.customWorkspaces);
  if (problem !== null) return { ok: false, problem };
  if (view.customWorkspaces.length >= MAX_CUSTOM_WORKSPACES) return { ok: false, problem: "limit" };
  const layout = layoutSnapshot();
  if (layout === null) return { ok: false, problem: "no-dock" };
  const added = view.addCustomWorkspace({
    id,
    name: cleanWorkspaceName(name),
    defaultAspect: view.aspect,
    layout,
  });
  return added ? { ok: true, id } : { ok: false, problem: "limit" };
}

/** Renames a custom workspace; the built-ins keep their names. */
export function renameWorkspace(id: WorkspaceId, name: string): WorkspaceResult {
  const view = viewStore.getState();
  if (!view.customWorkspaces.some((c) => c.id === id)) return { ok: false, problem: "no-dock" };
  const problem = workspaceNameProblem(name, view.customWorkspaces, id);
  if (problem !== null) return { ok: false, problem };
  view.renameCustomWorkspace(id, name);
  return { ok: true, id };
}

/** Deletes a custom workspace; when it is showing, the dock goes to Long-form. */
export function deleteWorkspace(id: WorkspaceId): boolean {
  const view = viewStore.getState();
  if (!view.customWorkspaces.some((c) => c.id === id)) return false;
  view.deleteCustomWorkspace(id, "long-form");
  return true;
}
