# ADR-0065: A hide flag on text effect layers

- **Status:** Accepted (product owner, 2026-12-03)
- **Date:** 2026-12-03
- **Deciders:** Product owner (decided 2026-12-03 with the text design, #342); recorded by the integrator on 2026-12-04
- **Supersedes:** none
- **Architecture refs:** `docs/01-architecture.md` §4.2, §17; resolution R37 in [05-work-breakdown.md](../05-work-breakdown.md); [ADR-0006](0006-project-format.md)

> Process: [docs/06-dev-process.md](../06-dev-process.md) §9. WP-3A.08 implements it; WP-3A.07 draws the eye buttons.

## Context

The approved text design gives every outline, shadow and glow row in the inspector an eye button ([EffectStack](../../design/components/EffectStack/README.md)), and the background box has one too. A person hides a layer to compare the look with and without it, then shows it again with its settings intact. Today a layer is either in the style or deleted, so hiding would lose its settings. Nothing is released, and R37 says a Phase 3 format change joins the current unreleased schema version.

## Considered options

1. **A `visible` flag on each layer, default `true` (chosen).** Hiding is one `text.set_style` patch, undo restores it, and a file written before the flag opens with every layer shown.
2. **Remove the layer and keep it in editor state.** Rejected: an agent, the CLI and a reopened project would not see the hidden layer, which breaks command parity (ADR-0002, ADR-0005).
3. **Zero the layer's strength** (alpha, width or radius). Rejected: it overwrites the value the person wants back.

## Decision

Confirmed by the product owner on 2026-12-03 ("Yes, add a hide flag"): each outline, shadow and glow and the background box get an optional `visible` flag.

- **Format.** `Stroke`, `Shadow`, `Glow` and `Background` gain `visible: bool`, default `true`, left out of the file while `true`. It is an additive field of schema v3 (R37): no version bump, no migration, and a v3 file written before it opens with every layer visible.
- **Commands.** No new command. `text.set_style` sets the flag through its existing patch, and `text.get` returns it. Undo and redo restore it like any other style field.
- **Render.** The render pass skips a hidden layer, so a frame with a hidden layer is identical to one without that layer.
- **Out of scope.** The eye buttons (WP-3A.07) and per-run styles (#375).

## Consequences

- The layer keeps its settings while hidden; the inspector's summary and the agent's `text.get` both show it.
- A build that predates the flag refuses a file that uses it, because these layer types reject unknown fields. Acceptable while nothing is released; after a release a format change is a new version (§17).
- Caption styles (WP-3E) reuse the same layer types and get the flag with them.

## Links

- [WP-3A.08](../wbs/P3-text-captions.md), [WP-3A.07](../wbs/P3-text-captions.md); issue #342 (text design)
- [Architecture §4.2, §17](../01-architecture.md)
