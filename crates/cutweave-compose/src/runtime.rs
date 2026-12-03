// SPDX-License-Identifier: GPL-3.0-or-later
//! The [`SceneRuntime`] trait and its QuickJS implementation, [`QuickJsRuntime`]: one sandboxed
//! QuickJS-ng runtime per loaded composition (ADR-0012). The sandbox is described in
//! [`crate::sandbox`].
//!
//! A runtime is not `Send` (QuickJS runtimes are single-threaded): keep it on one thread, or use
//! a [`SceneWorker`](crate::SceneWorker), which owns one on a thread of its own and adds a
//! watchdog. QuickJS checks its stack limit against the native stack of the calling thread, so
//! that thread needs more native stack than [`Limits::stack_bytes`] (S4b finding 11): the
//! default 512 KiB limit is safe on a 2 MiB thread, Rust's default for spawned threads.

use std::cell::Cell;
use std::collections::{HashMap, VecDeque};
use std::fmt::Write as _;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rquickjs::context::intrinsic::{
    Eval, Json, MapSet, Promise, RegExp, RegExpCompiler, TypedArrays,
};
use rquickjs::{Atom, Context, Ctx, Function, Module, Object, Persistent, Runtime, Type, Value};

use crate::diagnostic::{Diagnostic, codes};
use crate::frame::{Frame, FrameInput, LogLine, placeholder};
use crate::prelude::{self, HARNESS_MODULE};
use crate::props::PropsSchema;
use crate::read::{Field, Key, ReadError, Source, View, read_scene};
use crate::scene::{MAX_NODES, Node, SceneGraph, SceneHash};
use crate::transpile::{Compiled, SANDBOX_GLOBALS};

/// The sandbox's limits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// The QuickJS heap limit for the whole runtime (64 MiB). Hitting it is `CW0303`.
    pub memory_bytes: usize,
    /// The JS stack limit (512 KiB). Exceeding it is `CW0304`.
    pub stack_bytes: usize,
    /// A frame slower than this gets a `CW0308` warning (10 ms).
    pub soft_time: Duration,
    /// A frame still running after this is interrupted, `CW0302` (50 ms). A frame that ends
    /// after it inside a native builtin, which the interrupt cannot preempt, fails the same way.
    pub hard_time: Duration,
    /// The budget for loading: evaluating the modules and `describe` (500 ms).
    pub load_time: Duration,
    /// A deterministic CPU budget per call, in interrupt polls: QuickJS polls every 10,000
    /// function calls and loop back-edges. Unlike the time limits it does not depend on the
    /// machine or its load, so a frame that fits fits everywhere. `None`: time limits only.
    pub fuel: Option<u64>,
    /// The most nodes in one frame (at most [`MAX_NODES`]).
    pub max_nodes: usize,
    /// How many evaluated frames the frame cache keeps.
    pub frame_cache: usize,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            memory_bytes: 64 << 20,
            stack_bytes: 512 << 10,
            soft_time: Duration::from_millis(10),
            hard_time: Duration::from_millis(50),
            load_time: Duration::from_millis(500),
            fuel: Some(DEFAULT_FUEL),
            max_nodes: MAX_NODES,
            frame_cache: 64,
        }
    }
}

/// The default fuel: about 10 million loop iterations or calls per frame, over 100 times what
/// the fully animated 200-node test scene uses (under 10 polls a frame; tested).
pub const DEFAULT_FUEL: u64 = 1_000;

/// What `describe` says about a composition.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct CompositionDescription {
    /// The contribution id (`acme.lower-third`).
    pub id: String,
    /// Default length of a new instance, in seconds.
    pub duration: f64,
    /// The props schema (JSON Schema 2020-12 with `x-cutweave-ui` hints).
    pub props: serde_json::Value,
}

/// A composition that could not be loaded.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
#[error("{diagnostic}")]
pub struct LoadError {
    /// Why.
    pub diagnostic: Diagnostic,
}

/// Something that evaluates frames of a loaded composition.
pub trait SceneRuntime {
    /// The composition's id, default duration and props schema.
    fn description(&self) -> &CompositionDescription;

