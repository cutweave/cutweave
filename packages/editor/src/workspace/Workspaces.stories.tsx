// SPDX-License-Identifier: GPL-3.0-or-later
// Custom workspaces (WP-2H.01b): the title bar's menu of the person's own workspaces, and the
// questions behind it: a name to save the layout under, a new name, and a yes before deleting.
// The name is checked as it is typed: a name already in use says so and holds Save back.
import { type ReactNode, useLayoutEffect, useRef } from "react";
import { WorkspaceMenu } from "../shell/WorkspaceMenu.tsx";
import { type CustomWorkspace, viewStore } from "../state/viewStore.ts";
import { EditorStory } from "../stories/EditorStory.tsx";
import {
  DeleteWorkspaceDialog,
  RenameWorkspaceDialog,
  SaveLayoutDialog,
} from "./WorkspaceDialogs.tsx";

export default {
  title: "Editor/Workspaces",
};

/** What "Reset layout" goes back to; the stories never switch, so it is never read. */
const LAYOUT = {} as unknown as CustomWorkspace["layout"];

const PODCAST = "custom-4e5f6a7b";

const CUSTOMS: readonly CustomWorkspace[] = [
  { id: "custom-0a1b2c3d", name: "Colour and audio", defaultAspect: "16:9", layout: LAYOUT },
  { id: PODCAST, name: "Podcast", defaultAspect: "16:9", layout: LAYOUT },
  { id: "custom-8c9d0e1f", name: "Vertical captions", defaultAspect: "9:16", layout: LAYOUT },
];

/** Three saved workspaces, and Podcast showing. */
function saved(): void {
  viewStore.setState({ customWorkspaces: CUSTOMS, workspaceId: PODCAST });
}

const dialog = (body: ReactNode) => ({
  render: () => <EditorStory seed={saved}>{body}</EditorStory>,
});

/** View > Save layout as…: a name for the panels as they are now. */
export const SaveLayout = dialog(<SaveLayoutDialog />);

/**
 * A name that is taken, as typed: the field is marked, the problem reads under it and Save waits
 * for another name.
 */
export const NameTaken = {
  ...dialog(<SaveLayoutDialog />),
  play: ({ canvasElement }: { readonly canvasElement: HTMLElement }) => {
    const field = canvasElement.ownerDocument.querySelector<HTMLInputElement>(
      '[role="dialog"] input',
    );
    if (field === null) return;
    // As typing does: the field's value changes, then the input event React listens for.
    const setValue = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
    setValue?.call(field, "Podcast");
    field.dispatchEvent(new Event("input", { bubbles: true }));
  },
};

/** Rename workspace…: the name it has now, ready to be typed over. */
export const Rename = dialog(<RenameWorkspaceDialog workspace={PODCAST} />);

/** Delete workspace…: asked once, since the layout cannot be brought back. */
export const Delete = dialog(<DeleteWorkspaceDialog workspace={PODCAST} />);

const titleBar = {
  display: "flex",
  alignItems: "center",
  height: "var(--toolbar)",
  padding: "0 var(--space-2)",
  background: "var(--surface-0)",
} as const;

/** Presses the button inside once, before the first paint, as a click with the mouse does. */
function Pressed({ children }: { readonly children: ReactNode }) {
  const root = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const button = root.current?.querySelector("button");
    button?.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, button: 0 }));
  }, []);
  return (
    <div ref={root} style={titleBar}>
      {children}
    </div>
  );
}

/**
 * The workspace menu open from the title bar while Podcast shows (its name is on the button):
 * the person's workspaces to switch to, Save layout as…, and Rename and Delete for the one
 * showing.
 */
export const MenuOpen = {
  render: () => (
    <EditorStory seed={saved} size={{ width: "var(--layer-width-md)" }}>
      <Pressed>
        <WorkspaceMenu />
      </Pressed>
    </EditorStory>
  ),
};
