// SPDX-License-Identifier: GPL-3.0-or-later
// The project flows' dialogs as a person meets them (WP-1M.07, issues #367 and #396). Each story
// seeds the prompt the flow would have raised and renders the real `ProjectDialogs`, so what is on
// screen is what the editor shows; the buttons resolve the prompt, which is all a flow waits for.
//
// The crash-recovery dialog offers Restore or Discard before anything is replayed. It is driven by
// `project.recovery_available`, so everything it shows is what the engine found before the person
// decides: how many transactions a restore brings back (a dry run of the replay counted them,
// #396), when the last of them was committed, and whether newer ones will be lost. Seeded through
// `sessionStore`, so no crashed engine and no journal are needed.
import type { RecoveryInfo } from "@cutweave/protocol";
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
 * Built from local time, so the dialog reads 14:05 wherever the screenshot is taken.
 */
const LAST_AT = new Date(2026, 10, 23, 14, 5).getTime();

const RECOVERY: RecoveryInfo = {
  records: 12,
  base_rev: 1,
  last_rev: 13,
  last_ts: LAST_AT,
  chain_incomplete: false,
  records_lost: false,
};

/** The recovery dialog over `recovery`, with no other dialog competing for the screen. */
const showRecovery = (recovery: RecoveryInfo) => ({
  render: () => (
    <EditorStory
      seed={() => {
        sessionStore.setState({ known: true, name: "Harbour cut", recovery });
        // `EditorStory` resets the session store but not the UI one, and a `busy` left over
        // from another story would show the dialog with both buttons disabled.
        sessionUiStore.setState({ unsaved: null, naming: null, busy: false });
      }}
    >
      <ProjectDialogs />
    </EditorStory>
  ),
});

/**
 * The common case: the engine died with 12 committed transactions not yet saved, and every one
 * of them replays. Restore brings them back; Discard keeps the project as last saved and puts
 * the journal in the backups folder.
 */
export const Recovery = showRecovery(RECOVERY);

/**
 * An ordinary crash: the journal ends mid-write, so the scan finds that its records do not run
 * unbroken to the end (`chain_incomplete`). The torn record was never acknowledged, so nothing
 * the person saw is missing, and the dialog looks exactly like the common case: **no warning**.
 * Before #396 this state showed one, because the dialog could not tell it from a lost record.
 */
export const RecoveryChainIncomplete = showRecovery({ ...RECOVERY, chain_incomplete: true });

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
        // `resetEditorStores` does not own the prompts, so each story sets all of them. `busy`
        // is one of them: it survives into the next story and would render both buttons
        // disabled, which the recovery stories above found the hard way (#337).
        sessionUiStore.setState({
          unsaved: null,
          naming: null,
          busy: false,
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
          busy: false,
          unsaved: { project: "Launch teaser", resolve: noop },
        });
      }}
    >
      <ProjectDialogs />
    </EditorStory>
  ),
};

/**
 * Records will be lost (#396): the tenth of twelve transactions reads whole but its patch does
 * not apply to the document, so replay will stop there. The engine found that before offering,
 * so the text and the button promise the nine that will come back, and a warning says the
 * newest edits will not, and where they are kept.
 */
export const RecoveryRecordsLost = showRecovery({
  ...RECOVERY,
  records: 9,
  last_rev: 10,
  records_lost: true,
});

/**
 * Records will be lost and none will come back: the first transaction after the save does not
 * apply, or (#398) the journal cannot be read at all, its header or its first transaction. The
 * dialog looks the same for each: there is nothing to restore, so only Discard is offered, as
 * the primary action, and one sentence says the edits could not be read and names the backups
 * folder, which the note under it then leaves out.
 */
export const RecoveryNothingRestorable = showRecovery({
  ...RECOVERY,
  records: 0,
  last_rev: 1,
  records_lost: true,
});
