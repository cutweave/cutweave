# ADR-0052: An Invalid error carries a reason code

- **Status:** Accepted (product owner, 2026-11-30); to be built in Phase 2 under issue #302
- **Date:** 2026-11-30
- **Deciders:** Product owner (issue #302)
- **Supersedes:** none
- **Architecture refs:** `docs/01-architecture.md` §5.1 (commands and errors), §14; issues #302, #278, #279; [ADR-0050](0050-a-view-patch-names-the-project-it-is-for.md) (`ConflictReason::WrongProject`)

## Context

`CmdError` gives every refusal a machine code for its *kind* — `invalid`, `conflict`, `forbidden`,
`unsupported` — and some kinds narrow it further. A `Conflict` carries a `ConflictReason`, a closed
enum of seven values with snake_case wire names (`stale_rev`, `item_in_gesture`, `wrong_project`).
A failed job carries an `error_code` (#238).

`Invalid` carries no such thing. Its fields are a JSON Pointer into the params and a human message:

```rust
Invalid {
    /// JSON Pointer (RFC 6901) into the params.
    path: String,
    /// What is wrong.
    msg: String,
}
```

`Invalid` is also the busiest refusal in the system, because it is what a semantic check returns.
So a client that must tell one refusal from another has only the English prose to go on, and two
places are already doing exactly that.

`packages/editor/src/compound/reasons.ts` holds **fourteen regular expressions** matched against the
engine's message, to decide what to show a person:

```ts
{ test: /cannot play itself/i,                  key: "compoundClip.reason.cycle" },
{ test: /compound clips use this sequence/i,    key: "compoundClip.reason.inUse" },
{ test: /may nest (\d+) sequences deep/i,       key: "compoundClip.reason.tooDeep", number: "limit" },
…
```

One of them even captures a number out of the prose to fill in a limit. The file's own header says
what this is:

> The messages carry no code of their own yet (WBS 2B.04 "As built": `Invalid` has no `code`), so
> they are told apart by their wording; a change to a message there breaks a test here, not a
> person's toast.

That is the honest version of the problem, and it understates it in one way. `model.test.ts` pins
those strings, so a reworded engine message is caught by a test — but only because the editor and
the engine are in one repository and one test run. Any other client has no such protection. And a
message that is ever translated, or reworded for a person rather than an agent, cannot be matched
at all.

WP-2B.04 (#278) ran into the same wall from the other side: it refuses a compound cycle with a
clear message rather than a typed code, and left it that way deliberately, because adding a code
changes the error wire shape for every command.

## Decision drivers

- A refusal a client must act on differently is part of the contract. Prose is not a contract: it
  changes for good reasons — clarity, translation, a better suggestion — and every such change is
  a silent breaking change today.
- The system already has the right pattern in `ConflictReason`. A second, different mechanism for
  the same job would be worse than either alone.
- The wire shape of `Invalid` is used by every command. Whatever is added must be additive and
  optional, so an older client and an unmigrated call site both keep working.
- The codes are for programs. The message stays for people and for agents reading text.
- A free-form code string would be the cheapest thing to build and the worst to live with: it
  invites a new spelling per call site and can never be exhaustively handled.

## Decision

**`Invalid` gains an optional reason code, drawn from a small closed list per family, as
`ConflictReason` does for conflicts.**

The product owner chose the closed-list-per-family shape over a free-form string, on 2026-11-30.

Concretely:

1. `CmdError::Invalid` gains a third field, `reason: Option<InvalidReason>`. It is optional, and
   `None` serializes as an absent field, so today's wire form is unchanged for every call site
   that has not been given a code.
2. `InvalidReason` is **family-tagged**: a closed Rust enum whose variants each carry that family's
   own closed enum, for example `InvalidReason::Compound(CompoundReason)`. A family is a coherent
   area of the model, not a command.
3. On the wire a reason is a single string, `"<family>.<code>"` — `compound.cycle`,
   `compound.too_deep` — in snake_case per segment, matching `ConflictReason`'s naming. One string
   field keeps client matching simple while Rust keeps the list closed and exhaustively matchable.
4. **The message is unaffected.** `msg` and `path` keep their meaning, and a code never replaces
   the human text.
5. **A code carries no data.** Where a client needs a number out of a refusal — the nesting limit
   behind `compound.too_deep` — that number belongs in a typed field, not parsed from prose. See
   the open question below.

The first family is `compound`, because two shipped work packages are already matching on its
wording. Its codes come from the fourteen patterns in `reasons.ts`: `cycle`, `sequence_in_use`,
`too_deep`, `too_wide`, `selection_gap`, `no_length`, `no_track`, `empty_sequence`,
`trimmed_start`, `trimmed_end`, `speed`, `reversed`, `frozen`, `no_room`.

Other families get codes when a client needs them, not pre-emptively. An `Invalid` with no reason
stays perfectly legal — most schema validation failures want the pointer and the message and
nothing more.

## Consequences

**Good.**

- `reasons.ts` loses its regular expressions and becomes a map from code to text. A reworded engine
  message stops being a breaking change for the editor, and stops being an undetectable one for
  everybody else.
- WP-2B.04's deliberate gap closes: a compound cycle can be refused with a code.
- Messages become free to improve and to translate.
- Because the field is optional, this can be built family by family, and the compound family alone
  pays for the work.

**Bad, or at least a cost.**

- One more thing to get right at each call site. A code that is wrong is worse than no code, since
  a client will trust it.
- The closed list is a contract: removing or renaming a code is a breaking change, and adding one
  means a client may meet a code it does not know. Clients must treat an unknown reason as "no
  reason" and fall back to the message — this is the same rule that already applies to a `Conflict`
  with an unfamiliar reason, and it must be stated in the client guidance.
- Families need judgement. Too many and clients match on a moving target; too few and a family's
  list stops being small.

**Explicitly not decided here.** This ADR does not add codes to any family other than `compound`,
does not change `path` or `msg`, and does not touch the other `CmdError` variants.

## Open question for the build

`compound.too_deep` and `compound.too_wide` are refusals whose number a client genuinely needs —
today `reasons.ts` captures `(\d+)` out of the message to fill in a limit. A code alone does not
carry it, so either:

- **(a)** `Invalid` also gains an optional typed field for it, or
- **(b)** the limit keeps coming from the message for now, and those two codes are the ones where
  prose-parsing survives.

(a) is the cleaner contract and the larger change; (b) leaves a known wart in exactly the place
this ADR exists to remove. **Recommendation: (a)**, decided when the compound family is built, with
the field shaped by what the two codes actually need rather than invented here. Whichever is chosen
goes in the as-built note.

## Alternatives considered

**A free-form code string.** Cheapest to build. Rejected by the product owner: nothing stops a new
spelling per call site, no client can handle the set exhaustively, and it would diverge from
`ConflictReason` for no gain.

**One flat global `InvalidReason` enum.** Simpler on the wire, no family segment. Rejected because
`Invalid` is the busiest refusal in the system: a single list would grow without bound, and every
client matching it would have to care about codes from areas it never touches.

**A new error kind per family, beside `Invalid`.** Would give each family its own typed variant.
Rejected: it changes the error kind for existing refusals, which breaks every client that switches
on the kind, to solve a problem an optional field solves additively.

**Leave it, and keep pinning the strings in tests.** This is the status quo, and it works inside
this repository only because the editor and engine share a test run. Rejected: it is not a contract
anyone outside can rely on, and it makes every message improvement a risk.

## As built (issue #302, 2026-11-30)

- **Engine.** `CmdError::Invalid` is `{path, msg, reason: Option<InvalidReason>, limit: Option<u32>}`.
  `InvalidReason` is `Compound(CompoundReason)`, serialized by hand as the one string
  `"compound.<code>"`; `CompoundReason` has the fourteen codes above. Both are `#[non_exhaustive]`.
  `reason` and `limit` are absent on the wire when `None`, so every call site without a code
  keeps its wire form (pinned by a test). `CmdError::invalid(..).with_reason(..).with_limit(..)`
  is how a site gets a code; `under()` and the media sinks that rewrite a path keep both.
- **`#[non_exhaustive]` is a deliberate deviation from the Decision's wording.** Decision 2 says Rust
  "keeps the list closed and exhaustively matchable". Both `InvalidReason` and `CompoundReason`
  are `#[non_exhaustive]`, so a crate other than `cutweave-commands` cannot match them
  exhaustively and needs a wildcard arm. That trades exhaustive matching for additive evolution,
  which the ADR also requires ("adding one means a client may meet a code it does not know"; a new
  code or family must not break a client). The two lines pull against each other, and this build
  chose the second. The exhaustiveness line is narrower than it sounds: it holds inside the
  defining crate (`name()`, `family()` and `code()` are exhaustive matches, so a new code cannot be
  left without a wire name), and the closed list is closed on the wire (one `<family>.<code>`
  string per code, a schema enum), not for a downstream Rust `match`.
- **Open question: (a), shaped as one number.** The two codes that name a number name the same
  kind of number, a ceiling (`MAX_COMPOUND_DEPTH`, `MAX_COMPOUND_SCENES`), and the editor uses
  only that. So the field is `limit: Option<u32>`, on `Invalid` beside `reason`, set for
  `compound.too_deep` and `compound.too_wide` and nowhere else. The depth the edit would have
  reached and the canvases it would have needed stay in the message: nothing needs them as data,
  and adding them would have been the general-purpose bag the ADR warns against. A code that
  needs a different number later adds its own field.
- **Unknown reasons.** A Rust client reading a wire reason it does not know yields
  `reason: None` (the error still parses). `reasons.ts` treats a missing or unknown reason as
  not recognized and the caller says what it said before; a `compound.too_deep` that arrives
  without its `limit` is treated the same way rather than worded with a blank.
- **Where the codes are attached.** `check_edge` (cycle, too_deep, too_wide: `sequence.insert_as_compound`,
  `timeline.insert` of a compound asset, `timeline.paste`), `inner_duration` (empty_sequence),
  `compound.create` (selection_gap, no_length, no_track, too_deep, too_wide),
  `compound.break_apart` (trimmed_start, trimmed_end, speed, reversed, frozen, no_room), and
  `sequence.delete` (sequence_in_use).
- **Editor.** `describeCompoundRefusal(error, t)` reads `error.data.reason` through a map from
  code to `TKey`; the fourteen regular expressions are gone, and the tests send a reworded message
  with a code.
- **`compound.no_length` is in the list but nothing can emit it today.** Its site (`compound.create`
  refusing a selection whose span is zero) is attached, but the model rejects a zero-length item
  ("duration must be positive"), so no reachable document makes the command meet one. It is a
  defensive guard, not an observable refusal, and has no engine test for that reason. It stays
  because `reasons.ts` carried a pattern for it before this work, and removing a code from a
  published closed list is a breaking change while keeping an unreachable one costs a client only a
  branch it never takes. Do not delete it as dead code.
- **Not done:** no other family has codes. (Since then: the `project` family, below.)

## As built: the `project` family (issues #400, #401, 2026-12-02)

The second family, added under this ADR's rule that a family gets codes when a client needs them:
the editor told a refused `project.open` apart by four regular expressions over the engine's
English (`packages/editor/src/session/errors.ts`), and one wording, a lock from another computer,
matched none of them, so the person saw the raw sentence with a process id, a computer name and a
Unix time in it (#400).

- **Codes.** `ProjectReason`, wire `project.<code>`: `locked` (another Cutweave process has it
  open, on this computer or a share whose locks reach it), `locked_elsewhere` (a lock record from
  another computer, which cannot be checked from here), `not_found` (no `.cutweave` document at
  the path), `ambiguous` (several in the folder and none named after it), `exists` (a project is
  already there: `project.save_as` onto one, or onto the open project's own folder). The five
  names are the issue's; the source showed no better split. `#[non_exhaustive]` like
  `CompoundReason`.
- **Where.** `session::io_error`, the one conversion of a `ProjectIoError` into a `CmdError`,
  sets them, so `project.open` and `project.save_as` carry them. An engine *started* on a project
  that will not open reports `StartError` and the launch protocol's codes, which are unchanged.
  No `limit` is set.
- **The messages lost their paths (#347's rule, #401).** `ProjectIoError`'s texts no longer
  quote the path, the folder or the project name; `io_error` puts the path (or the name) in
  `quoted`. A lock names neither its holder's process nor its start time in any message: they
  are the `holder` of `ProjectIoError::Locked` and of the launch protocol's `project_locked`
  line. A lock from another computer quotes that computer's name as a `name`. The text no longer
  tells anyone to "choose to take over the lock": nothing offers that (`steal_foreign_lock` is no
  command's param). An `Internal` for a failed file operation drops the path, as #347 did for
  the others.
- **Editor.** `describeProjectError` maps the five codes to text through a table, like
  `reasons.ts`; `locked_elsewhere` has words of its own and `ambiguous` no longer reads as "could
  not find". A reason it does not know falls back to the message.
- **Not covered, deliberately:** a read-only refusal is `unsupported`, and this ADR gives a code
  to `invalid` only, so the editor still tells it apart by its wording ("read-only"), pinned by
  `errors.test.ts`. Giving `Unsupported` a reason would be a new decision, not a family.
