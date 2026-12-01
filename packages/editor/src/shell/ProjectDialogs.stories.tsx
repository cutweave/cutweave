// SPDX-License-Identifier: GPL-3.0-or-later
// The project flows' dialogs as a person meets them (WP-1M.07, issue #367). Each story seeds the
// prompt the flow would have raised and renders the real `ProjectDialogs`, so what is on screen
// is what the editor shows; the buttons resolve the prompt, which is all a flow waits for.
import { engineStore } from "../engine/engineStore.ts";
import { sessionStore } from "../session/sessionStore.ts";
import { sessionUiStore } from "../session/sessionUiStore.ts";
import { EditorStory } from "../stories/EditorStory.tsx";
import { ProjectDialogs } from "./ProjectDialogs.tsx";

export default {
  title: "Editor/Project dialogs",
};

const noop = (): void => {};

/**
 * Closing the window with unsaved edits and an engine that has stopped for good (issue #367):
 * neither Save nor Discard could be honoured, so the notice says what happened, where the edits
 * are, and offers Close window or Restart engine. The product owner's answer was "tell me, then
 * close", so Close window is the emphasized one.
 */
export const EngineStopped = {
  render: () => (
    <EditorStory
      seed={() => {
        sessionStore.setState({ known: true, name: "Launch teaser", dirty: true });
        engineStore.setState({ blocked: { kind: "engine-failed", message: "4 times in 60 s" } });
        // `resetEditorStores` does not own the prompts, so each story sets all of them.
        sessionUiStore.setState({
          unsaved: null,
          naming: null,
          engineStopped: { project: "Launch teaser", resolve: noop },
        });
      }}
    >
      <ProjectDialogs />
    </EditorStory>
  ),
};

/** The ordinary prompt, for comparison: an engine is there, so Save and Discard both work. */
export const Unsaved = {
  render: () => (
    <EditorStory
      seed={() => {
        sessionStore.setState({ known: true, name: "Launch teaser", dirty: true });
        sessionUiStore.setState({
          engineStopped: null,
          naming: null,
          unsaved: { project: "Launch teaser", resolve: noop },
        });
      }}
    >
      <ProjectDialogs />
    </EditorStory>
  ),
};
