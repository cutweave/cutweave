---
name: merge-conflicts
description: Resolve Cutweave's recurring merge conflicts — generated files, the ADR index and architecture decision-log tables, user-flow rows, wbs.json — and allocate or renumber ADR and flow numbers. Use during any integration merge with conflicts, and before giving an ADR or flow a number.
---

# Resolve the usual conflicts

## Generated files: never hand-merge
`schema/`, `packages/protocol/src/generated/`, `docs/reference/commands.md`,
`crates/cutweave-commands/src/schema_hash.rs`, `docs/wbs/wbs.json`:
```bash
git checkout --ours <file>      # or --theirs; it doesn't matter, they're regenerated next
cargo xtask gen                 # schemas, TS types, commands.md, schema hash
just wbs-json                   # wbs.json (wbs-lint fails if it's stale)
git add -A
```
**Only these files.** Never `git checkout --ours/--theirs` a hand-written file (e.g. `testing/strategies.rs`, menus, i18n): it drops the other side's non-conflicting additions too. Resolve the conflict hunks only, keeping both sides' additions.

## Decision tables: keep every row, in number order
`docs/adr/README.md` (rows like `| [00NN] link | … | Status | Decided by |`) and `docs/01-architecture.md`
§23 (`| 0NN | … | Status |`). Resolve with a script (UTF-8, LF), then check each row's status:
```python
import pathlib, re
def key(l):
    m = re.match(r"^\| \[?(\d{3,4})", l); return int(m.group(1)) if m else 9999
for f in ["docs/adr/README.md", "docs/01-architecture.md"]:
    p = pathlib.Path(f); t = p.read_text(encoding="utf-8")
    pat = re.compile(r"<<<<<<< [^\n]*\n(.*?)=======\n(.*?)>>>>>>> [^\n]*\n", re.S)
    def fix(m):
        rows = {}
        for l in (m.group(1) + m.group(2)).splitlines():
            if l.strip(): rows.setdefault(key(l), l)   # prefer the first side's version of a row
        return "\n".join(rows[k] for k in sorted(rows)) + "\n"
    p.write_text(pat.sub(fix, t), encoding="utf-8", newline="\n")
```
- Prefer the row with the newer status: **Accepted** beats Proposed.
- Afterwards, re-sort the whole §23 block. Rows outside the conflict hunk can be out of order.
- `docs/user-flows.md`: keep both rows, ordered by F-number.

## Numbers: check every branch before assigning
ADR numbers and flow numbers (F-n) collide when parallel agents pick "the next free one".
- **Before an agent gets a number,** look at main and every open branch:
  ```bash
  for b in $(git for-each-ref --format='%(refname:short)' refs/heads); do
    git ls-tree -r --name-only $b docs/adr | grep -oE '[0-9]{4}' ; done | sort -u | tail
  git grep -hoE '\| F[0-9]+ \|' $(git for-each-ref --format='%(refname:short)' refs/heads) -- docs/user-flows.md | sort -u | tail
  ```
- **On a collision,** the branch that lands later is renumbered:
  - `git mv docs/adr/00NN-x.md docs/adr/00MM-x.md`;
  - replace `ADR-00NN` and the file name everywhere on that branch: ADR text, README row, arch §23 row (written `| 0NN |`), WBS, specs, code comments;
  - flows: rename the `F-n` in `docs/user-flows.md`, the spec's title, and any references.

## Assembling a batch: check each branch, then compile after every merge

**Before a branch joins a batch, build it on its own tip:**
```bash
cargo check --workspace --all-targets      # plus `cargo test --no-run` if it touches tests
cargo xtask gen --check                    # if it touches a #[wire] type or a command schema
```
A branch that fails is fixed **on its own branch**, never inside the batch. Agents often hand over
without running anything — gates hold the machine, so their work is edit-only — and that hand-over
is honest. Catching it is the assembler's job.

**`cargo check` compiles stale generated files perfectly happily**, which is why the second line is
there. `fix/351-wrong-reported-values` renamed wire fields (`integrated_lufs`, `true_peak_dbtp`)
and touched no generated file: `schema/commands.json`, the generated TypeScript types and both
`SCHEMA_HASH` constants still describe the old names. It builds, and the gate then fails on
`gen --check` at the far end of a long run, after the batch has already absorbed it.

