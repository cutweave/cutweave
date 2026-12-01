# ADR-0057: An invariant break is an engine bug, not journal damage

- **Status:** Accepted (product owner, 2026-12-01) for the recovery half, built under issue #337; the prevention half is appended when its cost has been measured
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
