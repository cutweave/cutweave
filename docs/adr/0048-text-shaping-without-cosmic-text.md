# ADR-0048: Text shaping uses swash directly, without cosmic-text

- **Status:** Accepted (product owner, 2026-11-29); built in WP-3A.03 (#267)
- **Date:** 2026-11-29
- **Deciders:** Product owner (exec:human review, #36)
- **Supersedes:** the "cosmic-text shaping" part of [ADR-0007](0007-text-rendering.md); its MSDF decision stands
- **Architecture refs:** `docs/01-architecture.md` §23; `docs/wbs/P3-text-captions.md` WP-3A.03

## Context

ADR-0007 chose "cosmic-text + swash" for shaping and its own MSDF atlas for drawing. When WP-3A.03
built text layout, only the swash half was needed, and cosmic-text got in the way three times:

- It can set only the `wght` variation axis, which it derives from the requested weight. Titles
  need any axis a variable font has.
- Its `Font::new` refuses a `fontdb::Source::File`, which is how `FontDb` holds system and scanned
  fonts.
- Its line breaking has no dictionary model, so Thai, Lao, Khmer, Burmese and CJK break badly.

## Decision

`cutweave-text` shapes with `swash` (complex scripts, marks, ligatures, emoji clusters, any
variable-font axis), takes bidirectional levels from `unicode-bidi` (UAX #9) and line and word
boundaries from `icu_segmenter` (UAX #14 and #29, dictionary models, no `lstm`). cosmic-text is not
linked. Drawing is unchanged: the MSDF atlas from ADR-0007.

## Consequences

- Shaping happens once in font units, so auto-fit only re-places glyphs.
- Line breaking is table lookups with no floating-point step, so it is identical on every platform.
- All three crates build for `wasm32` and pass `cargo deny`.
- `FontDb::database()` stays available if cosmic-text is ever wanted again.
- The bidi rule L2 and kinsoku tables are ours to maintain (`cutweave-text`).