Note what this does **not** cause: a runtime schema-hash mismatch. Both `SCHEMA_HASH` constants —
`crates/cutweave-commands/src/schema_hash.rs` and `packages/protocol/src/generated/schema-hash.ts`
— are the sha256 of `schema/commands.json`, written by the same `gen` run, so a tree that never
regenerates has both stale and therefore **agreeing**. An engine and an editor built from one tree
cannot disagree about it.

Batch C skipped this and took in `fix/347-untrusted-text-labelling`, whose own tip never compiled:
it added `quoted: Vec<QuotedText>` to two enums and left `QuotedText` out of `mod wire`'s import
list. That was repaired inside the batch and misreported as a merge artifact, because the shape of
the error — a missing name in an import list — looks exactly like one.

Doing this also keeps **every merge step buildable, so the batch can be bisected later.** Batch C
could not be: F46 began failing somewhere in it, and the midpoint would not build, so twelve of its
twenty-one merge points were untestable. A batch that is not compiled at each merge cannot be
bisected afterwards, exactly when a bisect is what you need.

For a TypeScript-only branch, `pnpm typecheck` stands in for `cargo check`.

**A branch that changes test files has its own tests run, not just the type checker.** `pnpm
typecheck` and `cargo check` say the code compiles, not that it is still true. `fix/367` passed
typecheck on its own tip and carried a stale expectation: its own commit made `internal_error`
answers carry `shortDetail(error)`, and the table row still expected no `detail`. That surfaced
only after two merges had gone in on top of it, where it looked like an incompatibility the
assembly had caused. Running it on the branch's own tip showed the same failure, so it was always
the branch's — but the batch had to be held to find that out.

**A `verifyDepsBeforeRun` failure means install and rerun, never fail the branch.** A worktree with
no `node_modules` makes `pnpm typecheck` exit 1 with `ERR_PNPM_VERIFY_DEPS_BEFORE_RUN` before it
type-checks anything, so the branch is **unchecked**, not broken. Three of batch D's seven branches
reported exactly that; `pnpm install --offline --frozen-lockfile` (no network) and a rerun found
one of them clean and gave the other two their real errors. Taking the exit code at face value
would have sent three branches back and condemned a branch that was fine.

**`impl Iterator` with two `return` sites never compiles**, whatever you do to the ranges. Each
closure is its own type, so `Map<Range, {closure@97}>` and `Map<Range, {closure@103}>` are still
different types: matching the range kind is not enough, and suggesting it wastes a round trip.
Make one path produce the other's value (an empty range of the same shape), or box it.

**A branch whose tip has never compiled usually has more than one error.** `wp/294`'s visible
failure was one `E0308` in the cache crate; once that was fixed, the engine half showed a missing
re-export, a method that does not exist, an `Arc` treated as `Copy` and a non-exhaustive match.
Fixing the first error only tells you the second one exists.

### Compile after every merge
A conflict announces itself; an **incompatibility does not**. When one branch changes a shared type
or a function signature and other branches were written against the old shape, every branch merges
cleanly and nothing is wrong until something compiles the combination.

**After each merge in a batch, before the next one:**
```bash
cargo check --workspace --all-targets
```
About a minute per merge once the first one has warmed the cache, and it puts each break next to
the branch that caused it. Assembling nine branches and compiling once at the end does not: batch C
reached its gate with **ten errors across five crates**, all from two changes — a new field on
`CmdError::Invalid` and a new parameter on a shared helper — and each had to be traced back by hand.

**One cargo job per worktree at a time.** Two `cargo` commands against the same target directory do
not run in parallel: the second waits on the build lock. Three at once on batch C left a test run
sitting idle for minutes while it looked like it was working. Queue them.

**Get the whole snapshot set in one run:**
```bash
INSTA_FORCE_PASS=1 cargo nextest run -p <crate> -E 'test(<the snapshot test>)'
```
insta writes every differing snapshot as a `.snap.new` instead of failing at the first, which is
`--keep-going` for snapshots. A test that loops — `tools_list_snapshot` over three profiles,
`contract::schema_snapshots` over every command — otherwise reveals exactly one per run, and a
batch looks like it is regressing when it is only reporting slowly. Batch C's contract set had
**ten** waiting behind the first.

