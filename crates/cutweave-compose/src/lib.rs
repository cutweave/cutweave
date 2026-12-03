// SPDX-License-Identifier: GPL-3.0-or-later
//! `cutweave-compose`: the composition runtime (arch §12, ADR-0012, WP-3B.03).
//!
//! Compositions (lower thirds, titles, text animations, caption styles) are TypeScript/JSX
//! modules written against `@cutweave/compose` (WP-3B.02, `docs/reference/compose.md`). This
//! crate turns their source into scene graphs:
//!
//! 1. [`compile`] transpiles the [`Sources`] with oxc (TS/JSX → JS, local modules resolved,
//!    the sandbox policy applied) into a [`Compiled`] composition, or structured
//!    [`Diagnostic`]s `{file, line, col, code, message}`.
//! 2. [`QuickJsRuntime::new`] loads it into a QuickJS sandbox ([`sandbox`]) and reads its
//!    [`CompositionDescription`] (id, default duration, props schema).
//! 3. [`SceneRuntime::eval`] renders a frame ([`FrameInput`]: frame, frame rate, length, scene
//!    size, props, seed) into a [`SceneGraph`], checked against `schema/scene-graph.json`; a
//!    failure gives a placeholder scene with an error overlay instead, never a crash.
//!
//! Frames are cached by everything they depend on, and unchanged subtrees keep their `Arc`
//! between frames (see [`Node::hash`]). [`SceneWorker`] runs a runtime on its own thread with
//! a watchdog.

// A failure is a `Diagnostic` (about 170 bytes), returned at most once per frame or per load:
// boxing it would add an allocation to the failure path to save a copy.
#![allow(clippy::result_large_err)]

pub mod diagnostic;
mod frame;
mod prelude;
mod props;
mod read;
mod runtime;
pub mod sandbox;
pub mod scene;
mod transpile;
mod worker;

pub use diagnostic::{Code, Diagnostic, Severity, codes};
pub use frame::{Frame, FrameInput, LogLine, SceneSize, item_seed, placeholder};
pub use props::PropsSchema;
pub use read::SceneError;
pub use runtime::{
    CompositionDescription, DEFAULT_FUEL, Limits, LoadError, QuickJsRuntime, SceneRuntime,
};
pub use scene::{Node, NodeKind, SceneGraph, SceneHash};
pub use transpile::{
    COMPOSE_MODULE, CompileError, Compiled, JSX_RUNTIME_MODULE, MAX_FILE_BYTES, MAX_FILES,
    MAX_TOTAL_BYTES, Sources, compile, is_valid_file_name,
};
pub use worker::{SceneWorker, WorkerError};

/// Compiles and loads a single-file composition with the default limits.
///
/// # Errors
/// The compile diagnostics, or the load error as one diagnostic.
pub fn load(name: &str, source: &str) -> Result<QuickJsRuntime, Vec<Diagnostic>> {
    let compiled = compile(&Sources::single(name, source)).map_err(|e| e.diagnostics)?;
    QuickJsRuntime::new(&compiled, Limits::default()).map_err(|e| vec![e.diagnostic])
}