    /// The scene of one frame, or why there is none.
    ///
    /// # Errors
    /// A diagnostic when the props do not match the schema, the composition throws, runs out of
    /// time, memory or stack, or returns something that is not a scene.
    fn try_eval(&mut self, input: &FrameInput<'_>) -> Result<Arc<SceneGraph>, Diagnostic>;

    /// The frame to draw: the composition's scene or, when it failed, a placeholder with an
    /// error overlay. Never panics on anything the composition does.
    fn eval(&mut self, input: &FrameInput<'_>) -> Frame {
        match self.try_eval(input) {
            Ok(scene) => Frame {
                scene,
                error: None,
                warnings: Vec::new(),
                logs: Vec::new(),
                cached: false,
            },
            Err(e) => Frame {
                scene: Arc::new(placeholder(input.size, &e)),
                error: Some(e),
                warnings: Vec::new(),
                logs: Vec::new(),
                cached: false,
            },
        }
    }
}

/// The interrupt handler's state.
#[derive(Default)]
struct Guard {
    deadline: Cell<Option<Instant>>,
    /// Interrupt polls so far (the fuel counter).
    polls: Cell<u64>,
    /// The poll count at which the current call runs out of fuel.
    fuel_end: Cell<Option<u64>>,
    fired: Cell<bool>,
    out_of_fuel: Cell<bool>,
}

/// What a thrown JS value says.
#[derive(Default)]
struct Thrown {
    name: String,
    message: String,
    stack: Option<String>,
    code: Option<String>,
}

fn thrown(ctx: &Ctx<'_>) -> Thrown {
    let v = ctx.catch();
    if let Some(o) = v.as_object() {
        let get = |k: &str| o.get::<_, Option<String>>(k).ok().flatten();
        Thrown {
            name: get("name").unwrap_or_else(|| "Error".into()),
            message: get("message").unwrap_or_default(),
            stack: get("stack"),
            code: get("cwCode"),
        }
    } else if let Some(s) = v.as_string() {
        Thrown {
            name: "Error".into(),
            message: s.to_string().unwrap_or_default(),
            ..Thrown::default()
        }
    } else {
        Thrown {
            name: "Error".into(),
            message: format!("a {} was thrown", v.type_name()),
            ..Thrown::default()
        }
    }
}

/// The harness functions the host calls.
struct Harness {
    props: Persistent<Function<'static>>,
    frame: Persistent<Function<'static>>,
    take_logs: Persistent<Function<'static>>,
}

/// One cached props value: its hash and the frozen JS object.
struct PropsEntry {
    hash: SceneHash,
    value: Persistent<Value<'static>>,
}

/// The key of the frame cache: everything a frame depends on.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct FrameKey {
    props: SceneHash,
    frame: i64,
    frames: i64,
    rate: (u32, u32),
    size: (u64, u64),
    seed: u32,
}

/// Subtrees seen in the last two frames, by hash: a subtree that did not change is the same
/// `Arc` in both frames.
#[derive(Default)]
struct SubtreeCache {
    current: HashMap<SceneHash, Arc<Node>, HashPrefix>,
    previous: HashMap<SceneHash, Arc<Node>, HashPrefix>,
}

/// Hashes a [`SceneHash`] by its first 8 bytes: it is a BLAKE3 digest, uniform already.
#[derive(Clone, Copy, Default)]
struct HashPrefix;

impl std::hash::BuildHasher for HashPrefix {
    type Hasher = PrefixHasher;
    fn build_hasher(&self) -> PrefixHasher {
        PrefixHasher(0)
    }
}

struct PrefixHasher(u64);

impl std::hash::Hasher for PrefixHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        let mut first = [0u8; 8];
        let n = bytes.len().min(8);
        first[..n].copy_from_slice(&bytes[..n]);
        self.0 ^= u64::from_le_bytes(first);
    }
}

impl SubtreeCache {
    fn next_frame(&mut self) {
        std::mem::swap(&mut self.current, &mut self.previous);
        self.current.clear();
    }

    fn intern(&mut self, node: Node) -> Arc<Node> {
        let hash = node.hash();
        if let Some(n) = self.current.get(&hash) {
            return Arc::clone(n);
        }
        let n = match self.previous.remove(&hash) {
            Some(n) => n,
            None => Arc::new(node),
        };
        self.current.insert(hash, Arc::clone(&n));
        n
    }
}

/// A loaded composition in its own QuickJS sandbox.
pub struct QuickJsRuntime {
    // Field order is drop order: JS handles before the context, the context before the runtime.
    props_cache: VecDeque<PropsEntry>,
    definition: Persistent<Value<'static>>,
    harness: Harness,
    ctx: Context,
    rt: Runtime,
    guard: Rc<Guard>,
    compiled: Compiled,
    limits: Limits,
    description: CompositionDescription,
    schema: PropsSchema,
    frames: HashMap<FrameKey, Arc<SceneGraph>>,
    frame_order: VecDeque<FrameKey>,
    subtrees: SubtreeCache,
    last_warnings: Vec<Diagnostic>,
    last_logs: Vec<LogLine>,
    frozen: usize,
}