**Read every one before accepting it.** `FORCE_PASS` makes them visible, not approved: of those
ten, eight were descriptions, one added `exported_rev` (ADR-0055) and one was a wholly new
command's snapshot (ADR-0056). Accepting the batch unread would have accepted the two that are
not descriptions. Then run it normally to confirm it is clean.

**Get the whole lint list in one run:**
```bash
cargo clippy --workspace --all-targets --keep-going -- -D warnings
```
Without `--keep-going`, cargo stops at the first failing crate and `just check` shows you exactly
one error however many there are — batch C yielded five, found one gate round at a time. Crates
depending on a failing one are still skipped, so expect one short second round.

**Merge the branch that changes a shared type first**, then compile each later branch against it.

Two more things that batch found:
- **A test can be stale without failing to compile.** One caller destructured a 2-tuple from a
  helper that now returns 3; the obvious repair compiled and then failed at runtime, because the
  branch that grew the tuple had also moved values out of a message and into a labelled field.
  When a signature change forces an edit in a test, read what the test *asserts*, not just its shape.
- **A test added while resolving a merge has never been run by a gate.** Run it before you commit
  it, and say it is unrun when you hand the branch over.

**Before `cargo xtask gen`,** run `cargo test -p cutweave-ops --lib`. It covers the registry rules
(`registers_without_conflicts`) in seconds, including the 100-character cap on a `CommandSpec`
summary. `gen` stops at the **first** violation, so finding them that way costs a full round trip
each.

**An error raised while cleaning up replaces the error you needed.** In JavaScript a `finally`
that throws discards the body's exception; the same holds for any teardown that fails after a
failure. Batch C's F46 looked like a 90-second hang in teardown for weeks. It was a stale
assertion at `expect(message).toContain("Move clip")` — `fix/347` had deliberately taken that
label out of the `item_in_gesture` message — which fired **with the mouse button still down
mid-drag**, so `finally { close() }` asked the app to quit with a gesture held and the quit
never finished. The timeout error then replaced the assertion error. The same thing happened
to a probe of mine the same day: it threw before `killTree`, the processes it meant to inspect
stayed alive and locked the temp home, and the cleanup's `EPERM` replaced the real error.
So: when a failure is in teardown, suspect that the body already failed, and make an instrument
incapable of changing the failure it measures (wrap its own writes in `try`/`catch`).

**Find out where the program writes its own log before instrumenting it.** `RUST_LOG` does
nothing for the engine: it writes JSON lines at INFO to `<HOME>/.cutweave/logs/engine-<pid>.log`,
and the e2e harness points `HOME` at a temp directory it deletes in `close()`'s `finally`. That
log had been written on every failing run and thrown away each time. Also check what the log
*can* say: only `rpc client hello` is logged at INFO, so absent lines are not absent calls —
reasoning from the silence pointed at the wrong process entirely.

**To find where two trees diverge, count events, not symptoms.** The hang reproduced identically
on nine probes and told us nothing. Running the same flow on a built `main` and diffing the
engine logs settled it in one pass: F46 makes three agent connections, `main` logs all three
and C logs only the first, so the divergence was 25 ms after the first agent call rather than at
the quit where every symptom appeared. Keep one built `main` worktree around for this.

**Never read an exit code through a pipe.** `cargo build … | tail -5` reports `tail`'s status, so a
failed build looks clean. Redirect to a file and read `$?`.

## Other conflicts
- **WBS text:** keep the merged WP's "as built" lines and any later additions. If a WP landed before a dependency it was planned on, move that piece into the later WP rather than keeping a dependency on finished work.
- **Docs-only changes carried on a branch with unrelated commits:** `git cherry-pick -x <sha>` instead of merging the branch.

## Editing safely
- **Edit docs with Python:** `read_text(encoding="utf-8")` / `write_text(..., encoding="utf-8", newline="\n")`.
- **Never use `sed` on text containing Windows paths:** `\U` and `\c` in the replacement mangle it.
- **Keep LF line endings.** Biome and the gates fail on CRLF.
