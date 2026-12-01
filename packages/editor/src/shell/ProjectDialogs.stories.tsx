// SPDX-License-Identifier: GPL-3.0-or-later
// The crash-recovery dialog (WP-1M.07), which offers Restore or Discard before anything is
// replayed. It is driven by `project.recovery_available`, so everything it shows is what the
// scan found: how many transactions are pending, when the last one was committed, and whether
// the chain of records runs unbroken to the journal's end (#337). Seeded through
// `sessionStore`, so no crashed engine and no journal are needed.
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
 * The common case: the engine died with 12 committed transactions not yet saved, and the scan
 * read the chain whole. Restore replays them; Discard keeps the project as last saved and puts
 * the journal in the backups folder.
 */
export const Recovery = showRecovery(RECOVERY);

/**
 * The scan found that the records do not run unbroken to the journal's end, so replay will
 * stop before it. **This is also what an ordinary crash looks like**, because the journal ends
 * mid-write: the flag is true after any crash, and after one of those at most the single
 * change being written is missing and it was never acknowledged. The other causes (a corrupt
 * record, a bad magic, a missing header, a revision gap) lose an acknowledged record and
 * everything after it, which is worse. One sentence has to cover both, so it is pitched at the
 * worse one; telling the two apart would mean a second field or an enum on three wire types
 * (#337), which is a contract change and is only designed, not built.
 */
export const RecoveryChainIncomplete = showRecovery({ ...RECOVERY, chain_incomplete: true });