impl QuickJsRuntime {
    /// Creates a sandbox, loads `@cutweave/compose` and the composition, and reads its
    /// description.
    ///
    /// # Errors
    /// A [`LoadError`] when a module throws while loading (`CW0301`), runs out of time or memory,
    /// the default export is not a composition (`CW0306`), or the runtime cannot start (`CW0309`).
    #[allow(clippy::too_many_lines)] // One load sequence, read top to bottom.
    pub fn new(compiled: &Compiled, limits: Limits) -> Result<QuickJsRuntime, LoadError> {
        let engine = |e: &dyn std::fmt::Display| LoadError {
            diagnostic: Diagnostic::error(
                codes::ENGINE,
                format!("the composition runtime failed: {e}"),
            ),
        };
        let prelude = prelude::modules().map_err(|e| engine(&e))?;
        let rt = Runtime::new().map_err(|e| engine(&e))?;
        rt.set_memory_limit(limits.memory_bytes);
        rt.set_max_stack_size(limits.stack_bytes);
        // Per-frame garbage is acyclic and freed by reference counting; a high threshold skips
        // most cycle-collector passes.
        rt.set_gc_threshold(1 << 20);
        let guard = Rc::new(Guard::default());
        {
            let g = Rc::clone(&guard);
            rt.set_interrupt_handler(Some(Box::new(move || {
                let polls = g.polls.get() + 1;
                g.polls.set(polls);
                if g.fuel_end.get().is_some_and(|end| polls > end) {
                    g.out_of_fuel.set(true);
                    g.fired.set(true);
                    return true;
                }
                // The watchdog's wall clock decides only whether a frame is cut off, never what
                // a frame contains.
                if g.deadline.get().is_some_and(|d| Instant::now() >= d) {
                    g.fired.set(true);
                    return true;
                }
                false
            })));
        }
        // No Date, Performance, WeakRef, Proxy or DOMException intrinsics. `Eval` is the C-level
        // compiler the host needs for modules; the global `eval` goes in `harden`.
        let ctx = Context::custom::<(
            Eval,
            Json,
            MapSet,
            RegExpCompiler,
            RegExp,
            TypedArrays,
            Promise,
        )>(&rt)
        .map_err(|e| engine(&e))?;

        let parts = Parts {
            ctx: &ctx,
            rt: &rt,
            guard: &guard,
            compiled,
            limits: &limits,
        };
        let load_fuel = limits.fuel.map(|f| f.saturating_mul(10));
        let globals = serde_json::to_string(SANDBOX_GLOBALS).map_err(|e| engine(&e))?;
        // The trusted modules, then `harden`, before any composition code exists in the realm.
        let (harness, load, frozen) = parts
            .guarded(limits.load_time, load_fuel, |ctx| {
                let mut harness = None;
                for m in prelude {
                    let declared = Module::declare(ctx.clone(), m.name.as_str(), m.js.as_str())?;
                    if m.name == HARNESS_MODULE {
                        harness = Some(declared);
                    }
                }
                let (module, done) = harness.ok_or(rquickjs::Error::Unknown)?.eval()?;
                done.finish::<()>()?;
                let harden: Function = module.get("harden")?;
                let frozen: usize = harden.call((globals.as_str(),))?;
                let h = Harness {
                    props: Persistent::save(ctx, module.get::<_, Function>("props")?),
                    frame: Persistent::save(ctx, module.get::<_, Function>("frame")?),
                    take_logs: Persistent::save(ctx, module.get::<_, Function>("takeLogs")?),
                };
                let load: Function = module.get("load")?;
                Ok((h, Persistent::save(ctx, load), frozen))
            })
            .map_err(|diagnostic| LoadError { diagnostic })?;
        // The composition's modules; its entry's default export goes through `describe`.
        let (definition, description) = parts
            .guarded(limits.load_time, load_fuel, |ctx| {
                let mut entry = None;
                for m in compiled.modules.iter() {
                    let declared = Module::declare(ctx.clone(), m.name.as_str(), m.js.as_str())?;
                    if m.name == compiled.entry {
                        entry = Some(declared);
                    }
                }
                let (module, done) = entry.ok_or(rquickjs::Error::Unknown)?.eval()?;
                done.finish::<()>()?;
                let def: Value = module.get("default")?;
                let load = load.restore(ctx)?;
                let pair: rquickjs::Array = load.call((def,))?;
                let json: String = pair.get(0)?;
                let definition: Value = pair.get(1)?;
                Ok((Persistent::save(ctx, definition), json))
            })
            .map_err(|mut diagnostic| {
                // `describe` throws from inside the package when the export is not a composition.
                if diagnostic.code == codes::EXCEPTION && diagnostic.file.is_none() {
                    diagnostic.code = codes::DEFINITION;
                }
                LoadError { diagnostic }
            })?;
        let description: CompositionDescription =
            serde_json::from_str::<serde_json::Value>(&description)
                .ok()
                .and_then(|v| {
                    Some(CompositionDescription {
                        id: v.get("id")?.as_str()?.to_string(),
                        duration: v.get("duration")?.as_f64()?,
                        props: v.get("props")?.clone(),
                    })
                })
                .ok_or_else(|| LoadError {
                    diagnostic: Diagnostic::error(
                        codes::DEFINITION,
                        "describe() returned something that is not a description",
                    ),
                })?;
        let schema = PropsSchema::new(description.props.clone()).map_err(|e| LoadError {
            diagnostic: Diagnostic::error(codes::DEFINITION, format!("the props schema: {e}")),
        })?;
        tracing::debug!(id = %description.id, frozen, "composition loaded");
        Ok(QuickJsRuntime {
            props_cache: VecDeque::new(),
            definition,
            harness,
            ctx,
            rt,
            guard,
            compiled: compiled.clone(),
            limits,
            description,
            schema,
            frames: HashMap::new(),
            frame_order: VecDeque::new(),
            subtrees: SubtreeCache::default(),
            last_warnings: Vec::new(),
            last_logs: Vec::new(),
            frozen,
        })
    }

