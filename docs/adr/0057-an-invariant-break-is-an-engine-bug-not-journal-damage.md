# ADR-0057: An invariant break is an engine bug, not journal damage

- **Status:** Accepted (product owner, 2026-12-01) for the recovery half, built under issue #337; the prevention half is appended when its cost has been measured; the amendment for issue #396 (the recovery offer says what a restore will bring back) is **Accepted** (owner's standing instruction of 2026-12-01, recommended option; recorded 2026-12-02); the addendum for issue #398 (an unreadable journal is an offer too) is **Accepted** (owner's standing instruction of 2026-12-01, recommended option; recorded 2026-12-02); the addendum for issue #412 (an unreadable segment a later save started is a loss) is **Accepted** (owner's standing instruction of 2026-12-01, recommended option; recorded 2026-12-03)
- **Date:** 2026-12-01
- **Deciders:** Product owner (issue #337)
- **Supersedes:** none
- **Architecture refs:** `docs/01-architecture.md` §5.1 (commands), §7 (persistence and recovery); issues #337, #374, #336

## Context

A transaction that breaks a document invariant **commits with no complaint**. The commit path's
`violations()` check is gated on `if t.rebased` (`crates/cutweave-commands/src/doc/state.rs`), so a
plain uncontended commit — nearly all of them — is unchecked. Neither **load nor save** validates:
`crates/cutweave-engine/src/project_io/mod.rs` contains no `violations()` or `validate()` call at
all, so a broken document is **silently persisted**.

Journal replay, however, **did** check — and stopped. It set `damaged = true`, preserved the
segment as `journal-replaced-*`, and dropped that record **and every record after it**.

So the system had a divergence, and it ran in the harmful direction. Recovery could not produce a
document the engine would have refused; it refused to reproduce one the engine **had already
accepted**. An engine bug was converted into **silent loss of the user's later, valid work**, at
recovery time, with nothing before that point telling anyone.

Two things kept this invisible:

- `crates/cutweave-engine/src/journal/scan.rs` asserted the guarantee that does not exist, in as
  many words: *"the engine never commits one that breaks an invariant"*. A comment asserting an
  invariant nobody checks.
- `StopReason::Invariant` was **constructed in one place and asserted nowhere**, so the entire
  recovery behaviour on this divergence was untested.

## Decision

### Replay restores the record and the work after it

Asked directly, the product owner answered **"Yes, fix it now (Recommended)."** So:

**Replay applies an invariant-breaking record as the engine accepted it, records the fact, and
keeps every later record.** The document is restored exactly as it was live — invariant break and
all — rather than quietly repaired, because repairing it would be a second guess at what the user
meant.

The fact is recorded in three layers, so the load-bearing part does not depend on the wire:

1. **`ReplayReport::invalid: Vec<ReplayInvariant>`** — a non-wire Rust type, one entry per record,
   each naming the segment, the offset and the first violation that record introduced. This is the
   record of fact and what the tests assert.
2. **A `tracing::warn!` per record**, carrying segment, offset, transaction and violation, saying
   that the document needs looking over and the journal does not.
3. **`ProjectRecoverOutput.invalid: u32`** — a **new, additive field on a wire result**. A count,
   not a list: the wire stays bounded and the detail lives in the log. Existing clients reading
   `project`, `applied` or `damaged` are unaffected.

Each existing channel was considered and rejected as dishonest: `applied` counts restored
transactions and says nothing about soundness; `records`, `base_rev` and `last_rev` on
`project.recovery_available` are pre-replay facts, decided before any invariant is known; and
`damaged` is the tempting one that must not be reused, for the reason below. The choice was a new
field or silence, and silence is what misleads.

### `damaged` keeps its meaning: the journal could not be read

**An invariant break does not set `damaged`.** It is computed in two places from `report.stopped`
alone, so because such a record no longer produces a stop, **neither expression needed changing**
and `damaged` now means only what its documentation always claimed: the journal could not be read,
and work was therefore lost.

The journal was read in full here, every transaction was restored, and nothing was lost. Calling
that "damaged" spends the credibility the next real warning will need.

A consequence that follows and must not be "tidied" away: `preserve_resume` is
`(discard && file_len > resume.offset) || damaged`, so with `damaged` false the segment is **not**
set aside as `journal-replaced-*`. That is correct — recovery keeps appending to that very segment,
and preserving it would mean copying a healthy journal into backups and telling the user their file
had been replaced. The computation carries a comment saying so.

### A reason nothing produces is removed

`StopReason::Invariant` is deleted. Nothing constructs it any more, and a variant of "why reading a
segment stopped" that is never a reason anything stopped is the same class of false statement as
the docstring above. `StopReason` is not serialized, so this is not a wire change.

### What the person is told

When `invalid > 0` the recovery dialog says so, in the design voice, leading with what is true and
reassuring — the work is back — and then that the project is worth looking over. It must **not** use
the word "damaged", which here would be false.

## Consequences

- **The data loss is gone.** A record the engine accepted is restored, and so is everything after
  it. That was the urgent half, which is why it landed before the prevention half was measured.
- The document can now be restored in a state that fails `validate()`. That is deliberate and
  honest: the alternative is losing the user's work over the engine's mistake. It also means
  `invalid > 0` is a **bug report about Cutweave**, and the log carries what an engineer needs.
- A violation is **attributed once**, to the record that introduced it. Every later record's
  `violations()` still contains an earlier break, so the checking pass carries the previously-seen
  set forward; without that, one bad record would blame every transaction after it, and a record
  that *fixes* a violation would be blamed too. A sound chain still pays **zero** validation cost:
  the fast pass runs with no checking, and the attributing pass runs only when the end state is
  invalid.
- **Genuine corruption is untouched.** It is detected in the scan, before replay — a bad checksum,
  magic, header or a malformed or truncated record — and `Gap` and `PatchMismatch` remain in-replay
  stops. The invariant check sits *after* a successful apply, so it is reachable only by a record
  that decoded, checksummed, continued the revision chain and applied cleanly. The distinction is
  principled: *the bytes could not be read or applied* versus *the bytes applied fine and produced
  a document the engine should not have produced*. Only the second is an engine bug; only the first
  is damage.
- The schema hash moves with the new field, so the editor and the engine ship together.

## The prevention half, not yet decided

The owner's answer on prevention was **"Refuse, after measuring (Recommended)"**: drop the
`if t.rebased` guard so **every** commit runs the check, keeping `check_rebased`'s
diff-against-before so a user whose document is already invalid is not locked out.

That is **conditional on a measurement** and is therefore not part of this decision yet. Two things
are already known and should be recorded before anyone gathers a figure:

- **The obvious benchmark would measure the wrong thing.** `cutweave-bench`'s fixture places with
  `"link": false` and attaches nothing, so it has zero linked groups and zero attachments — exactly
  the structures the invariant is about. A fixture variant with attached, linked pairs is needed,
  and the honest answer is **two numbers**, not one.
- **The cost objection is already partly conceded by the design, and the cost is one call, not two.**
  `check_rebased` and `check_still_valid` each run `violations()` once and **return early when it is
  empty**; the second call happens only for a document that is *already* invalid. So a rebased
  commit, an undo and a redo each pay one full validation in release today, and dropping the
  `if t.rebased` guard would make a plain commit pay the same one. The measured figure is therefore
  the figure, with no doubling.

When the figures exist, this ADR gains an appended section: Accepted with the numbers in it, or the
numbers brought back to the owner if the cost is unacceptable.

### Follow-up this decision does not settle

**#374** — one linked-partner rule with two behaviours: `item.link` refuses where `audio.extract`
silently inherits the parent. That divergence exists *because* nothing central enforces the rule, so
it is resolved by the prevention half rather than by picking one per-command flavour and copying it.
A small owner question comes with it: once the central check refuses, `audio.extract` must either
attach the sound itself before committing — keeping today's helpful behaviour, now explicit — or
start refusing.

## Amendment, 2026-12-02: the recovery offer says what a restore will bring back

- **Status:** Accepted (owner's standing instruction of 2026-12-01: take the recommended option; recorded 2026-12-02). The recommended option below was chosen.
- **Scope:** the decision above is unchanged. This adds one field to the recovery offer and
  changes how its counts are found, so the offer and the restore cannot disagree. Found by #396.

### What #396 found

The offer (`project.recovery_available`, and `recovery` on `ProjectStatus` and `project.opened`)
came from a scan that applied nothing. It counted every record that decoded and continued the
revision chain. A record can do both and still not apply, because its patch's preimages differ
from the document, and only replay finds that: it stops there (`StopReason::PatchMismatch`) and
restores neither that record nor any after it. So the dialog promised every record, warned of
nothing, and the restore brought back fewer, with `records_lost` set on a result the dialog never
sees. The sentence above that calls `records` and `last_rev` "pre-replay facts" was the cause,
written down as a design.

The dialog's one warning was also on the wrong flag. It was gated on `chain_incomplete`, which is
true after every ordinary crash (ADR-0055), so it warned when nothing was lost and stayed silent
when something was.

### Decision (recommended)

1. **The offer is a dry run of the restore.** When a project opens with unsaved work, the engine
   replays the chain onto the saved document, with the same function and the same document the
   restore will use (the fast pass, without the invariant checks, which never stop a replay), and
   offers what that replay produced. `records` is how many transactions will be restored, and
   `last_rev` and `last_ts` belong to the last of them. Their documentation already promised this
   ("Transactions a restore would replay", "The revision a restore reaches"), so this is a fix to
   their values, not a new shape.
2. **The offer gains `records_lost: bool`**, on `RecoveryAvailable`, `RecoveryInfo` and the
   `project.recovery_available` payload. It is `ProjectRecoverOutput.records_lost` known before
   the restore instead of after it: the same name for the same fact, computed by the same rule
   (`ReplayReport::records_lost`) from the same replay. A torn tail does not set it, since that
   record was never acknowledged. An invariant-breaking record does not set it either: by the
   decision above it is restored, so it is not a loss and the dry run counts it as restored.
3. **`chain_incomplete` keeps its meaning and stops deciding what the person is told.** It still
   says that the chain does not run unbroken to the journal's end. The dialog warns on
   `records_lost` alone, so an ordinary crash no longer shows a warning. When records will be
   lost, the warning says so and says in one sentence that they are kept in the project's
   backups folder. The engine already preserves that segment there.
4. **An offer with nothing to restore is still an offer.** If the first transaction after the
   save will not apply, the offer has `records: 0`, `records_lost: true`, `last_rev` equal to
   `base_rev`, and `last_ts` set to the newest transaction the journal holds. The dialog then
   offers Discard alone. Returning no offer would make the loss silent. An unreadable first
   record yields the same offer since #398 (see the addendum below).

### Options considered

- **Recommended: the above.** It adds one field to three carriers and moves the schema hash.
- **No new field.** The dry run would set `chain_incomplete` on a patch mismatch and supply the
  counts. The shape stays the same, but the warning stays pitched at the worse case and shows
  after every ordinary crash, the false alarm ADR-0055 found. A client still could not tell
  "nothing lost" from "records lost" before deciding.
- **An enum in place of `chain_incomplete`** (`whole`, `torn`, `lost`). It is one field with
  three states, but it renames a field ADR-0055 accepted a day earlier and breaks every reader
  of it, for no fact the recommended option lacks.
- **A cheaper check than a replay**, such as testing each record's preimages against the saved
  document alone. Rejected as unsound: a preimage depends on every record before it, so only
  applying them in order answers the question. The replay is cheap. The model's persistent
  collections make each step's copy O(1), so it costs about the size of the patches, and the
  restore pays that cost again anyway.

### Consequences

- An open with unsaved work replays the journal twice, once to offer and once to restore. The
  offer's replay skips the invariant checks, so a sound journal costs one patch pass more than
  before. An open with nothing unsaved costs nothing more, because there is nothing to replay.
- The offer is assessed when the project opens, against the document as opened (media already
  relinked), so it is exactly what the session's restore will replay onto. If the journal must
  be scanned again after a failed start, the first assessment stands.
- The schema hash changes, so the editor and the engine ship together. `records_lost` is a new
  required field on an output, and a client that does not read it is unaffected.
- `ProjectRecoverOutput.records_lost` is still derived by hand in the engine's
  `decide_recovery`, alongside `ReplayReport::records_lost`. A test pins that the offer and the
  result agree. Moving that line to the shared rule is a one-line follow-up outside this change.

## Addendum, 2026-12-02: a journal that cannot be read is an offer too (#398)

- **Status:** Accepted (owner's standing instruction of 2026-12-01: take the recommended option;
  recorded 2026-12-02). The recommended option below was chosen.
- **Scope:** appends to the #396 amendment. No field is added and no shape changes. It widens
  when an offer is made, says what `last_ts` holds when no transaction can be read, and makes
  the torn-tail exemption apply only at the journal's tail.

### What #398 found

When the first record of the unsaved work could not be read, the scan had no transaction to
count and made no offer. The project opened as saved and the journal went to the backups
folder with nothing said. It happens two ways. The newest segment's header is unreadable, so
no segment that reads continues the saved document and the chain is empty. Or the header reads
and the first transaction does not. A supervised restart was silent the same way, because main
calls `project.recover` only when the status carries an offer.

Checking the rule also showed that a torn record in a segment followed by a later segment
counted as no loss. The engine wrote on after that record, so it had been acknowledged, and
replay dropped the later segment with it.

### Decision (recommended)

1. **Unsaved work whose first record cannot be read is an offer with nothing to restore:**
   `records: 0`, `last_rev` equal to `base_rev`, `chain_incomplete: true` and
   `records_lost: true`. This is #396's zero-restorable state, so the dialog offers Discard
   alone. Saves wait for the decision as they do for any offer, and `project.recover` reports
   `records_lost` by the same rule. There are two cases:
   - The chain stops before its first transaction at a record that may have been acknowledged:
     anything but a torn record at the journal's end, or a revision gap.
   - No segment that reads continues the saved document, and a journal file's header cannot be
     read past a torn end. `base_rev` is then 0, the revision the session starts the saved
     document at when there is no journal, and the restore reports a stop at that file.

   A file cut short inside its magic or its header, or right after the magic, holds nothing that
   was acknowledged, so it yields no offer.
2. **When no transaction can be read, `last_ts` is when the journal file was last written,** as
   the file system reports it. For an unreadable header it is the newest such file, and the Unix
   epoch where the file system gives no time. This is the one change in what a field says. The
   dialog does not show the time when nothing will come back.
3. **A torn record is a torn tail only in the journal's last segment.** Anywhere else the engine
   wrote on after it, so it was acknowledged, and replay skips the later segments as well. In
   that case `records_lost` is set and the segment is kept in the backups folder. `ReplayStop`
   gains `at_end`, which is Rust-only and not on the wire. This makes the code match what the
   fields already said: "a torn tail does not set it".
4. **The dialog** says in one sentence that the unsaved edits could not be read and are kept in
   the project's backups folder. The note under it stops naming the folder a second time. The
   same sentence covers #396's case, where the first transaction reads but does not apply, and
   matches the restart notice's wording (#394, #397).

### Options considered

- **Recommended: the above.** No wire shape changes. The schema hash moves only with the doc
  comments.
- **A new field to tell "could not be read" from "does not apply".** Rejected: the person is
  told the same thing and does the same thing (Discard). A client that needs the difference
  already has `chain_incomplete`, which is set when reading stopped and clear when every record
  read whole.
- **`last_ts` from the segment header's `created_at`.** That time is in the journal, but it is
  when the segment began, which can be hours before the lost work, and an unreadable header has
  none.
- **Also reporting an unreadable file beside a chain that reads.** Rejected for now. Nothing
  tells a newer segment whose header failed from the previous journal, whose work the saved
  document already holds, so the warning would also appear after a clean save. **Since filed
  (#412).**

### Consequences

- A journal the engine cannot read is reported once. Deciding moves the file to the backups
  folder, so the next open is clean.
- A restart over such a journal reports `applied: 0` and `records_lost: true`, and the restart
  notice (#394, #397) says that none of the unsaved edits could be read.
- An open reads each journal file's modification time once more.

## Addendum, 2026-12-02: an unreadable segment a later save started is a loss (#412)

- **Status:** Accepted (owner's standing instruction of 2026-12-01: take the recommended option;
  recorded 2026-12-03). The recommended option below was chosen and is what the code implements.
- **Scope:** appends to the #398 addendum and replaces its rejected option "also reporting an
  unreadable file beside a chain that reads". No field is added, no shape changes and the
  journal format is untouched.

### What #412 found

A save rotates the journal before it writes the document: the new segment is synced with a
header naming the document about to be written, and the edits after the save go to it. If the
document write then fails, the document on disk is the older one, and the chain that continues
it runs through the older segment, which holds the edits up to the save. When the newer
segment's header cannot be read as well, that chain still reads, so the project opened from it
and the edits in the newer segment were dropped with nothing said. #398 left this out because
nothing seemed to tell that file from the previous journal of a clean save, whose work the saved
document holds; a warning would have fired after every clean save with a damaged previous
journal.

### Decision (recommended)

1. **The segment's name places it.** The writer names a segment `<base-rev>.jnl`, or
   `<base-rev>-<k>.jnl` when that name is taken, and a save starts its segment at the revision
   it saves. Every segment builds on a revision at least that of the one before it. So beside a
   chain that reads, an unreadable file whose name builds on a revision **past** the chain's
   first segment (the one naming the document on disk) was started by a later save whose
   document did not land, and the work in it is newer than the document.
2. **Such a file is a loss**, reported like #398's: the offer sets `chain_incomplete` and
   `records_lost`, `records` counts what the chain brings back, and the restore reports a stop
   at that file. A file cut short in its magic or its header still yields nothing, since nothing
   in it was acknowledged. The file goes to the backups folder as every unreadable file does.
3. **Anything else beside a chain that reads stays silent**: a name at or before the saved
   revision, or one the writer would not have given. The previous journal of a clean save is
   always among these, so a clean save never warns.

### The case this does not see

A save of the revision already on disk (saving twice with no edit between) whose document
write fails names its segment like the previous journal of a clean double save (`1.jnl` beside
`1-1.jnl`, and `<k>` is reused once a name is free). If that segment's header is then unreadable,
the edits after it are still dropped without a word. It needs, in order: a save of an unchanged
project, a failed document write, edits, a crash, and a damaged header. A test pins the clean
side of the same names (see Consequences); nothing in the files tells the two apart. **Since filed (#426).**

### Options considered

- **Recommended: the above.** No format change; it closes the case that follows an ordinary
  edit and save, and leaves the one above.
- **A header field naming the segments a save supersedes** (`supersedes: ["1.jnl"]`). The
  newest readable header would then account for every older file, and an unreadable file it
  does not name is newer, which also closes the case above. It adds a field to the journal
  format (format 4) and does nothing for segments written before it. Not taken now; it is the
  way to close the remaining case if the owner wants it.
- **Modification times.** A newer segment is written after the chain's last write, but copying
  a project folder resets or reorders them, coarse file systems give equal times, and a clock
  change reverses them. Rejected as unsound.
- **Leave it unreported**, as #398 did. Rejected: the case is the one a failed save produces,
  and the person loses edits with nothing said.

### Consequences

- `crates/cutweave-engine/tests/journal.rs` pins both sides:
  `an_unreadable_segment_of_a_save_that_did_not_land_is_a_loss` and
  `a_damaged_previous_journal_of_the_same_revision_is_not_a_loss`, beside #398's
  `a_damaged_previous_journal_beside_a_chain_that_reads_is_not_a_loss`.
- A file renamed by hand, or by a sync tool (`2 (1).jnl`), is not placed and stays silent, as
  before this addendum.
