// SPDX-License-Identifier: GPL-3.0-or-later
// The crash-recovery dialog (WP-1M.07), which offers Restore or Discard before anything is
// replayed. It is driven by `project.recovery_available`, so everything it shows is what the
// engine found before the person decides: how many transactions a restore brings back (a dry run
// of the replay counted them, #396), when the last of them was committed, and whether newer ones
// will be lost. Seeded through `sessionStore`, so no crashed engine and no journal are needed.
import type { RecoveryInfo } from "@cutweave/protocol";
import { sessionStore } from "../session/sessionStore.ts";
import { sessionUiStore } from "../session/sessionUiStore.ts";
import { EditorStory } from "../stories/EditorStory.tsx";
import { ProjectDialogs } from "./ProjectDialogs.tsx";

export default {
  title: "Editor/Project dialogs",
};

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