    /// The limits this runtime runs under.
    #[must_use]
    pub fn limits(&self) -> &Limits {
        &self.limits
    }

    /// The QuickJS heap in use, in bytes.
    #[must_use]
    pub fn memory_used(&self) -> i64 {
        self.rt.memory_usage().memory_used_size
    }

    /// Interrupt polls so far (the fuel counter).
    #[must_use]
    pub fn polls(&self) -> u64 {
        self.guard.polls.get()
    }

    /// How many objects `harden` froze when the runtime started.
    #[must_use]
    pub fn frozen_objects(&self) -> usize {
        self.frozen
    }

    /// Forgets every cached frame and subtree.
    pub fn clear_cache(&mut self) {
        self.frames.clear();
        self.frame_order.clear();
        self.subtrees = SubtreeCache::default();
    }

    fn parts(&self) -> Parts<'_> {
        Parts {
            ctx: &self.ctx,
            rt: &self.rt,
            guard: &self.guard,
            compiled: &self.compiled,
            limits: &self.limits,
        }
    }

    /// The frozen JS props object for `json` (cached for the last few distinct props).
    fn props_value(
        &mut self,
        json: &str,
        hash: SceneHash,
    ) -> Result<Persistent<Value<'static>>, Diagnostic> {
        if let Some(e) = self.props_cache.iter().find(|e| e.hash == hash) {
            return Ok(e.value.clone());
        }
        let f = self.harness.props.clone();
        let value = self
            .parts()
            .guarded(self.limits.hard_time, self.limits.fuel, |ctx| {
                let f = f.restore(ctx)?;
                let v: Value = f.call((json,))?;
                Ok(Persistent::save(ctx, v))
            })?;
        if self.props_cache.len() >= 4 {
            self.props_cache.pop_front();
        }
        self.props_cache.push_back(PropsEntry {
            hash,
            value: value.clone(),
        });
        Ok(value)
    }

    /// Evaluates a frame without the frame cache (the subtree cache still applies).
    fn render(
        &mut self,
        input: &FrameInput<'_>,
        props: Persistent<Value<'static>>,
    ) -> Result<SceneGraph, Diagnostic> {
        self.last_warnings.clear();
        self.last_logs.clear();
        self.subtrees.next_frame();
        let frame_fn = self.harness.frame.clone();
        let def = self.definition.clone();
        let logs_fn = self.harness.take_logs.clone();
        // Frame numbers beyond 2^53 cannot be numbers in JS; nobody has that many frames.
        #[allow(clippy::cast_precision_loss)]
        let (frame, frames) = (input.frame as f64, input.frames as f64);
        let fps = input.rate.as_f64();
        let (w, h, seed) = (input.size.w, input.size.h, input.seed);
        let max_nodes = self.limits.max_nodes;
        let subtrees = &mut self.subtrees;
        let guard = Rc::clone(&self.guard);
        let start = Instant::now();
        let parts = Parts {
            ctx: &self.ctx,
            rt: &self.rt,
            guard: &self.guard,
            compiled: &self.compiled,
            limits: &self.limits,
        };
        let result = parts.guarded(self.limits.hard_time, self.limits.fuel, |ctx| {
            let f = frame_fn.restore(ctx)?;
            let def = def.restore(ctx)?;
            let props = props.restore(ctx)?;
            let size = Object::new(ctx.clone())?;
            size.set("w", w)?;
            size.set("h", h)?;
            let scene: Value = f.call((def, props, frame, fps, frames, size, f64::from(seed)))?;
            let mut source = QjsSource::new(ctx, subtrees)?;
            let nodes = match read_scene(&mut source, scene, max_nodes) {
                // A getter on a node threw or was interrupted: the guard classifies it.
                Err(ReadError::Abort(e)) => return Err(e),
                other => other,
            };
            // Microtasks queued by render() cannot change the scene; run them inside the same
            // budget so they cannot pile up across frames. Once the budget is spent, the rest
            // are left: the frame has failed anyway.
            while !guard.fired.get() && ctx.execute_pending_job() {}
            let logs: Option<String> = logs_fn.restore(ctx)?.call(())?;
            Ok((nodes, logs))
        });
        let elapsed = start.elapsed();
        let (nodes, logs) = result?;
        if let Some(logs) = logs
            && let Ok(v) = serde_json::from_str::<serde_json::Value>(&logs)
        {
            if let Some(lines) = v.get("logs").cloned() {
                self.last_logs = serde_json::from_value(lines).unwrap_or_default();
            }
            let dropped = v
                .get("dropped")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0);
            if dropped > 0 {
                self.last_logs.push(LogLine {
                    level: "warn".into(),
                    message: format!("{dropped} more console lines were dropped"),
                });
            }
        }
        if elapsed > self.limits.soft_time {
            self.last_warnings.push(Diagnostic::warning(
                codes::SLOW_FRAME,
                format!(
                    "frame {} took {:.1} ms (soft limit {} ms)",
                    input.frame,
                    elapsed.as_secs_f64() * 1e3,
                    self.limits.soft_time.as_millis()
                ),
            ));
        }
        match nodes {
            Ok(nodes) => Ok(SceneGraph::new(nodes)),
            Err(ReadError::Invalid { path, message }) => Err(Diagnostic::error(
                codes::SCENE_INVALID,
                format!("render() returned an invalid scene: {message}"),
            )
            .with_path(path)),
            Err(ReadError::TooMany) => Err(Diagnostic::error(
                codes::SCENE_TOO_LARGE,
                format!("render() returned more than {max_nodes} nodes"),
            )),
            Err(ReadError::TooDeep { path }) => Err(Diagnostic::error(
                codes::SCENE_TOO_DEEP,
                format!(
                    "render() nested nodes deeper than {} levels",
                    crate::scene::MAX_DEPTH
                ),
            )
            .with_path(path)),
            Err(ReadError::Abort(e)) => Err(Diagnostic::error(
                codes::ENGINE,
                format!("reading the scene failed: {e}"),
            )),
        }
    }

    /// Re-evaluates `frames` in order and then in reverse, bypassing the frame cache, and fails
    /// with `CW0307` when a frame's scene differs: `render` kept state between frames (in a
    /// module variable, say), so scrubbing, caching and parallel export would disagree.
    ///
    /// # Errors
    /// The first frame's error, or `CW0307` naming the frame that changed.
    pub fn check_pure(&mut self, inputs: &[FrameInput<'_>]) -> Result<(), Diagnostic> {
        let mut forward = Vec::with_capacity(inputs.len());
        for input in inputs {
            let props = self.prepare(input)?.1;
            forward.push(self.render(input, props)?.hash());
        }
        for (input, hash) in inputs.iter().zip(forward).rev() {
            let props = self.prepare(input)?.1;
            if self.render(input, props)?.hash() != hash {
                return Err(Diagnostic::error(
                    codes::IMPURE,
                    format!(
                        "render() gave a different scene for frame {} the second time",
                        input.frame
                    ),
                )
                .with_help(
                    "render must be a pure function of ctx: keep no state in module variables",
                ));
            }
        }
        Ok(())
    }

    /// Checks the input and props; returns the frame-cache key and the JS props.
    fn prepare(
        &mut self,
        input: &FrameInput<'_>,
    ) -> Result<(FrameKey, Persistent<Value<'static>>), Diagnostic> {
        if !input.size.is_valid() {
            return Err(Diagnostic::error(
                codes::ENGINE,
                "the scene size must be positive",
            ));
        }
        if input.frames < 1 {
            return Err(Diagnostic::error(
                codes::ENGINE,
                "an instance is at least one frame long",
            ));
        }
        let json = serde_json::to_string(input.props).unwrap_or_default();
        let hash = SceneHash(*blake3::hash(json.as_bytes()).as_bytes());
        if !self.props_cache.iter().any(|e| e.hash == hash) {
            self.schema.validate(input.props).map_err(|mut errors| {
                let first = errors.remove(0);
                if errors.is_empty() {
                    first
                } else {
                    let more = errors.len();
                    let mut d = first;
                    let _ = write!(d.message, " (and {more} more)");
                    d
                }
            })?;
        }
        let key = FrameKey {
            props: hash,
            frame: input.frame,
            frames: input.frames,
            rate: (input.rate.num(), input.rate.den()),
            size: (input.size.w.to_bits(), input.size.h.to_bits()),
            seed: input.seed,
        };
        let props = self.props_value(&json, hash)?;
        Ok((key, props))
    }

    /// The warnings of the last evaluated frame.
    #[must_use]
    pub fn last_warnings(&self) -> &[Diagnostic] {
        &self.last_warnings
    }

    /// The console lines of the last evaluated frame.
    #[must_use]
    pub fn last_logs(&self) -> &[LogLine] {
        &self.last_logs
    }

    /// The frame from the cache, or rendered and remembered; `true` when it was cached.
    fn eval_cached(
        &mut self,
        input: &FrameInput<'_>,
    ) -> Result<(Arc<SceneGraph>, bool), Diagnostic> {
        let (key, props) = self.prepare(input)?;
        if let Some(scene) = self.cached(&key) {
            self.last_warnings.clear();
            self.last_logs.clear();
            return Ok((scene, true));
        }
        let scene = Arc::new(self.render(input, props)?);
        self.remember(key, Arc::clone(&scene));
        Ok((scene, false))
    }

    fn cached(&self, key: &FrameKey) -> Option<Arc<SceneGraph>> {
        self.frames.get(key).cloned()
    }

    fn remember(&mut self, key: FrameKey, scene: Arc<SceneGraph>) {
        if self.limits.frame_cache == 0 {
            return;
        }
        if self.frames.insert(key, scene).is_none() {
            self.frame_order.push_back(key);
        }
        while self.frame_order.len() > self.limits.frame_cache {
            if let Some(old) = self.frame_order.pop_front() {
                self.frames.remove(&old);
            }
        }
    }
}

