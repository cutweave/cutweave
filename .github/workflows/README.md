# CI workflows

Workflows are authored in WP-0A.03. Third-party actions are limited to `actions/*`,
`dtolnay/rust-toolchain`, `Swatinem/rust-cache` and `taiki-e/install-action`, each pinned by full
commit SHA with a version comment (Renovate keeps the pins current).

## Required status checks (branch protection)

| Check | Notes |
|---|---|
| `rust (windows-latest)`, `rust (macos-latest)`, `rust (ubuntu-24.04)` | fmt, clippy, nextest, doc-tests, dependency rule, license headers |
| `ts (windows-latest)`, `ts (macos-latest)`, `ts (ubuntu-24.04)` | Biome, typecheck, Vitest, build |
| `wasm-check` | `cargo xtask check-wasm` |
| `deny` | `cargo deny check` and `pnpm audit --audit-level high` |
| `schema-snapshot` | `cargo xtask gen --check` (no-op until WP-1N) |
| `docs-lint` | relative markdown links resolve |
| `actionlint` | workflow lint |

Informational (not required): `gui-probe (x11|wayland)`, `gpu-probe (<os>)`,
`engine-linux (ubuntu-22.04 container)`, `golden-frames (windows-latest, WARP)` (WP-1O.01: the
reference-update guard with the `golden-update` label, then the golden frames; it becomes a
required check when the M1 gate aggregates the required checks, WP-1O.04).

`bench.yml` (WP-2J.04): `bench-gate (ubuntu-24.04)` and `bench-gate (windows-latest)` fail a pull request whose engine or timeline benchmark is more than 15% worse than main's stored baseline (relative only, never a budget); `nightly (<machine>)` judges the absolute budgets on the self-hosted reference machines (off until the repository variable `BENCH_REFERENCE_RUNNERS` is `true`). Both are informational until they have run clean on main; see `bench/README.md`. **Manual only for now** (product owner, 2026-12-02; #421): `bench.yml`, like `nightly.yml` and `m1-gate.yml`, runs only when dispatched with the owner's OK, so neither check runs on pull requests or pushes yet.

`three-os.yml` (WP-2I.06b, #356; manual dispatch only, approved by the product owner for the M2 evidence runs, then switched off): `agent-e2e (<os>)` runs the two scripted MCP agents (`just agent-e2e`) and `crash (<os>)` the crash harness's self-test and three runs of 20 crashes, on Windows, macOS and Linux, uploading text evidence only. Inputs `suite` (`all`, `agent`, `crash`) and `os` (`all`, `windows`, `macos`, `linux`) narrow a rerun. The agent suite needs an unexpired FFmpeg bundle artifact from `ffmpeg.yml`; comparison rules are in `crates/cutweave-cli/tests/agent_e2e/README.md`.

The `ffmpeg` cargo feature is off in CI until WP-0A.06.
