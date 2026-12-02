# Cutweave task runner (docs/06-dev-process.md §2). Run `just --list`.
# On Windows, recipes run under Git Bash.

set shell := ["bash", "-euo", "pipefail", "-c"]

default:
    @just --list

# Toolchains, pnpm install, FFmpeg bundle, hooks, corpus manifest
setup:
    rustup show active-toolchain
    pnpm install --frozen-lockfile
    @echo "setup: FFmpeg bundle, git hooks and corpus manifest arrive in WP-0A.06"

# Electron + Vite HMR + dev engine (target/debug/cutweave, else the fake engine); cargo watch arrives with WP-1A
dev:
    pnpm --filter @cutweave/desktop dev

# fmt, clippy -D warnings, nextest + doc-tests, wasm32 check, dep rule, license headers, cargo-deny, bench gate checks, no-literals lint, unknown-CSS-token lint, Vitest alias lint, pending-snapshot lint, fixed-temp-name lint, Biome, hard-coded-string lint and message extraction check (i18n), math wasm module, Vitest
check:
    cargo fmt --all --check
    cargo clippy --workspace --all-targets -- -D warnings
    cargo nextest run --workspace
    cargo test --workspace --doc
    cargo xtask check-wasm
    cargo xtask check-deps
    cargo xtask license-headers --check
    cargo deny check
    cargo xtask tokens --check
    just wbs-lint
    just bench-gate-check
    just lint-literals
    just lint-css-tokens
    just lint-snapshots
    just lint-temp-names
    just lint-error-text
    just lint-vitest-aliases
    pnpm lint
    pnpm lint:i18n
    pnpm i18n:extract --check
    pnpm format:check
    pnpm typecheck
    just bridge --fixture
    just wasm --check
    python scripts/run-vitest.py
    cargo xtask gen --check
    python scripts/check-md-links.py
    just spec-check

# Base: main's first parent on main, else the merge base with main (`--base REV`; `--dry-run` plans).
# Shared-config changes (root Cargo.toml, lockfile-only, toolchain, justfile) fall back to `check`.
# Gate steps the change can affect: changed crates + their dependents, TS/docs/schema only if relevant
check-affected *args:
    python scripts/check-affected.py {{args}}

# WBS lint (offline): parse docs/wbs, check ids/deps/cycles/sizes, verify docs/wbs/wbs.json snapshot
wbs-lint:
    python scripts/wbs-to-issues/wbs_to_issues.py --check
    python -m unittest discover -s scripts/wbs-to-issues

# The benchmark gate's own checks (WP-2J.04): the configuration files agree with each other (bench/gate.toml, known-misses.toml, budgets.toml, machines.toml), then the unit tests of tools/bench-compare on its sample JSON
bench-gate-check:
    python tools/bench-compare/bench_compare.py validate
    python -m unittest discover -s tools/bench-compare

# No literal colors, px font sizes or font stacks in packages/*/src (self-test first)
lint-literals:
    python scripts/check-no-literals.py --self-test
    python scripts/check-no-literals.py

# No command-error message quotes a path or a name from outside the engine (#347): unit tests,
# planted fixtures, then the repository
lint-error-text:
    python -m unittest discover -s scripts -p "test_check_error*"
    python scripts/check-error-text.py --self-test
    python scripts/check-error-text.py

# Every var(--token) in CSS/TSX under packages/, apps/, design/ names a generated token or a property declared in the same package (unit tests first)
lint-css-tokens:
    python -m unittest discover -s scripts -p "test_check_css*"
    python scripts/check-css-tokens.py

# No tracked insta `.snap.new` pending snapshots and no `assertion_line:` in a `.snap` (unit tests first)
lint-snapshots:
    python -m unittest discover -s scripts -p "test_check_snap*"
    python scripts/check-snapshots.py

# Every first name joined onto the system temp dir carries a per-process component, so two checkouts sharing one `.tmp` cannot meet (#318; unit tests first)
lint-temp-names:
    python -m unittest discover -s scripts -p "test_check_temp*"
    python scripts/check-temp-names.py

# Vitest inside a package resolves its workspace imports: every package whose suites import another workspace package has its own config taking the aliases from vite-shared.ts (self-test first)
lint-vitest-aliases:
    python scripts/check-vitest-aliases.py --self-test
    python scripts/check-vitest-aliases.py