impl std::fmt::Debug for QuickJsRuntime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("QuickJsRuntime")
            .field("id", &self.description.id)
            .field("limits", &self.limits)
            .finish_non_exhaustive()
    }
}

impl SceneRuntime for QuickJsRuntime {
    fn description(&self) -> &CompositionDescription {
        &self.description
    }

    fn try_eval(&mut self, input: &FrameInput<'_>) -> Result<Arc<SceneGraph>, Diagnostic> {
        self.eval_cached(input).map(|(scene, _)| scene)
    }

    fn eval(&mut self, input: &FrameInput<'_>) -> Frame {
        let result = self.eval_cached(input);
        let cached = matches!(result, Ok((_, true)));
        let result = result.map(|(scene, _)| scene);
        let warnings = std::mem::take(&mut self.last_warnings);
        let logs = std::mem::take(&mut self.last_logs);
        match result {
            Ok(scene) => Frame {
                scene,
                error: None,
                warnings,
                logs,
                cached,
            },
            Err(e) => {
                tracing::debug!(id = %self.description.id, frame = input.frame, error = %e, "composition frame failed");
                Frame {
                    scene: Arc::new(placeholder(input.size, &e)),
                    error: Some(e),
                    warnings,
                    logs,
                    cached: false,
                }
            }
        }
    }
}

/// Borrowed pieces of a runtime, enough to run a guarded call.
struct Parts<'a> {
    ctx: &'a Context,
    rt: &'a Runtime,
    guard: &'a Guard,
    compiled: &'a Compiled,
    limits: &'a Limits,
}

impl Parts<'_> {
    /// Runs `f` under the time limit `limit` and `fuel`; a JS exception becomes a diagnostic.
    fn guarded<T>(
        &self,
        limit: Duration,
        fuel: Option<u64>,
        f: impl for<'js> FnOnce(&Ctx<'js>) -> rquickjs::Result<T>,
    ) -> Result<T, Diagnostic> {
        let g = self.guard;
        g.fired.set(false);
        g.out_of_fuel.set(false);
        g.fuel_end
            .set(fuel.map(|f| g.polls.get().saturating_add(f)));
        let start = Instant::now();
        g.deadline.set(Some(start + limit));
        let result = self
            .ctx
            .with(|ctx| f(&ctx).map_err(|e| self.classify(&ctx, &e, limit)));
        g.deadline.set(None);
        g.fuel_end.set(None);
        let result = match result {
            // An interrupt can end a microtask without failing the call that ran it; the
            // budget was still spent.
            Ok(_) if g.fired.get() => Err(self.timeout(limit, false)),
            // The interrupt is polled in bytecode and the regex engine only: a long native
            // builtin (a huge default sort) can return after the limit. It still failed.
            Ok(_) if start.elapsed() > limit => Err(self.timeout(limit, true)),
            other => other,
        };
        if result.is_err() {
            // Reclaim what an aborted call left (reference counting frees the rest).
            self.rt.run_gc();
        }
        result
    }

    fn timeout(&self, limit: Duration, late: bool) -> Diagnostic {
        let g = self.guard;
        let mut d = if g.out_of_fuel.get() {
            Diagnostic::error(
                codes::TIMEOUT,
                format!(
                    "the frame used more than its CPU budget ({} million steps) and was stopped",
                    self.limits.fuel.unwrap_or_default() / 100
                ),
            )
        } else {
            Diagnostic::error(
                codes::TIMEOUT,
                format!(
                    "the frame took longer than {} ms and was stopped",
                    limit.as_millis()
                ),
            )
        };
        if late {
            d.message = format!(
                "the frame took longer than {} ms (inside a built-in function, which cannot be interrupted)",
                limit.as_millis()
            );
        }
        d.with_help("render must be a quick pure function of ctx: look for an endless loop or very large data")
    }

    fn classify(&self, ctx: &Ctx<'_>, err: &rquickjs::Error, limit: Duration) -> Diagnostic {
        match err {
            rquickjs::Error::Exception => {
                let t = thrown(ctx);
                if self.guard.fired.get() {
                    return self.timeout(limit, false);
                }
                self.exception(&t)
            }
            rquickjs::Error::Allocation => Diagnostic::error(
                codes::OUT_OF_MEMORY,
                format!(
                    "the composition ran out of memory (limit {} MiB)",
                    self.limits.memory_bytes >> 20
                ),
            ),
            other => {
                if self.guard.fired.get() {
                    return self.timeout(limit, false);
                }
                Diagnostic::error(
                    codes::ENGINE,
                    format!("the composition runtime failed: {other}"),
                )
            }
        }
    }

    /// Maps a JS stack (`at f (file:line:col)`) back to the sources: the frames, and the first
    /// position inside the composition's own files.
    fn map_stack(&self, stack: &str) -> (Vec<String>, Option<(String, u32, u32)>) {
        let mut frames = Vec::new();
        let mut first = None;
        for line in stack.lines() {
            let Some(rest) = line.trim().strip_prefix("at ") else {
                continue;
            };
            let (func, place) = match rest.rfind(" (") {
                Some(i) if rest.ends_with(')') => (&rest[..i], &rest[i + 2..rest.len() - 1]),
                _ => ("<anonymous>", rest),
            };
            let mut parts = place.rsplitn(3, ':');
            let col = parts.next().and_then(|c| c.parse::<u32>().ok());
            let line_no = parts.next().and_then(|c| c.parse::<u32>().ok());
            let file = parts.next().unwrap_or(place);
            match (self.compiled.has_file(file), line_no, col) {
                (true, Some(l), Some(c)) => {
                    let (sl, sc) = self.compiled.original(file, l, c).unwrap_or((l, c));
                    if first.is_none() {
                        first = Some((file.to_string(), sl, sc));
                    }
                    frames.push(format!("{func} ({file}:{sl}:{sc})"));
                }
                _ => frames.push(format!("{func} ({place})")),
            }
            if frames.len() >= 20 {
                break;
            }
        }
        (frames, first)
    }

    fn exception(&self, t: &Thrown) -> Diagnostic {
        let (stack, at) = t
            .stack
            .as_deref()
            .map_or((Vec::new(), None), |s| self.map_stack(s));
        let text = format!("{}: {}", t.name, t.message);
        let mut d = match t.code.as_deref() {
            Some("CW0310") => Diagnostic::error(codes::SANDBOX, text)
                .with_help("compositions have no I/O, clock, timers or code generation; see cutweave_compose::sandbox"),
            Some("CW0305") => Diagnostic::error(codes::ASYNC_RENDER, text),
            _ if t.name == "InternalError" && t.message.contains("out of memory") => Diagnostic::error(
                codes::OUT_OF_MEMORY,
                format!(
                    "the composition ran out of memory (limit {} MiB)",
                    self.limits.memory_bytes >> 20
                ),
            ),
            _ if t.name == "RangeError" && t.message.contains("call stack") => {
                Diagnostic::error(codes::STACK_OVERFLOW, text).with_help("look for unbounded recursion")
            }
            _ => Diagnostic::error(codes::EXCEPTION, text),
        };
        if let Some((file, line, col)) = at {
            d = d.at(file, line, col);
        }
        d.stack = stack;
        d
    }
}