# Storybook build + Playwright visual regression, axe, offline fonts (`just ui-snapshots --update` rewrites this OS's baselines; the committed set is Windows, packages/ui/__screenshots__/windows-chromium-sw)
[positional-arguments]
ui-snapshots *args:
    # Worktrees get LFS pointer files; materialize the baselines from the shared LFS store first.
    git lfs checkout packages/ui/__screenshots__
    pnpm --filter @cutweave/ui run test:visual "$@"

# Regenerate the committed docs/wbs/wbs.json snapshot
wbs-json:
    python scripts/wbs-to-issues/wbs_to_issues.py --write

# Sync WBS work packages to GitHub issues (`just wbs-sync --repo cutweave/cutweave --phase P0 --dry-run`)
wbs-sync *args:
    python scripts/wbs-to-issues/wbs_to_issues.py --sync {{args}}

# Golden frames (testdata/golden/README.md): the reference-update guard, then build the CLI with FFmpeg, render the six golden projects headless on the software adapter and compare with that adapter's references (`--adapter key:<set>`, `--all-adapters`, `--update --i-know --reason "..."`)
golden *args:
    . scripts/ffmpeg/env.sh && cargo xtask golden {{args}}

# Criterion + engine benchmarks against the budgets (`just bench --compare main`)
bench *args:
    cargo xtask bench --suite smoke --out bench/results.json {{args}}
    cargo xtask bench-check bench/results.json

# Build the cutweave-bridge napi addon into apps/desktop/native/ (`just bridge --release`; `--fixture` adds the Rust test writer)
bridge *args:
    node apps/desktop/scripts/build-bridge.ts {{args}}

# The UI's shared math module (WP-2C.06): build crates/cutweave-wasm for wasm32 into packages/protocol/wasm/, regenerate its typings and check the 150 KB gzip budget (`--check` fails on stale typings instead of rewriting them)
wasm *args:
    node packages/protocol/wasm/build.ts {{args}}

# The whole desktop Playwright suite (security, fuses, bridge, preview, resync, supervisor, smoke, export dialog, and the user flows): the same run as `just e2e-flows`
[positional-arguments]
e2e *args:
    just e2e-flows "$@"

# The user-flow suite (ADR-0018, docs/user-flows.md): builds the engine (with FFmpeg when the bundle is set up, so the real-media flows F13, F14 and F17 run; without it they skip), the CLI, the preview addon and the app, then drives it like a person (`just e2e-flows -g F8` runs one flow). It also runs the specs beside the flows in apps/desktop/e2e (security, fuses, bridge, preview, resync, supervisor, smoke, export dialog); the m1 specs belong to `just m1-gate`. On Windows the app runs on a separate desktop, so its windows never take your keyboard or mouse (scripts/hidden-desktop.py); CUTWEAVE_E2E_VISIBLE=1 shows them
[positional-arguments]
e2e-flows *args: e2e-build
    { . scripts/ffmpeg/env.sh 2>/dev/null || true; } && python scripts/hidden-desktop.py -- pnpm --filter @cutweave/desktop e2e:flows "$@"

# Everything the user flows run against: the engine (with FFmpeg when the bundle is there), the CLI, the preview addon and the app
e2e-build:
    if . scripts/ffmpeg/env.sh 2>/dev/null; then cargo build -p cutweave-engine --bin cutweave-engine-serve --features ffmpeg; else echo "e2e-flows: no FFmpeg bundle (just ffmpeg-fetch): the engine is built without FFmpeg and the real-media flows skip"; cargo build -p cutweave-engine --bin cutweave-engine-serve; fi
    cargo build -p cutweave-cli --bin cutweave
    pnpm --filter @cutweave/desktop build:bridge --fixture
    pnpm --filter @cutweave/desktop build:node
    pnpm --filter @cutweave/desktop build:renderer

# The flows' real-cursor steps (window drag, double-click on the title, screen pixels; Windows): they move your mouse, so run them when nobody is using the machine
e2e-real-input *args:
    cargo build -p cutweave-engine --bin cutweave-engine-serve
    cargo build -p cutweave-cli --bin cutweave
    pnpm --filter @cutweave/desktop build:node
    pnpm --filter @cutweave/desktop build:renderer
    CUTWEAVE_E2E_REAL_INPUT=1 pnpm --filter @cutweave/desktop exec playwright test e2e/flows/window-and-menu.spec.ts e2e/flows/f47-detached-panels.spec.ts {{args}}

# The rmcp conformance suite and the scripted agent (both MCP revisions; stdio and HTTP). Offline; also part of `just check`.
mcp-conformance:
    cargo nextest run -p cutweave-cli --test mcp_conformance