/// QuickJS values as a [`Source`]: the host reads the returned node objects straight from the
/// heap (S4b finding 3: about 5× cheaper than JSON), matching property names by atom.
struct QjsSource<'js, 'c> {
    atoms: HashMap<Atom<'js>, Field, AtomHash>,
    subtrees: &'c mut SubtreeCache,
}

/// Atoms hash as their 32-bit id: a multiply is enough.
#[derive(Clone, Copy, Default)]
struct AtomHash;

impl std::hash::BuildHasher for AtomHash {
    type Hasher = AtomHasher;
    fn build_hasher(&self) -> AtomHasher {
        AtomHasher(0)
    }
}

struct AtomHasher(u64);

impl std::hash::Hasher for AtomHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for b in bytes {
            self.0 = (self.0 ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3);
        }
    }
    fn write_u32(&mut self, n: u32) {
        self.0 = u64::from(n).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    }
}

/// The most items read from one array or object (a scene has at most 5,000 nodes).
const MAX_ITEMS: usize = 10_000;

impl<'js, 'c> QjsSource<'js, 'c> {
    fn new(ctx: &Ctx<'js>, subtrees: &'c mut SubtreeCache) -> rquickjs::Result<QjsSource<'js, 'c>> {
        let mut atoms = HashMap::with_capacity_and_hasher(Field::ALL.len(), AtomHash);
        for f in Field::ALL {
            atoms.insert(Atom::from_str(ctx.clone(), f.name())?, *f);
        }
        Ok(QjsSource { atoms, subtrees })
    }
}

impl<'js> Source for QjsSource<'js, '_> {
    type Value = Value<'js>;
    type Abort = rquickjs::Error;

    fn view(&mut self, v: Value<'js>) -> rquickjs::Result<View<Value<'js>>> {
        self.view_js(&v)
    }

    fn intern(&mut self, node: Node) -> Arc<Node> {
        self.subtrees.intern(node)
    }
}

impl<'js> QjsSource<'js, '_> {
    fn view_js(&mut self, v: &Value<'js>) -> rquickjs::Result<View<Value<'js>>> {
        Ok(match v.type_of() {
            Type::Uninitialized | Type::Undefined => View::Undefined,
            Type::Null => View::Null,
            Type::Bool => View::Bool(v.as_bool().unwrap_or_default()),
            Type::Int => View::Number(f64::from(v.as_int().unwrap_or_default())),
            Type::Float => View::Number(v.as_float().unwrap_or(f64::NAN)),
            Type::String => match v.as_string() {
                Some(s) => View::String(s.to_string()?),
                None => View::Other("a string"),
            },
            Type::Array => {
                let Some(a) = v.as_array() else {
                    return Ok(View::Other("an array"));
                };
                if a.len() > MAX_ITEMS {
                    return Ok(View::Other("an array of more than 10,000 items"));
                }
                View::Array(a.iter::<Value>().collect::<rquickjs::Result<Vec<_>>>()?)
            }
            Type::Object => {
                let Some(o) = v.as_object() else {
                    return Ok(View::Other("an object"));
                };
                let props = o.props::<Atom, Value>();
                let mut entries = Vec::with_capacity(props.size_hint().0.min(MAX_ITEMS));
                for prop in props {
                    let (atom, value) = prop?;
                    if value.is_undefined() {
                        continue;
                    }
                    if entries.len() >= MAX_ITEMS {
                        return Ok(View::Other("an object with more than 10,000 properties"));
                    }
                    let key = match self.atoms.get(&atom) {
                        Some(f) => Key::Known(*f),
                        None => Key::Unknown(atom.to_string()?),
                    };
                    entries.push((key, value));
                }
                View::Object(entries)
            }
            Type::Function | Type::Constructor => View::Other("a function"),
            Type::Symbol => View::Other("a symbol"),
            Type::BigInt => View::Other("a bigint"),
            Type::Promise => View::Other("a promise"),
            _ => View::Other("an unsupported value"),
        })
    }
}