# The two scripted agents (WP-2I.06: a YouTube edit and a 9:16 short, MCP tools only, on real corpus media; also the CLI parity and determinism checks). Needs the FFmpeg bundle and the corpus; CUTWEAVE_UPDATE_FIXTURES=1 rewrites the fixtures and docs/examples/agent-session-p2*. Offline
agent-e2e:
    . scripts/ffmpeg/env.sh && CUTWEAVE_AGENT_E2E_REQUIRED=1 cargo test -p cutweave-cli --features ffmpeg --test agent_e2e

# The same two scripted agents over the attach transport (#356): each against a GUI-mode engine started as the desktop app starts it, through `cutweave mcp --attach`. Same checks, same fixtures; the transcript, call counts and byte sizes go to target/agent-e2e-attach/ (CUTWEAVE_AGENT_E2E_OUT) to compare with a CI run. By hand only, never scheduled
agent-e2e-attach:
    . scripts/ffmpeg/env.sh && CUTWEAVE_AGENT_E2E_REQUIRED=1 CUTWEAVE_AGENT_E2E_TRANSPORT=attach CUTWEAVE_AGENT_E2E_OUT="${CUTWEAVE_AGENT_E2E_OUT:-target/agent-e2e-attach}" cargo test -p cutweave-cli --features ffmpeg --test agent_e2e

# MCP Inspector CLI (pinned) against `cutweave mcp --headless` (stdio) and a headless engine's /mcp (HTTP). Needs Node and network (npx); not part of `just check`.
mcp-inspect:
    cargo build -p cutweave-cli
    python scripts/mcp-inspect.py

# Fetch the test-media corpus (not committed; checksummed)
corpus *args:
    cargo xtask fetch-corpus {{args}}
    cargo xtask corpus-verify --allow-unpinned {{args}}

# Run Agent Kit eval tasks (`just evals --client claude`)
evals *args:
    @echo "evals: not implemented yet (arrives in Phase 6)"

# Download the newest CI-built FFmpeg shared bundle for this OS into third_party/ffmpeg/ and print FFMPEG_DIR (`--help` for options)
ffmpeg-fetch *args:
    bash scripts/ffmpeg/fetch.sh {{args}}

# cutweave-media against the FFmpeg bundle (feature `ffmpeg`: backend contract, version lock, log routing; docs/dev/ffmpeg.md)
test-ffmpeg *args:
    . scripts/ffmpeg/env.sh && cargo nextest run -p cutweave-media --features ffmpeg {{args}}

# The M1 demo video (`just m1-demo`): runs the M1 UI test (e2e/m1/m1-exit.spec.ts, real media: needs the FFmpeg bundle and the corpus) with Playwright's video recording on and copies the main window's video to target/m1/demo/m1-demo.webm
m1-demo: e2e-build
    rm -rf target/m1/demo target/m1/demo-raw && mkdir -p target/m1/demo target/m1/demo-raw
    { . scripts/ffmpeg/env.sh 2>/dev/null || true; } && CUTWEAVE_E2E_VIDEO_DIR="$PWD/target/m1/demo-raw" pnpm --filter @cutweave/desktop exec playwright test e2e/m1/m1-exit.spec.ts
    cp target/m1/demo-raw/main-window-1.webm target/m1/demo/m1-demo.webm
    rm -rf target/m1/demo-raw
    @ls -l target/m1/demo/m1-demo.webm

# The M1 exit gate (WP-1O.04, docs/milestones/M1-exit.md; the demo video is `just m1-demo`): builds the engine and CLI with FFmpeg and the app, then runs the M1 acceptance suite (UI cut and export, the same cut by an MCP agent compared with it, crash trials, golden frames, parity) and reports pass or fail per exit criterion into target/m1/ (`--trials N`, `--full` adds `just check`, `--evidence DIR`, `--criteria 1,2`)
m1-gate *args:
    python scripts/m1-gate.py {{args}}

# Everything CI checks that this machine can run: the fast gate, Storybook visual regression,
# axe and offline-fonts tests against this OS's baselines, and the golden frames on the software
# adapter. Run before merging to main.
ci-local:
    just check
    just ui-snapshots
    just golden

# Loom model checks for the document actor (slow; run before touching doc-actor concurrency)
loom:
    RUSTFLAGS="--cfg cutweave_loom" cargo test -p cutweave-commands --release --test doc_loom

# The executable specs: the edit-semantics fixtures (WP-2A.01) and the keyframe reference vectors (WP-2C.01)
spec-check:
    cargo xtask check-fixtures
    python docs/spec/keyframes_ref.py
